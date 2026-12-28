import FastpqFundedRebalance
import FastpqFundedContents
import FastpqFundedIndex

/-! Indexed deletion in FundedPaths. The caller owns the incoming edge
or the arena root. A successful recursive call returns its replacement,
leaves the old backing intact and puts exactly one slot on the free list.
The two-child case writes both successor endpoints before descending.
Fuel bounds call depth and is discharged by the represented tree height. -/

namespace Fastpq.Security.FundedRemove
open FundedTree (Tree Span items height erase Ordered rebalance)
open FundedArena (Valid Arena Interval sentinel Edits Active release)
open FundedRotations (Frame View span put put_frame ownership excludes outside transported)
open FundedBalance (AVL)
set_option maxHeartbeats 1900000
set_option maxRecDepth 8192

def edge (n : Interval) (left : Bool) (j : Nat) :=
  if left then {n with left := j} else {n with right := j}

def finish (i : Nat) (left : Bool) (child : Option (Nat × Arena)) : Option (Nat × Arena) := do
  let (j,b) ← child
  let n ← b.nodes[i]?
  FundedRebalance.run (put b i (edge n left j)) i

def replace (a : Arena) (i : Nat) (n y : Interval) :=
  let m := {n with start := y.start}
  put (put a i m) i {m with stop := y.stop}

structure Shrunk (a : Arena) (fs ids : List Nat) (b : Arena) (js : List Nat) (d : Nat) : Prop where
  valid : Valid b (d :: fs)
  dropped : d ∈ ids
  subset : js ⊆ ids
  backing : b.backing = a.backing
  size : b.nodes.length = a.nodes.length
  root : b.root = a.root
  live : b.live + 1 = a.live
  keep : ∀ k, k ∉ ids → b.nodes[k]? = a.nodes[k]?
  edits : ∀ {init}, Edits init a → Edits init b

private def Out (a : Arena) (fs ids : List Nat) (t : Tree) (op : Option (Nat × Arena)) :=
  ∃ j b js d, op = some (j,b) ∧ View b j t js ∧ Shrunk a fs ids b js d

private theorem read_put {a : Arena} {i n} (h : a.nodes[i]? = some n) (m : Interval) :
    (put a i m).nodes[i]? = some m :=
  List.getElem?_set_self (List.getElem?_eq_some_iff.mp h).choose

private theorem framed {a b c fs ids js d} (s : Shrunk a fs ids b js d)
    (f : Frame b c js) : Shrunk a fs ids c js d :=
  ⟨f.valid s.valid,s.dropped,s.subset,f.backing.trans s.backing,f.size.trans s.size,
   f.root.trans s.root,by rw [f.live,s.live],
   fun k h => (f.keep k (fun e => h (s.subset e))).trans (s.keep k h),
   fun e => f.edits (s.edits e)⟩

private theorem prefixed {a b fs ids t op} (f : Frame a b ids) (done : Out b fs ids t op) :
    Out a fs ids t op := by
  obtain ⟨j,c,js,d,step,v,s⟩ := done
  exact ⟨j,c,js,d,step,v,s.valid,s.dropped,s.subset,s.backing.trans f.backing,
    s.size.trans f.size,s.root.trans f.root,s.live.trans f.live,
    fun k h => (s.keep k h).trans (f.keep k h),fun e => s.edits (f.edits e)⟩

private theorem separated {ls rs : List Nat} {i} (nd : (ls ++ i :: rs).Nodup) :
    (∀ j ∈ ls, j ∉ rs) ∧ (∀ j ∈ rs, j ∉ ls) := by
  have h := (List.nodup_append.mp nd).2.2
  exact ⟨fun j l r => h j l j (List.mem_cons_of_mem _ r) rfl,
    fun j r l => h j l j (List.mem_cons_of_mem _ r) rfl⟩

private theorem rebuilt {ls rs xs ys : List Nat} {i} (nd : (ls ++ i :: rs).Nodup)
    (l : xs ⊆ ls) (r : ys ⊆ rs) (ln : xs.Nodup) (rn : ys.Nodup) :
    (xs ++ i :: ys).Nodup ∧ (xs ++ i :: ys) ⊆ (ls ++ i :: rs) := by
  obtain ⟨left,right⟩ := excludes nd
  constructor
  · refine List.nodup_append.mpr ⟨ln,List.nodup_cons.mpr ⟨fun h => right (r h),rn⟩,?_⟩
    rintro j hj _ hk rfl
    rcases List.mem_cons.mp hk with rfl|h
    · exact left (l hj)
    exact (separated nd).1 _ (l hj) (r h)
  · intro k h
    simp only [List.mem_append,List.mem_cons] at h ⊢
    exact h.imp (fun e => l e) (Or.imp_right fun e => r e)

