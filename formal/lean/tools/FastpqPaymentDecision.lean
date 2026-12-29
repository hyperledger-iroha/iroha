import FastpqDecodedReturn
import FastpqPaymentInput

/-! A report for a single payment with physical observer writes, a checked
destructor at every normal exit, and a transaction read from its signed
bytes. The payment gate is the additional ledger check. A FASTPQ decision
by itself has no transaction authentication input. -/
namespace Fastpq.Security.PaymentDecision
open FieldRealization FixedAirInputs VerifierSchedule
open BodyArguments (boundSP resultSlot)
open ReportVerifier (input)
open ReportOperands (prepare counts)
open ReportExecution (expected snapshot)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

structure Frame where
  context : ReportExit.Context
  args : BodyArguments.Inputs UInt64
  plans : Nat
  padding : UInt64
  rights : ReturnBytes.Rights
  grants : DecodedReturn.Grants
  memory : ReturnBytes.Memory
  observer : ReportObserver.Environment

structure Valid (c : Frame) : Prop where
  clear : DecodedReturn.Clear c.grants
  writable : ReportExit.outside c.context.out.toNat
  access : ReturnBytes.Access c.rights (boundSP+8600) (boundSP+8672) resultSlot

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (c : Frame)

def finish (s : ReportMachine.State) :=
  ((ReportMachine.run (ReportCode.code c.context.r) 114 991 {s with copies := []}).map
    ReportExecution.inspect).bind
    (DecodedReturn.replay c.context c.grants c.observer c.rights c.memory)

def after (t : Nat × VerifierReport.Work) :=
  ReportMemory.replay c.rights (ReportExit.prepare c.context c.memory) boundSP resultSlot
    (snapshot t.1 t.2)

def check (t : Nat × VerifierReport.Work) :=
  (after c t).bind fun z =>
    if (DecodedReturn.trace c.grants z).isSome then some t else none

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
  obtain ⟨z,done,eq⟩ := DecodedReturn.replay_eq c.context c.grants c.observer
    c.rights c.memory t.root (expected t) valid.clear valid.writable valid.access fits small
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


def Released (t : Nat × VerifierReport.Work) :=
  ∃ m z, after c t = some m ∧ DecodedReturn.trace c.grants m = some z

theorem returned (valid : Valid c) (t : Nat × VerifierReport.Work) :
    result v p h a log c = some t ↔
      (Implementation.decision v p h a log).map (Codegen.result v p h a log) = some t ∧
      Released c t := by
  rw [decision v p h a log c valid,Option.bind_eq_some_iff]
  constructor
  · rintro ⟨u,ok,printed⟩
    obtain ⟨m,copy,ret⟩ := Option.bind_eq_some_iff.mp printed
    split at ret
    · rename_i done
      cases ret
      obtain ⟨z,last⟩ := Option.isSome_iff_exists.mp done
      exact ⟨ok,m,z,copy,last⟩
    · cases ret
  · rintro ⟨ok,m,z,copy,last⟩
    refine ⟨t,ok,?_⟩
    simp only [check,copy,Option.bind_some,last,Option.isSome_some,↓reduceIte]

/-- The receipt identifies a decoding of this submission. -/
theorem decoded (valid : Valid c) {t}
    (ok : result v p h a log c = some t) :
    ∃ d, NoritoScope.decode a.env (Implementation.wire p a) = some d ∧
      a.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧ d.rowRoot = t.1 := by
  have pass := ((returned v p h a log c valid t).mp ok).1
  rw [Implementation.decision_eq] at pass
  obtain ⟨pair,body,rfl⟩ := Option.map_eq_some_iff.mp pass
  obtain ⟨d,wire,rest⟩ := Option.bind_eq_some_iff.mp body
  obtain ⟨receipt,_,fin⟩ := Option.bind_eq_some_iff.mp rest
  unfold NoritoScope.read at wire
  split at wire
  · cases fin
    have info := ((NoritoScope.decode_exact ..).mp wire).1
    exact ⟨d,wire,info.1,info.2.1,rfl⟩
  · cases wire

/-- A correspondence obligation on the incoming heap image. This is
separate from the verifier's decision and from the wire decoder. -/
def Represents : Prop :=
  ∀ t m z d, after c t = some m → DecodedReturn.trace c.grants m = some z →
    NoritoScope.decode a.env (Implementation.wire p a) = some d →
    DecodedStorage.matchesProof d z.requests = true

theorem storage (valid : Valid c) {t}
    (image : Represents p a c) (ok : result v p h a log c = some t) :
    ∃ m z, after c t = some m ∧ DecodedReturn.trace c.grants m = some z ∧
      z.requests.length = 39 ∧ (DecodedHeap.released z.requests).Nodup ∧
      ((z.requests.take 20).map (fun q =>
        Runtime.Vec.capacity q.header.length 16 * 16 + q.bytes)).sum ≤ 664664 ∧
      ∀ q ∈ z.requests, ∀ i, q.header.pointer ≤ i → i < q.header.pointer+q.bytes →
        z.finalState.2 i = none := by
  obtain ⟨d,wire,_,pre,_⟩ := decoded v p h a log c valid ok
  obtain ⟨m,z,copy,done⟩ := ((returned v p h a log c valid t).mp ok).2
  have match' := image t m z d copy done wire
  have effect := (DecodedReturn.traced done).2.2.2.2
  exact ⟨m,z,copy,done,DecodedStorage.count d _ pre match',
    (DecodedHeap.unique _ _ _ effect).1,(DecodedStorage.budget d _ pre match').2,
    fun q mem i lo hi => DecodedHeap.gone _ _ _ effect i q mem ⟨lo,hi⟩⟩

end
end Fastpq.Security.PaymentDecision
