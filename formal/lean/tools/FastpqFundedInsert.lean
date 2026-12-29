import FastpqFundedRebalance
import FastpqFundedContents

/-! Indexed insertion in FundedPaths. The recursive return supplies
the one changed child index. The node's previous stored height is stale
until `rebalance` refreshes it. All writes are confined to the original
subtree plus the slot acquired at the sentinel.
TODO: connect the recursive program to the compiler's stack and slice
operations and its native representation of a prepaid buffer. -/
namespace Fastpq.Security.FundedInsert
open FundedTree (Span Tree height items Ordered add rebalance)
open FundedIntervals (top)
open FundedBalance (AVL)
open FundedArena (Arena Interval Active Valid Edits sentinel acquire leaf)
open FundedRotations (View Frame span put excludes ownership transported)
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

def install (a : Arena) (i : Nat) (f : Interval → Interval) : Option (Nat × Arena) := do
  let n ← a.nodes[i]?
  FundedRebalance.run (put a i (f n)) i

def run : Nat → Arena → Nat → Span → Option (Nat × Arena)
  | 0, _, _, _ => none
  | fuel+1, a, i, x => do
    if i = sentinel then
      acquire a x.lo.toUInt32 x.hi.toUInt32
    else
      let n ← a.nodes[i]?
      if x.lo < n.start.toNat then
        let (j,b) ← run fuel a n.left x
        install b i fun old => {old with left := j}
      else if x.lo = n.start.toNat then none
      else
        let (j,b) ← run fuel a n.right x
        install b i fun old => {old with right := j}

structure Delta (a : Arena) (fs : List Nat) (b : Arena) : Prop where
  valid : Valid b fs.tail
  live : b.live = a.live + 1
  backing : b.backing = a.backing
  root : b.root = a.root
  edits : ∀ {s}, Edits s a → Edits s b
  fresh : ¬ Active a (fs.headD a.nodes.length)
  length : b.nodes.length = if fs = [] then a.nodes.length + 1 else a.nodes.length

structure Inserted (a : Arena) (fs ids : List Nat) (t : Tree) (j : Nat)
    (b : Arena) (js : List Nat) : Prop extends Delta a fs b where
  view : View b j t js
  avl : AVL t
  ordered : Ordered t
  members : ∀ k, k ∈ js ↔ k = fs.headD a.nodes.length ∨ k ∈ ids
  outside : ∀ k, k ∉ js → b.nodes[k]? = a.nodes[k]?
  keep : ∀ k, Active a k → k ∉ ids → b.nodes[k]? = a.nodes[k]?

private theorem widened {a fs b k} {ids js : List Nat} (d : Delta a fs b)
    (members : ∀ p, p ∈ js ↔ p = fs.headD a.nodes.length ∨ p ∈ ids)
    (outside : ∀ p, p ∉ js → b.nodes[p]? = a.nodes[p]?)
    (h : Active a k) (ne : k ∉ ids) : b.nodes[k]? = a.nodes[k]? := by
  apply outside
  rw [members]
  rintro (rfl|m)
  · exact d.fresh h
  · exact ne m

private theorem progress {a fs b c changes} (d : Delta a fs b) (f : Frame b c changes) :
    Delta a fs c :=
  ⟨f.valid d.valid,f.live.trans d.live,f.backing.trans d.backing,f.root.trans d.root,
    fun h => f.edits (d.edits h),d.fresh,f.size.trans d.length⟩

private theorem finish {a fs b ids i n l r ls rs} (f : Interval → Interval)
    (d : Delta a fs b) (idx : i ≠ sentinel) (rd : b.nodes[i]? = some n)
    (live : n.height ≠ 0) (positive : (f n).height ≠ 0)
    (lhs : View b (f n).left l ls) (rhs : View b (f n).right r rs)
    (hl : AVL l) (hr : AVL r)
    (nd : (ls ++ i :: rs).Nodup)
    (members : ∀ k, k ∈ ls ++ i :: rs ↔ k = fs.headD a.nodes.length ∨ k ∈ ids)
    (outside : ∀ k, k ∉ ls ++ i :: rs → b.nodes[k]? = a.nodes[k]?)
    (avl : AVL (rebalance l (span (f n)) r)) (ord : Ordered (rebalance l (span (f n)) r)) :
    ∃ j c js, install b i f = some (j,c) ∧
      Inserted a fs ids (rebalance l (span (f n)) r) j c js := by
  let mid := put b i (f n)
  have pf : Frame b mid [i] := FundedRotations.put_frame ⟨_,rd,live⟩ positive
  have pm : mid.nodes[i]? = some (f n) :=
    List.getElem?_set_self (List.getElem?_eq_some_iff.mp rd).choose
  obtain ⟨absL,absR⟩ := excludes nd
  obtain ⟨j,c,step,frame,view⟩ :=
    FundedRebalance.run_ok (pf.valid d.valid) idx pm positive nd
      (FundedRotations.outside lhs pf absL) (FundedRotations.outside rhs pf absR) hl hr
  have same : ∀ k, k ∉ ls ++ i :: rs → c.nodes[k]? = a.nodes[k]? := by
    intro k free
    have ni : k ∉ [i] := by simp; intro eq; exact free (by simp [eq])
    exact (frame.keep k free).trans ((pf.keep k ni).trans (outside k free))
  refine ⟨j,c,ls ++ i :: rs,?_,progress (progress d pf) frame,view,avl,ord,members,same,?_⟩
  · simpa [install,rd,mid] using step
  · exact fun _ h free => widened (progress (progress d pf) frame) members same h free

