import FastpqIteratorWire
import FastpqIteratorMemory
import FastpqHeapGrants
import Fastpq.Security.RuntimeStorage

/-! Lifetime of the segment vector and its raw byte vectors. The fields
decoder reserves the outer backing first and pushes a descriptor after
each successful raw byte decode. Slice drop visits just those descriptors,
then releases the full backing, including spare capacity.

The address input gives proposed locations in the caller's heap region.
A positive allocator response still has to pass the layout and freshness
checks. Only the segment vectors are in this ownership table. The roots,
temporary span table and outer decode budget are separate resources.
TODO: derive the grants, address provenance and memory separation from
the native allocator and the lifetime of the complete Rust caller. -/

-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>
-- Rust: crates/norito/src/core/byte_sequence.rs::pub(super) fn decode_raw_byte_sequence(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.IteratorOwner
open NoritoProof (Bytes)
open Codegen (Segment)
open IteratorMemory (Layout LayoutOK array buf record writes install Write)
open DecodedHeap (Request retire State)
open HeapWrite (alloc Before)
open ReportDrop (Owners)
open HeapGrants (Response Safe Admitted Fresh)
open ReturnBytes (Memory)
open Runtime.Vec (capacity)
set_option maxRecDepth 8192
set_option maxHeartbeats 750000

structure Addresses where
  base : Nat
  buffer : Nat → Nat

/-- Relative to the modeled stack, the outer slot follows the verifier
ceiling. The segment allocations can appear in any order above that slot. -/
def plan (p : Addresses) (fs : List Bytes) : Layout :=
  ⟨0x12008,p.base,capacity fs.length 24,p.buffer,
   fun i => capacity (fs[i]?.getD []).length 1⟩

def backing (a : Layout) (n : Nat) : Request :=
  ⟨a.outer,8,24,⟨a.base,n,a.capacity⟩⟩

def child (a : Layout) (t : Bytes × Nat) : Request :=
  ⟨a.base+24*t.2,1,1,buf a t.2 t.1⟩

def fields (a : Layout) (fs : List Bytes) := fs.zipIdx.map (child a)

def requests (a : Layout) (fs : List Bytes) := backing a 0 :: fields a fs

def drops (a : Layout) (fs : List Bytes) := fields a fs ++ [backing a fs.length]

def rangeOK (q : Request) :=
  0x12020 ≤ q.header.pointer ∧ q.header.pointer%q.alignment = 0 ∧
    q.bytes < 2^63 ∧ q.header.pointer+q.bytes < 2^64

instance (q : Request) : Decidable (rangeOK q) := by unfold rangeOK; infer_instance

def checked (g : Response) (q : Request) := g q && decide (rangeOK q)

def reserve (g : Response) (p : Addresses) (fs : List Bytes) :=
  HeapGrants.run (checked g) (requests (plan p fs) fs)

/-- A prefix can be empty even when the backing is nonempty. -/
structure Shape (a : Layout) (fs : List Bytes) (l : Segment) : Prop where
  slot : a.outer = 0x12008
  room : fs.length ≤ a.capacity
  owns : 0 < a.capacity
  inner : ∀ i b, fs[i]? = some b → 0 < b.length ∧ b.length ≤ a.reserved i
  allocation : l.allocation < 2^64
  fit : ∀ k ∈ BundleVerify.limits l, k < 2^64

variable {a : Layout} {fs : List Bytes} {l : Segment} {p : Addresses}
  {g : Response} {owners : Owners}

theorem shape {r caps n wire w}
    (read : IteratorWire.preflight r caps l n wire = some w)
    (small : l.allocation < 2^64) (fit : ∀ k ∈ BundleVerify.limits l, k < 2^64)
    (p : Addresses) : Shape (plan p w.frames) w.frames l := by
  obtain ⟨_,_,_,pos,_,_,_,_,len,_,_,each,_⟩ := (IteratorWire.admitted ..).mp read
  have ne : w.frames.length ≠ 0 := by omega
  refine ⟨rfl,?_,?_,?_,small,fit⟩
  · simp [plan,capacity,ne]; omega
  · simp [plan,capacity,ne,Runtime.Vec.minimum]; omega
  · intro i b get
    have nz := (each _ (List.mem_of_getElem? get)).1
    refine ⟨nz,?_⟩
    have neB : b ≠ [] := by intro eq; rw [eq] at nz; cases nz
    simp [plan,get,capacity,neB]; omega

theorem take_shape (ok : Shape a fs l) (n : Nat) : Shape a (fs.take n) l := by
  refine ⟨ok.slot,by rw [List.length_take]; exact Nat.le_trans (Nat.min_le_right ..) ok.room,ok.owns,?_,
    ok.allocation,ok.fit⟩
  intro i b h
  rw [List.getElem?_take] at h
  split at h
  · exact ok.inner i b h
  · cases h

private theorem member {i b} (h : fs[i]? = some b) :
    child a (b,i) ∈ fields a fs :=
  List.mem_map.mpr ⟨(b,i),List.mk_mem_zipIdx_iff_getElem?.mpr h,rfl⟩

private theorem validRange {qs : List Request} (ok : Admitted (checked g) qs)
    (q : Request) (mem : q ∈ qs) (pos : 0 < q.bytes) : rangeOK q :=
  of_decide_eq_true (Bool.and_eq_true_iff.mp (ok.2 q mem pos)).2

/-- These bounds follow from successful nonoverlapping grants. In
particular capacity, rather than initialized length, separates buffers. -/
structure Live (a : Layout) (fs : List Bytes) : Prop where
  high : 0x12020 ≤ a.base
  outer : IteratorFrames.Valid (array a fs)
  inner : ∀ i b, fs[i]? = some b →
    0x12020 ≤ a.buffer i ∧ b.length ≤ a.reserved i ∧ a.reserved i < 2^63 ∧
    a.buffer i+a.reserved i < 2^64 ∧
    ReturnBytes.Apart a.base (24*a.capacity) (a.buffer i) (a.reserved i)
  apart : ∀ i j b c, fs[i]? = some b → fs[j]? = some c → i < j →
    ReturnBytes.Apart (a.buffer i) (a.reserved i) (a.buffer j) (a.reserved j)

private theorem child_pos (ok : Shape a fs l) {i b} (get : fs[i]? = some b) :
    0 < (child a (b,i)).bytes := by
  obtain ⟨pos,len⟩ := ok.inner i b get
  simpa only [child,DecodedHeap.Request.bytes,buf,Nat.mul_one] using Nat.lt_of_lt_of_le pos len

theorem granted (ok : Shape a fs l) (done : Admitted (checked g) (requests a fs)) :
    Live a fs := by
  have pos : 0 < (backing a 0).bytes := Nat.mul_pos ok.owns (by decide : 0 < (24 : Nat))
  obtain ⟨high,aligned,extent,top⟩ := validRange done _ (.head _) pos
  simp only [backing,DecodedHeap.Request.bytes,Nat.mul_comm a.capacity] at high aligned extent top
  obtain ⟨cross,disjoint⟩ := List.pairwise_cons.mp done.1.2
  refine ⟨high,⟨by change 0 < a.base;omega,aligned,ok.room,extent,top⟩,?_,?_⟩
  · intro i b get
    have size := child_pos ok get
    obtain ⟨hi,_,fit,bound⟩ := validRange done _ (.tail _ (member get)) size
    have outside := cross _ (member get) pos size
    simp only [child,backing,DecodedHeap.Request.bytes,buf,Nat.mul_one,Nat.mul_comm a.capacity]
      at hi fit bound outside
    exact ⟨hi,(ok.inner _ _ get).2,fit,bound,outside⟩
  · intro i j b c first last lt
    obtain ⟨hi,eqi⟩ := List.getElem?_eq_some_iff.mp first
    obtain ⟨hj,eqj⟩ := List.getElem?_eq_some_iff.mp last
    have distinct := List.pairwise_iff_getElem.mp disjoint i j (by simpa [fields] using hi)
      (by simpa [fields] using hj) lt
    simp only [fields,List.getElem_map,List.getElem_zipIdx,Nat.zero_add,eqi,eqj] at distinct
    have sep := distinct (child_pos ok first) (child_pos ok last)
    simpa only [child,DecodedHeap.Request.bytes,buf,Nat.mul_one] using sep

private def fixed (a : Layout) (fs : List Bytes) (l : Segment) : List Write :=
  [⟨0x11030,DecoderRefinement.bytesOf (BundleVerify.limits l)⟩,
   ⟨0x12000,DecoderRefinement.writeLE 8 l.allocation⟩,record a.outer (array a fs)]

private def pair (a : Layout) (t : Bytes × Nat) : List Write :=
  [record (a.base+24*t.2) (buf a t.2 t.1),⟨a.buffer t.2,t.1⟩]

private theorem bounds (ok : Shape a fs l) (live : Live a fs)
    {i j} {b c : Bytes} (hi : fs[i]? = some b) (hj : fs[j]? = some c) :
    ReturnBytes.Apart (a.base+24*i) 24 (a.buffer j) (a.reserved j) := by
  have lt := (List.getElem?_eq_some_iff.mp hi).choose
  have room := ok.room
  have sep := (live.inner j c hj).2.2.2.2
  unfold ReturnBytes.Apart at sep ⊢
  omega

private theorem separate (ok : Shape a fs l) (live : Live a fs)
    {i j} {b c : Bytes} (hi : fs[i]? = some b) (hj : fs[j]? = some c)
    (lt : i < j) (u : Write) (hu : u ∈ pair a (b,i)) (v : Write) (hv : v ∈ pair a (c,j)) :
    IteratorMemory.apart u v := by
  have bi := bounds ok live hi hj
  have bj := bounds ok live hj hi
  have bc := live.apart i j b c hi hj lt
  have lb := (ok.inner i b hi).2
  have lc := (ok.inner j c hj).2
  simp only [pair,List.mem_cons,List.not_mem_nil,or_false] at hu hv
  unfold ReturnBytes.Apart at bi bj bc
  rcases hu with rfl | rfl <;> rcases hv with rfl | rfl <;>
    simp only [IteratorMemory.apart,ReturnBytes.Apart,record,HeapWrite.width] <;> omega

theorem disjoint (ok : Shape a fs l) (live : Live a fs) :
    (writes a fs l).Pairwise IteratorMemory.apart := by
  change (fixed a fs l ++ fs.zipIdx.flatMap (pair a)).Pairwise IteratorMemory.apart
  have table : (DecoderRefinement.bytesOf (BundleVerify.limits l)).length = 72 := rfl
  have word : (DecoderRefinement.writeLE 8 l.allocation).length = 8 := rfl
  refine List.pairwise_append.mpr ⟨?_,List.pairwise_flatMap.mpr ⟨?_,?_⟩,?_⟩
  · simp [fixed,ok.slot,List.pairwise_cons,IteratorMemory.apart,ReturnBytes.Apart,
      record,HeapWrite.width,table,word]
  · rintro ⟨bs,i⟩ mem
    have get := List.mk_mem_zipIdx_iff_getElem?.mp mem
    have sep := bounds ok live get get
    have len := (ok.inner i bs get).2
    unfold ReturnBytes.Apart at sep
    simp [pair,List.pairwise_cons,IteratorMemory.apart,ReturnBytes.Apart,
      record,HeapWrite.width]
    omega
  · apply List.pairwise_iff_getElem.mpr
    intro i j hi hj lt
    have hi' : i < fs.length := by simpa using hi
    have hj' : j < fs.length := by simpa using hj
    rw [List.getElem_zipIdx hi,List.getElem_zipIdx hj,Nat.zero_add,Nat.zero_add]
    exact separate ok live (List.getElem?_eq_getElem hi') (List.getElem?_eq_getElem hj') lt
  · intro u hu v hv
    obtain ⟨⟨bs,i⟩,mem,hv⟩ := List.mem_flatMap.mp hv
    have high := (live.inner i bs (List.mk_mem_zipIdx_iff_getElem?.mp mem)).1
    have base := live.high
    simp only [fixed,pair,List.mem_cons,List.not_mem_nil,or_false] at hu hv
    rcases hu with rfl | rfl | rfl <;> rcases hv with rfl | rfl <;>
      simp only [IteratorMemory.apart,ReturnBytes.Apart,record,HeapWrite.width,table,
        word,ok.slot] <;> omega

theorem layout (ok : Shape a fs l) (done : Admitted (checked g) (requests a fs)) :
    LayoutOK a fs l := by
  have live := granted ok done
  refine ⟨by simp [ok.slot],live.outer,Nat.le_trans (by decide) live.high,?_,
    disjoint ok live,ok.allocation,ok.fit⟩
  intro i b get
  obtain ⟨high,len,fit,top,_⟩ := live.inner i b get
  exact ⟨Nat.le_trans (by decide) high,len,fit,top⟩

private theorem before (ok : Shape a fs l) (live : Live a fs) :
    (drops a fs).Pairwise Before := by
  refine List.pairwise_append.mpr ⟨?_,by simp,?_⟩
  · have all (q : Request) (hq : q ∈ fields a fs) (r : Request) (hr : r ∈ fields a fs) :
        Before q r := by
      obtain ⟨⟨bs,i⟩,mi,rfl⟩ := List.mem_map.mp hq
      obtain ⟨⟨cs,j⟩,mj,rfl⟩ := List.mem_map.mp hr
      have sep := bounds ok live (List.mk_mem_zipIdx_iff_getElem?.mp mj)
        (List.mk_mem_zipIdx_iff_getElem?.mp mi)
      intro _
      simp only [child,DecodedHeap.Request.bytes,buf,Nat.mul_one]
      exact Or.symm sep
    apply List.pairwise_iff_getElem.mpr
    exact fun _ _ hi hj _ => all _ (List.getElem_mem hi) _ (List.getElem_mem hj)
  · intro q hq r hr _
    obtain ⟨⟨bs,i⟩,mi,rfl⟩ := List.mem_map.mp hq
    obtain rfl := List.mem_singleton.mp hr
    have high := (live.inner _ _ (List.mk_mem_zipIdx_iff_getElem?.mp mi)).1
    simp only [child,backing,buf,ReturnBytes.Apart,ok.slot]
    exact Or.inr high

/-- Push operations change only the initialized length of the backing
descriptor. Child-first drop uses the same live allocations. -/
theorem reorder (safe : Safe (requests a fs)) :
    Safe (drops a fs) ∧ alloc (requests a fs) = alloc (drops a fs) := by
  let initialized := backing a fs.length :: fields a fs
  have safe' : Safe initialized := by
    obtain ⟨above,apart⟩ := safe
    obtain ⟨sep,tail⟩ := List.pairwise_cons.mp apart
    refine ⟨?_,List.pairwise_cons.mpr ⟨sep,tail⟩⟩
    intro q mem
    rcases List.mem_cons.mp mem with rfl | childMem
    · exact above (backing a 0) (.head _)
    · exact above _ (.tail _ childMem)
  have same : alloc (requests a fs) = alloc initialized :=
    HeapWrite.alloc_eq _ _ rfl
  have perm : initialized.Perm (drops a fs) := (List.perm_append_singleton ..).symm
  exact ⟨safe'.perm perm,same.trans (safe'.alloc_perm perm)⟩

