import FastpqFundedIntervals

/-! Indexed slot storage for `execution_effect/funded_paths.rs`.
The live counter and free-list head are stored fields. The list of free
indices is a proof witness reconstructed by following left pointers in
the initialized prefix. It is absent from the executable operations.
An arena has the fixed prepaid backing of the 64-bit Interval layout.
FundedStorage accounts for every live slot between recursive edits.
TODO: connect the slice writes to native code and the physical allocator. -/

namespace Fastpq.Security.FundedArena
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

def sentinel : Nat := 18446744073709551615

structure Interval where
  start : UInt32
  stop : UInt32
  left : Nat
  right : Nat
  height : UInt8
  deriving DecidableEq, Repr

def leaf (lo hi : UInt32) : Interval := ⟨lo,hi,sentinel,sentinel,1⟩
def vacant (link : Nat) : Interval := ⟨0,0,link,sentinel,0⟩

structure Backing where
  pool : Nat
  address : Nat
  capacity : Nat
  held : Nat
  deriving DecidableEq, Repr

structure Arena where
  backing : Backing
  nodes : List Interval
  root : Nat
  free : Nat
  live : Nat
  deriving DecidableEq, Repr

def first : List Nat → Nat
  | [] => sentinel
  | i :: _ => i

def chain (ns : List Interval) : List Nat → Prop
  | [] => True
  | i :: tail => ns[i]? = some (vacant (first tail)) ∧ chain ns tail

structure Valid (a : Arena) (fs : List Nat) : Prop where
  limit : a.backing.capacity ≤ sentinel
  held : a.backing.held = 32 * a.backing.capacity
  layout : a.backing.held ≤ 9223372036854775807
  cap : a.nodes.length ≤ a.backing.capacity
  count : a.live + fs.length = a.nodes.length
  head : a.free = first fs
  links : chain a.nodes fs
  unique : fs.Nodup
  occupied : ∀ i n, a.nodes[i]? = some n → i ∉ fs → n.height ≠ 0

def Active (a : Arena) (i : Nat) := ∃ n, a.nodes[i]? = some n ∧ n.height ≠ 0

def initial (pool address count : Nat) : Arena :=
  ⟨⟨pool,address,count,32*count⟩,[],sentinel,sentinel,0⟩

theorem fresh {pool address count} (bytes : 32 * count ≤ 9223372036854775807) :
    Valid (initial pool address count) [] := by
  refine ⟨?_,rfl,bytes,Nat.zero_le _,rfl,rfl,True.intro,List.nodup_nil,?_⟩
  · change count ≤ sentinel
    unfold sentinel
    omega
  · simp [initial]

private theorem in_range {i : Nat} {n : Interval} {ns : List Interval} (h : ns[i]? = some n) :
    i < ns.length := (List.getElem?_eq_some_iff.mp h).choose

private theorem chain_read {ns fs} (ok : chain ns fs) {i} (h : i ∈ fs) :
    ∃ link, ns[i]? = some (vacant link) := by
  induction fs with
  | nil => contradiction
  | cons j tail ih =>
    rcases List.mem_cons.mp h with rfl|t
    · exact ⟨_,ok.1⟩
    · exact ih ok.2 t

private theorem other {xs ys fs} (ok : chain xs fs)
    (keep : ∀ j ∈ fs, ys[j]? = xs[j]?) : chain ys fs := by
  induction fs with
  | nil => trivial
  | cons j tail ih =>
    exact ⟨(keep _ List.mem_cons_self).trans ok.1,
      ih ok.2 (fun k h => keep k (List.mem_cons_of_mem _ h))⟩

theorem partition {a fs i} (ok : Valid a fs) :
    Active a i ↔ i < a.nodes.length ∧ i ∉ fs := by
  constructor
  · rintro ⟨n,read,active⟩
    refine ⟨in_range read,fun free => ?_⟩
    obtain ⟨k,h⟩ := chain_read ok.links free
    cases Option.some.inj (read.symm.trans h)
    exact active rfl
  · rintro ⟨index,live⟩
    exact ⟨_,List.getElem?_eq_getElem index,ok.occupied _ _ (List.getElem?_eq_getElem index) live⟩

private theorem shorter {xs ys : List Nat} (nodup : xs.Nodup) (sub : xs ⊆ ys) :
    xs.length ≤ ys.length := by
  induction xs generalizing ys with
  | nil => exact Nat.zero_le _
  | cons i tail ih =>
    obtain ⟨ne,nd⟩ := List.nodup_cons.mp nodup
    have inside : i ∈ ys := sub List.mem_cons_self
    have small := ih (ys := ys.erase i) nd (by
      intro j h
      exact (List.mem_erase_of_ne (by intro e; exact ne (e ▸ h))).mpr
        (sub (List.mem_cons_of_mem _ h)))
    rw [List.length_erase_of_mem inside] at small
    cases ys <;> simp_all