private theorem finish_ok {a b fs ids ls rs i n j d left l r}
    (s : Shrunk a fs ids b (ls ++ i :: rs) d)
    (idx : i ≠ sentinel) (read : b.nodes[i]? = some n) (live : n.height ≠ 0)
    (nd : (ls ++ i :: rs).Nodup)
    (lhs : View b (edge n left j).left l ls) (rhs : View b (edge n left j).right r rs)
    (hl : AVL l) (hr : AVL r) :
    Out a fs ids (rebalance l (span n) r) (finish i left (some (j,b))) := by
  let v := edge n left j
  have pos : v.height ≠ 0 := by cases left <;> exact live
  have eq : span v = span n := by cases left <;> rfl
  have f : Frame b (put b i v) [i] := put_frame ⟨_,read,live⟩ pos
  obtain ⟨k,c,run,g,view⟩ := FundedRebalance.run_ok (f.valid s.valid) idx
    (read_put read v) pos nd (outside lhs f (excludes nd).1) (outside rhs f (excludes nd).2) hl hr
  rw [eq] at view
  refine ⟨k,c,_,d,?_,view,framed (framed s (FundedRotations.widen f (by simp))) g⟩
  simp only [finish,Option.bind_eq_bind,Option.bind_some,read]
  exact run

private theorem left_ok {a b fs i n ls rs j js d l r}
    (idx : i ≠ sentinel) (read : a.nodes[i]? = some n) (live : n.height ≠ 0)
    (nd : (ls ++ i :: rs).Nodup) (lhs : View b j l js) (rhs : View a n.right r rs)
    (hl : AVL l) (hr : AVL r) (s : Shrunk a fs ls b js d) :
    Out a fs (ls ++ i :: rs) (rebalance l (span n) r) (finish i true (some (j,b))) := by
  obtain ⟨nd',sub⟩ := rebuilt nd s.subset (List.Subset.refl rs) (ownership lhs).1 (ownership rhs).1
  have read' := (s.keep i (excludes nd).1).trans read
  have rhs' := transported rhs (fun k h => s.keep k ((separated nd).2 k h))
  refine finish_ok (d := d) ?_ idx read' live nd' lhs rhs' hl hr
  exact ⟨s.valid,List.mem_append_left _ s.dropped,sub,s.backing,s.size,s.root,s.live,
    fun _ h => s.keep _ (fun e => h (List.mem_append_left _ e)),s.edits⟩

private theorem right_ok {a b fs i n ls rs j js d l r}
    (idx : i ≠ sentinel) (read : a.nodes[i]? = some n) (live : n.height ≠ 0)
    (nd : (ls ++ i :: rs).Nodup) (lhs : View a n.left l ls) (rhs : View b j r js)
    (hl : AVL l) (hr : AVL r) (s : Shrunk a fs rs b js d) :
    Out a fs (ls ++ i :: rs) (rebalance l (span n) r) (finish i false (some (j,b))) := by
  obtain ⟨nd',sub⟩ := rebuilt nd (List.Subset.refl ls) s.subset (ownership lhs).1 (ownership rhs).1
  have read' := (s.keep i (excludes nd).2).trans read
  have lhs' := transported lhs (fun k h => s.keep k ((separated nd).1 k h))
  have subR : rs ⊆ ls ++ i :: rs :=
    fun _ h => List.mem_append_right _ (List.mem_cons_of_mem _ h)
  refine finish_ok (d := d) ?_ idx read' live nd' lhs' rhs hl hr
  exact ⟨s.valid,subR s.dropped,sub,s.backing,s.size,s.root,s.live,
    fun _ h => s.keep _ (fun e => h (subR e)),s.edits⟩

private theorem single {a fs ids i j t js} (valid : Valid a fs) (live : Active a i)
    (mem : i ∈ ids) (child : View a j t js) (sub : js ⊆ ids) (ne : i ∉ js) :
    Out a fs ids t (some (j,release a i)) := by
  obtain ⟨_,count,back,root,keep⟩ := FundedArena.released_frame valid live
  refine ⟨_,_,_,i,rfl,transported child ?_,FundedArena.released valid live,mem,sub,back,
    List.length_set,root,count,?_,fun e => .drop e live⟩
  · exact fun k h => keep k (by intro eq; exact ne (eq ▸ h))
  exact fun k h => keep k (by intro eq; exact h (eq ▸ mem))

private theorem copied {a : Arena} {i n} (read : a.nodes[i]? = some n) (live : n.height ≠ 0)
    (y : Interval) :
    Frame a (replace a i n y) [i] ∧
    (replace a i n y).nodes[i]? = some {n with start := y.start, stop := y.stop} := by
  let m := {n with start := y.start}
  let o := {m with stop := y.stop}
  have f : Frame a (put a i m) [i] := put_frame ⟨_,read,live⟩ live
  have read' := read_put read m
  have g : Frame (put a i m) (put (put a i m) i o) [i] := put_frame ⟨_,read',live⟩ live
  exact ⟨FundedRotations.composed f g (fun _ h => ⟨h,h⟩),read_put read' o⟩

private theorem empty_index {a i ids} (h : View a i .nil ids) : i = sentinel := by
  cases h
  rfl