private theorem initialized (m : Memory) (ok : LayoutOK a fs l)
    (q : Request) (mem : q ∈ drops a fs) :
    DecodedHeap.header (install m a fs l) q.slot = some q.header := by
  have store := IteratorMemory.recovered m a fs l ok
  rcases List.mem_append.mp mem with inner | last
  · obtain ⟨⟨bs,i⟩,mi,rfl⟩ := List.mem_map.mp inner
    obtain ⟨high,len,fit,top⟩ := ok.inner _ _ (List.mk_mem_zipIdx_iff_getElem?.mp mi)
    apply (HeapWrite.header_iff ..).mpr
    refine ⟨?_,?_⟩
    · change a.reserved i < 2^64 ∧ a.buffer i < 2^64 ∧ bs.length < 2^64
      omega
    · exact IteratorMemory.placed m (writes a fs l) ok.disjoint
        (record (a.base+24*i) (buf a i bs))
        (.tail _ (.tail _ (.tail _ (List.mem_flatMap.mpr ⟨_,mi,.head _⟩))))
  · obtain rfl := List.mem_singleton.mp last
    exact store.array

def release (owners : Owners) (m : Memory) (a : Layout) (fs : List Bytes) (l : Segment) :=
  retire (owners,install m a fs l) (drops a fs)

