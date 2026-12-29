import Diagonal

/-!
Each term j supplies a separate vector of weights on every axis. Sparse
coefficients are represented as a list of monomials before collection.
The prover uses a single shared tensor in every term and round.
-/
namespace Route
open Lean.Grind Gap
variable {E J : Type} [Field E]

structure Axis (J E : Type) where
  K : Nat
  w : J → Nat → E

abbrev Data (E : Type) := List Nat → E

def rows : List (Axis J E) → List (List Nat)
  | [] => [[]]
  | a :: rest => (rows rest).flatMap fun y => (List.range a.K).map fun i => i::y

def weight (j : J) : List (Axis J E) → List Nat → E
  | [], _ => 1
  | _ :: _, [] => 0
  | a :: rest, i :: y => a.w j i * weight j rest y

def linearForm (a : List (Axis J E)) (d : Data E) (j : J) :=
  sum (rows a) fun x => d x * weight j a x

def claim (js : List J) (a : List (Axis J E)) (d : Data E) (c : J → E) :=
  sum js fun j => c j * linearForm a d j

def slice (d : Data E) (y : List Nat) (i : Nat) := d (i::y)

def foldData (a : Axis J E) (d : Data E) (t : E) : Data E :=
  fun y => ev (words (slice d y) a.K) t

def foldCoeff (a : Axis J E) (c : J → E) (t : E) (j : J) :=
  c j * ev (weights (a.w j) a.K) t

def message (js : List J) (a : Axis J E) (rest : List (Axis J E)) (d : Data E)
    (c : J → E) : Polynomial E :=
  js.flatMap fun j => (rows rest).flatMap fun y =>
    term a.K (c j * weight j rest y) (slice d y) (a.w j)

theorem claim_linear (js : List J) (a : List (Axis J E)) (d : Data E)
    (c b : J → E) (s : E) :
    claim js a d (fun j => c j+s*b j) = claim js a d c + s*claim js a d b := by
  unfold claim
  rw [←sum_mul,←sum_add]
  apply sum_congr
  intro j
  grind

theorem claim_four (f g p q : J) (a : List (Axis J E)) (d : Data E) (c : J → E) :
    claim [f,g,p,q] a d c =
      c f * linearForm a d f + c g * linearForm a d g +
      c p * linearForm a d p + c q * linearForm a d q := by
  simp only [claim,sum]
  grind

theorem split_form (a : Axis J E) (rest : List (Axis J E)) (d : Data E) (j : J) :
    linearForm (a::rest) d j =
    sum (rows rest) (fun y => weight j rest y * dot (slice d y) (a.w j) a.K) := by
  rw [linearForm,rows,sum_flatMap]
  apply sum_congr
  intro y
  rw [sum_map,sum_range,dot_total,←total_scaled]
  apply total_congr
  intro i _
  rw [weight,slice]
  grind

theorem middle (js : List J) (a : Axis J E) (rest : List (Axis J E)) (d : Data E)
    (c : J → E) (hk : 0<a.K) :
    coeff (message js a rest d c) (a.K-1) = claim js (a::rest) d c := by
  rw [message,sum_coeff,claim]
  apply sum_congr
  intro j
  rw [sum_coeff,split_form,←sum_mul]
  apply sum_congr
  intro y
  rw [term_coeff _ _ _ _ hk]
  grind

theorem next_claim (js : List J) (a : Axis J E) (rest : List (Axis J E)) (d : Data E)
    (c : J → E) (t : E) :
    ev (message js a rest d c) t =
      claim js rest (foldData a d t) (foldCoeff a c t) := by
  rw [message,sum_ev,claim]
  apply sum_congr
  intro j
  rw [sum_ev,linearForm,←sum_mul]
  apply sum_congr
  intro y
  rw [term_ev,foldCoeff,foldData]
  grind

theorem message_bound (js : List J) (a : Axis J E) (rest : List (Axis J E))
    (d : Data E) (c : J → E) : below (message js a rest d c) (2*(a.K-1)+1) :=
  sum_below _ _ _ fun _ => sum_below _ _ _ fun _ => term_bound _ _ _ _

theorem folded_data (a : Axis J E) (d : Data E) (t : E) (y : List Nat) :
    foldData a d t y = total (fun i => d (i::y) * t^i) a.K :=
  words_ev (slice d y) a.K t

theorem folded_coeff (a : Axis J E) (c : J → E) (t : E) (j : J) :
    foldCoeff a c t j = c j * total (fun i => a.w j i*t^(a.K-1-i)) a.K := by
  rw [foldCoeff,weights_ev]

/-- A false incoming claim can transition to the correct outgoing claim
only at roots of the difference from the honest round polynomial. -/
theorem round_count (js : List J) (a : Axis J E) (rest : List (Axis J E))
    (d : Data E) (c : J → E) (hk : 0<a.K) (received : Polynomial E)
    (hr : below received (2*(a.K-1)+1))
    (bad : coeff received (a.K-1) ≠ claim js (a::rest) d c)
    (ts : List E) (hn : ts.Nodup)
    (h : ∀ t ∈ ts, ev received t =
      claim js rest (foldData a d t) (foldCoeff a c t)) :
    ts.length ≤ 2*(a.K-1) := by
  have hm := message_bound js a rest d c
  have hd : below (neg (message js a rest d c)) (2*(a.K-1)+1) := by
    intro x hx
    obtain ⟨y,hy,rfl⟩ := List.mem_map.mp hx
    exact hm y hy
  have hz : coeff (received ++ neg (message js a rest d c)) (a.K-1) ≠ 0 := by
    rw [coeff_append,coeff_neg,middle js a rest d c hk]
    grind
  apply roots_bound (below_append hr hd) hz hn
  intro t ht
  rw [ev_append,ev_neg,next_claim,h t ht]
  grind

end Route
