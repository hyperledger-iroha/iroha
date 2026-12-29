import FastpqPaymentDecision
import FastpqObserverFields

/-! The work event and the received report have identical counts. Both
are read from the actual normal-return path after the five local drops,
the prefix drop, the decoded proof drop and the frame restorations. -/
namespace Fastpq.Security.ObservedPayment
open FieldRealization FixedAirInputs
open PaymentDecision (Frame Valid result after)
open BodyArguments (boundSP resultSlot)
open ReturnBytes (Memory readResult load)
open ObserverFields (Observed event delivered)
set_option maxRecDepth 16384
set_option maxHeartbeats 1500000

variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Implementation.Submission) (log : Oracle.Table)
  (c : Frame)

theorem observed (valid : Valid c) {t} (ok : result v p h a log c = some t) :
    ∃ m z b n, after c t = some m ∧ DecodedReturn.trace c.grants m = some z ∧
      Observed c.context c.observer (DecodedReturn.drops c.grants) z.localExit.2 b n t.1 t.2 := by
  obtain ⟨pass,m,z,copy,steps⟩ := (PaymentDecision.returned v p h a log c valid t).mp ok
  obtain ⟨⟨root,q⟩,receipt,rfl⟩ := Option.map_eq_some_iff.mp pass
  have fit := (ReportBounds.widths v p h a log receipt).1
  let w := (Codegen.result v p h a log (root,q)).2
  obtain ⟨u,done,ready,value⟩ := ReportExit.internal (ReportExit.prepared c.context c.memory)
    c.rights root w valid.access fit.rootWidth fit.counters
  have eq : u = m := Option.some.inj (done.symm.trans copy)
  subst u
  have stable := ReturnCleanup.stable (h' := z.localExit.1) (n := z.localExit.2)
    valid.clear.body (DecodedReturn.traced steps).1
  have live : ReportExit.Ready c.context z.localExit.2 :=
    ReportExit.ready_keep ready (fun i hp _ => stable i hp)
  have same : load z.localExit.2 resultSlot 112 = load m resultSlot 112 :=
    ReturnCleanup.load_eq resultSlot 112 fun i hi =>
      stable _ (.inl ⟨Nat.le_add_right _ _,Nat.add_lt_add_left hi _⟩)
  have read : readResult z.localExit.2 resultSlot = some (root,w) := by
    unfold readResult at value ⊢
    rwa [same]
  obtain ⟨b,n,obs⟩ := ObserverFields.returned c.context c.observer live
    (DecodedReturn.clean valid.clear) valid.writable read
  exact ⟨m,z,b,n,copy,steps,obs⟩

theorem same_counts (valid : Valid c) {t} (ok : result v p h a log c = some t) :
    ∃ m z b n, after c t = some m ∧ DecodedReturn.trace c.grants m = some z ∧
      ReportExit.leave c.context (DecodedReturn.drops c.grants) z.localExit.2 =
        some ⟨b,BodyArguments.wrapperSP,ReportExit.atClosure c.context⟩ ∧
      ReportExit.finish c.context (DecodedReturn.drops c.grants)
        (ReportObserver.physical c.context.r c.observer) z.localExit.2 =
        some ⟨n,BodyArguments.entrySP,c.context.g⟩ ∧
      load (delivered c.context c.observer b) (event+8) 72 =
        load n (c.context.out.toNat+40) 72 ∧ readResult n c.context.out.toNat = some t := by
  obtain ⟨m,z,b,n,copy,done,obs⟩ := observed v p h a log c valid ok
  exact ⟨m,z,b,n,copy,done,obs.leave,obs.finish,obs.work.trans obs.sent.symm,obs.final⟩

end Fastpq.Security.ObservedPayment