structure Released (owners : Owners) (m : Memory) (a : Layout) (fs : List Bytes)
    (l : Segment) (t : State) : Prop where
  ran : release owners m a fs l = some t
  empty : ∀ p, t.1.live p = none
  removed : ∀ q ∈ drops a fs, ∀ i, i < q.bytes → t.2 (q.header.pointer+i) = none
  unique : (DecodedHeap.released (drops a fs)).Nodup

theorem cleanup (m : Memory) (ok : Shape a fs l)
    (done : Admitted (checked g) (requests a fs)) :
    ∃ t, Released (alloc (requests a fs)) m a fs l t := by
  obtain ⟨safe,same⟩ := reorder done.1
  rw [same]
  obtain ⟨t,run⟩ := HeapWrite.retire_ok (alloc (drops a fs), install m a fs l)
    (drops a fs) (initialized m (layout ok done)) safe.live
    (before ok (granted ok done)) safe.nodup
  refine ⟨t,run,HeapWrite.alloc_empty _ _ _ run,?_,safe.nodup⟩
  intro q mem i lt
  exact DecodedHeap.gone _ _ _ run _ q mem ⟨Nat.le_add_right ..,Nat.add_lt_add_left lt _⟩

theorem borrowed (m : Memory) (ok : Shape a fs l)
    (done : Admitted (checked g) (requests a fs)) {i b} (get : fs[i]? = some b) :
    let mem := install m a fs l
    ∃ x, IteratorFrames.registers mem a.outer i = some x ∧
      x.ordinal.toNat = i ∧ x.frame.toNat = a.base+24*i ∧
      BundleVerify.Supplied x mem b l ∧ x.bytes.toNat = a.buffer i ∧
      (alloc (requests a fs)).live (a.buffer i) = some (.allocation (a.reserved i) 1) := by
  have memok := layout ok done
  have stored := IteratorMemory.recovered m a fs l memok
  have init := initialized m memok (child a (b,i)) (List.mem_append_left _ (member get))
  have ready := done.1.live _ (.tail _ (member get)) (child_pos ok get)
  obtain ⟨x,reg,ord,addr,sup⟩ := IteratorFrames.supplied_at stored get
  refine ⟨x,reg,ord,addr,sup,?_,?_⟩
  · have inside := (List.getElem?_eq_some_iff.mp get).choose
    have step := IteratorFrames.issued stored.array stored.valid inside init stored.ceiling
    cases Option.some.inj (reg.symm.trans step)
    obtain ⟨_,_,_,bound⟩ := memok.inner i b get
    change a.buffer i % 2^64 = a.buffer i
    exact Nat.mod_eq_of_lt (by omega)
  · simpa only [child,DecodedHeap.Request.bytes,buf,Nat.mul_one] using ready

