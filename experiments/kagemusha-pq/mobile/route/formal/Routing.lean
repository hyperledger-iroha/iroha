import JointRound

/-!
Fold through a vector of separately indexed challenge coordinates.
The deterministic identities hold for every choice of those coordinates.
-/
namespace Route
open Lean.Grind Gap
variable {E J : Type} [Field E]

def tail (u : Nat → E) : Nat → E := fun i => u (i+1)

def monomial (u : Nat → E) : List Nat → E
  | [] => 1
  | i :: y => (u 0)^i * monomial (tail u) y

def evaluate (axes : List (Axis J E)) (d : Data E) (u : Nat → E) :=
  sum (rows axes) fun x => d x * monomial u x

def finishData : List (Axis J E) → Data E → (Nat → E) → E
  | [], d, _ => d []
  | a :: rest, d, u => finishData rest (foldData a d (u 0)) (tail u)

def finishCoeff : List (Axis J E) → (J → E) → (Nat → E) → (J → E)
  | [], c, _ => c
  | a :: rest, c, u => finishCoeff rest (foldCoeff a c (u 0)) (tail u)

def reversedProduct (j : J) : List (Axis J E) → (Nat → E) → E
  | [], _ => 1
  | a :: rest, u => total (fun i => a.w j i * (u 0)^(a.K-1-i)) a.K *
      reversedProduct j rest (tail u)

theorem evaluate_fold (a : Axis J E) (rest : List (Axis J E)) (d : Data E) (u : Nat → E) :
    evaluate (a::rest) d u = evaluate rest (foldData a d (u 0)) (tail u) := by
  unfold evaluate
  rw [rows,sum_flatMap]
  apply sum_congr
  intro y
  rw [sum_map,sum_range,folded_data]
  have h : total (fun i => d (i::y) * (u 0)^i) a.K * monomial (tail u) y =
      monomial (tail u) y * total (fun i => d (i::y) * (u 0)^i) a.K := by grind
  rw [h,←total_scaled]
  apply total_congr
  intro i _
  rw [monomial]
  grind

theorem data_identity (axes : List (Axis J E)) (d : Data E) (u : Nat → E) :
    finishData axes d u = evaluate axes d u := by
  induction axes generalizing d u with
  | nil => simp only [finishData,evaluate,rows,sum,monomial]; grind
  | cons a rest ih => rw [finishData,ih,evaluate_fold]

theorem coefficient_identity (axes : List (Axis J E)) (c : J → E) (u : Nat → E) (j : J) :
    finishCoeff axes c u j = c j * reversedProduct j axes u := by
  induction axes generalizing c u with
  | nil => simp only [finishCoeff,reversedProduct]; grind
  | cons a rest ih =>
    rw [finishCoeff,ih,folded_coeff,reversedProduct]
    grind

def powerAxes (j : J) : List (Axis J E) → (Nat → E) → Prop
  | [], _ => True
  | a :: rest, u =>
    (∀ i, i < a.K → a.w j i = (u 0)^i) ∧ powerAxes j rest (tail u)

theorem power_weights (axes : List (Axis J E)) (u : Nat → E) (j : J)
    (h : powerAxes j axes u) (x : List Nat) (hx : x ∈ rows axes) :
    weight j axes x = monomial u x := by
  induction axes generalizing u x with
  | nil =>
    simp only [rows,List.mem_singleton] at hx
    rw [hx,weight,monomial]
  | cons a rest ih =>
    obtain ⟨y,hy,hx'⟩ := List.mem_flatMap.mp hx
    obtain ⟨i,hi,rfl⟩ := List.mem_map.mp hx'
    rw [powerAxes] at h
    rw [weight,monomial,h.1 i (List.mem_range.mp hi),ih (tail u) h.2 y hy]

/-- The existing fixed D(u) reads are separable terms in exactly the same
claim as the fresh projections. Only the enumerated addresses are needed. -/
theorem existing_read (axes : List (Axis J E)) (d : Data E) (u : Nat → E)
    (j : J) (h : powerAxes j axes u) :
    linearForm axes d j = evaluate axes d u := by
  have hs (xs : List (List Nat)) (hx : ∀ x ∈ xs, weight j axes x = monomial u x) :
      sum xs (fun x => d x * weight j axes x) = sum xs (fun x => d x * monomial u x) := by
    induction xs with
    | nil => rfl
    | cons x xs ih =>
      rw [sum,sum,hx x (by simp),ih (fun y hy => hx y (List.mem_cons_of_mem _ hy))]
  exact hs (rows axes) (power_weights axes u j h)

theorem routed_four (f g p q : J) (axes : List (Axis J E)) (d : Data E)
    (c : J → E) (u v : Nat → E) (hp : powerAxes p axes u) (hq : powerAxes q axes v) :
    claim [f,g,p,q] axes d c =
      c f * linearForm axes d f + c g * linearForm axes d g +
      c p * evaluate axes d u + c q * evaluate axes d v := by
  rw [claim_four,existing_read axes d u p hp,existing_read axes d v q hq]

def transcript (js : List J) : List (Axis J E) → Data E → (J → E) →
    (Nat → E) → List (Polynomial E)
  | [], _, _, _ => []
  | a :: rest, d, c, u => message js a rest d c ::
      transcript js rest (foldData a d (u 0)) (foldCoeff a c (u 0)) (tail u)

def verify (js : List J) : List (Axis J E) → (J → E) → (Nat → E) →
    List (Polynomial E) → E → E → Prop
  | [], c, _, [], incoming, final => incoming = final * sum js c
  | a :: rest, c, u, p :: ps, incoming, final =>
    0 < a.K ∧ below p (2*(a.K-1)+1) ∧ coeff p (a.K-1) = incoming ∧
    verify js rest (foldCoeff a c (u 0)) (tail u) ps (ev p (u 0)) final
  | _, _, _, _, _, _ => False

theorem trace_length (js : List J) (axes : List (Axis J E)) (d : Data E)
    (c : J → E) (u : Nat → E) :
    (transcript js axes d c u).length = axes.length := by
  induction axes generalizing d c u with
  | nil => rfl
  | cons a rest ih => rw [transcript,List.length_cons,List.length_cons,ih]

theorem complete (js : List J) (axes : List (Axis J E)) (d : Data E)
    (c : J → E) (u : Nat → E) (hk : ∀ a ∈ axes, 0<a.K) :
    verify js axes c u (transcript js axes d c u) (claim js axes d c)
      (evaluate axes d u) := by
  induction axes generalizing d c u with
  | nil =>
    simp only [transcript,verify,claim,linearForm,evaluate,rows,weight,monomial,sum]
    rw [←sum_mul]
    apply sum_congr
    intro j
    grind
  | cons a rest ih =>
    rw [transcript,verify,next_claim,evaluate_fold]
    have ha := hk a (by simp)
    exact ⟨ha,message_bound _ _ _ _ _,middle _ _ _ _ _ ha,
      ih _ _ _ (fun b hb => hk b (List.mem_cons_of_mem _ hb))⟩

end Route
