import FastpqMappedSelection
import FastpqIteratorStop

/-! A continuous run of the mapped effect iterator. Initialize the cursor
and data bank once. Every next call feeds its returned descriptor pointer to
deref. Every deref returns the bank passed to the following iteration.
The final next call takes the exhaustion path, including its stack stores.

The caller chooses the register bank between pairs as a function of the
ordinal and the preceding return state. The model installs the argument,
link register and stack pointer and resets condition flags at each entry.
No other caller instructions or caller stores to this bank are modeled.
The verifier uses its existing byte-memory semantics and emits the same
reports and checked accumulator updates as the accepted loop. -/
namespace Fastpq.Security.IteratorContinuity
open IteratorFlat (Bank State Placement Preserved triple set enter restored takePath stopPath)
open IteratorMapping (Process Completion Valid load trace resolver)
open IteratorAdmission (Input Prepared memory)
open IteratorFrames (cursor)
open MappedSelection (Changes ReadableWords head linkReg)
open NoritoProof (Bytes)
set_option maxRecDepth 12288
set_option maxHeartbeats 1200000
noncomputable section

/-- One stack and cursor placement works for the entire descriptor array. -/
structure Space (u : Input) (t : Prepared) (b sp ptr : Nat) : Prop where
  cursor : Placement b sp ptr
  frame : ∀ i, i < t.wire.frames.length → Placement b sp (u.layout.base+24*i)
  apart : ∀ i, i < t.wire.frames.length → IteratorSelected.Apart ptr (u.layout.base+24*i)

structure At (u : Input) (t : Prepared) (sp ptr i : Nat) (mem : Bank) : Prop where
  cur : triple mem ptr = cursor (head u t) i
  words : ReadableWords u t sp ptr mem

variable {b sp ptr i : Nat} {rest : Completion} {prior m : Process}
  {u : Input} {t : Prepared} {mem : Bank} {x : BundleCall.Input UInt64}

/-- The model's low scratch addresses establish existence only in the
data bank. Actual host placements may instead instantiate Space directly. -/
theorem available (image : Valid b) (ok : IteratorAdmission.prepare u = some t) :
    ∃ sp ptr, Space u t b sp ptr := by
  have layout := u.allocated t.wire ((IteratorAdmission.prepared ..).mp ok).2.1
  have high := layout.high
  obtain ⟨_,aligned,capacity,_,bound⟩ := layout.outer
  simp only [IteratorMemory.array] at aligned capacity bound
  have align := image.aligned
  have room := image.room
  refine ⟨64,176,⟨by omega,by omega,by decide,by decide,by decide,by decide,by decide⟩,?_,?_⟩
  · intro j live
    exact ⟨by omega,by omega,by decide,by decide,by omega,by omega,by omega⟩
  · intro j _
    exact Or.inl (by omega)

def initial (u : Input) (t : Prepared) (ptr : Nat) (fill : Bank) :=
  IteratorSelected.install (IteratorSelected.words (memory u t.wire) fill)
    ptr (cursor (head u t) 0)

theorem initialized (u : Input) (t : Prepared) (sp ptr : Nat) (fill : Bank) :
    At u t sp ptr 0 (initial u t ptr fill) := by
  refine ⟨IteratorSelected.cursor_read ..,?_⟩
  intro k n _ hp got
  have h0 : k ≠ ptr := by omega
  have h8 : k ≠ ptr+8 := by omega
  have h16 : k ≠ ptr+16 := by omega
  simp [initial,IteratorSelected.install,IteratorFlat.set,IteratorSelected.words,h0,h8,h16,got]

private theorem retained {before after : Bank}
    (saved : Preserved sp ptr before after) (live : ReadableWords u t sp ptr before) :
    ReadableWords u t sp ptr after :=
  fun k n hs hp got => (saved k hs hp).trans (live k n hs hp got)

/-- Recover the descriptor of any ordinal in a later bank. This uses the
original header reads and the common placement, never a fresh install. -/
theorem At.descriptor (a : At u t sp ptr i mem) (space : Space u t b sp ptr)
    {j : Nat} (live : j < t.wire.frames.length) {buf : DecodedHeap.Header}
    (read : DecodedHeap.header (memory u t.wire) (u.layout.base+24*j) = some buf) :
    triple mem (u.layout.base+24*j) = IteratorFrames.descriptor buf := by
  have disjoint := (space.frame j live).separate
  have away := space.apart j live
  unfold IteratorSelected.Apart at away
  obtain ⟨cap,h0,h⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨data,h8,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨len,h16,eq⟩ := Option.bind_eq_some_iff.mp h
  cases eq
  rw [triple,a.words _ _ (by omega) (by omega) h0,
    a.words _ _ (by omega) (by omega) h8,a.words _ _ (by omega) (by omega) h16]
  rfl