theorem live_positive {a fs i} (ok : Valid a fs) (live : Active a i) : 0 < a.live := by
  obtain ⟨bound,freshIndex⟩ := (partition ok).mp live
  have sub : i :: fs ⊆ List.range a.nodes.length := by
    intro j h
    apply List.mem_range.mpr
    rcases List.mem_cons.mp h with rfl|present
    · exact bound
    · obtain ⟨_,access⟩ := chain_read ok.links present
      exact in_range access
  have count := shorter (List.nodup_cons.mpr ⟨freshIndex,ok.unique⟩) sub
  rw [List.length_range,List.length_cons] at count
  have := ok.count
  omega

def release (a : Arena) (i : Nat) : Arena :=
  { a with nodes := a.nodes.set i (vacant a.free), free := i, live := a.live - 1 }

theorem released {a fs i} (ok : Valid a fs) (live : Active a i) :
    Valid (release a i) (i :: fs) := by
  obtain ⟨index,ne⟩ := (partition ok).mp live
  have pos := live_positive ok live
  refine ⟨ok.limit,ok.held,ok.layout,?_,?_,rfl,?_,List.nodup_cons.mpr ⟨ne,ok.unique⟩,?_⟩
  · simpa only [release,List.length_set] using ok.cap
  · simp only [release,List.length_set,List.length_cons]
    have := ok.count
    omega
  · constructor
    · simp only [release,List.getElem?_set_self index,ok.head]
    · apply other ok.links
      intro j h
      exact List.getElem?_set_ne (by intro e; exact ne (e ▸ h))
  · intro j n read freshIndex
    have diff : i ≠ j := by intro e; exact freshIndex (e ▸ List.mem_cons_self)
    simp only [release,List.getElem?_set_ne diff] at read
    exact ok.occupied _ _ read (fun h => freshIndex (List.mem_cons_of_mem _ h))

theorem released_frame {a fs i} (ok : Valid a fs) (live : Active a i) :
    (release a i).nodes[i]? = some (vacant a.free) ∧
    (release a i).live + 1 = a.live ∧
    (release a i).backing = a.backing ∧ (release a i).root = a.root ∧
    ∀ j, i ≠ j → (release a i).nodes[j]? = a.nodes[j]? := by
  have pos := live_positive ok live
  exact ⟨List.getElem?_set_self ((partition ok).mp live).1,Nat.sub_add_cancel pos,rfl,rfl,
    fun _ diff => List.getElem?_set_ne diff⟩

def push (a : Arena) (v : Interval) : Arena :=
  { a with nodes := a.nodes ++ [v], live := a.live + 1 }

def pop (a : Arena) (v : Interval) (link : Nat) : Arena :=
  { a with nodes := a.nodes.set a.free v, free := link, live := a.live + 1 }

/-- An absent result represents an out-of-bounds read or a failed
`push_reserved` assertion. The arena guard rules out both below. -/
def acquire (a : Arena) (lo hi : UInt32) : Option (Nat × Arena) :=
  let v := leaf lo hi
  if a.free = sentinel then
    if a.nodes.length < a.backing.capacity then some (a.nodes.length,push a v) else none
  else
    (a.nodes[a.free]?).map (fun old => (a.free,pop a v old.left))

structure Taken (a : Arena) (fs : List Nat) (lo hi : UInt32) (i : Nat) (b : Arena) : Prop where
  valid : Valid b fs.tail
  index : i < b.nodes.length
  fresh : ¬ Active a i
  write : b.nodes[i]? = some (leaf lo hi)
  keep : ∀ j, i ≠ j → b.nodes[j]? = a.nodes[j]?
  live : b.live = a.live + 1
  backing : b.backing = a.backing
  root : b.root = a.root
  length : b.nodes.length = if fs = [] then a.nodes.length + 1 else a.nodes.length
  choice : i = fs.headD a.nodes.length

