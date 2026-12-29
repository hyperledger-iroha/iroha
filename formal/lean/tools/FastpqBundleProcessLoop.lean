import FastpqBundleProcess
import FastpqBundleRootImage

/-! In the execution-effect loop both lazy slots, the iterator, the
borrowed slices and all eight retained caller blocks share a process.
The two returns and the verifier ceiling determine each call.
The root vector uses a separate part of the local reservation.
The returned bytes include each input frame's original commitment.

TODO: refine the caller between the retained windows, the native body
and the host's reservation and resolution policies. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.BundleProcessLoop
open IteratorMapping (Completion Process)
open IteratorAdmission (Input Prepared)
open IteratorProcess (Cpu Post)
open IteratorFlat (Bank)
open IteratorFixups (File Imports Installed)
open IteratorPlacement (Published cold)
open IteratorRetention (Retained)
open CaptureLoading (Mapped)
open ProcessPlacement (Placed Geometry base block)
open ProcessContinuity (Caller Space mounted)
open Native.Abi (Relation)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 2000000
set_option maxRecDepth 16384
noncomputable section

variable {m orig : Process} {rest : Completion} {links : Imports} {u : Input} {t : Prepared}
    {i b sp ptr : Nat} {regs : Bank}

private theorem call {x : IteratorLink.External} {path : List Nat} {post goal : Bank → Post}
    (ran : IteratorCached.call u b sp ptr m regs x path post)
    (more : ∀ entry ret s, post entry ret s → goal entry ret s) :
    IteratorCached.call u b sp ptr m regs x path goal := by
  unfold IteratorCached.call at ran ⊢
  cases e : IteratorLink.bound .effect x u.slide (IteratorPlacement.pointers m) with
  | none => rw [e] at ran; contradiction
  | some pair =>
    rw [e] at ran
    exact IteratorCached.extend ran (more _)

/-- The next call may write stack and cursor words. Dereference
observes the resulting descriptor address and does not write. -/
private theorem afterBorrow {x : BundleCall.Input UInt64} {post : Cpu → Prop}
    (map : Mapped u.slide rest m) (localSlot : Placed u t sp)
    (ran : IteratorCached.item u t b sp (sp+112) i x m regs post) :
    IteratorCached.item u t b sp (sp+112) i x m regs
      (fun z => Mapped u.slide rest z.mem ∧ post z) := by
  obtain ⟨cur,body⟩ := ran
  refine ⟨cur,call body ?_⟩
  rintro _ _ _ ⟨ret,idx,frame,cursor,off,same,deref⟩
  refine ⟨ret,idx,frame,cursor,off,same,call deref ?_⟩
  rintro _ _ _ ⟨back,bytes,len,noWrite,cont⟩
  exact ⟨back,bytes,len,noWrite,by rw [noWrite]; exact BundleProcess.preserved map localSlot off,cont⟩

variable {σ : Type} (v : Verifier.Profile Base Extension)
    (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)

/-- Every returned slice goes directly to a verifier call fetched from
the same process. The recursive state carries this memory forward. -/
def loop (rest : Completion) (orig : Process) (links : Imports) (b sp : Nat)
    (u : Input) (t : Prepared) (ctx : Nat → IteratorLoop.Context)
    (final : BundleWork.State) (caller : Caller) :
    Nat → Nat → Process → Bank → BundleWork.State → ReturnBytes.Memory → Prop
  | 0,i,m,r,acc,roots =>
    i = t.wire.frames.length ∧ acc = final ∧ Mapped u.slide (BundleRootImage.overlay rest) m ∧
    BundleHandoff.stop orig links u t b sp (sp+112) m r (fun z =>
      Mapped u.slide (BundleRootImage.overlay rest) z.mem ∧
      BundleRootVector.Returned sp t.wire.frames final roots z.mem ∧
      ∀ data len ceiling, BundleProcess.test u.slide
        ⟨(z.reg 0).toUInt64,(z.reg 1).toUInt64,data,len,ceiling⟩ z.mem = some false)
  | n+1,i,m,r,acc,roots =>
    ∃ bs receipt next, t.wire.frames[i]? = some bs ∧
      IteratorLoop.decision v ctx u.limits i bs = some receipt ∧
      final.roots[i]? = some receipt.1 ∧
      BundleHandoff.item orig links u t b sp (sp+112) i m r (fun x z =>
        x.ordinal.toNat = i ∧ x.frame.toNat = u.layout.base+24*i ∧ x.frame ≠ 0 ∧
        Mapped u.slide (BundleRootImage.overlay rest) z.mem ∧
        BundleProcess.Arguments u.slide x z.mem ∧
        BundleProcess.enter .effect u.slide x z.mem = some (bs,u.limits) ∧
        BundleProcess.invoke v raw f .effect u.slide ctx x z.mem =
          some (IteratorLoop.report v ctx u.limits i bs receipt) ∧
        BundleWork.append acc (IteratorLoop.report v ctx u.limits i bs receipt) = some next ∧
        let before := BundleRootVector.merge sp t.wire.frames.length roots z.mem
        ∃ after, BundleRootImage.append z.mem u.slide sp receipt.1 before = some after ∧
          BundleRootVector.Writes sp i before after ∧ BundleRootVector.Prefix after sp t.wire.frames (i+1) next ∧
          loop rest orig links b sp u t ctx final caller n (i+1) z.mem
            (caller.resume i z.reg) next after)