private theorem slice (ok : IteratorAdmission.prepare u = some t)
    (space : Space u t b sp ptr) (a : At u t sp ptr (i+1) mem)
    (live : i < t.wire.frames.length)
    (reg : IteratorFrames.registers (memory u t.wire) u.layout.outer i = some x) :
    mem (u.layout.base+24*i+8) = x.bytes.toNat ∧
    mem (u.layout.base+24*i+16) = x.length.toNat := by
  have storage := IteratorAdmission.stored ok
  obtain ⟨buf,read,_⟩ := storage.inner _ _ (List.getElem?_eq_getElem live)
  have width := ((HeapWrite.header_iff _ ⟨_,1,1,buf⟩).mp read).1
  have got := IteratorFrames.issued storage.array storage.valid live read storage.ceiling
  have desc := a.descriptor space live read
  have data := congrArg IteratorMachine.Triple.middle desc
  have len := congrArg IteratorMachine.Triple.last desc
  rw [Option.some.inj (reg.symm.trans got)]
  simp only [IteratorFrames.supplied,Nat.toUInt64,UInt64.toNat_ofNat',
    Nat.mod_eq_of_lt width.2.1,Nat.mod_eq_of_lt width.2.2]
  exact ⟨data,len⟩

/-- The continuation receives the concrete post-dereference state. -/
def item (m : Process) (b sp ptr : Nat) (u : Input) (t : Prepared)
    (i : Nat) (x : BundleCall.Input UInt64) (mem regs : Bank) (cont : State → Prop) :=
  let entry := set regs 30 (linkReg u .next)
  trace m b (fun ret s =>
    restored entry sp ret s ∧ s.reg 0 = i ∧ s.reg 1 = x.frame.toNat ∧
    Preserved sp ptr mem s.mem ∧ At u t sp ptr (i+1) s.mem ∧
    trace m b (fun ret' z =>
      restored (set s.reg 30 (linkReg u .deref)) sp ret' z ∧
      z.reg 0 = x.bytes.toNat ∧ z.reg 1 = x.length.toNat ∧ z.mem = s.mem ∧ cont z)
      [68,69,70,71] (IteratorRoute.address b .deref).toNat
      (enter s.mem (set s.reg 30 (linkReg u .deref)) sp (s.reg 1)))
    takePath (IteratorRoute.address b .next).toNat (enter mem entry sp ptr)

theorem item_run (image : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) (space : Space u t b sp ptr)
    (a : At u t sp ptr i mem) (live : i < t.wire.frames.length)
    (reg : IteratorFrames.registers (memory u t.wire) u.layout.outer i = some x)
    (address : x.frame.toNat = u.layout.base+24*i)
    (regs : Bank) (cont : State → Prop)
    (resume : ∀ z : State, At u t sp ptr (i+1) z.mem → cont z) :
    item m b sp ptr u t i x mem regs cont := by
  let h := head u t
  have valid : IteratorFrames.Valid h := (IteratorAdmission.stored ok).valid
  have inside : i < h.length := live
  have win : IteratorSource.Window (triple mem ptr) :=
    a.cur.symm ▸ IteratorSource.window valid (Nat.le_of_lt inside)
  have pos : mem ptr = h.pointer+24*i := congrArg IteratorMachine.Triple.first a.cur
  have last : mem (ptr+8) = h.pointer+24*h.length := congrArg IteratorMachine.Triple.middle a.cur
  have count : mem (ptr+16) = i := congrArg IteratorMachine.Triple.last a.cur
  have more : mem ptr ≠ mem (ptr+8) := by omega
  have room : mem (ptr+16)+1 < 2^64 := by have := valid.extent; have := valid.capacity; omega
  have link := (MappedSelection.calls image keep ok).provider
  unfold item
  rw [MappedSelection.runner image keep,IteratorRoute.valid .next link,Nat.add_assoc b]
  refine IteratorFlat.weaken ?_ (IteratorFlat.advanced space.cursor mem _ win more room)
  rintro ret s ⟨back,number,addr,cur,save⟩
  have atNext : At u t sp ptr (i+1) s.mem := by
    refine ⟨?_,retained save a.words⟩
    rw [cur,pos,last,count,cursor,Nat.mul_add,Nat.mul_one,Nat.add_assoc]
  have actual : s.reg 1 = u.layout.base+24*i := addr.trans pos
  refine ⟨back,number.trans count,actual.trans address.symm,save,atNext,?_⟩
  rw [actual,IteratorRoute.valid .deref link,Nat.add_assoc b]
  obtain ⟨bytes,len⟩ := slice ok space atNext live reg
  refine IteratorFlat.weaken ?_ (IteratorFlat.deref (space.frame i live) s.mem _)
  rintro ret' z ⟨back',data,size,same⟩
  exact ⟨back',data.trans bytes,size.trans len,same,resume z (same.symm ▸ atNext)⟩

