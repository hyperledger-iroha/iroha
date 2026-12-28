import FastpqFundedTree
import FastpqFundedArena

/-! Indexed rotations from FundedPaths. A subtree owns its in-order
sequence of distinct slots. Other live nodes can be temporarily detached
during a recursive operation. Each rotation returns the replacement
index to its caller, which still owns the parent edge or arena root.
TODO: connect these local rewrites to the compiled recursive calls and
native slice reads and stores. -/
namespace Fastpq.Security.FundedRotations
open FundedTree (Span Tree height rotL rotR)
open FundedArena (Arena Interval sentinel Active Valid Edits updated)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

def span (n : Interval) : Span := ⟨n.start.toNat, n.stop.toNat⟩

/-- A slot view records both child addresses, exact stored heights and
disjoint ownership. Empty children have the distinguished null index. -/
inductive View (a : Arena) : Nat → Tree → List Nat → Prop
  | nil : View a sentinel .nil []
  | node {i n l x r ls rs}
      (index : i ≠ sentinel)
      (read : a.nodes[i]? = some n)
      (value : span n = x)
      (cache : n.height.toNat = max (height l) (height r) + 1)
      (distinct : (ls ++ i :: rs).Nodup)
      (left : View a n.left l ls)
      (right : View a n.right r rs) :
      View a i (.node l x r) (ls ++ i :: rs)

def readHeight (a : Arena) (i : Nat) : Option Nat :=
  if i = sentinel then some 0 else a.nodes[i]?.map (fun n => n.height.toNat)

theorem cached {a i t ids} (h : View a i t ids) :
    readHeight a i = some (height t) := by
  cases h with
  | nil => simp [readHeight,height]
  | node idx read _ cache => simp [readHeight,idx,read,cache,height]

theorem transported {a b i t ids} (h : View a i t ids)
    (keep : ∀ j ∈ ids, b.nodes[j]? = a.nodes[j]?) : View b i t ids := by
  induction h with
  | nil => exact .nil
  | @node i n l x r ls rs idx read value cache nd _ _ il ir =>
    refine .node idx ((keep i (by simp)).trans read) value cache nd (il ?_) (ir ?_)
    · exact fun j mem => keep j (by simp [mem])
    · exact fun j mem => keep j (by simp [mem])

theorem excludes {ls rs : List Nat} {i : Nat} (nd : (ls ++ i :: rs).Nodup) :
    i ∉ ls ∧ i ∉ rs := by
  obtain ⟨_,rest,disjoint⟩ := List.nodup_append.mp nd
  exact ⟨fun h => disjoint i h i List.mem_cons_self rfl, (List.nodup_cons.mp rest).1⟩

/-- A local edit preserves the backing store, free list and live count.
Installing the returned subtree root is a separate caller operation. -/
structure Frame (a b : Arena) (changed : List Nat) : Prop where
  backing : b.backing = a.backing
  size : b.nodes.length = a.nodes.length
  root : b.root = a.root
  free : b.free = a.free
  live : b.live = a.live
  keep : ∀ j, j ∉ changed → b.nodes[j]? = a.nodes[j]?
  valid : ∀ {fs}, Valid a fs → Valid b fs
  edits : ∀ {init}, Edits init a → Edits init b

def put (a : Arena) (i : Nat) (n : Interval) : Arena :=
  {a with nodes := a.nodes.set i n}

theorem put_frame {a i n} (live : Active a i) (positive : n.height ≠ 0) :
    Frame a (put a i n) [i] := by
  refine ⟨rfl,List.length_set,rfl,rfl,rfl,?_,fun v => updated v live _ positive,
    fun e => .edit e live positive⟩
  exact fun j ne => List.getElem?_set_ne (by intro eq; exact ne (by simp [eq]))

theorem composed {a b c xs ys zs} (f : Frame a b xs) (g : Frame b c ys)
    (incl : ∀ j ∉ zs, j ∉ xs ∧ j ∉ ys) : Frame a c zs :=
  ⟨g.backing.trans f.backing,g.size.trans f.size,g.root.trans f.root,
    g.free.trans f.free,g.live.trans f.live,
    fun j ne => (g.keep j (incl j ne).2).trans (f.keep j (incl j ne).1),
    fun v => g.valid (f.valid v),fun e => g.edits (f.edits e)⟩

