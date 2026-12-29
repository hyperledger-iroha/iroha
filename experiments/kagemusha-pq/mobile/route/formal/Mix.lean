import Std

/-!
Enumerate m independent coefficients from a finite list. For any fixed
nonzero discrepancy vector the zero fiber has size at most N^(m−1).
A coefficient that is disabled by a slot is modeled by a zero discrepancy.
-/
namespace Route.Mix
open Lean.Grind
open scoped Classical
variable {E : Type} [Field E]

def value : List E → List E → E
  | a :: ds, x :: xs => a*x + value ds xs
  | _, _ => 0

/-- If supplied and true component values are fixed, their two mixed
claims differ by the mix of their componentwise differences. -/
theorem difference (a b m : List E) (h : a.length=b.length) :
    value a m - value b m = value (List.zipWith (fun x y => x-y) a b) m := by
  induction a generalizing b m with
  | nil =>
    cases b with
    | nil => simp only [value,List.zipWith_nil_left]; grind
    | cons y ys => simp at h
  | cons x xs ih =>
    cases b with
    | nil => simp at h
    | cons y ys =>
      rw [List.length_cons,List.length_cons] at h
      cases m with
      | nil => simp only [List.zipWith_cons_cons,value]; grind
      | cons c cs =>
        simp only [List.zipWith_cons_cons,value]
        rw [←ih ys cs (by omega)]
        grind

def draws (s : List E) : Nat → List (List E)
  | 0 => [[]]
  | k+1 => (draws s k).flatMap fun xs => s.map fun x => x::xs

noncomputable def zeroAt (d : List E) (x : List E) := decide (value d x = 0)

omit [Field E] in
theorem rectangular (xs : List (List E)) (s : List E) :
    (xs.flatMap fun vs => s.map fun x => x::vs).length = xs.length * s.length := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    rw [List.flatMap_cons,List.length_append,List.length_map,ih,List.length_cons,Nat.succ_mul]
    omega

omit [Field E] in
theorem draw_count (s : List E) (k : Nat) :
    (draws s k).length = s.length^k := by
  induction k with
  | zero => simp [draws]
  | succ k ih => rw [draws,rectangular,ih,Nat.pow_succ]

omit [Field E] in
theorem draw_size (s : List E) (k : Nat) (x : List E) (hx : x ∈ draws s k) :
    x.length = k := by
  induction k generalizing x with
  | zero =>
    simp only [draws,List.mem_singleton] at hx
    rw [hx]; rfl
  | succ k ih =>
    obtain ⟨ys,hy,hx'⟩ := List.mem_flatMap.mp hx
    obtain ⟨a,_,rfl⟩ := List.mem_map.mp hx'
    rw [List.length_cons,ih ys hy]

/-- Fix every other coefficient, including any constant contribution. -/
theorem pivot {a x y c : E} (ha : a ≠ 0)
    (hx : a*x+c=0) (hy : a*y+c=0) : x = y := by
  have := Field.mul_inv_cancel ha
  grind

theorem one_hit (s : List E) (hn : s.Nodup) (a c : E) (ha : a ≠ 0) :
    (s.filter (fun x => decide (a*x+c=0))).length ≤ 1 := by
  let xs := s.filter (fun x => decide (a*x+c=0))
  have hd : xs.Nodup := hn.sublist List.filter_sublist
  have hx : ∀ x ∈ xs, a*x+c=0 := fun _ h => of_decide_eq_true (List.mem_filter.mp h).2
  change xs.length ≤ 1
  generalize xs = ys at hd hx ⊢
  cases ys with
  | nil => simp
  | cons x ys =>
    cases ys with
    | nil => simp
    | cons y ys =>
      have h := pivot ha (hx x (by simp)) (hx y (by simp))
      subst y
      exact False.elim ((List.nodup_cons.mp hd).1 (by simp))