def stop (m : Process) (b sp ptr : Nat) (u : Input) (t : Prepared)
    (mem regs : Bank) :=
  let entry := set regs 30 (linkReg u .next)
  trace m b (fun ret z =>
    restored entry sp ret z ∧ z.reg 0 = mem (sp+64) ∧ z.reg 1 = 0 ∧
    IteratorStop.Outside sp mem z.mem ∧ At u t sp ptr t.wire.frames.length z.mem)
    stopPath (IteratorRoute.address b .next).toNat (enter mem entry sp ptr)

theorem stop_run (image : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) (space : Space u t b sp ptr)
    (a : At u t sp ptr t.wire.frames.length mem) (regs : Bank) :
    stop m b sp ptr u t mem regs := by
  have endPos : mem ptr = mem (ptr+8) :=
    (congrArg IteratorMachine.Triple.first a.cur).trans
      (congrArg IteratorMachine.Triple.middle a.cur).symm
  have link := (MappedSelection.calls image keep ok).provider
  unfold stop
  rw [MappedSelection.runner image keep,IteratorRoute.valid .next link,Nat.add_assoc b]
  refine IteratorFlat.weaken ?_ (IteratorStop.exhausted space.cursor mem _ endPos)
  rintro ret z ⟨back,stack,zero,same,stable⟩
  exact ⟨back,stack,zero,stable,same.trans a.cur,
    retained (fun k hs _ => stable k hs) a.words⟩

abbrev Caller := Nat → State → Bank

open FieldRealization FixedAirInputs

variable {σ : Type} (v : Verifier.Profile Base Extension)
    (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)

/-- The recursive continuation uses the bank produced by the two calls.
The receipt determines the appended child, including its work report.
Only the last call is permitted to return the terminal null descriptor. -/
def run (m : Process) (b sp ptr : Nat) (u : Input) (t : Prepared)
    (ctx : Nat → IteratorLoop.Context) (final : BundleWork.State) (caller : Caller) :
    Nat → Nat → Bank → Bank → BundleWork.State → Prop
  | 0, i, mem, regs, acc =>
    i = t.wire.frames.length ∧ acc = final ∧ stop m b sp ptr u t mem regs
  | n+1, i, mem, regs, acc =>
    ∃ bs x receipt next, t.wire.frames[i]? = some bs ∧
      IteratorFrames.registers (memory u t.wire) u.layout.outer i = some x ∧
      x.ordinal.toNat = i ∧ x.frame.toNat = u.layout.base+24*i ∧ x.frame ≠ 0 ∧
      BundleVerify.enter .effect u.slide x (memory u t.wire) = some (bs,u.limits) ∧
      IteratorLoop.decision v ctx u.limits i bs = some receipt ∧
      final.roots[i]? = some receipt.1 ∧
      BundleWork.invoke v raw f .effect u.slide (IteratorLoop.bindCall ctx (memory u t.wire) x) =
        some (IteratorLoop.report v ctx u.limits i bs receipt) ∧
      BundleWork.append acc (IteratorLoop.report v ctx u.limits i bs receipt) = some next ∧
      item m b sp ptr u t i x mem regs (fun z =>
        run m b sp ptr u t ctx final caller n (i+1) z.mem (caller i z) next)

variable {ctx : Nat → IteratorLoop.Context} {final : BundleWork.State}