section
variable {v raw f} {ctx : Nat → IteratorLoop.Context} {state acc : BundleWork.State}
    {caller : Caller} {n : Nat}

theorem run (ok : IteratorAdmission.prepare u = some t) (space : Space u t b sp (sp+112))
    (localSlot : Placed u t sp) (map : Mapped u.slide (BundleRootImage.overlay rest) m)
    (kept : Retained b links orig m) (fp : regs 29 < 2^64)
    {roots : ReturnBytes.Memory} (stored : BundleRootVector.Prefix roots sp t.wire.frames i acc)
    (ran : IteratorCached.run v raw f b sp (sp+112) u t ctx state caller n i m regs acc) :
    loop v raw f rest orig links b sp u t ctx state caller n i m regs acc roots := by
  induction n generalizing i m regs acc roots with
  | zero =>
    rw [IteratorCached.run] at ran
    refine ⟨ran.1,ran.2.1,map,BundleHandoff.exhausted
      (IteratorRetention.exhausted ok space kept fp ran.2.2) ?_⟩
    intro z zero off
    have last := BundleProcess.preserved map localSlot off
    have done := BundleRootVector.finished stored ran.1 z.mem
    rw [ran.2.1] at done
    exact ⟨last,done,BundleProcess.stopped
      (rest := fun p => (BundleRootImage.extra p).getD (rest p)) last u.mapped z.reg zero⟩
  | succ n ih =>
    rw [IteratorCached.run] at ran
    obtain ⟨bs,x,receipt,acc',found,order,frame,addr,decision,root,body⟩ := ran
    have live := (List.getElem?_eq_some_iff.mp found).choose
    rw [loop]
    refine ⟨bs,receipt,acc',found,decision,root,?_⟩
    apply BundleHandoff.borrowed (bs := bs) ok order frame addr
    refine IteratorRetention.next ok space kept fp live frame (afterBorrow map localSlot body) ?_
    rintro z ready fits ⟨current,read,invoked,append,tail⟩
    have callerMap : Mapped u.slide (BundleWindows.overlay
        (fun p => (BundleRootImage.extra p).getD (rest p))) z.mem := current
    have loaded := (BundleProcess.enter_eq callerMap u.mapped .effect x).trans read
    obtain ⟨after,push,off,filled⟩ := BundleRootVector.appended (v := v) (ctx := ctx)
      (l := u.limits) stored z.mem found decision append
    have native := (BundleRootImage.appended current u.mapped localSlot.image.room
      (BundleRootBytes.accepted decision).2.1 _).trans push
    refine ⟨read,order,frame,addr,current,BundleProcess.arguments callerMap u.mapped addr loaded,loaded,
      (BundleProcess.invoke_eq v raw f callerMap u.mapped _ _ _).trans invoked,
      append,after,native,off,filled,?_⟩
    exact ih current ready (caller.bounded i z.reg fits) filled tail

end

