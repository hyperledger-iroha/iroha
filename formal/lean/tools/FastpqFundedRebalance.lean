import FastpqFundedRotations
import FastpqFundedBalance

/-! The indexed FundedPaths::rebalance. A recursive call has updated one
child edge. The parent is still live, but its height may be stale. After
the first refresh, both signed balance tests use actual cached heights.
An inner rotation of an AVL child preserves its height, so updating the
edge without refreshing the parent again is valid. -/
namespace Fastpq.Security.FundedRebalance
open FundedArena (Arena Interval sentinel Valid Active updated)
open FundedTree (Tree Span height rotL rotR rebalance items)
open FundedRotations (View Frame span put refresh rotateL rotateR balance
  unpack excludes member widen composed unchanged difference relinked)
open FundedBalance (AVL)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def childDelta (a : Arena) (i : Nat) (isLeft : Bool) : Option Int := do
  let n ← a.nodes[i]?
  balance a (if isLeft then n.left else n.right)

def turn (a : Arena) (i : Nat) (isLeft : Bool) : Option Arena := do
  let n ← a.nodes[i]?
  let (j,b) ← if isLeft then rotateL a n.left else rotateR a n.right
  let row ← b.nodes[i]?
  return put b i (if isLeft then {row with left := j} else {row with right := j})

def repair (a : Arena) (i : Nat) : Option (Nat × Arena) := do
  let d ← balance a i
  if 1 < d then
    let child ← childDelta a i true
    let b ← if child < 0 then turn a i true else some a
    rotateR b i
  else if d < -1 then
    let child ← childDelta a i false
    let b ← if 0 < child then turn a i false else some a
    rotateL b i
  else return (i,a)

def run (a : Arena) (i : Nat) := (refresh a i).bind fun b => repair b i

def Refines (a : Arena) (ids : List Nat) (t : Tree) (op : Option (Nat × Arena)) :=
  ∃ j b, op = some (j,b) ∧ Frame a b ids ∧ View b j t ids

private theorem tight {n : Interval} {h : Nat} (cache : n.height.toNat = h + 1) :
    n.height ≠ 0 := by
  intro zero
  rw [zero] at cache
  change 0 = h + 1 at cache
  omega

private theorem separate {ls rs : List Nat} {i} (nd : (ls ++ i :: rs).Nodup) :
    (∀ j ∈ ls, j ∉ rs) ∧ (∀ j ∈ rs, j ∉ ls) := by
  have h := (List.nodup_append.mp nd).2.2
  exact ⟨fun j l r => h j l j (List.mem_cons_of_mem _ r) rfl,
    fun j r l => h j l j (List.mem_cons_of_mem _ r) rfl⟩

private theorem subframe {a b i j l x r p y q ids} (v : View a i (.node l x r) ids)
    (w : View b j (.node p y q) ids) (f : Frame a b [i,j]) :
    Frame a b ids := by
  refine widen f ?_
  intro x h
  simp only [List.mem_cons,List.not_mem_nil,or_false] at h
  rcases h with rfl|rfl
  · exact member v
  · exact member w

private theorem put_same {a i n} (read : a.nodes[i]? = some n) (v : Interval) :
    (put a i v).nodes[i]? = some v :=
  List.getElem?_set_self (List.getElem?_eq_some_iff.mp read).choose

/-- A left-heavy parent may need to rotate its left child first. -/
theorem inner_left {a i p x q y r z s ids}
    (view : View a i (.node (.node p x (.node q y r)) z s) ids)
    (gap : height (.node q y r) = height p + 1) :
    ∃ b, turn a i true = some b ∧ Frame a b ids ∧
      View b i (.node (rotL (.node p x (.node q y r))) z s) ids := by
  obtain ⟨n,ls,rs,rfl,idx,read,rfl,cache,nd,lhs,rhs⟩ := unpack view
  obtain ⟨j,b,step,f,v⟩ :=
    FundedRotations.left_of_right_heavy lhs (by omega)
  have localFrame := subframe lhs v f
  obtain ⟨ne,_⟩ := excludes nd
  have old : b.nodes[i]? = some n := (localFrame.keep _ ne).trans read
  let row := {n with left := j}
  have g : Frame b (put b i row) [i] :=
    FundedRotations.put_frame ⟨_,old,tight cache⟩ (tight cache)
  have keep := unchanged rhs localFrame (separate nd).2
  have eq : height (rotL (.node p x (.node q y r))) =
      height (.node p x (.node q y r)) := by
    simp only [rotL,height] at gap ⊢
    omega
  refine ⟨put b i row,?_, composed localFrame g ?_,
    .node idx (put_same old _) rfl ?_ nd
      (FundedRotations.outside v g ne) (FundedRotations.outside keep g (excludes nd).2)⟩
  · simp [turn,read,step,old,row]
  · simp; grind
  · rw [eq]
    exact cache