private theorem created {a fs} (valid : Valid a fs) (x : Span) (lo : x.lo ≤ top)
    (hi : x.hi ≤ top) (room : a.live < a.backing.capacity) :
    ∃ i b ids, acquire a x.lo.toUInt32 x.hi.toUInt32 = some (i,b) ∧
      Inserted a fs [] (.node .nil x .nil) i b ids := by
  obtain ⟨i,b,call,taken⟩ :=
    FundedArena.acquired valid room x.lo.toUInt32 x.hi.toUInt32
  have ne : i ≠ sentinel :=
    Nat.ne_of_lt (Nat.lt_of_lt_of_le taken.index (Nat.le_trans taken.valid.cap taken.valid.limit))
  have src : span (leaf x.lo.toUInt32 x.hi.toUInt32) = x := by
    have lo' : x.lo < 2^32 := Nat.lt_succ_of_le lo
    have hi' : x.hi < 2^32 := Nat.lt_succ_of_le hi
    simp [span,leaf,Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt lo',Nat.mod_eq_of_lt hi']
  have d : Delta a fs b :=
    ⟨taken.valid,taken.live,taken.backing,taken.root,fun h => .take h call,
      taken.choice ▸ taken.fresh,taken.length⟩
  refine ⟨i,b,[i],call,d,?_,?_,?_,?_,?_,?_⟩
  · exact .node (ls := []) (rs := []) ne taken.write src rfl (by simp) .nil .nil
  · simp [AVL,height]
  · simp [Ordered,items]
  · simp [taken.choice]
  · intro k h
    exact taken.keep k (by intro e; exact h (by simp [e]))
  · intro k active _
    exact taken.keep k (by intro e; exact taken.fresh (e.symm ▸ active))

private theorem joined_left {ls rs ns : List Nat} {i p : Nat} (nd : (ls ++ i :: rs).Nodup)
    (fresh : p ∉ ls ++ i :: rs) (unique : ns.Nodup) (mem : ∀ k, k ∈ ns ↔ k = p ∨ k ∈ ls) :
    (ns ++ i :: rs).Nodup := by
  obtain ⟨_,rest,disjoint⟩ := List.nodup_append.mp nd
  refine List.nodup_append.mpr ⟨unique,rest,?_⟩
  intro u h v g
  rcases (mem u).mp h with rfl|old
  · intro e
    exact fresh (List.mem_append.mpr (.inr (e.symm ▸ g)))
  · exact disjoint u old v g

private theorem joined_right {ls rs ns : List Nat} {i p : Nat} (nd : (ls ++ i :: rs).Nodup)
    (fresh : p ∉ ls ++ i :: rs) (unique : ns.Nodup) (mem : ∀ k, k ∈ ns ↔ k = p ∨ k ∈ rs) :
    (ls ++ i :: ns).Nodup := by
  obtain ⟨left,rest,disjoint⟩ := List.nodup_append.mp nd
  refine List.nodup_append.mpr ⟨left,List.nodup_cons.mpr ⟨?_,unique⟩,?_⟩
  · intro h
    rcases (mem i).mp h with eq|old
    · exact fresh (by simp [eq])
    · exact (List.nodup_cons.mp rest).1 old
  · intro u h v g
    rcases List.mem_cons.mp g with rfl|m
    · exact disjoint u h _ List.mem_cons_self
    rcases (mem v).mp m with rfl|old
    · intro eq
      exact fresh (List.mem_append.mpr (.inl (eq ▸ h)))
    · exact disjoint u h v (List.mem_cons_of_mem _ old)