/-- Search the original placement grid, blocking two additional
candidates for the part of the file beyond the pointer tables. -/
private theorem choose (shape : Geometry u t) (start : Nat) (bound : start ≤ 379) :
    ∃ k, start ≤ k ∧ k ≤ start+132 ∧ Placed u t (base k) ∧
      ReturnBytes.Apart (base k) 65536 u.slide.toNat 13533184 := by
  let ids := block (u.slide.toNat + 0x520000) :: block (u.slide.toNat + 0xa40000) ::
    ProcessPlacement.blocked u t
  have len : ids.length ≤ 132 := by
    have lim := shape.frames
    simp only [ids,ProcessPlacement.blocked,List.length_cons,List.length_map,List.length_range]
    omega
  let k := ProcessPlacement.first ids.length start ids
  obtain ⟨lo,hi,free⟩ := ProcessPlacement.search ids.length start ids (Nat.le_refl _)
  have small : k ≤ start+132 := by unfold k; omega
  change k ∉ ids at free
  simp only [ids,List.mem_cons,not_or] at free
  have site := ProcessPlacement.placed shape (show k < 512 by omega) free.2.2
  have fst := site.caller
  have snd := ProcessPlacement.apart k (u.slide.toNat + 0x520000) 0x520000 (by decide) free.1
  have last := ProcessPlacement.apart k (u.slide.toNat + 0xa40000) 0x520000 (by decide) free.2.1
  refine ⟨k,lo,small,site,?_⟩
  unfold ReturnBytes.Apart at fst snd last ⊢
  omega

def Free (u : Input) (t : Prepared) (b : Nat) :=
  Placed u t b ∧ ReturnBytes.Apart b 65536 u.slide.toNat 13533184

theorem placement (ok : IteratorAdmission.prepare u = some t) (shape : Geometry u t) :
    ∃ b sp, Free u t b ∧ Free u t sp ∧ BundleRootVector.Separated u t b sp ∧ Space u t b sp (sp+112) := by
  obtain ⟨i,_,hi,provider,sep⟩ := choose shape 0 (by decide)
  obtain ⟨j,lo,_,localSlot,clear⟩ := choose shape 133 (by decide)
  have away : base i+65536 ≤ base j := by unfold base; omega
  refine ⟨_,_,⟨provider,sep⟩,⟨localSlot,clear⟩,
    BundleRootVector.separate localSlot shape.frames away clear,?_⟩
  have layout := u.allocated t.wire ((IteratorAdmission.prepared ..).mp ok).2.1
  obtain ⟨_,align,capacity,_,endPtr⟩ := layout.outer
  simp only [IteratorMemory.array] at align capacity endPtr
  have code := provider.image.aligned
  have room := provider.image.room
  have aligned := localSlot.image.aligned
  have top := localSlot.image.room
  have array := localSlot.array
  unfold ReturnBytes.Apart at array
  refine ⟨⟨⟨by omega,by omega,by omega,by omega,by omega,by omega,by omega⟩,?_,?_⟩,
    by omega,by omega,?_⟩
  · intro k live
    exact ⟨by omega,by omega,by omega,by omega,by omega,by omega,by omega⟩
  · intro k live
    unfold IteratorSelected.Apart
    omega
  · intro p used
    have := localSlot.separate p used
    omega

def Loaded (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table)
    (file : File) (laid : Process) (links : Imports) (rest : Completion)
    (a : IteratorExecution.Prepared) (t : Prepared) (d : AuthenticatedExecution.Evidence)
    (state : BundleWork.State) : Prop :=
  ∃ b sp, ∃ place : Free a.input t b, Free a.input t sp ∧ BundleRootVector.Separated a.input t b sp ∧
    ∃ moved orig,
      IteratorExecution.Verified v p h raw f (ProcessPlacement.relocate q place.1.image)
        calls moved t d state ∧
      moved.input = a.input ∧ moved.owners = a.owners ∧ moved.env.provider = b ∧
      Installed file laid b links orig ∧ Mapped moved.input.slide (BundleRootImage.overlay rest) orig ∧
      ∀ (r s : Relation) (x y : IteratorLink.External), y ≠ x →
        ∃ mid last,
          Published moved.input.slide b r x orig (cold moved.input.slide orig) mid ∧
          Published moved.input.slide b s y orig mid last ∧
          Mapped moved.input.slide (BundleRootImage.overlay rest) mid ∧
          Mapped moved.input.slide (BundleRootImage.overlay rest) last ∧
          ∀ fill regs : Bank, (∀ k, fill k < 2^64) → regs 29 < 2^64 → ∀ caller : Caller,
            let proc := mounted last b sp (sp+112) moved.input t fill
            Mapped moved.input.slide (BundleRootImage.overlay rest) proc ∧ Retained b links orig proc ∧
            loop v raw f rest orig links b sp moved.input t
              (IteratorBatch.contextAt p h moved.input moved.env calls t.wire)
              state caller t.wire.frames.length 0 proc regs BundleWork.initial
              (BundleRootVector.start proc sp t.wire.frames.length)

