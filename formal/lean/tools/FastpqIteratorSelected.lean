import FastpqIteratorExecution
import FastpqIteratorRefinement

/-! Two provider calls on a common data memory. The first updates the
cursor, then the second borrows that exact descriptor. The caller supplies
space for its iterator and stack. The initial descriptor is read from the
same byte memory as the admitted proof, including the capacity word. -/
namespace Fastpq.Security.IteratorSelected
open IteratorFlat
open IteratorFrames (Valid cursor descriptor)
open DecodedHeap (Header header)
open IteratorMachine (Triple)
open ReturnBytes (Memory)
open BundleCall (Input)
open Native.Abi (Relation)
set_option maxRecDepth 8192
set_option maxHeartbeats 1400000

variable {sp ptr b i : Nat} {slide : UInt64} {m : Memory} {h buf : Header}

/-- The filler is arbitrary outside readable words. -/
def words (m : Memory) (fill : Bank) : Bank :=
  fun p => (ReportDrop.word m p).getD (fill p)

theorem read {p : Nat} (got : header m p = some buf) (fill : Bank) :
    triple (words m fill) p = descriptor buf := by
  obtain ⟨cap,a,rest⟩ := Option.bind_eq_some_iff.mp got
  obtain ⟨data,c,rest⟩ := Option.bind_eq_some_iff.mp rest
  obtain ⟨len,d,eq⟩ := Option.bind_eq_some_iff.mp rest
  cases eq
  simp [triple,words,a,c,d,descriptor]

def install (v : Bank) (ptr : Nat) (d : Triple) :=
  set (set (set v ptr d.first) (ptr+8) d.middle) (ptr+16) d.last

theorem cursor_read (v : Bank) (ptr : Nat) (d : Triple) :
    triple (install v ptr d) ptr = d := by
  simp [triple,install,IteratorFlat.set]

def Apart (x y : Nat) := x+24 ≤ y ∨ y+24 ≤ x

theorem other {a : Nat} (away : Apart ptr a) (v : Bank) (d : Triple) :
    triple (install v ptr d) a = triple v a := by
  unfold Apart at away
  have h1 (x y : Nat) (hx : x < 24) (hy : y < 24) : a+x ≠ ptr+y := by omega
  have h2 (x : Nat) (hx : x < 24) : a+x ≠ ptr := by omega
  have h3 (y : Nat) (hy : y < 24) : a ≠ ptr+y := by omega
  have h4 : a ≠ ptr := by omega
  simp (disch := decide) [triple,install,IteratorFlat.set, *]


/-- The two calls use their own caller sites. The descriptor address
comes directly from x1 of the first call. -/
def consecutive (b sp ptr : Nat) (m r : Bank) (after : Triple)
    (i addr data len : Nat) (entry lr entry' lr' : UInt64) :=
  executes b (fun ret s =>
    restored (set r 30 lr.toNat) sp ret s ∧ s.reg 0 = i ∧ s.reg 1 = addr ∧
    triple s.mem ptr = after ∧
    executes b (fun ret' s' =>
      restored (set s.reg 30 lr'.toNat) sp ret' s' ∧
      s'.reg 0 = data ∧ s'.reg 1 = len ∧ s'.mem = s.mem)
      [68,69,70,71] entry'.toNat (enter s.mem (set s.reg 30 lr'.toNat) sp (s.reg 1)))
    takePath entry.toNat (enter m (set r 30 lr.toNat) sp ptr)

def linked (rel : Relation) (slide : UInt64) (b sp ptr : Nat) (m r : Bank)
    (after : Triple) (i addr data len : Nat) :=
  ∃ entry lr entry' lr',
    IteratorLink.dispatch rel .next slide (IteratorExports.resolver b) = some (entry,lr) ∧
    IteratorLink.dispatch rel .deref slide (IteratorExports.resolver b) = some (entry',lr') ∧
    consecutive b sp ptr m r after i addr data len entry lr entry' lr'