theorem inner_right {a i p x q y r z s ids}
    (view : View a i (.node p x (.node (.node q y r) z s)) ids)
    (gap : height (.node q y r) = height s + 1) :
    ∃ b, turn a i false = some b ∧ Frame a b ids ∧
      View b i (.node p x (rotR (.node (.node q y r) z s))) ids := by
  obtain ⟨n,ls,rs,rfl,idx,read,rfl,cache,nd,lhs,rhs⟩ := unpack view
  obtain ⟨j,b,step,f,v⟩ :=
    FundedRotations.right_of_left_heavy rhs (by omega)
  have localFrame := subframe rhs v f
  obtain ⟨_,ne⟩ := excludes nd
  have old : b.nodes[i]? = some n := (localFrame.keep _ ne).trans read
  let row := {n with right := j}
  have g : Frame b (put b i row) [i] :=
    FundedRotations.put_frame ⟨_,old,tight cache⟩ (tight cache)
  have keep := unchanged lhs localFrame (separate nd).1
  have eq : height (rotR (.node (.node q y r) z s)) =
      height (.node (.node q y r) z s) := by
    simp only [rotR,height] at gap ⊢
    omega
  refine ⟨put b i row,?_, composed localFrame g ?_,
    .node idx (put_same old _) rfl ?_ nd
      (FundedRotations.outside keep g (excludes nd).1) (FundedRotations.outside v g ne)⟩
  · simp [turn,read,step,old,row]
  · simp; grind
  · rw [eq]
    exact cache

private theorem final_right {a i l x m y r ids}
    (view : View a i (.node (.node l x m) y r) ids)
    (heavy : height r < height (.node l x m)) :
    Refines a ids (rotR (.node (.node l x m) y r)) (rotateR a i) := by
  obtain ⟨j,b,step,frame,v⟩ := FundedRotations.right_of_left_heavy view heavy
  exact ⟨j,b,step,subframe view v frame,v⟩

private theorem final_left {a i l x m y r ids}
    (view : View a i (.node l x (.node m y r)) ids)
    (heavy : height l < height (.node m y r)) :
    Refines a ids (rotL (.node l x (.node m y r))) (rotateL a i) := by
  obtain ⟨j,b,step,frame,v⟩ := FundedRotations.left_of_right_heavy view heavy
  exact ⟨j,b,step,subframe view v frame,v⟩

private theorem chain {a b ids t op} (frame : Frame a b ids) (h : Refines b ids t op) :
    Refines a ids t op := by
  obtain ⟨j,c,step,next,v⟩ := h
  exact ⟨j,c,step,composed frame next (by simp),v⟩

private theorem left_delta {a i p x q y r ids}
    (h : View a i (.node (.node p x q) y r) ids) :
    childDelta a i true = some ((height p : Int) - height q) := by
  obtain ⟨_,_,_,_,_,read,_,_,_,lhs,_⟩ := unpack h
  simp [childDelta,read,(difference lhs).1]

private theorem right_delta {a i l x p y q ids}
    (h : View a i (.node l x (.node p y q)) ids) :
    childDelta a i false = some ((height p : Int) - height q) := by
  obtain ⟨_,_,_,_,_,read,_,_,_,_,rhs⟩ := unpack h
  simp [childDelta,read,(difference rhs).1]

theorem repaired {a i l x r ids} (view : View a i (.node l x r) ids) (hl : AVL l) (hr : AVL r) :
    Refines a ids (rebalance l x r) (repair a i) := by
  have d := (difference view).1
  by_cases left : height r + 1 < height l
  · have lgt : 1 < (height l : Int) - height r := by omega
    simp only [rebalance,left,repair,d,lgt,Option.bind_eq_bind,Option.bind_some,↓reduceIte]
    cases l with
    | nil => simp [height] at left
    | node p y q =>
      obtain ⟨_,_,_,upper⟩ := hl
      simp only [left_delta view,Option.bind_some]
      by_cases inner : height p < height q
      · have lt : (height p : Int) - height q < 0 := by omega
        simp only [inner,lt,↓reduceIte]
        cases q with
        | nil => simp [height] at inner
        | node u z v =>
          obtain ⟨b,turnStep,frame,updated⟩ := inner_left view (by omega)
          simp only [turnStep,Option.bind_some]
          apply chain frame
          apply final_right updated
          simp only [height] at left
          simp only [height]
          omega
      · have ge : ¬ (height p : Int) - height q < 0 := by omega
        simp only [inner,ge,↓reduceIte]
        exact final_right view (by omega)
  have le : ¬ 1 < (height l : Int) - height r := by omega
  by_cases right : height l + 1 < height r
  · have rgt : (height l : Int) - height r < -1 := by omega
    simp only [rebalance,left,right,repair,d,le,rgt,Option.bind_eq_bind,Option.bind_some,↓reduceIte]
    cases r with
    | nil => simp [height] at right
    | node p y q =>
      obtain ⟨_,_,upper,_⟩ := hr
      simp only [right_delta view,Option.bind_some]
      by_cases inner : height q < height p
      · have gt : 0 < (height p : Int) - height q := by omega
        simp only [inner,gt,↓reduceIte]
        cases p with
        | nil => simp [height] at inner
        | node u z v =>
          obtain ⟨b,turnStep,frame,updated⟩ := inner_right view (by omega)
          simp only [turnStep,Option.bind_some]
          apply chain frame
          apply final_left updated
          simp only [height] at right
          simp only [height]
          omega
      · have ge : ¬ 0 < (height p : Int) - height q := by omega
        simp only [inner,ge,↓reduceIte]
        exact final_left view (by omega)
  have ge : ¬ (height l : Int) - height r < -1 := by omega
  simp only [rebalance,left,right,repair,d,le,ge,Option.bind_eq_bind,Option.bind_some,↓reduceIte]
  exact ⟨i,a,rfl,⟨rfl,rfl,rfl,rfl,rfl,fun _ _ => rfl,fun h => h,fun e => e⟩,view⟩