def refresh (a : Arena) (i : Nat) : Option Arena := do
  let n ← a.nodes[i]?
  let l ← readHeight a n.left
  let r ← readHeight a n.right
  let h := max l r + 1
  guard (h < 256)
  return put a i {n with height := h.toUInt8}

/-- Modify an edge, then read back both children's stored heights. -/
def relink (a : Arena) (i : Nat) (f : Interval → Interval) : Option Arena := do
  let n ← a.nodes[i]?
  refresh (put a i (f n)) i

def rotateL (a : Arena) (i : Nat) : Option (Nat × Arena) := do
  let x ← a.nodes[i]?
  let y ← a.nodes[x.right]?
  let b ← relink a i fun n => {n with right := y.left}
  let c ← relink b x.right fun n => {n with left := i}
  return (x.right,c)

def rotateR (a : Arena) (i : Nat) : Option (Nat × Arena) := do
  let y ← a.nodes[i]?
  let x ← a.nodes[y.left]?
  let b ← relink a i fun n => {n with left := x.right}
  let c ← relink b y.left fun n => {n with right := i}
  return (y.left,c)

private theorem self_read {a i n} (h : a.nodes[i]? = some n) (v : Interval) :
    (put a i v).nodes[i]? = some v :=
  List.getElem?_set_self (List.getElem?_eq_some_iff.mp h).choose

private theorem positive {n : Interval} {h : Nat} (cache : n.height.toNat = h + 1) :
    n.height ≠ 0 := by
  intro eq
  rw [eq] at cache
  change 0 = h + 1 at cache
  omega

theorem outside {a b i t ids j} (h : View a i t ids) (f : Frame a b [j])
    (free : j ∉ ids) : View b i t ids :=
  transported h fun k mem => f.keep k (by simp; intro eq; exact free (eq ▸ mem))

