import Groups
import Mix

/-!
Conditional composition of the initial mix with the six routing rounds.
A slot has 52 projection discrepancies and two inherited discrepancies.
A missing projection disables its first 52 entries. The draw count always
includes both full 54-word blocks, even if some draws are ignored.
-/
namespace Route.Mix
open Lean.Grind Gap
open scoped Classical
variable {E J : Type} [Field E]

def errors (left right : Bool) (xs ys : List E) (x y : E × E) :=
  slot left xs x ++ slot right ys y

def nonzero (left right : Bool) (xs ys : List E) (x y : E × E) :=
  ((left = true ∧ ∃ a ∈ xs, a ≠ 0) ∨ x.1 ≠ 0 ∨ x.2 ≠ 0) ∨
  ((right = true ∧ ∃ a ∈ ys, a ≠ 0) ∨ y.1 ≠ 0 ∨ y.2 ≠ 0)

theorem errors_size (left right : Bool) (xs ys : List E) (x y : E × E)
    (hx : xs.length=52) (hy : ys.length=52) :
    (errors left right xs ys x y).length = 108 := by
  rw [errors,List.length_append,slot_width left xs hx x,slot_width right ys hy y]

theorem errors_nonzero (left right : Bool) (xs ys : List E) (x y : E × E)
    (h : nonzero left right xs ys x y) :
    ∃ a ∈ errors left right xs ys x y, a ≠ 0 := by
  rcases h with h|h
  · obtain ⟨a,ha,hne⟩ := (eligible left xs x).mpr h
    exact ⟨a,List.mem_append.mpr (Or.inl ha),hne⟩
  · obtain ⟨a,ha,hne⟩ := (eligible right ys y).mpr h
    exact ⟨a,List.mem_append.mpr (Or.inr ha),hne⟩

theorem two_slots (s : List E) (hn : s.Nodup) (left right : Bool) (xs ys : List E) (x y : E × E)
    (hx : xs.length=52) (hy : ys.length=52) (h : nonzero left right xs ys x y) :
    ((draws s 108).filter (zeroAt (errors left right xs ys x y))).length * s.length ≤
      s.length^108 := by
  have hc := cancellation s hn _ (errors_nonzero left right xs ys x y h)
  rw [errors_size left right xs ys x y hx hy] at hc
  exact hc

/-- Count only histories in the enumerated domain. Conditions on the
mixing implementation are needed solely for assignments of length 108. -/
theorem branches (s : List E) (d : List E) (hd : d.length=108)
    (cost : List E → Nat)
    (ha : ∀ m, m.length=108 → cost m ≤ s.length^6)
    (hg : ∀ m, m.length=108 → value d m ≠ 0 → cost m*s.length ≤ 1524*s.length^6)
    (hc : ((draws s 108).filter (zeroAt d)).length * s.length ≤ s.length^108) :
    ((draws s 108).map cost).sum * s.length ≤ 1525*s.length^114 := by
  let ext := fun m : List E => if m.length = d.length then cost m else 0
  have h1 : ∀ m, ext m ≤ s.length^6 := by
    intro m
    unfold ext
    split
    · exact ha m (by omega)
    · exact Nat.zero_le _
  have h2 : ∀ m, zeroAt d m = false → ext m*s.length ≤ 1524*s.length^6 := by
    intro m hz
    unfold ext
    split
    · exact hg m (by omega) (of_decide_eq_false hz)
    · simp
  have ht := sum_branches (draws s 108) (zeroAt d) ext s.length
    (s.length^6) (1524*s.length^6) h1 h2
  have he : (draws s 108).map ext = (draws s 108).map cost := by
    apply List.map_congr_left
    intro m hm
    exact if_pos (Eq.trans (draw_size s 108 m hm) hd.symm)
  rw [he,draw_count] at ht
  apply Nat.le_trans ht
  rw [Nat.mul_comm (s.length^6) s.length,←Nat.mul_assoc]
  have h := Nat.mul_le_mul_right (s.length^6) hc
  apply Nat.le_trans (Nat.add_le_add_right h _)
  rw [Nat.mul_comm 1524 (s.length^6),←Nat.mul_assoc,←Nat.pow_add]
  exact Nat.le_of_eq (by
    change s.length^114 + s.length^114 * 1524 = 1525 * s.length^114
    rw [Nat.succ_mul,Nat.mul_comm 1524,Nat.add_comm])

/-- The combined terms may depend on this batch's 108 mix coefficients.
A sender also sees every prior coordinate before choosing the next message. -/
structure Batch (J E : Type) where
  labels : List E → List J
  axes : List E → List (Axis J E)
  coeffs : List E → J → E
  incoming : List E → E
  send : List E → List E → Polynomial E

namespace Batch

variable (b : Batch J E)

def valid (d : Data E) (e : List E) :=
  ∀ m : List E, m.length=108 →
    (b.axes m).map Axis.K = sizes ∧
    b.incoming m - claim (b.labels m) (b.axes m) d (b.coeffs m) = value e m

noncomputable def cost (d : Data E) (s m : List E) :=
  accepted (b.labels m) s (b.send m) (b.axes m) [] d (b.coeffs m) (b.incoming m)

theorem combined (s : List E) (hn : s.Nodup)
    (e : List E) (he : e.length=108) (hne : ∃ a ∈ e, a ≠ 0)
    (d : Data E) (h : b.valid d e) :
    ((draws s 108).map (b.cost d s)).sum * s.length ≤ 1525*s.length^114 := by
  have hc := cancellation s hn e hne
  rw [he] at hc
  apply branches s e he _ _ _ hc
  · intro m hm
    have ht := total_trials (b.labels m) s (b.send m) (b.axes m)
      [] d (b.coeffs m) (b.incoming m)
    rw [(six_widths _ (h m hm).1).1] at ht
    exact ht
  · intro m hm hv
    obtain ⟨shape,linear⟩ := h m hm
    apply six_rounds (b.labels m) s hn (b.send m) _ shape d (b.coeffs m) (b.incoming m)
    intro eq
    apply hv
    rw [←linear,eq]
    grind

end Batch
end Route.Mix