private theorem remaining (image : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) (space : Space u t b sp ptr)
    (all : MappedSelection.EveryFrame v raw f m b u t ctx final)
    (caller : Caller) (n : Nat) (count : i+n = t.wire.frames.length)
    (a : At u t sp ptr i mem) (regs : Bank) (acc : BundleWork.State)
    (loop : IteratorLoop.loop v raw f .effect u.slide ctx IteratorLoop.read (memory u t.wire)
      (n+1) (cursor (head u t) i) acc = some final) :
    run v raw f m b sp ptr u t ctx final caller n i mem regs acc := by
  have store := IteratorAdmission.stored ok
  induction n generalizing i mem regs acc with
  | zero =>
    have endPos : i = t.wire.frames.length := count
    subst i
    have done : IteratorLoop.read (memory u t.wire)
        (cursor (head u t) t.wire.frames.length) = some none :=
      (IteratorLoop.stopped store).1
    rw [IteratorLoop.loop,done] at loop
    exact ⟨rfl,Option.some.inj loop,stop_run image keep ok space a regs⟩
  | succ n ih =>
    have live : i < t.wire.frames.length := by omega
    have found := List.getElem?_eq_getElem live
    obtain ⟨x,receipt,reg,ord,addr,sup,entered,decision,root,child,_⟩ := all _ _ found
    obtain ⟨y,advance,reg',_⟩ := IteratorLoop.step store found
    cases Option.some.inj (reg.symm.trans reg')
    change IteratorLoop.read (memory u t.wire) (cursor (head u t) i) =
      some (some (x,cursor (head u t) (i+1))) at advance
    rw [IteratorLoop.loop,advance] at loop
    simp only [bind,Option.bind_some,child] at loop
    obtain ⟨next,appended,tail⟩ := Option.bind_eq_some_iff.mp loop
    rw [run]
    refine ⟨_,x,receipt,next,found,reg,ord,addr,sup.frame,entered,decision,root,child,appended,
      item_run image keep ok space a live reg addr regs _ ?_⟩
    intro z ready
    exact ih (by omega) ready (caller i z) next tail

/-- An arbitrary initial bank is sufficient when its cursor and readable
words agree with the decoded memory. No later iteration fabricates a new
descriptor bank from that byte memory. -/
theorem continuous (image : Valid b) (keep : Changes b (load rest prior b) m)
    (ok : IteratorAdmission.prepare u = some t) (space : Space u t b sp ptr)
    (accepted : IteratorLoop.linkedRun v raw f .effect u.slide ctx b (resolver m b)
      (memory u t.wire) u.layout.outer = some final)
    (a : At u t sp ptr 0 mem) (regs : Bank) (caller : Caller) :
    run v raw f m b sp ptr u t ctx final caller t.wire.frames.length 0
      mem regs BundleWork.initial := by
  have all := MappedSelection.all_frames v raw f image keep ok accepted
  have store := IteratorAdmission.stored ok
  rw [IteratorLoop.linked _ _ _ _ _ _ (MappedSelection.calls image keep ok).provider,
    IteratorLoop.run,store.array] at accepted
  exact remaining v raw f image keep ok space all caller _ (Nat.zero_add _) a regs _ accepted

theorem executed (p : Bytes) (h : StatementVerifier.Program)
    (q : IteratorExecution.Request) (table : Oracle.Table) {d state}
    (image : Valid q.base)
    (ok : IteratorExecution.execute v p h raw f q table = some (d,state)) :
    ∃ a t, IteratorExecution.Verified v p h raw f q table a t d state ∧
      a.env.provider = q.base ∧ a.input.slide = q.slide ∧
      (∃ sp ptr, Space a.input t q.base sp ptr) ∧
      ∀ rest prior m, Changes q.base (load rest prior q.base) m →
        a.env.resolver = resolver m q.base ∧ MappedSelection.Calls m q.base a.input t ∧
        ∀ sp ptr, Space a.input t q.base sp ptr →
          ∀ fill regs caller, run v raw f m q.base sp ptr a.input t
            (IteratorBatch.contextAt p h a.input a.env table t.wire) state caller
            t.wire.frames.length 0 (initial a.input t ptr fill) regs BundleWork.initial := by
  obtain ⟨a,t,verified,provider,slide,all⟩ :=
    MappedSelection.executed v raw f p h q table image ok
  have prep := verified.batch.prepared
  refine ⟨a,t,verified,provider,slide,available image prep,?_⟩
  intro rest prior m keep
  obtain ⟨names,calls,accepted,_⟩ := all rest prior m keep
  refine ⟨names,calls,?_⟩
  intro sp ptr space fill regs caller
  exact continuous v raw f image keep prep space accepted (initialized _ _ _ _ fill) regs caller

end
end Fastpq.Security.IteratorContinuity