/-- The child pointers may already refer to updated subtrees. Neither
subtree needs to be part of the old view. -/
theorem relinked {a : Arena} {i : Nat} {old : Interval} (f : Interval → Interval)
    {l r : Tree} {ls rs : List Nat} (idx : i ≠ sentinel)
    (read : a.nodes[i]? = some old) (live : old.height ≠ 0)
    (pos : (f old).height ≠ 0)
    (lhs : View a (f old).left l ls) (rhs : View a (f old).right r rs)
    (nd : (ls ++ i :: rs).Nodup) (fit : max (height l) (height r) + 1 < 256) :
    ∃ b, relink a i f = some b ∧ Frame a b [i] ∧
      View b i (.node l (span (f old)) r) (ls ++ i :: rs) := by
  let h := max (height l) (height r) + 1
  let b := put a i (f old)
  let replacement := {f old with height := h.toUInt8}
  have eq : replacement.height.toNat = h := by
    change h.toUInt8.toNat = h
    rw [Nat.toUInt8,UInt8.toNat_ofNat',Nat.mod_eq_of_lt fit]
  have bRead : b.nodes[i]? = some (f old) := self_read read _
  have bf : Frame a b [i] := put_frame ⟨_,read,live⟩ pos
  have cf : Frame b (put b i replacement) [i] :=
    put_frame ⟨_,bRead,pos⟩ (positive eq)
  have frame := composed (zs := [i]) bf cf (fun _ ne => ⟨ne,ne⟩)
  obtain ⟨leftNe,rightNe⟩ := excludes nd
  have x := cached (outside lhs bf leftNe)
  have y := cached (outside rhs bf rightNe)
  refine ⟨put b i replacement,?_,frame, ?_⟩
  · simp only [relink,read,Option.bind_eq_bind,Option.bind_some]
    change refresh b i = _
    simp [refresh,bRead,x,y,fit,replacement,h]
    rfl
  · exact .node idx (self_read bRead _) rfl eq nd (outside lhs frame leftNe)
      (outside rhs frame rightNe)

theorem unpack {a i l x r ids} (view : View a i (.node l x r) ids) :
    ∃ (n : Interval) (ls rs : List Nat), ids = ls ++ i :: rs ∧ i ≠ sentinel ∧
      a.nodes[i]? = some n ∧ span n = x ∧
      n.height.toNat = max (height l) (height r) + 1 ∧ (ls ++ i :: rs).Nodup ∧
      View a n.left l ls ∧ View a n.right r rs := by
  cases view with
  | node idx rd vx cx nd left right =>
    exact ⟨_,_,_,rfl,idx,rd,vx,cx,nd,left,right⟩

theorem left {a i l x m y r ids} (view : View a i (.node l x (.node m y r)) ids)
    (fit : height (rotL (.node l x (.node m y r))) < 256) :
    ∃ j b, rotateL a i = some (j,b) ∧ Frame a b [i,j] ∧
      View b j (rotL (.node l x (.node m y r))) ids := by
  obtain ⟨u,ls,ms,rfl,idx,rd,rfl,cx,nd,lhs,sub⟩ := unpack view
  obtain ⟨v,mid,rs,rfl,jdx,rv,rfl,cy,_,middle,rhs⟩ := unpack sub
  simp only [rotL,height] at fit
  let f := fun n : Interval => {n with right := v.left}
  let g := fun n : Interval => {n with left := i}
  have split : ((ls ++ i :: mid) ++ u.right :: rs).Nodup := by
    simpa only [List.append_assoc,List.cons_append] using nd
  have pre := (List.nodup_append.mp split).1
  have diff : u.right ≠ i := by
    have h := (excludes split).1
    intro eq; exact h (by simp [eq])
  have rightFree : i ∉ rs := by
    have h := (excludes nd).2
    intro e; exact h (by simp [e])
  obtain ⟨b,step,fb,child⟩ :=
    relinked f idx rd (positive cx) (positive cx) lhs middle pre (by omega)
  have rv' : b.nodes[u.right]? = some v := (fb.keep _ (by simpa using diff)).trans rv
  obtain ⟨c,final,fc,root⟩ :=
    relinked g jdx rv' (positive cy) (positive cy) child (outside rhs fb rightFree) split fit
  refine ⟨u.right,c,?_,composed fb fc (by simp),?_⟩
  · simp only [rotateL,rd,rv,Option.bind_eq_bind,Option.bind_some]
    dsimp [f,g] at step final
    simp [step,final]
  · simp only [List.append_assoc,List.cons_append] at root
    exact root

theorem right {a i l x m y r ids} (view : View a i (.node (.node l x m) y r) ids)
    (fit : height (rotR (.node (.node l x m) y r)) < 256) :
    ∃ j b, rotateR a i = some (j,b) ∧ Frame a b [i,j] ∧
      View b j (rotR (.node (.node l x m) y r)) ids := by
  obtain ⟨v,ms,rs,rfl,idx,rd,rfl,cy,nd,sub,rhs⟩ := unpack view
  obtain ⟨u,ls,mid,rfl,jdx,ru,rfl,cx,_,lhs,middle⟩ := unpack sub
  simp only [rotR,height] at fit
  let f := fun n : Interval => {n with left := u.right}
  let g := fun n : Interval => {n with right := i}
  have split : (ls ++ v.left :: (mid ++ i :: rs)).Nodup := by
    simpa only [List.append_assoc,List.cons_append] using nd
  have pre := (List.nodup_cons.mp (List.nodup_append.mp split).2.1).2
  have diff : v.left ≠ i := by
    have h := (excludes split).2
    intro eq; exact h (by simp [eq])
  have leftFree : i ∉ ls := by
    have h := (excludes nd).1
    intro e; exact h (by simp [e])
  obtain ⟨b,step,fb,child⟩ :=
    relinked f idx rd (positive cy) (positive cy) middle rhs pre (by omega)
  have ru' : b.nodes[v.left]? = some u := (fb.keep _ (by simpa using diff)).trans ru
  obtain ⟨c,final,fc,root⟩ :=
    relinked g jdx ru' (positive cx) (positive cx) (outside lhs fb leftFree) child split fit
  refine ⟨v.left,c,?_,composed fb fc (by simp),?_⟩
  · simp only [rotateR,rd,ru,Option.bind_eq_bind,Option.bind_some]
    dsimp [f,g] at step final
    simp [step,final]
  · simp only [List.append_assoc,List.cons_append]
    exact root

theorem fits {a i t ids} (h : View a i t ids) : height t < 256 := by
  cases h with
  | nil => decide
  | @node i n l x r ls rs idx rd value cache =>
    rw [height,← cache]
    exact n.height.toNat_lt

/-- The side condition is the strict imbalance used for the inner
rotation. It suffices even without an AVL assumption on the children. -/
theorem left_of_right_heavy {a i l x m y r ids}
    (view : View a i (.node l x (.node m y r)) ids)
    (heavy : height l < height (.node m y r)) :
    ∃ j b, rotateL a i = some (j,b) ∧ Frame a b [i,j] ∧
      View b j (rotL (.node l x (.node m y r))) ids := by
  apply left view
  have h := fits view
  simp only [rotL,height] at *
  omega

theorem right_of_left_heavy {a i l x m y r ids}
    (view : View a i (.node (.node l x m) y r) ids)
    (heavy : height r < height (.node l x m)) :
    ∃ j b, rotateR a i = some (j,b) ∧ Frame a b [i,j] ∧
      View b j (rotR (.node (.node l x m) y r)) ids := by
  apply right view
  have h := fits view
  simp only [rotR,height] at *
  omega

/-- Every slot in the footprint is live. The converse can be asserted
at the whole-tree boundary, without requiring it for a subtree. -/
theorem ownership {a i t ids} (view : View a i t ids) :
    ids.Nodup ∧ ids.length = (FundedTree.items t).length ∧
    ∀ j ∈ ids, Active a j := by
  induction view with
  | nil => simp [FundedTree.items]
  | @node i n l x r ls rs idx rd value cache nd _ _ il ir =>
    refine ⟨nd,by simp [FundedTree.items,il.2.1,ir.2.1],?_⟩
    intro j mem
    rcases List.mem_append.mp mem with leftSide|rightSide
    · exact il.2.2 j leftSide
    rcases List.mem_cons.mp rightSide with rfl|rightSide
    · exact ⟨n,rd,positive cache⟩
    · exact ir.2.2 j rightSide

theorem member {a i l x r ids} (view : View a i (.node l x r) ids) : i ∈ ids := by
  obtain ⟨_,_,_,rfl,_⟩ := unpack view
  simp

theorem widen {a b xs ys} (f : Frame a b xs) (sub : xs ⊆ ys) : Frame a b ys :=
  ⟨f.backing,f.size,f.root,f.free,f.live,fun j h => f.keep j (fun e => h (sub e)),
    f.valid,f.edits⟩

theorem unchanged {a b ids js i t} (view : View a i t ids)
    (f : Frame a b js) (separate : ∀ j ∈ ids, j ∉ js) : View b i t ids :=
  transported view fun j h => f.keep j (separate j h)

theorem represented {a i t ids fs} (ok : Valid a fs) (view : View a i t ids) :
    ∀ j ∈ ids, j < sentinel ∧ j ∉ fs := by
  intro j mem
  obtain ⟨index,live⟩ := (FundedArena.partition ok).mp ((ownership view).2.2 j mem)
  exact ⟨Nat.lt_of_lt_of_le index (Nat.le_trans ok.cap ok.limit),live⟩

/-- The signed balance uses the two child cache reads, which can be
subtracted as signed 16-bit values without overflow. -/
def balance (a : Arena) (i : Nat) : Option Int := do
  let n ← a.nodes[i]?
  let l ← readHeight a n.left
  let r ← readHeight a n.right
  return (l : Int) - r

theorem difference {a i l x r ids} (view : View a i (.node l x r) ids) :
    balance a i = some ((height l : Int) - height r) ∧
      -32768 ≤ (height l : Int) - height r ∧ (height l : Int) - height r < 32768 := by
  obtain ⟨n,_,_,_,_,rd,_,_,_,lhs,rhs⟩ := unpack view
  have lf := fits lhs
  have rf := fits rhs
  exact ⟨by simp [balance,rd,cached lhs,cached rhs],by omega,by omega⟩

end Fastpq.Security.FundedRotations