private theorem pushed {a} (ok : Valid a []) (room : a.live < a.backing.capacity)
    (lo hi : UInt32) : Taken a [] lo hi a.nodes.length (push a (leaf lo hi)) := by
  have eq : a.live = a.nodes.length := ok.count
  have len : (push a (leaf lo hi)).nodes.length = a.nodes.length + 1 := by
    simp [push]
  refine ⟨?_,by omega,fun h => (Nat.lt_irrefl _) ((partition ok).mp h).1,
    List.getElem?_concat_length,?_,rfl,rfl,rfl,len,rfl⟩
  · refine ⟨ok.limit,ok.held,ok.layout,?_,?_,ok.head,True.intro,List.nodup_nil,?_⟩
    · change (push a _).nodes.length ≤ a.backing.capacity
      omega
    · simp [push,eq]
    · intro j n read _
      by_cases h : j < a.nodes.length
      · simp only [push,List.getElem?_append_left h] at read
        exact ok.occupied _ _ read (by simp)
      · have bound := in_range read
        have heq : j = a.nodes.length := by omega
        subst j
        simp only [push,List.getElem?_concat_length,Option.some.injEq] at read
        subst n
        exact (by decide : (1 : UInt8) ≠ 0)
  · intro j diff
    by_cases h : j < a.nodes.length
    · exact List.getElem?_append_left h
    · rw [List.getElem?_eq_none (by omega),List.getElem?_eq_none (by omega)]

private theorem popped {a i tail} (ok : Valid a (i :: tail)) (lo hi : UInt32) :
    Taken a (i :: tail) lo hi i (pop a (leaf lo hi) (first tail)) := by
  have head : a.free = i := ok.head
  have link := ok.links.1
  have index := in_range link
  obtain ⟨ne,nd⟩ := List.nodup_cons.mp ok.unique
  have frame (j) (diff : i ≠ j) :
      (pop a (leaf lo hi) (first tail)).nodes[j]? = a.nodes[j]? := by
    simp only [pop,head,List.getElem?_set_ne diff]
  have write : (pop a (leaf lo hi) (first tail)).nodes[i]? = some (leaf lo hi) := by
    simp only [pop,head,List.getElem?_set_self index]
  refine ⟨?_,in_range write,fun h => ((partition ok).mp h).2 List.mem_cons_self,
    write,frame,rfl,rfl,rfl,?_,rfl⟩
  · refine ⟨ok.limit,ok.held,ok.layout,?_,?_,rfl,?_,nd,?_⟩
    · simpa only [pop,List.length_set] using ok.cap
    · have count := ok.count
      simp only [List.length_cons] at count
      simp only [pop,List.length_set,List.tail_cons]
      omega
    · apply other ok.links.2
      intro j present
      exact frame j (by intro same;exact ne (same ▸ present))
    · intro j n read freshIndex
      by_cases equal : i = j
      · subst j
        cases Option.some.inj (read.symm.trans write)
        exact (by decide : (1 : UInt8) ≠ 0)
      · rw [frame _ equal] at read
        exact ok.occupied _ _ read (fun h => (List.mem_cons.mp h).elim
          (fun h => equal h.symm) freshIndex)
  · simp [pop]

theorem acquired {a fs} (ok : Valid a fs) (room : a.live < a.backing.capacity)
    (lo hi : UInt32) :
    ∃ i b, acquire a lo hi = some (i,b) ∧ Taken a fs lo hi i b := by
  cases fs with
  | nil =>
    have head : a.free = sentinel := ok.head
    have count : a.live = a.nodes.length := ok.count
    refine ⟨_,_,?_,pushed ok room lo hi⟩
    simp [acquire,head,show a.nodes.length < a.backing.capacity by omega]
  | cons i tail =>
    have head : a.free = i := ok.head
    have read := ok.links.1
    have idx := in_range read
    have cap := ok.cap
    have limit := ok.limit
    have proper : i ≠ sentinel := by omega
    refine ⟨_,_,?_,popped ok lo hi⟩
    simp [acquire,head,proper,read,vacant]

theorem acquire_iff {a fs} (ok : Valid a fs) (lo hi : UInt32) :
    (acquire a lo hi).isSome = true ↔ a.live < a.backing.capacity := by
  constructor
  · intro success
    have count := ok.count
    have cap := ok.cap
    cases fs with
    | nil =>
      have h : a.free = sentinel := ok.head
      have full : a.live = a.nodes.length := count
      simp only [acquire,h,↓reduceIte] at success
      split at success <;> first | omega | contradiction
    | cons i tail =>
      rw [List.length_cons] at count
      omega
  · intro room
    obtain ⟨i,b,h,_⟩ := acquired ok room lo hi
    rw [h]
    rfl

theorem reused {a fs i} (ok : Valid a fs) (live : Active a i) (lo hi : UInt32) :
    acquire (release a i) lo hi = some (i,{a with nodes := a.nodes.set i (leaf lo hi)}) := by
  have pos := live_positive ok live
  have ix := ((partition ok).mp live).1
  have cap := ok.cap
  have limit := ok.limit
  have ne : i ≠ sentinel := by omega
  simp only [acquire,release,pop,List.getElem?_set_self ix,ne,↓reduceIte,Option.map_some,
    vacant,List.set_set,Nat.sub_add_cancel pos]

