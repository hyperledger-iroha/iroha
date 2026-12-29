import FastpqFundedTree

/-! Balance and cached-height obligations for the functional image of
`execution_effect/funded_paths.rs`. Heights count nodes. An update changes
one subtree by at most one level, so the parent needs at most the single
or double rotation chosen by the code. -/
namespace Fastpq.Security.FundedBalance
open FundedTree
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

def AVL : Tree → Prop
  | .nil => True
  | .node l _ r => AVL l ∧ AVL r ∧ height l ≤ height r + 1 ∧ height r ≤ height l + 1

theorem empty : AVL .nil := by trivial

/-- When both children are balanced, the temporary gap can be at most
two after a single recursive update. Restoring balance removes at most
one level. A parent already within one level keeps its height. -/
def Restored (l r t : Tree) : Prop :=
  AVL t ∧ height t ≤ max (height l) (height r) + 1 ∧
  max (height l) (height r) ≤ height t ∧
  (height l ≤ height r + 1 → height r ≤ height l + 1 →
    height t = max (height l) (height r) + 1)

theorem restored (l : Tree) (x : Span) (r : Tree) (hl : AVL l) (hr : AVL r)
    (bl : height l ≤ height r + 2) (br : height r ≤ height l + 2) :
    Restored l r (rebalance l x r) := by
  unfold rebalance
  split
  · rename_i heavy
    cases l with
    | nil => simp [height] at heavy
    | node a y b =>
      obtain ⟨ha,hb,ab,ba⟩ := hl
      simp only [height] at heavy bl br
      dsimp only
      split
      · rename_i inner
        cases b with
        | nil => simp [height] at inner
        | node u z v =>
          obtain ⟨hu,hv,uv,vu⟩ := hb
          simp only [height] at ab ba inner heavy bl br
          simp only [Restored,rotL,rotR,AVL,height,ha,hu,hv,hr,true_and]
          repeat' apply And.intro
          all_goals omega
      · simp only [Restored,rotR,AVL,height,ha,hb,hr,true_and]
        repeat' apply And.intro
        all_goals omega
  split
  · rename_i heavy
    cases r with
    | nil => simp [height] at heavy
    | node a y b =>
      obtain ⟨ha,hb,ab,ba⟩ := hr
      simp only [height] at heavy bl br
      dsimp only
      split
      · rename_i inner
        cases a with
        | nil => simp [height] at inner
        | node u z v =>
          obtain ⟨hu,hv,uv,vu⟩ := ha
          simp only [height] at ab ba inner heavy bl br
          simp only [Restored,rotR,rotL,AVL,height,hl,hu,hv,hb,true_and]
          repeat' apply And.intro
          all_goals omega
      · simp only [Restored,rotL,AVL,height,hl,ha,hb,true_and]
        repeat' apply And.intro
        all_goals omega
  · exact ⟨⟨hl,hr,by omega,by omega⟩,Nat.le_refl _, Nat.le_succ _, fun _ _ => rfl⟩

theorem added (t : Tree) (x : Span) (h : AVL t) :
    AVL (add t x) ∧ height t ≤ height (add t x) ∧ height (add t x) ≤ height t + 1 := by
  induction t with
  | nil => simp [add, AVL, height]
  | node l y r il ir =>
    obtain ⟨hl,hr,bl,br⟩ := h
    rw [add,height]
    split
    · obtain ⟨next,ge,le⟩ := il hl
      obtain ⟨valid,upper,lower,eq⟩ :=
        restored (add l x) y r next hr (by omega) (by omega)
      refine ⟨valid,?_,by omega⟩
      by_cases short : height (add l x) ≤ height r + 1
      · rw [eq short (by omega)]; omega
      · omega
    split
    · exact ⟨⟨hl,hr,bl,br⟩, Nat.le_refl _, Nat.le_succ _⟩
    · obtain ⟨next,ge,le⟩ := ir hr
      obtain ⟨valid,upper,lower,eq⟩ :=
        restored l y (add r x) hl next (by omega) (by omega)
      refine ⟨valid,?_,by omega⟩
      by_cases short : height (add r x) ≤ height l + 1
      · rw [eq (by omega) short]; omega
      · omega

private theorem missing (r : Tree) (h : minimum r = none) : r = .nil := by
  cases r with
  | nil => rfl
  | node a y b =>
    rw [minimum] at h
    cases minimum a <;> simp_all