private theorem take_fields (a : Layout) (fs : List Bytes) (k : Nat) :
    fields a (fs.take k) = (fields a fs).take k := by
  apply List.ext_getElem
  · simp [fields]
  · intro i hi hj
    simp [fields]

/-- Reservation reports the first refused site, with the table of
allocations held by the initialized prefix. A refusal of the backing
itself has no earlier live grant. -/
theorem refused {q : Request} (ok : Shape a fs l)
    (stop : HeapGrants.run (checked g) (requests a fs) = .stopped owners q) :
    (q = backing a 0 ∧ owners = alloc [] ∧ ¬HeapGrants.Accept (checked g) [] q) ∨
    ∃ i b, fs[i]? = some b ∧ q = child a (b,i) ∧
      ¬HeapGrants.Accept (checked g) (requests a (fs.take i)) q ∧
      Admitted (checked g) (requests a (fs.take i)) ∧
      owners = alloc (requests a (fs.take i)) ∧
      ∀ m, ∃ t, Released owners m a (fs.take i) l t := by
  rcases HeapGrants.complete (checked g) (requests a fs) with
    ⟨_,ready⟩ | ⟨xs,r,tail,split,admitted,fail,result⟩
  · rw [stop] at ready; cases ready
  rw [stop] at result
  obtain ⟨rfl,rfl⟩ := HeapGrants.Outcome.stopped.inj result
  cases xs with
  | nil =>
    have head := (List.cons.inj split).1
    exact .inl ⟨head.symm,rfl,fail⟩
  | cons x xs =>
    obtain ⟨eq,rest⟩ := List.cons.inj split
    subst x
    change fields a fs = xs ++ (q :: tail) at rest
    have first : fields a (fs.take xs.length) = xs := by
      rw [take_fields,rest,List.take_left]
    have pos : xs.length < fs.length := by
      have n := congrArg List.length rest
      simp [fields] at n
      omega
    have slot : (fields a fs)[xs.length]? = some q := by
      rw [rest,List.getElem?_append_right (Nat.le_refl _),Nat.sub_self]; rfl
    have actual : q = child a (fs[xs.length],xs.length) := by
      rw [fields,List.getElem?_eq_getElem (by simpa [fields] using pos),
        List.getElem_map,List.getElem_zipIdx,Nat.zero_add] at slot
      exact (Option.some.inj slot).symm
    have priorList : requests a (fs.take xs.length) = backing a 0 :: xs := by
      rw [requests,first]
    refine .inr ⟨xs.length,_,List.getElem?_eq_getElem pos,actual,?_,?_,?_,?_⟩
    · rw [priorList];exact fail
    · rw [priorList];exact admitted
    · rw [priorList]
    · intro m
      rw [← priorList] at admitted ⊢
      exact cleanup m (take_shape ok _) admitted