private theorem finite {xs ys : List Nat} (nd : xs.Nodup) (sub : xs ⊆ ys) :
    xs.length ≤ ys.length := by
  induction xs generalizing ys with
  | nil => exact Nat.zero_le _
  | cons i is ih =>
    obtain ⟨ne,rest⟩ := List.nodup_cons.mp nd
    have inside := sub List.mem_cons_self
    have smaller := ih (ys := ys.erase i) rest (by
      intro j h
      exact (List.mem_erase_of_ne (by intro e; exact ne (e ▸ h))).mpr
        (sub (List.mem_cons_of_mem _ h)))
    rw [List.length_erase_of_mem inside] at smaller
    cases ys <;> simp_all

theorem capacity {a i t ids fs} (valid : Valid a fs) (v : View a i t ids) :
    (items t).length < 2^64 := by
  obtain ⟨nd,len,_⟩ := FundedRotations.ownership v
  have small := finite (ys := List.range sentinel) nd (by
    intro j h
    exact List.mem_range.mpr (FundedRotations.represented valid v j h).1)
  rw [List.length_range,len] at small
  exact Nat.lt_succ_of_le small

private theorem identity {a : Arena} {i n} (read : a.nodes[i]? = some n) :
    put a i n = a := by
  obtain ⟨h,rfl⟩ := List.getElem?_eq_some_iff.mp read
  simp [put,List.set_getElem_self h]

/-- The caller has already installed the updated child index. No
assumption on the old height is needed beyond the slot being live. -/
theorem run_ok {a : Arena} {fs i n ls rs l r}
    (valid : Valid a fs) (idx : i ≠ sentinel) (read : a.nodes[i]? = some n)
    (live : n.height ≠ 0) (nd : (ls ++ i :: rs).Nodup)
    (lhs : View a n.left l ls) (rhs : View a n.right r rs) (hl : AVL l) (hr : AVL r) :
    Refines a (ls ++ i :: rs) (rebalance l (span n) r) (run a i) := by
  have fits := FundedBalance.refresh_fits l r hl hr (capacity valid lhs) (capacity valid rhs)
  obtain ⟨b,step,frame,view⟩ :=
    relinked id idx read live live lhs rhs nd fits
  have beginStep : refresh a i = some b := by
    simpa [FundedRotations.relink,read,identity read] using step
  rw [run,beginStep,Option.bind_some]
  exact chain (widen frame (by simp)) (repaired view hl hr)

/-- Combining the height invariant and the indexed execution gives
the next balanced subtree on the same backing and the same free list. -/
theorem balanced {a : Arena} {fs i n ls rs l r}
    (valid : Valid a fs) (idx : i ≠ sentinel) (read : a.nodes[i]? = some n)
    (live : n.height ≠ 0) (nd : (ls ++ i :: rs).Nodup)
    (lhs : View a n.left l ls) (rhs : View a n.right r rs) (hl : AVL l) (hr : AVL r)
    (bl : height l ≤ height r + 2) (br : height r ≤ height l + 2) :
    let t := rebalance l (span n) r
    ∃ j b, run a i = some (j,b) ∧ Valid b fs ∧ AVL t ∧
      Frame a b (ls ++ i :: rs) ∧ View b j t (ls ++ i :: rs) := by
  obtain ⟨j,b,h,f,v⟩ := run_ok valid idx read live nd lhs rhs hl hr
  exact ⟨j,b,h,f.valid valid,(FundedBalance.restored l _ r hl hr bl br).1,f,v⟩

end Fastpq.Security.FundedRebalance