/-- An in-place edit to a live interval preserves allocation metadata.
Tree rotations and successor replacement must retain a positive height. -/
theorem updated {a fs i} (ok : Valid a fs) (live : Active a i) (n : Interval)
    (positive : n.height ≠ 0) :
    Valid {a with nodes := a.nodes.set i n} fs := by
  obtain ⟨index,ne⟩ := (partition ok).mp live
  refine ⟨ok.limit,ok.held,ok.layout,?_,?_,ok.head,?_,ok.unique,?_⟩
  · simpa only [List.length_set] using ok.cap
  · simpa only [List.length_set] using ok.count
  · apply other ok.links
    intro j present
    exact List.getElem?_set_ne (by intro e;exact ne (e ▸ present))
  · intro j node read active
    by_cases same : i = j
    · subst j
      have eq := Option.some.inj ((List.getElem?_set_self index).symm.trans read)
      exact eq ▸ positive
    · have unchanged := (List.getElem?_set_ne same).symm.trans read
      exact ok.occupied _ _ unchanged active

/-- Every initialized slot is in the paid layout and differs from NONE.
Offsets here are relative to the start of the allocation. -/
theorem slot {a fs i} (ok : Valid a fs) (index : i < a.nodes.length) :
    i < sentinel ∧ 32 * i + 32 ≤ a.backing.held ∧ 32 * i + 32 ≤ 9223372036854775807 := by
  have := ok.limit
  have := ok.cap
  have := ok.held
  have := ok.layout
  omega

theorem separated {a fs i j} (ok : Valid a fs)
    (ix : i < a.nodes.length) (jx : j < a.nodes.length) (diff : i ≠ j) :
    (32 * i + 32 ≤ 32 * j ∨ 32 * j + 32 ≤ 32 * i) ∧
    32 * i + 32 ≤ a.backing.held ∧ 32 * j + 32 ≤ a.backing.held :=
  ⟨by omega,(slot ok ix).2.1,(slot ok jx).2.1⟩

/-- A successful acquisition changes exactly one slot's ownership. -/
theorem gained {a fs lo hi i b} (take : Taken a fs lo hi i b) (j : Nat) :
    Active b j ↔ i = j ∨ Active a j := by
  by_cases same : i = j
  · subst j
    exact ⟨fun _ => .inl rfl,fun _ => ⟨_,take.write,(by decide : (1 : UInt8) ≠ 0)⟩⟩
  · unfold Active
    rw [take.keep _ same]
    simp [same]

theorem lost {a fs i} (ok : Valid a fs) (live : Active a i) (j : Nat) :
    Active (release a i) j ↔ i ≠ j ∧ Active a j := by
  rw [partition (released ok live),partition ok]
  simp only [release,List.length_set,List.mem_cons]
  grind

/-- The refund from a failed physical allocation goes to the original
refund route. It does not enlarge the reservation's remaining balance.
`location` supplies the outcome of a nonzero backing allocation. The
zero-size case does not allocate and uses an unobservable empty address. -/
inductive Init
  | foreign
  | overflow
  | insufficient
  | failed (remaining refund : Nat)
  | ready (a : Arena) (remaining : Nat)

def reserve (budget pool count credits : Nat) (location : Option Nat) : Init :=
  let bytes := 32 * count
  if budget ≠ pool then .foreign
  else if 9223372036854775807 < bytes then .overflow
  else if credits < bytes then .insufficient
  else if bytes = 0 then .ready (initial pool 0 count) credits
  else match location with
    | none => .failed (credits - bytes) bytes
    | some addr => .ready (initial pool addr count) (credits - bytes)

theorem prepaid {budget pool count credits loc a rem}
    (h : reserve budget pool count credits loc = .ready a rem) :
    Valid a [] ∧ a.backing.pool = budget ∧ a.backing.capacity = count ∧
    a.backing.held + rem = credits ∧ (count = 0 ∨ loc = some a.backing.address) := by
  unfold reserve at h
  dsimp only at h
  split at h
  · contradiction
  split at h
  · contradiction
  split at h
  · contradiction
  split at h
  · cases h
    refine ⟨fresh (by omega),by simp [initial]; omega,rfl,?_,.inl (by omega)⟩
    simp only [initial]
    omega
  split at h
  · contradiction
  cases h
  refine ⟨fresh (by omega),by simp [initial]; omega,rfl,?_,.inr rfl⟩
  simp only [initial]
  omega