theorem accepted (ok : Shape a fs l)
    (ready : HeapGrants.run (checked g) (requests a fs) = .ready owners) :
    LayoutOK a fs l ∧ owners = alloc (drops a fs) ∧
    ∀ m, ∃ t, Released owners m a fs l t := by
  obtain ⟨done,rfl⟩ := (HeapGrants.ready_iff ..).mp ready
  exact ⟨layout ok done,(reorder done.1).2,fun m => cleanup m ok done⟩

theorem allocated {r caps n wire w}
    (read : IteratorWire.preflight r caps l n wire = some w)
    (small : l.allocation < 2^64) (fit : ∀ k ∈ BundleVerify.limits l, k < 2^64)
    (ready : reserve g p w.frames = .ready owners) :
    ∀ v, IteratorWire.preflight r caps l n wire = some v →
      LayoutOK (plan p w.frames) v.frames l := by
  intro v other
  cases Option.some.inj (read.symm.trans other)
  exact (accepted (shape read small fit p) ready).1

/-- Every initialized slot is backed by a single grant for its Vec's
capacity. The outer table remains live for the whole immutable borrow. -/
theorem lifetime {r caps n wire w}
    (read : IteratorWire.preflight r caps l n wire = some w)
    (small : l.allocation < 2^64) (fit : ∀ k ∈ BundleVerify.limits l, k < 2^64)
    (ready : reserve g p w.frames = .ready owners) (m : Memory) :
    let a := plan p w.frames
    let mem := install m a w.frames l
    IteratorFrames.Stored mem a.outer (array a w.frames) w.frames l ∧
    owners.live a.base = some (.allocation (a.capacity*24) 8) ∧
    (∀ i b, w.frames[i]? = some b →
      ∃ x, IteratorFrames.registers mem a.outer i = some x ∧
        x.ordinal.toNat = i ∧ x.frame.toNat = a.base+24*i ∧
        BundleVerify.Supplied x mem b l ∧ x.bytes.toNat = a.buffer i ∧
        owners.live (a.buffer i) = some (.allocation (a.reserved i) 1)) ∧
    ∃ t, Released owners m a w.frames l t := by
  have ok := shape read small fit p
  obtain ⟨done,rfl⟩ := (HeapGrants.ready_iff ..).mp ready
  exact ⟨IteratorMemory.recovered m _ _ _ (layout ok done),
    done.1.live _ (.head _) (Nat.mul_pos ok.owns (by decide : 0 < (24 : Nat))),
    fun _ _ get => borrowed m ok done get,cleanup m ok done⟩

