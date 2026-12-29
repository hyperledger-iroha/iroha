import FastpqDigest
import FastpqPrefixRelease

/-! Joint specialization to the two payment hashes, the controller
commitment and six checked drops. The supported memory paths can fail.
The input statement, Ed25519 operation and block data are the inputs
of the authenticated experiment. -/

namespace Fastpq.Security.PaymentReturn
open FieldRealization FixedAirInputs VerifierSchedule
open BodyArguments (boundSP resultSlot)
open ReportVerifier (input)
open ReportOperands (prepare counts)
open ReportExecution (expected snapshot)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 120000

structure Frame where
  context : ReportExit.Context
  args : BodyArguments.Inputs UInt64
  plans : Nat
  padding : UInt64
  rights : ReturnBytes.Rights
  heap : ReportDrop.Owners
  binding : ReportDrop.Owners
  memory : ReturnBytes.Memory
  closure : ReportExit.Drop
  observer : ReportExit.Observer

structure Valid (c : Frame) : Prop where
  localClear : ReturnCleanup.Clear c.heap
  bindingClear : ReturnCleanup.Clear c.binding
  closure : ReportExit.Preserves BodyArguments.closureSP ReportExit.closureCalls c.closure
  quiet : ReportExit.Quiet c.observer
  writable : ReportExit.outside c.context.out.toNat
  access : ReturnBytes.Access c.rights (boundSP+8600) (boundSP+8672) resultSlot

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (c : Frame)

def finish (s : ReportMachine.State) :=
  ((ReportMachine.run (ReportCode.code c.context.r) 114 991 {s with copies := []}).map
    ReportExecution.inspect).bind
    (PrefixRelease.replay c.context c.heap c.binding c.closure c.observer c.rights c.memory)

def after (t : Nat × VerifierReport.Work) :=
  ReportMemory.replay c.rights (ReportExit.prepare c.context c.memory) boundSP resultSlot
    (snapshot t.1 t.2)

def check (t : Nat × VerifierReport.Work) :=
  (after c t).bind fun z =>
    if PrefixRelease.releases c.heap c.binding z then some t else none

def pass (z : Nat × Receipt) :=
  (ReturnedPayment.produce v p h a log c.context.r c.args c.plans c.padding z.1 z.2).bind
    (finish c)

def result := (ReportVerifier.routed v p h a log).bind (pass v p h a log c)

theorem read (valid : Valid c) (t : ReportMachine.Args) (s : ReportMachine.State)
    (live : ReportInputs.project s.mem = ReportMachine.initial t)
    (fits : t.root < 256^32) (small : ∀ n ∈ Codegen.counters (expected t), n < 2^64) :
    finish c s = check c (t.root,expected t) := by
  have hash : (expected t).hashCalls < 2^64 := small _ (by simp [Codegen.counters])
  have out := (ReportInputs.execute_live c.context.r t s live).trans
    (ReportExecution.returned c.context.r t hash)
  obtain ⟨z,done,eq⟩ := PrefixRelease.replay_eq c.context c.heap c.binding c.closure c.observer
    c.rights c.memory t.root (expected t) valid.localClear valid.bindingClear valid.closure
    valid.quiet valid.writable valid.access fits small
  have image : after c (t.root,expected t) = some z := done
  rw [finish,out,Option.bind_some,eq,check,image,Option.bind_some]

theorem decision (valid : Valid c) :
    result v p h a log c =
      ((Implementation.decision v p h a log).map (Codegen.result v p h a log)).bind (check c) := by
  rw [result,ReportVerifier.routed_eq]
  cases ok : Implementation.decision v p h a log with
  | none => rfl
  | some z =>
    obtain ⟨row,q⟩ := z
    let t := input v p h a log row q
    obtain ⟨s,done,path⟩ :=
      ReturnedPayment.produced v p h a log c.context.r c.args c.plans c.padding ok
    have live := ReportInputs.initial_from_prelude c.context.r (prepare c.args t) (counts t) s path
    have eq : ReportInputs.args (prepare c.args t) (counts t) = t :=
      ReportOperands.decision v p h a log c.args ok
    rewrite [eq] at live
    have fit := (ReportBounds.widths v p h a log ok).1
    have value : Codegen.result v p h a log (row,q) = (t.root,expected t) := rfl
    simp only [Option.bind_some,Option.map_some,value,pass,done]
    exact read c valid t s live fit.rootWidth fit.counters


