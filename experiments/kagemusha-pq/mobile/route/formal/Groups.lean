import Adaptive

/-!
Either fresh projection may itself be a sum of many separable terms.
Term labels can include a projection identifier, so that each group has
its own coefficients and weights. All groups use the same D.
-/
namespace Route
open Lean.Grind Gap
variable {E J : Type} [Field E]

theorem claim_append (js ks : List J) (axes : List (Axis J E)) (d : Data E) (c : J → E) :
    claim (js ++ ks) axes d c = claim js axes d c + claim ks axes d c := by
  unfold claim
  rw [sum_append]

theorem routed_groups (first second : List J) (p q r s : J) (axes : List (Axis J E))
    (d : Data E) (c : J → E) (u v w z : Nat → E) (hp : powerAxes p axes u)
    (hq : powerAxes q axes v) (hr : powerAxes r axes w) (hs : powerAxes s axes z) :
    claim (first ++ second ++ [p,q,r,s]) axes d c =
      claim first axes d c + claim second axes d c +
      c p * evaluate axes d u + c q * evaluate axes d v +
      c r * evaluate axes d w + c s * evaluate axes d z := by
  rw [claim_append,claim_append,claim_four,existing_read axes d u p hp,
    existing_read axes d v q hq,existing_read axes d w r hr,existing_read axes d z s hs]
  grind

def sizes := [128,128,128,256,64,64]

def slots : List Nat → Nat
  | [] => 0
  | k :: rest => 2*(k-1) + slots rest

omit [Field E] in
theorem charge_eq (axes : List (Axis J E)) :
    charge axes = slots (axes.map Axis.K) := by
  induction axes with
  | nil => rfl
  | cons a rest ih => rw [charge,List.map_cons,slots,ih]

omit [Field E] in
theorem six_widths (axes : List (Axis J E)) (shape : axes.map Axis.K = sizes) :
    axes.length = 6 ∧ charge axes = 1524 ∧ 16 * charge axes = 24384 := by
  have h := congrArg List.length shape
  rw [List.length_map] at h
  rw [charge_eq,shape]
  exact ⟨h,by decide,by decide⟩

theorem six_rounds (js : List J) (s : List E) (hn : s.Nodup)
    (send : List E → Polynomial E) (axes : List (Axis J E))
    (shape : axes.map Axis.K = sizes)
    (d : Data E) (c : J → E) (incoming : E) (bad : incoming ≠ claim js axes d c) :
    accepted js s send axes [] d c incoming * s.length ≤ 1524 * s.length^6 := by
  have h := adaptive_count js s hn send axes [] d c incoming bad
  obtain ⟨hl,hc,_⟩ := six_widths axes shape
  rw [hl,hc] at h
  exact h

end Route
