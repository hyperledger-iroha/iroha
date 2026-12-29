import Routing

/-!
The verifier already has the incoming claim, so the middle coefficient can
be omitted. A terminal division is justified only for a nonzero multiplier.
-/
namespace Route
open Lean.Grind Gap
variable {E J : Type} [Field E]

def reconstruct (K : Nat) (lo hi : Polynomial E) (incoming t : E) :=
  ev lo t + t^(K-1)*incoming + t^K * ev hi t

theorem split_round (js : List J) (a : Axis J E) (rest : List (Axis J E)) (d : Data E)
    (c : J → E) (hk : 0<a.K) :
    let p := message js a rest d c
    let lo := low p (a.K-1)
    let hi := high p (a.K-1)
    below lo (a.K-1) ∧ below hi (a.K-1) ∧
    ∀ t, reconstruct a.K lo hi (claim js (a::rest) d c) t =
      claim js rest (foldData a d t) (foldCoeff a c t) := by
  refine ⟨below_low _ _,below_high (message_bound js a rest d c),?_⟩
  intro t
  have h := split_eval (message js a rest d c) (a.K-1) t
  rw [middle js a rest d c hk,show a.K-1+1=a.K by omega,next_claim] at h
  exact h.symm

def multiplier (js : List J) (axes : List (Axis J E)) (c : J → E) (u : Nat → E) :=
  sum js (fun j => c j * reversedProduct j axes u)

theorem multiplier_eq (js : List J) (axes : List (Axis J E)) (c : J → E) (u : Nat → E) :
    sum js (finishCoeff axes c u) = multiplier js axes c u :=
  sum_congr _ (coefficient_identity axes c u)

theorem terminal (js : List J) (axes : List (Axis J E)) (c : J → E) (u : Nat → E)
    (ps : List (Polynomial E)) (incoming v w : E)
    (h1 : verify js axes c u ps incoming v) (h2 : verify js axes c u ps incoming w) :
    v * multiplier js axes c u = w * multiplier js axes c u := by
  rw [←multiplier_eq]
  induction axes generalizing c u ps incoming with
  | nil =>
    cases ps with
    | nil =>
      rw [verify] at h1 h2
      rw [finishCoeff,←h1,←h2]
    | cons p ps => simp [verify] at h1
  | cons a rest ih =>
    cases ps with
    | nil => simp [verify] at h1
    | cons p ps =>
      rw [verify] at h1 h2
      rw [finishCoeff]
      exact ih _ _ _ _ h1.2.2.2 h2.2.2.2

/-- A nonzero multiplier makes the final value unique for a fixed transcript. -/
theorem unique_end (js : List J) (axes : List (Axis J E)) (c : J → E) (u : Nat → E)
    (ps : List (Polynomial E)) (incoming v w : E)
    (h1 : verify js axes c u ps incoming v) (h2 : verify js axes c u ps incoming w)
    (hn : multiplier js axes c u ≠ 0) : v = w := by
  have h := terminal js axes c u ps incoming v w h1 h2
  have := cancel_product hn (show multiplier js axes c u * (v-w) = 0 by grind)
  grind

theorem honest_end (js : List J) (axes : List (Axis J E)) (d : Data E)
    (c : J → E) (u : Nat → E) (hk : ∀ a ∈ axes, 0<a.K)
    (v : E) (h : verify js axes c u (transcript js axes d c u) (claim js axes d c) v)
    (hn : multiplier js axes c u ≠ 0) :
    v = sum (rows axes) (fun x => d x * monomial u x) :=
  unique_end js axes c u _ _ v (evaluate axes d u) h (complete js axes d c u hk) hn

/-- The terminal field operation, with its explicit precondition. -/
theorem recover (incoming v m : E) (h : incoming = v*m) (hn : m ≠ 0) :
    incoming/m = v := by
  have := Field.mul_inv_cancel hn
  rw [Field.div_eq_mul_inv,h]
  grind

end Route