private theorem continuation (h : Header) (i : Nat) (r : Bank) (mem : Bank)
    (frame : Placement b sp (h.pointer+24*i)) (apart : Apart ptr (h.pointer+24*i))
    (cur : triple mem ptr = cursor h i)
    (desc : triple mem (h.pointer+24*i) = descriptor buf) (lr' : UInt64)
    (ret : Nat) (s : State)
    (returned : restored r sp ret s ∧ s.reg 0 = mem (ptr+16) ∧ s.reg 1 = mem ptr ∧
      triple s.mem ptr = ⟨mem ptr+24,mem (ptr+8),mem (ptr+16)+1⟩ ∧
      (∀ k, (k < sp ∨ sp+112 ≤ k) → (k < ptr ∨ ptr+24 ≤ k) → s.mem k = mem k)) :
    restored r sp ret s ∧ s.reg 0 = i ∧ s.reg 1 = h.pointer+24*i ∧
    triple s.mem ptr = cursor h (i+1) ∧
    executes b (fun ret' s' =>
      restored (set s.reg 30 lr'.toNat) sp ret' s' ∧
      s'.reg 0 = buf.pointer ∧ s'.reg 1 = buf.length ∧ s'.mem = s.mem)
      [68,69,70,71] (pc b 68) (enter s.mem (set s.reg 30 lr'.toNat) sp (s.reg 1)) := by
  have pos : mem ptr = h.pointer+24*i := congrArg Triple.first cur
  have endPos : mem (ptr+8) = h.pointer+24*h.length := congrArg Triple.middle cur
  have count : mem (ptr+16) = i := congrArg Triple.last cur
  obtain ⟨restored',n,p,after,save⟩ := returned
  rw [pos] at p
  refine ⟨restored',n.trans count,p,?_,?_⟩
  · rw [after,pos,count,endPos,cursor,Nat.mul_add,Nat.mul_one,Nat.add_assoc]
  rw [p]
  have keep (k : Nat) (small : k < 24) :
      s.mem (h.pointer+24*i+k) = mem (h.pointer+24*i+k) := by
    have := frame.separate
    unfold Apart at apart
    apply save <;> omega
  have kept : triple s.mem (h.pointer+24*i) = descriptor buf := by
    have base : s.mem (h.pointer+24*i) = mem (h.pointer+24*i) := keep 0 (by decide)
    rw [← desc,triple,triple,keep 8 (by decide),keep 16 (by decide),base]
  have data : s.mem (h.pointer+24*i+8) = buf.pointer := congrArg Triple.middle kept
  have len : s.mem (h.pointer+24*i+16) = buf.length := congrArg Triple.last kept
  rw [← data,← len]
  exact IteratorFlat.deref frame _ _

theorem pair (v : Valid h) (live : i < h.length) (rel : Relation)
    (hs : Link.NativeLoading.placement slide) (a : Placement b sp ptr)
    (frame : Placement b sp (h.pointer+24*i)) (apart : Apart ptr (h.pointer+24*i))
    (mem r : Bank) (cur : triple mem ptr = cursor h i)
    (desc : triple mem (h.pointer+24*i) = descriptor buf) :
    linked rel slide b sp ptr mem r (cursor h (i+1)) i (h.pointer+24*i)
      buf.pointer buf.length := by
  have room : b+16384+24 ≤ 2^64 := by have := a.room; omega
  have image := IteratorExports.linked hs a.aligned room
  refine ⟨_,_,_,_,IteratorExports.dispatch rel .next hs a.aligned room,
    IteratorExports.dispatch rel .deref hs a.aligned room,?_⟩
  unfold consecutive
  rw [IteratorRoute.valid _ image,IteratorRoute.valid _ image,Nat.add_assoc b,Nat.add_assoc b]
  have w : IteratorSource.Window (triple mem ptr) := cur.symm ▸ IteratorSource.window v (Nat.le_of_lt live)
  have pos : mem ptr = h.pointer+24*i := congrArg Triple.first cur
  have endPos : mem (ptr+8) = h.pointer+24*h.length := congrArg Triple.middle cur
  have count : mem (ptr+16) = i := congrArg Triple.last cur
  have more : mem ptr ≠ mem (ptr+8) := by omega
  have bound : mem (ptr+16)+1 < 2^64 := by have := v.extent; have := v.capacity; omega
  exact weaken (continuation h i _ mem frame apart cur desc _)
    (advanced a mem _ w more bound)

/-- Both return values agree with the input registers of the admitted
call. Only words justified by successful reads of the frame are used. -/
theorem selected {u : IteratorAdmission.Input} {t : IteratorAdmission.Prepared}
    (ok : IteratorAdmission.prepare u = some t)
    (a : Placement b sp ptr)
    (frame : Placement b sp (u.layout.base+24*u.position))
    (apart : Apart ptr (u.layout.base+24*u.position)) (fill r : Bank) :
    let head := IteratorMemory.array u.layout t.wire.frames
    let mem := words (IteratorAdmission.memory u t.wire) fill
    linked .effect u.slide b sp ptr (install mem ptr (cursor head u.position)) r
      (cursor head (u.position+1)) t.args.ordinal.toNat t.args.frame.toNat
        t.args.bytes.toNat t.args.length.toNat := by
  have proof := IteratorAdmission.issued ok
  obtain ⟨bs,get,_⟩ := proof.proof
  have storage := IteratorAdmission.stored ok
  obtain ⟨buf,readBuf,_,_,size,capacity,limit,_⟩ := storage.inner _ _ get
  have inside : u.position < (IteratorMemory.array u.layout t.wire.frames).length :=
    proof.live
  have picked := IteratorFrames.issued storage.array storage.valid inside readBuf storage.ceiling
  have reg := ((IteratorAdmission.prepared ..).mp ok).2.2
  have same := Option.some.inj (reg.symm.trans picked)
  have fit : buf.pointer < 2^64 := ((HeapWrite.word_iff ..).mp
      (show ReportDrop.word (IteratorAdmission.memory u t.wire) (u.layout.base+24*u.position+8) =
          some buf.pointer from by
        obtain ⟨_,_,rest⟩ := Option.bind_eq_some_iff.mp readBuf
        obtain ⟨_,word,rest⟩ := Option.bind_eq_some_iff.mp rest
        obtain ⟨_,_,eq⟩ := Option.bind_eq_some_iff.mp rest
        cases eq
        exact word)).1
  have data : t.args.bytes.toNat = buf.pointer := by
    rw [same,IteratorFrames.supplied,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  have len : t.args.length.toNat = buf.length := by
    rw [same,IteratorFrames.supplied,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  dsimp only
  rw [proof.register,proof.address,data,len]
  refine pair storage.valid inside .effect u.mapped a frame apart _ r (cursor_read ..) ?_
  exact (other apart _ _).trans (read readBuf fill)

def Space (u : IteratorAdmission.Input) (b sp ptr : Nat) :=
  Placement b sp ptr ∧ Placement b sp (u.layout.base+24*u.position) ∧
    Apart ptr (u.layout.base+24*u.position)

/-- This is the space needed by the two provider functions alone.
The rest of the node's live allocations are outside this lemma. -/
theorem available {u : IteratorAdmission.Input} {t : IteratorAdmission.Prepared}
    (ok : IteratorAdmission.prepare u = some t) (aligned : b%4096 = 0)
    (room : b+16384+24 ≤ 2^64) : ∃ sp ptr, Space u b sp ptr := by
  have live := (IteratorAdmission.issued ok).live
  have valid := (IteratorAdmission.stored ok).valid
  obtain ⟨_,align,len,_,bound⟩ := valid
  simp only [IteratorMemory.array] at align len bound
  by_cases low : u.layout.base+24*u.position < 256
  · refine ⟨512,624,⟨aligned,?_,by decide,by decide,by decide,by decide,?_⟩,
      ⟨aligned,?_,by decide,by decide,?_,?_,?_⟩,?_⟩ <;> try unfold Apart
    all_goals omega
  · refine ⟨64,176,⟨aligned,?_,by decide,by decide,by decide,by decide,?_⟩,
      ⟨aligned,?_,by decide,by decide,?_,?_,?_⟩,?_⟩ <;> try unfold Apart
    all_goals omega

def Calls (u : IteratorAdmission.Input) (t : IteratorAdmission.Prepared) (b : Nat) :=
  ∀ sp ptr, Space u b sp ptr → ∀ fill r : Bank,
    let head := IteratorMemory.array u.layout t.wire.frames
    let mem := words (IteratorAdmission.memory u t.wire) fill
    linked .effect u.slide b sp ptr (install mem ptr (cursor head u.position)) r
      (cursor head (u.position+1)) t.args.ordinal.toNat t.args.frame.toNat
        t.args.bytes.toNat t.args.length.toNat

open FieldRealization FixedAirInputs

theorem executed {σ : Type} (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table)
    {d s} (ok : IteratorExecution.execute v p h raw f q calls = some (d,s)) :
    ∃ a t, IteratorExecution.Verified v p h raw f q calls a t d s ∧
      a.input.slide = q.slide ∧ (∃ sp ptr, Space a.input q.base sp ptr) ∧
      Calls a.input t q.base := by
  obtain ⟨a,prep,_,t,proof⟩ := IteratorExecution.verified v p h raw f q calls ok
  have ready := proof.batch.prepared
  refine ⟨a,t,proof,?_,available ready q.aligned q.room,?_⟩
  · obtain ⟨_,_,rfl⟩ := Option.map_eq_some_iff.mp prep
    rfl
  · rintro sp ptr ⟨a1,a2,a3⟩ fill r
    exact selected ready a1 a2 a3 fill r

end Fastpq.Security.IteratorSelected
