import Ranges
import Interval
import LayoutTest

/-!
The physical mask, the stacked correction and the fixed-input layout test
use the same coefficients. The ordinary class count c excludes 72 labels.
A source position means a physically addressable slot, even if its value is
zero. These are field identities on given arrays, with no authentication or
challenge-generation claim.
-/
namespace Gap.Scoped
open Lean.Grind
variable {K : Type} {pos : Nat → Nat} {c : Nat}

/-- Forbidden indices are precisely those outside the scatter and panel. -/
theorem excluded (ok : Support.Layout pos) (cut : Ranges.cutOK c) (j : Nat) :
    Interval.exclude (c+72) j = true ↔ ¬Ranges.present pos c j := by
  rw [Ranges.coverage ok cut, Interval.exclude, decide_eq_true_eq]
  rfl

/-- Equivalently, look up addresses of actual scatter entries. -/
theorem outside (ok : Support.Layout pos) (cut : Ranges.cutOK c) (v p b : Nat → K) (j : Nat) :
    Interval.exclude (c+72) j = true ↔
      ¬((∃ z ∈ Support.compact pos c v p b, z.1.1 = j) ∨ Ranges.panel j) := by
  rw [Ranges.compact_coverage ok cut, Interval.exclude, decide_eq_true_eq]
  rfl

variable [Field K]

/-- Compact expansion already vanishes at forbidden indices. Replacing
    the panel preserves those zeros, including the internal panel gaps. -/
theorem scatter (ok : Support.Layout pos) (cut : Ranges.cutOK c) (v p b A L R : Nat → K)
    (j : Nat) (out : ¬Ranges.present pos c j) :
    Panel.Y (Support.expand (Support.compact pos c v p b)) A L R j = 0 := by
  obtain ⟨blank, off⟩ := Ranges.outside ok cut v p b j
    (fun h => out ((Ranges.coverage ok cut j).mpr h))
  unfold Panel.Y Panel.put
  split
  · unfold Ranges.panel at off
    have base : Panel.base = 1048448 := by decide
    unfold Panel.data
    rw [if_neg (by omega), if_neg (by omega), if_neg (by omega)]
  · exact blank

/-- Field correction on the four physical blocks. Keep the two endpoint
    terms separate from the masked source sum. -/
theorem correction (cut : Ranges.cutOK c) (y u v : Nat → K) (t : K) :
    dot (Stack.four 20 y (fun _ => 0) u v)
      (Interval.layout t 20 (Panel.base+32) (Interval.forbidden (c+72))) (2^22) =
    ev (LayoutTest.poly (2^20) (Interval.exclude (c+72)) y (u 0) (v (2^20-1))) t := by
  rw [Interval.layout_dot _ _ _ _ 20 _ _ (by decide),
      Interval.masked _ _ _ _ cut.2 (by decide), LayoutTest.poly, ev, ev]
  unfold LayoutTest.masked
  grind

def amend (w : Nat → K) (c : Nat) (t η : K) (j : Nat) :=
  w j + η*Interval.layout t 20 (Panel.base+32) (Interval.forbidden (c+72)) j

/-- Evaluate that weight off the Boolean cube by subtracting the occupied
    prefix and seven allowed runs from the full geometric product. -/
theorem extension (cut : Ranges.cutOK c) (b w : Nat → K) (t η : K) :
    mle b 22 (amend w c t η) =
    mle b 22 w + η*((1-b 21)*(1-b 20)*
      (Interval.P b t 20 - Interval.endpoint b t 20 (c+72) -
        Interval.ranges b t 20 Interval.runs - t^(2^20+1 : Nat)*chi b 20 (Panel.base+32)) +
      b 21*((1-b 20)*t^(2^20+1 : Nat)*chi b 20 0 +
        b 20*t^(2^20 : Nat)*chi b 20 (2^20-1))) := by
  unfold amend
  rw [Interval.combined_mle, Interval.evaluate, Interval.complement _ _ _ cut.2]

variable {F E : Type} [Field F] [Field E]
open LayoutTest (Test)
variable (p : Test F E K)

theorem endpoints (ok : Support.Layout pos) (cut : Ranges.cutOK c)
    (mask : p.forbid = Interval.exclude (c+72)) :
    (∀ j, coeff p.layout j = 0) ↔
      (∀ j, j < 2^20 → ¬Ranges.present pos c j → p.a.first.source j = 0) ∧
      p.firstU = p.a.first.L 0 ∧ p.lastV = 0 := by
  rw [p.endpoints, p.a.length, mask]
  simp only [excluded ok cut]

/-- When the fixed source is constructed by the scatter, only the two
    endpoint conditions remain. No source reconstruction is assumed in
    the converse direction of the preceding theorem. -/
theorem compact_endpoints (ok : Support.Layout pos) (cut : Ranges.cutOK c)
    (mask : p.forbid = Interval.exclude (c+72)) (v z b : Nat → K)
    (fixed : p.a.first.p.x = Support.expand (Support.compact pos c v z b)) :
    (∀ j, coeff p.layout j = 0) ↔ p.firstU = p.a.first.L 0 ∧ p.lastV = 0 := by
  rw [endpoints p ok cut mask]
  refine ⟨And.right, fun h => ⟨?_, h⟩⟩
  intro j _ out
  unfold PanelQuery.Claim.source
  rw [fixed]
  exact scatter ok cut v z b _ _ _ j out

def table :=
  Stack.four 20 p.a.first.source (fun _ => 0)
    (fun j => p.a.first.p.e.up (p.a.U j)) (fun j => p.a.first.p.e.up (p.a.V j))

/-- The extension and the scalar test refer to this identical amended weight. -/
theorem amended_dot (cut : Ranges.cutOK c) (mask : p.forbid = Interval.exclude (c+72))
    (w : Nat → K) (t η : K) :
    dot (table p) (amend w c t η) (2^22) =
      dot (table p) w (2^22) + η*ev p.layout t := by
  unfold table amend Test.layout Test.firstU Test.lastV
  rw [p.a.length, mask, ← correction cut p.a.first.source
    (fun j => p.a.first.p.e.up (p.a.U j)) (fun j => p.a.first.p.e.up (p.a.V j)) t]
  rw [Interval.combined_dot, Interval.layout_dot _ _ _ _ 20 _ _ (by decide)]

/-- Any unamended dot with the stated residual gains exactly the layout
    test by changing only its weight. The public check remains mandatory. -/
theorem pass (cut : Ranges.cutOK c) (mask : p.forbid = Interval.exclude (c+72))
    (w : Nat → K) (rhs ρ σ t η : K)
    (base : dot (table p) w (2^22) - rhs = p.a.early ρ + σ*p.a.late ρ) :
    (p.a.first.p.publicCheck ∧ dot (table p) (amend w c t η) (2^22) = rhs) ↔
      p.pass ρ σ t η := by
  rw [amended_dot p cut mask, Test.pass, ← base]
  grind

end Gap.Scoped
#print axioms Gap.Scoped.excluded
#print axioms Gap.Scoped.outside
#print axioms Gap.Scoped.scatter
#print axioms Gap.Scoped.correction
#print axioms Gap.Scoped.extension
#print axioms Gap.Scoped.endpoints
#print axioms Gap.Scoped.compact_endpoints
#print axioms Gap.Scoped.amended_dot
#print axioms Gap.Scoped.pass