private theorem nonempty_index {a i ids l x r} (h : View a i (.node l x r) ids) :
    i ≠ sentinel := by
  cases h with
  | node ne => exact ne

/-- An absent result records an invalid descent, missing neighbour,
exhausted fuel or failed rotation. None occurs on a represented key. -/
def remove (a : Arena) (i k : Nat) : Nat → Option (Nat × Arena)
  | 0 => none
  | fuel+1 =>
    if i = sentinel then none else
      match a.nodes[i]? with
      | none => none
      | some n =>
        if k < (span n).lo then finish i true (remove a n.left k fuel)
        else if (span n).lo < k then finish i false (remove a n.right k fuel)
        else if n.left = sentinel then some (n.right,release a i)
        else if n.right = sentinel then some (n.left,release a i)
        else do
          let next ← FundedIndex.minimum a n.right (fuel+1)
          let y ← a.nodes[next]?
          finish i false (remove (replace a i n y) n.right (span y).lo fuel)

theorem removed {a fs i t ids x fuel}
    (valid : Valid a fs) (view : View a i t ids) (avl : AVL t) (ord : Ordered t)
    (present : x ∈ items t) (fit : height t ≤ fuel) :
    ∃ j b js d, remove a i x.lo fuel = some (j,b) ∧
      View b j (erase t x.lo) js ∧ Shrunk a fs ids b js d := by
  induction t generalizing a i ids x fuel with
  | nil => contradiction
  | node l z r il ir =>
    cases fuel with
    | zero => simp [height] at fit
    | succ f =>
      obtain ⟨n,ls,rs,rfl,idx,read,rfl,cache,nd,lhs,rhs⟩ := FundedRotations.unpack view
      have live : n.height ≠ 0 := by
        intro h
        rw [h] at cache
        change 0 = _ + 1 at cache
        omega
      obtain ⟨hl,hr,_,_⟩ := avl
      obtain ⟨ol,orr,lt,gt⟩ := FundedContents.node.mp ord
      rw [height] at fit
      have lf : height l ≤ f := by omega
      have rf : height r ≤ f := by omega
      change Out a fs (ls ++ i :: rs) (erase (.node l (span n) r) x.lo)
        (remove a i x.lo (f+1))
      rw [remove]
      unfold erase
      simp only [idx,↓reduceIte,read]
      by_cases before : x.lo < (span n).lo
      · have here : x ∈ items l := by
          rcases FundedContents.member.mp present with h|rfl|h
          · exact h
          · exact False.elim (Nat.lt_irrefl _ before)
          exact False.elim (Nat.lt_asymm before (gt _ h))
        obtain ⟨j,b,js,d,step,v,s⟩ := il valid lhs hl ol here lf
        simp only [before,↓reduceIte,step]
        exact left_ok idx read live nd v rhs (FundedBalance.erased _ _ hl).1 hr s
      by_cases after : (span n).lo < x.lo
      · have here : x ∈ items r := by
          rcases FundedContents.member.mp present with h|rfl|h
          · exact False.elim (before (lt _ h))
          · exact False.elim (Nat.lt_irrefl _ after)
          exact h
        obtain ⟨j,b,js,d,step,v,s⟩ := ir valid rhs hr orr here rf
        simp only [before,after,↓reduceIte,step]
        exact right_ok idx read live nd lhs v hl (FundedBalance.erased _ _ hr).1 s
      have act : Active a i := ⟨_,read,live⟩
      have mem := FundedRotations.member view
      simp only [before,after,↓reduceIte]
      cases l with
      | nil =>
        simp only [empty_index lhs,↓reduceIte]
        exact single valid act mem rhs
          (fun _ h => List.mem_append_right _ (List.mem_cons_of_mem _ h)) (excludes nd).2
      | node p u q =>
        simp only [nonempty_index lhs,↓reduceIte]
        cases r with
        | nil =>
          simp only [FundedTree.minimum,empty_index rhs,↓reduceIte]
          exact single valid act mem lhs (fun _ h => List.mem_append_left _ h) (excludes nd).1
        | node v w z =>
          obtain ⟨k,y,least,_,found,_,first⟩ :=
            FundedIndex.minimum_ok rhs (nonempty_index rhs) (f+1) (Nat.lt_succ_of_le rf)
          obtain ⟨frame,copiedRead⟩ := copied read live y
          have lhs' := outside lhs frame (excludes nd).1
          have rhs' := outside rhs frame (excludes nd).2
          have here := (FundedContents.least orr first).1
          obtain ⟨j,b,js,d,step,subtree,s⟩ := ir (frame.valid valid) rhs' hr orr here rf
          simp only [nonempty_index rhs,↓reduceIte,first,least,found,
            Option.bind_eq_bind,Option.bind_some,step]
          refine prefixed (FundedRotations.widen frame (by simp)) ?_
          exact right_ok (n := {n with start := y.start, stop := y.stop}) idx copiedRead live nd lhs' subtree hl (FundedBalance.erased _ _ hr).1 s

end Fastpq.Security.FundedRemove