theorem erased (t : Tree) (k : Nat) (h : AVL t) :
    AVL (erase t k) ∧ height (erase t k) ≤ height t ∧ height t ≤ height (erase t k) + 1 := by
  induction t generalizing k with
  | nil => simp [erase, AVL, height]
  | node l x r il ir =>
    obtain ⟨hl,hr,bl,br⟩ := h
    unfold erase
    rw [height]
    split
    · obtain ⟨next,le,ge⟩ := il k hl
      obtain ⟨valid,upper,lower,eq⟩ :=
        restored (erase l k) x r next hr (by omega) (by omega)
      refine ⟨valid,by omega,?_⟩
      by_cases short : height r ≤ height (erase l k) + 1
      · rw [eq (by omega) short]; omega
      · omega
    have right (z : Span) (d : Nat) :
        AVL (rebalance l z (erase r d)) ∧
        height (rebalance l z (erase r d)) ≤ max (height l) (height r) + 1 ∧
        max (height l) (height r) + 1 ≤ height (rebalance l z (erase r d)) + 1 := by
      obtain ⟨next,le,ge⟩ := ir d hr
      obtain ⟨valid,upper,lower,eq⟩ :=
        restored l z (erase r d) hl next (by omega) (by omega)
      refine ⟨valid,by omega,?_⟩
      by_cases short : height l ≤ height (erase r d) + 1
      · rw [eq short (by omega)]; omega
      · omega
    split
    · exact right x k
    cases l with
    | nil => simpa [height] using hr
    | node u y v =>
      cases no : minimum r with
      | none =>
        rw [missing r no]
        simpa [height] using hl
      | some z => exact right z z.lo

/-- Every two levels at least double the number of external leaves. -/
theorem density (t : Tree) (h : AVL t) :
    2 ^ (height t / 2) ≤ (items t).length + 1 := by
  induction t with
  | nil => decide
  | node l x r il ir =>
    obtain ⟨hl,hr,bl,br⟩ := h
    let n := min (height l / 2) (height r / 2)
    have left : 2 ^ n ≤ (items l).length + 1 :=
      Nat.le_trans (Nat.pow_le_pow_right (by decide) (Nat.min_le_left ..)) (il hl)
    have right : 2 ^ n ≤ (items r).length + 1 :=
      Nat.le_trans (Nat.pow_le_pow_right (by decide) (Nat.min_le_right ..)) (ir hr)
    have growth : height (.node l x r) / 2 ≤ n + 1 := by
      rw [height]; unfold n; omega
    apply Nat.le_trans (Nat.pow_le_pow_right (by decide) growth)
    rw [Nat.pow_succ,items,List.length_append,List.length_cons]
    omega

/-- Even a table with a full 64-bit node count keeps the stored height
below 130. This leaves room for local height refresh during a rotation. -/
theorem bounded (t : Tree) (h : AVL t) (capacity : (items t).length < 2^64) :
    height t ≤ 129 := by
  have low := density t h
  by_cases tall : 65 ≤ height t / 2
  · have absurd := Nat.pow_le_pow_right (n := 2) (by decide) tall
    omega
  · omega

theorem refresh_fits (l r : Tree) (hl : AVL l) (hr : AVL r)
    (left : (items l).length < 2^64) (right : (items r).length < 2^64) :
    max (height l) (height r) + 1 < 256 := by
  have a := bounded _ hl left
  have b := bounded _ hr right
  omega

/-- Every stored node height is representable. A rotation refreshes its
old root before its new root, so both resulting subtree heights matter. -/
def Fits : Tree → Prop
  | .nil => True
  | .node l x r => height (.node l x r) < 256 ∧ Fits l ∧ Fits r

private theorem descendants (t : Tree) (h : height t < 256) : Fits t := by
  induction t with
  | nil => trivial
  | node l x r il ir =>
    refine ⟨h,il ?_,ir ?_⟩ <;> rw [height] at h <;> omega

private theorem left_height (t : Tree) : height (rotL t) ≤ height t + 1 := by
  cases t with
  | nil => decide
  | node a x r =>
    cases r <;> simp only [rotL,height] <;> omega

private theorem right_height (t : Tree) : height (rotR t) ≤ height t + 1 := by
  cases t with
  | nil => decide
  | node l x c =>
    cases l <;> simp only [rotR,height] <;> omega

/-- Include the intermediate child rotation even when its result is not
itself balanced. Either final rotation, or no rotation, fits in u8. -/
theorem writes (l : Tree) (x : Span) (r : Tree) (hl : AVL l) (hr : AVL r)
    (left : (items l).length < 2^64) (right : (items r).length < 2^64)
    (a b : Tree) (aStep : a = l ∨ a = rotL l) (bStep : b = r ∨ b = rotR r) :
    Fits (.node a x b) ∧ Fits (rotR (.node a x b)) ∧ Fits (rotL (.node a x b)) := by
  have xh := bounded _ hl left
  have yh := bounded _ hr right
  have limitA : height a ≤ 130 := by
    have := left_height l
    rcases aStep with rfl|rfl <;> omega
  have limitB : height b ≤ 130 := by
    have := right_height r
    rcases bStep with rfl|rfl <;> omega
  have root : height (.node a x b) ≤ 131 := by rw [height]; omega
  have rl := left_height (.node a x b)
  have rr := right_height (.node a x b)
  exact ⟨descendants _ (by omega), descendants _ (by omega), descendants _ (by omega)⟩

end Fastpq.Security.FundedBalance