theorem head_nonzero (s : List E) (hn : s.Nodup) (a : E) (ha : a ≠ 0)
    (d : List E) (tails : List (List E)) :
    ((tails.flatMap fun xs => s.map fun x => x::xs).filter (zeroAt (a::d))).length ≤
      tails.length := by
  induction tails with
  | nil => simp
  | cons xs rest ih =>
    rw [List.flatMap_cons,List.filter_append,List.length_append,List.filter_map,
      List.length_map,List.length_cons]
    have h : (s.filter (zeroAt (a::d) ∘ (fun x => x::xs))).length ≤ 1 :=
      one_hit s hn a (value d xs) ha
    omega

theorem head_zero (s : List E) (d : List E) (tails : List (List E)) :
    ((tails.flatMap fun xs => s.map fun x => x::xs).filter (zeroAt (0::d))).length =
      (tails.filter (zeroAt d)).length*s.length := by
  induction tails with
  | nil => simp
  | cons xs rest ih =>
    rw [List.flatMap_cons,List.filter_append,List.length_append,List.filter_map,
      List.length_map,ih]
    have same : zeroAt (0::d) ∘ (fun x => x::xs) = fun _ => zeroAt d xs := by
      funext x
      simp only [Function.comp_def,zeroAt,value]
      have h : (0:E)*x+value d xs=value d xs := by grind
      simp only [h]
    rw [same]
    cases h : zeroAt d xs with
    | false => simp [h]
    | true =>
      have hs : s.filter (fun _ => true) = s := List.filter_eq_self.mpr (fun _ _ => rfl)
      rw [hs,List.filter_cons_of_pos h,List.length_cons,Nat.succ_mul]
      omega

theorem cancellation (s : List E) (hn : s.Nodup) (d : List E) (hd : ∃ a ∈ d, a ≠ 0) :
    ((draws s d.length).filter (zeroAt d)).length * s.length ≤ s.length^d.length := by
  induction d with
  | nil => simp at hd
  | cons a d ih =>
    rw [List.length_cons,draws,Nat.pow_succ]
    apply Nat.mul_le_mul_right
    by_cases ha : a=0
    · subst a
      rw [head_zero]
      apply ih
      obtain ⟨b,hb,hnz⟩ := hd
      exact ⟨b,(List.mem_cons.mp hb).resolve_left hnz,hnz⟩
    · exact Nat.le_trans (head_nonzero s hn a ha d (draws s d.length))
        (Nat.le_of_eq (draw_count s d.length))

/-- In an inactive slot only indices 52 and 53, the inherited reads, are eligible. -/
def slot (active : Bool) (fresh : List E) (inherited : E × E) : List E :=
  (if active then fresh else List.replicate 52 0) ++ [inherited.1,inherited.2]

theorem slot_width (flag : Bool) (xs : List E) (hx : xs.length=52) (x : E × E) :
    (slot flag xs x).length = 54 := by
  cases flag <;> simp [slot,hx]

theorem eligible (flag : Bool) (xs : List E) (x : E × E) :
    (∃ a ∈ slot flag xs x, a ≠ 0) ↔
      (flag = true ∧ ∃ a ∈ xs, a ≠ 0) ∨ x.1 ≠ 0 ∨ x.2 ≠ 0 := by
  constructor
  · rintro ⟨a,ha,hne⟩
    rcases List.mem_append.mp ha with h|h
    · cases flag with
      | true => exact .inl ⟨rfl,a,h,hne⟩
      | false => simp [hne] at h
    · simp at h
      rcases h with rfl|rfl
      · exact .inr (.inl hne)
      · exact .inr (.inr hne)
  · rintro (⟨h,a,ha,hne⟩|h|h)
    · subst flag
      exact ⟨a,List.mem_append.mpr (.inl ha),hne⟩
    · exact ⟨x.1,List.mem_append.mpr (.inr (by simp)),h⟩
    · exact ⟨x.2,List.mem_append.mpr (.inr (by simp)),h⟩

end Route.Mix