theorem refunded {budget pool count credits loc rem refund}
    (h : reserve budget pool count credits loc = .failed rem refund) :
    budget = pool ∧ loc = none ∧ 0 < count ∧ refund = 32 * count ∧ rem + refund = credits := by
  unfold reserve at h
  dsimp only at h
  split at h
  · contradiction
  split at h
  · contradiction
  split at h
  · contradiction
  split at h
  · contradiction
  split at h
  · cases h
    exact ⟨by omega,rfl,by omega,rfl,by omega⟩
  contradiction

/-- Follow the actual links, reading no more slots than the initialized
length. An invalid index or a longer walk returns no list. -/
def follow (ns : List Interval) : Nat → Nat → Option (List Nat)
  | 0, i => if i = sentinel then some [] else none
  | fuel+1, i =>
    if i = sentinel then some [] else do
      let x ← ns[i]?
      let tail ← follow ns fuel x.left
      return i :: tail

private theorem path {ns fs} (h : chain ns fs) (bound : ns.length ≤ sentinel)
    {fuel : Nat} (len : fs.length ≤ fuel) : follow ns fuel (first fs) = some fs := by
  induction fs generalizing fuel with
  | nil => cases fuel <;> simp [follow,first]
  | cons i tail ih =>
    obtain ⟨read,rest⟩ := h
    have free := in_range read
    have ne : i ≠ sentinel := by omega
    cases fuel with
    | zero => simp at len
    | succ k =>
      have next := ih rest (fuel := k) (by simpa using len)
      change follow ns (k+1) i = _
      simp [follow,ne,read,vacant,next]

theorem reconstructed {a fs} (ok : Valid a fs) :
    follow a.nodes a.nodes.length a.free = some fs := by
  have count := ok.count
  rw [ok.head]
  exact path ok.links (Nat.le_trans ok.cap ok.limit) (by omega)

theorem checked_take {a fs lo hi i b} (ok : Valid a fs)
    (h : acquire a lo hi = some (i,b)) : Taken a fs lo hi i b := by
  have room := (acquire_iff ok lo hi).mp (by rw [h];rfl)
  obtain ⟨_,_,run,taken⟩ := acquired ok room lo hi
  cases Option.some.inj (run.symm.trans h)
  exact taken

/-- The tree may detach a live slot, edit one node or install a root
between requests. No operation in this fragment replaces the buffer. -/
inductive Edits : Arena → Arena → Prop
  | nil (a) : Edits a a
  | take {a b c lo hi i} (past : Edits a b) (h : acquire b lo hi = some (i,c)) : Edits a c
  | drop {a b i} (past : Edits a b) (live : Active b i) : Edits a (release b i)
  | edit {a b i n} (past : Edits a b) (live : Active b i) (height : n.height ≠ 0) :
      Edits a {b with nodes := b.nodes.set i n}
  | root {a b i} (past : Edits a b) : Edits a {b with root := i}

theorem retained {a fs b} (ok : Valid a fs) (seq : Edits a b) :
    b.backing = a.backing ∧ ∃ gs, Valid b gs := by
  induction seq with
  | nil => exact ⟨rfl,fs,ok⟩
  | take past h ih =>
    obtain ⟨same,gs,before⟩ := ih
    have t := checked_take before h
    exact ⟨t.backing.trans same,gs.tail,t.valid⟩
  | drop past live ih =>
    obtain ⟨same,gs,before⟩ := ih
    exact ⟨same,_,released before live⟩
  | edit past live height ih =>
    obtain ⟨same,gs,before⟩ := ih
    exact ⟨same,gs,updated before live _ height⟩
  | root past ih =>
    obtain ⟨same,gs,before⟩ := ih
    exact ⟨same,gs,⟨before.limit,before.held,before.layout,before.cap,before.count,
      before.head,before.links,before.unique,before.occupied⟩⟩

theorem custody {budget pool count credits loc a rem b}
    (h : reserve budget pool count credits loc = .ready a rem) (seq : Edits a b) :
    b.backing.pool = budget ∧ b.backing.address = a.backing.address ∧
    b.backing.held + rem = credits ∧ b.live ≤ count ∧
    ∃ fs, follow b.nodes b.nodes.length b.free = some fs ∧ Valid b fs := by
  obtain ⟨ok,owner,size,paid,_⟩ := prepaid h
  obtain ⟨same,gs,after⟩ := retained ok seq
  have len := after.cap
  have count' := after.count
  rw [same,size] at len
  refine ⟨?_,?_,?_,by omega,gs,reconstructed after,after⟩ <;> rw [same] <;> assumption

end Fastpq.Security.FundedArena