def Released (t : Nat × VerifierReport.Work) : Prop :=
  ∃ z u next ptr, after c t = some z ∧
    ReportDrop.series boundSP ReportDrop.boundCalls c.heap z = some u ∧
    ReportDrop.word z ReturnCleanup.arcSlot = some ptr ∧
    ReportDrop.word u.2 PrefixRelease.slot = some ptr ∧
    PrefixRelease.run c.binding PrefixRelease.slot u.2 = some next

theorem checked (t out : Nat × VerifierReport.Work) :
    check c t = some out ↔ t = out ∧ Released c out := by
  unfold check Released
  constructor
  · intro ok
    obtain ⟨z,written,ret⟩ := Option.bind_eq_some_iff.mp ok
    split at ret
    · rename_i released
      cases ret
      obtain ⟨next,done⟩ := Option.isSome_iff_exists.mp released
      obtain ⟨u,steps,tail⟩ := Option.bind_eq_some_iff.mp done
      split at tail
      · rename_i same
        obtain ⟨ptr,old,now⟩ := (PrefixRelease.same_iff ..).mp same
        exact ⟨rfl,z,u,next,ptr,written,steps,old,now,tail⟩
      · cases tail
    · cases ret
  · rintro ⟨rfl,z,u,next,ptr,written,steps,old,now,tail⟩
    have same := (PrefixRelease.same_iff ..).mpr ⟨ptr,old,now⟩
    have released : PrefixRelease.releases c.heap c.binding z = true := by
      simp only [PrefixRelease.releases,steps,Option.bind_some,same,↓reduceIte,tail,Option.isSome_some]
    simp only [written,Option.bind_some,released,↓reduceIte]

theorem returned (valid : Valid c) (t : Nat × VerifierReport.Work) :
    result v p h a log c = some t ↔
      (Implementation.decision v p h a log).map (Codegen.result v p h a log) = some t ∧
      Released c t := by
  rw [decision v p h a log c valid,Option.bind_eq_some_iff]
  constructor
  · rintro ⟨u,ok,printed⟩
    obtain ⟨rfl,rel⟩ := (checked c u t).mp printed
    exact ⟨ok,rel⟩
  · rintro ⟨ok,rel⟩
    exact ⟨t,ok,(checked c t t).mpr ⟨rfl,rel⟩⟩

variable (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  {σ : Type} (f : VerifierReport.Event → σ) (offset : UInt64)

theorem included (valid : Valid c) {t}
    (ok : result v p h (Codegen.submitted a l) log c = some t) :
    ReturnedPayment.accepts v p h a log c.context.r l raw f offset = true ∧ Released c t := by
  obtain ⟨accepted,rel⟩ := (returned v p h _ log c valid t).mp ok
  refine ⟨?_,rel⟩
  rw [ReturnedPayment.accepts_eq,Link.LoadedImage.mir_agreement,Codegen.mir_eq]
  cases verdict : Implementation.decision v p h (Codegen.submitted a l) log with
  | none => rw [verdict] at accepted; cases accepted
  | some _ => rfl

theorem every_witness (valid : Valid c) {origin text signed d x sheet cols t}
    (g : BlockReader.admitted origin text signed (PaymentDigest.install d) x a.source)
    (w : LedgerRows.Witness v h.code sheet a.source.fixed.statement cols)
    (ok : result v p h (Codegen.submitted a l) log c = some t) :
    ReturnedPayment.accepts v p h a log c.context.r l raw f offset = true ∧ Released c t ∧
    PaymentDigest.Calls signed d ∧ BlockReader.Position origin signed (PaymentDigest.install d) ∧
    BlockReader.Corresponds origin text signed (PaymentDigest.install d) x v h.code sheet
      a.source cols ∧ TransferPolicy.Allowed x.world x.actor x.source ∧
    ValidationFee.Admitted origin.origin.funded.fees (PaymentDigest.install d).tx := by
  have event := included v p h a log c l raw f offset valid ok
  have hashes := PaymentDigest.every_witness (d := d) (prog := h.code) g w
  have admission := ReturnedPayment.authorized v h (d := PaymentDigest.install d) g w
  exact ⟨event.1,event.2,hashes.1,hashes.2.1,hashes.2.2,admission.2⟩

end
end Fastpq.Security.PaymentReturn