/-- The base address comes from the submitted request. Any completion
of the uncaptured bytes and any successful full-image reservation work,
provided that the verifier inputs have their own storage. -/
def Joint (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table)
    (file : File) (prior : Process) (links : Imports)
    (a : IteratorExecution.Prepared) (t : Prepared) (d : AuthenticatedExecution.Evidence)
    (state : BundleWork.State) : Prop :=
  ∀ rest laid, CaptureLoading.reserve (BundleRootImage.overlay rest) prior a.input.slide = some laid →
    BundleProcess.Room a.input t → Loaded v p h raw f q calls file laid links rest a t d state

theorem joined (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table)
    (file : File) (prior : Process) (links : Imports)
    {a : IteratorExecution.Prepared} {t : Prepared} {d : AuthenticatedExecution.Evidence}
    {state : BundleWork.State}
    (verified : IteratorExecution.Verified v p h raw f q calls a t d state)
    (checked : IteratorFixups.accepts file = true) :
    Joint v p h raw f q calls file prior links a t d state := by
  intro rest laid reserved room
  obtain ⟨aligned,_,_,rfl⟩ := CaptureLoading.reserve_iff.mp reserved
  have shape := ProcessPlacement.geometry v p h raw f q calls verified
  obtain ⟨b,sp,place,localSlot,separated,space⟩ := placement verified.batch.prepared shape
  obtain ⟨_,moved,_,proof,input,owners,_,provider,_,_,_,all⟩ :=
    ProcessPlacement.realized v p h raw f q calls verified place.1
  obtain ⟨original,image⟩ :=
    IteratorFixups.initialized checked place.1.image
      (CaptureLoading.load (BundleRootImage.overlay rest) prior a.input.slide) links
  have actual : Placed moved.input t b := input.symm ▸ place.1
  have mapped : Mapped moved.input.slide (BundleRootImage.overlay rest) original := by
    rw [input]
    exact BundleProcess.provider (CaptureLoading.mapped aligned) place.1 checked image
  have localPlace : Placed moved.input t sp := input.symm ▸ localSlot.1
  have localSpace : Space moved.input t b sp (sp+112) := input.symm ▸ space
  have clear : BundleProcess.Room moved.input t := input.symm ▸ room
  have ok := proof.batch.prepared
  refine ⟨b,sp,place,localSlot,separated,moved,original,proof,input,owners,provider,image,mapped,?_⟩
  intro r s x y diff
  obtain ⟨mid,last,one,two,_,same,_⟩ := IteratorPlacement.pair actual image r s x y diff
  have installed := BundleProcess.published mapped two.slots
  refine ⟨mid,last,one,two,BundleProcess.published mapped one.slots,installed,?_⟩
  intro fill regs fits fp caller
  have keep : MappedSelection.Changes b
      (IteratorMapping.load (IteratorFixups.raw file)
        (CaptureLoading.load (BundleRootImage.overlay rest) prior a.input.slide) b) last :=
    fun p c lo hi hit prot => (same p lo hi).trans (image.changes p c lo hi hit prot)
  have warm := BoundPayment.targets actual localPlace (BundleProcess.reserved clear)
    ok localSpace image diff one two fill fits
  obtain ⟨_,_,ran⟩ := all _ _ last keep _ _ localSpace fill regs fits fp caller
  have executable := BundleProcess.mounted installed localPlace clear ok b fill
  have retained := IteratorRetention.mounted ok localSpace actual.separate
    (IteratorRetention.published actual image two.slots) fill
  exact ⟨executable,retained,run ok localSpace localPlace executable retained fp
    (BundleRootVector.start_ok (frames := t.wire.frames)
      (mounted last b sp (sp+112) moved.input t fill) localPlace shape.frames) (IteratorCached.cached localPlace warm ran)⟩

end
end Fastpq.Security.BundleProcessLoop