/-- Check the byte count presented to the allocator at this site. -/
def response (g : Response) (q : Request) (bytes : Nat) := bytes == q.bytes && g q

private theorem actual (q : Request) {n : Nat}
    (amount : q.header.capacity = capacity n q.stride)
    (grant : checked g q = true) :
    Runtime.Storage.raw (response g q) n q.stride = some q.header.capacity := by
  obtain ⟨yes,bounds⟩ := Bool.and_eq_true_iff.mp grant
  have size := (of_decide_eq_true bounds).2.2.1
  have same : capacity n q.stride * q.stride = q.bytes :=
    congrArg (· * q.stride) amount.symm
  rw [Runtime.Storage.raw_exact]
  simp only [Runtime.Vec.allocate,same,size,response,beq_self_eq_true,yes]
  split <;> simp [amount]

/-- The grant machine uses the RawVec capacities of the empty-vector
try_reserve calls on the sequence visitor and on the raw-byte path. -/
theorem capacities (ok : Shape (plan p fs) fs l)
    (ready : reserve g p fs = .ready owners) :
    let a := plan p fs
    Runtime.Storage.raw (response g (backing a 0)) fs.length 24 = some a.capacity ∧
    ∀ i b, fs[i]? = some b →
      Runtime.Storage.raw (response g (child a (b,i))) b.length 1 = some (a.reserved i) := by
  have done := ((HeapGrants.ready_iff ..).mp ready).1
  have positive : 0 < (backing (plan p fs) 0).bytes :=
    Nat.mul_pos ok.owns (by decide : 0 < (24 : Nat))
  refine ⟨actual _ (n := fs.length) rfl (done.2 _ (.head _) positive),?_⟩
  intro i b get
  exact actual (child (plan p fs) (b,i)) (n := b.length)
    (by simp [child,plan,buf,get]) (done.2 _ (.tail _ (member get)) (child_pos ok get))