theorem inserted {fuel a fs i t ids} {x : Span}
    (valid : Valid a fs) (view : View a i t ids) (avl : AVL t) (ordered : Ordered t)
    (fresh : ∀ z ∈ items t, z.lo ≠ x.lo) (lo : x.lo ≤ top) (hi : x.hi ≤ top)
    (room : a.live < a.backing.capacity) (enough : height t < fuel) :
    ∃ j b js, run fuel a i x = some (j,b) ∧ Inserted a fs ids (add t x) j b js := by
  induction t generalizing fuel i ids with
  | nil =>
    cases view
    cases fuel with
    | zero => omega
    | succ n => simpa [run,add] using created valid x lo hi room
  | node l y r il ir =>
    cases fuel with
    | zero => omega
    | succ fuel =>
      have active := (ownership view).2.2
      obtain ⟨n,ls,rs,rfl,idx,rd,rfl,cache,nd,lhs,rhs⟩ := FundedRotations.unpack view
      have pos : n.height ≠ 0 := by
        intro zero; rw [zero] at cache
        change 0 = _ + 1 at cache
        omega
      have alive : Active a i := ⟨n,rd,pos⟩
      have after := (FundedBalance.added _ x avl).1
      have order := (FundedContents.added ordered x fresh).1
      obtain ⟨hl,hr,_,_⟩ := avl
      obtain ⟨ol,orr,_,_⟩ := FundedContents.node.mp ordered
      have ne : x.lo ≠ n.start.toNat :=
        Ne.symm (fresh (span n) (FundedContents.member.mpr (.inr (.inl rfl))))
      obtain ⟨nL,nR⟩ := excludes nd
      have disjoint := (List.nodup_append.mp nd).2.2
      rw [height] at enough
      by_cases before : x.lo < n.start.toNat
      · obtain ⟨j,b,ns,step,out⟩ := il lhs hl ol
          (fun z m => fresh z (FundedContents.member.mpr (.inl m)))
          (fuel := fuel) (by omega)
        have rest : View b n.right r rs := transported rhs (fun k m =>
          out.keep _ ((ownership rhs).2.2 k m) fun h =>
            disjoint _ h _ (List.mem_cons_of_mem _ m) rfl)
        have free : fs.headD a.nodes.length ∉ ls ++ i :: rs := fun m => out.fresh (active _ m)
        have join := joined_left nd free (ownership out.view).1 out.members
        let f := fun old : Interval => {old with left := j}
        have back := (out.keep i alive nL).trans rd
        have key : x.lo < (span n).lo := before
        simp only [add,key,↓reduceIte] at after order ⊢
        have call : run (fuel+1) a i x = install b i f := by
          simp [run,idx,rd,before,step,f]
        rw [call]
        apply finish f out.toDelta idx back pos pos out.view rest out.avl hr join _ _ after order
        · intro k; simp only [List.mem_append,List.mem_cons,out.members]; grind
        · intro k h; exact out.outside k (fun m => h (List.mem_append.mpr (.inl m)))
      · obtain ⟨j,b,ns,step,out⟩ := ir rhs hr orr
          (fun z m => fresh z (FundedContents.member.mpr (.inr (.inr m))))
          (fuel := fuel) (by omega)
        have rest : View b n.left l ls := transported lhs (fun k m =>
          out.keep _ ((ownership lhs).2.2 k m) fun h =>
            disjoint _ m _ (List.mem_cons_of_mem _ h) rfl)
        have free : fs.headD a.nodes.length ∉ ls ++ i :: rs := fun m => out.fresh (active _ m)
        have join := joined_right nd free (ownership out.view).1 out.members
        let f := fun old : Interval => {old with right := j}
        have back := (out.keep i alive nR).trans rd
        have key : ¬ x.lo < (span n).lo := before
        have neq : x.lo ≠ (span n).lo := ne
        simp only [add,key,neq,↓reduceIte] at after order ⊢
        have call : run (fuel+1) a i x = install b i f := by
          simp [run,idx,rd,before,ne,step,f]
        rw [call]
        apply finish f out.toDelta idx back pos pos rest out.view hl out.avl join _ _ after order
        · intro k; simp only [List.mem_append,List.mem_cons,out.members]; grind
        · intro k h
          exact out.outside k (fun m =>
            h (List.mem_append.mpr (.inr (List.mem_cons_of_mem _ m))))

end Fastpq.Security.FundedInsert