private theorem complete {α : Type} (xs : List α) (cap : Nat) (room : xs.length ≤ cap) :
    Runtime.Storage.fill cap (Runtime.Storage.image []) (xs.map some) =
      some (true,Runtime.Storage.image xs) := by
  have all : Runtime.Storage.initial (xs.map some) = xs := by
    induction xs with
    | nil => rfl
    | cons x xs ih =>
      have len : xs.length ≤ cap := Nat.le_trans (Nat.le_succ _) room
      simp only [List.map_cons,Runtime.Storage.initial,ih len]
  rw [Runtime.Storage.fill_exact _ _ _ (by simpa using room),all]
  simp

theorem pushes (ok : Shape a fs l) :
    Runtime.Storage.fill a.capacity (Runtime.Storage.image []) ((fields a fs).map some) =
      some (true,Runtime.Storage.image (fields a fs)) ∧
    ∀ i b, fs[i]? = some b →
      Runtime.Storage.fill (a.reserved i) (Runtime.Storage.image []) (b.map some) =
        some (true,Runtime.Storage.image b) :=
  ⟨complete _ _ (by simpa [fields] using ok.room),
    fun i b get => complete _ _ (ok.inner i b get).2⟩

/-- A visitor failing at position i leaves exactly the first i live
descriptors. The failed slot is never written. -/
theorem stopped (ok : Shape a fs l) {i : Nat} (inside : i < fs.length) :
    Runtime.Storage.fill a.capacity (Runtime.Storage.image [])
      ((fields a (fs.take i)).map some ++ [none]) =
        some (false,Runtime.Storage.image (fields a (fs.take i))) := by
  have room := ok.room
  have bound : 0 + ((fields a (fs.take i)).map some ++ [none]).length ≤ a.capacity := by
    simp [fields,List.length_take,Nat.min_eq_left (Nat.le_of_lt inside)]
    omega
  have partialFill (xs : List Request) :
      Runtime.Storage.initial (xs.map some ++ [none]) = xs := by
    induction xs with
    | nil => rfl
    | cons x xs ih => simp [Runtime.Storage.initial,ih]
  rw [Runtime.Storage.fill_exact _ _ _ bound,partialFill]
  simp

/-- The release trace after a denied child reservation is the slice-drop
trace of the actual initialized slots followed by the outer allocation. -/
theorem prefix_drop {q : Request} (ok : Shape a fs l)
    (stop : HeapGrants.run (checked g) (requests a fs) = .stopped owners q)
    (someLive : owners ≠ alloc []) (m : Memory) :
    ∃ i b slots t, fs[i]? = some b ∧ q = child a (b,i) ∧
      Runtime.Storage.fill a.capacity (Runtime.Storage.image [])
        ((fields a (fs.take i)).map some ++ [none]) = some (false,slots) ∧
      Runtime.Storage.slice slots ++ [some (backing a i)] = (drops a (fs.take i)).map some ∧
      Released owners m a (fs.take i) l t := by
  rcases refused ok stop with denied|⟨i,b,get,failed,_,_,_,clean⟩
  · exact (someLive denied.2.1).elim
  have inside := (List.getElem?_eq_some_iff.mp get).choose
  obtain ⟨t,done⟩ := clean m
  refine ⟨i,b,_,t,get,failed,stopped ok inside,?_,done⟩
  simp [Runtime.Storage.slice_exact,drops,List.length_take,Nat.min_eq_left (Nat.le_of_lt inside)]

end Fastpq.Security.IteratorOwner
