import FastpqDeployLedgerRouting

/-! One execution supplies the signature, permission, account snapshot,
published fields, sorted transitions and both paths for any AIR witness.
No second archive lookup by digest or second successful payment is used. -/
namespace Fastpq.Security.DeployLedgerExecution
open DeployLedgerArchive (Snapshot pick tape view)
open DeployArchivePayment (submission Match)
open DeployArchiveRead (Full)
open FundedTape (Limits)
open IteratorExecution (Request)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
open PaymentChildren (decoder)
open ComputedPayment (budget)
set_option maxHeartbeats 650000
set_option maxRecDepth 16384
noncomputable section

variable {xs : List Snapshot} {q : Request} {cost : Limits} {z : Result}
    {policy : TransitionLimits.Limits} {count : UInt64} {d : Evidence}
    {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
    {lim : DeployArchiveRecord.Limits} {r : Full}

def Published (q : Request) (cost : Limits) (z : Result) (d : Evidence) :=
  let s := z.snapshot
  let x := PlanPayment.input z.recd.message z.recd.plan
  let v := z.item.op.values
  Row q cost z d ∧
    z.item.authority = FundedAuthority.digest d.tx.payload.authority ∧
    z.item.purpose = UserPurpose.digest d.tx.payload.authority x.left x.right v.amount ∧
    SignedAmount.archived (EffectWire.body z.item) = SignedAmount.payload d.tx.payloadBytes ∧
    TransitionReceipt.Exact q s.data z.product ∧
    ∃ b, FundedBinding.choose (base q z) s.data.effects cost = some b ∧
      b.effect = z.item ∧ b.entry = z.recd.output.entry ∧ b.input = x ∧
      b.output = z.recd.output ∧ SignedAmount.Bound (base q z) b z.recd d ∧
      TransitionReceipt.Selected q s.data z.product b

def Captured (q : Request) (z : Result) :=
  let s := z.snapshot
  let start := CaptureStamp.start s.context (view s.initial) s.explicitEmpty
  CaptureArchive.Linked q s.data s z.product ∧
    PermitDomain.Verified s ∧ PermitBatch.Batches start s.batches s.finalState ∧
    CapturePermit.execute s.context start s.batches = some s.finalState ∧
    CaptureArchive.Origin s.context s.batches q.ctx.ordinal.toNat z.item

def Authorized (v : Verifier.Profile Base Extension) (h : StatementVerifier.Program)
    (q : Request) (cost : Limits) (z : Result) (d : Evidence) :=
  let m := z.recd
  let w := initial q z
  let key := z.snapshot.context.2.hash
  let c := census q cost z
  let x := PlanPayment.input m.message m.plan
  SignatureRoute.Bound q.signedBytes d ∧
    ExecutorEntry.Bound z.snapshot.initial.world q.signedBytes m d key ∧
    ExecutorMemo.Agrees d.tx.payloadBytes key ∧
    InitialGate.Verified q.signedBytes w d ∧
    TransferDispatch.Bound v h q c w m d ∧
    TransferBridge.clear (fees q) m.plan.source = true ∧
    Iroha.Isi.Asset.Numeric.sourceAuthority w (LedgerPayment.actor d) m.plan.source = true ∧
    FundedStatement.Ready c x m.output ∧
    ((install q cost z).ctx.request.key m.output.entry.first.path).map TransferBridge.decode =
      some m.plan.source ∧
    ((install q cost z).ctx.request.key m.output.entry.second.path).map TransferBridge.decode =
      some m.plan.destination ∧
    (∃ a b, TransferBridge.Admitted (PlanPayment.context c m)
      (LedgerPayment.actor d) (LedgerPayment.source d) (LedgerPayment.receiver d)
      d.action.quantity w m.output.entry m.plan m.finalWorld a b) ∧
    PlanPayment.Rows v h q c m ∧ Routed q z

omit [DecidableEq P] in
theorem captured (made : Computed xs q cost policy count z)
    (matched : Match c lim r (install q cost z) cost (tape z.snapshot)) :
    Captured q z := by
  have ne : z.snapshot.data.effects ≠ [] := by
    intro zero
    have hit := made.hit
    rw [zero] at hit
    simp at hit
  obtain ⟨link,domain,batches,ran⟩ := DeployLedgerArchive.linked
    (s := z.snapshot) matched.journal.bound made.built ne
  exact ⟨⟨link.exactData,link.batches,link.journal,link.storage,link.origin⟩,
    domain,batches,ran,link.origin _ _ made.hit⟩

private theorem original (q : Request) (cost : Limits) (z : Result) (r : Full)
    (pass : ArchiveBinding.Submitted (submission (install q cost z) r cost)) :
    ArchiveBinding.Submitted (ArchiveJournal.specialize
      (TransitionReceipt.origin (DeployArchivePayment.request q r) z.snapshot.data z.product)
        (DeployArchiveJournal.store (.complete r)) cost) := by
  simp only [ArchiveBinding.Submitted,ArchiveBinding.Captured,BundleSelection.canonical,
    submission,DeployArchivePayment.request,ArchiveJournal.specialize,install,PlanPayment.request,
    FundedStatement.install,base,TransitionReceipt.origin,EffectSelection.batch,
    EffectSelection.publicBytes] at pass ⊢
  exact pass

private theorem bothPorts (q : Request) (cost : Limits) (z : Result) (r : Full)
    {b : FundedOrigin.Choice} (fields : b.input = PlanPayment.input z.recd.message z.recd.plan)
    (out : b.output = z.recd.output)
    (pass : TransitionReceipt.Ports (submission (install q cost z) r cost).ctx
      q.candidate.source.fixed.statement) :
    TransitionReceipt.Ports (FundedBinding.install
      (TransitionReceipt.origin q z.snapshot.data z.product) z.snapshot.data.effects cost b).ctx
      q.candidate.source.fixed.statement := by
  simp only [TransitionReceipt.Ports,EffectSelection.chain,FundedBinding.install,install,
    PlanPayment.request,FundedStatement.install,base,TransitionReceipt.origin,
    submission,DeployArchivePayment.request,ArchiveJournal.specialize,fields,out] at pass ⊢
  exact pass

theorem published {σ : Type} {v p h code} {f : VerifierReport.Event → σ} {calls a t state}
    (made : Computed xs q cost policy count z)
    (matched : Match c lim r (install q cost z) cost (tape z.snapshot))
    (seen : Row q cost z d)
    (verified : IteratorExecution.Verified v p h code f (submission (install q cost z) r cost)
      calls a t d state)
    (obs : FundedSelection.Observed (install q cost z) d) : Published q cost z d := by
  obtain ⟨b,found,item,entry,fields,out⟩ := choice made matched seen
  have checked := FundedBinding.checked found
  have censusEq : b.census (base q z) z.snapshot.data.effects cost = census q cost z := by
    unfold FundedOrigin.Choice.census census
    rw [item]
    rfl
  have run := made.run
  rw [← censusEq] at run
  have observed := obs
  unfold install at observed
  rw [← censusEq] at observed
  have amount := SignedAmount.bound (PlanPayment.generated run) fields.symm checked observed
  have auth : z.item.authority = FundedAuthority.digest d.tx.payload.authority :=
    seen.authority.trans (FundedAuthority.actor _)
  have qty := (EffectWire.valid seen.valid).1
  have purpose := seen.purpose
  have num : EffectSelection.amount z.recd.output.entry.amount = z.item.op.values.amount.raw := by
    rw [← item]
    exact seen.paths.quantity.symm.trans amount.quantity
  have purpose' := UserPurpose.projected d.tx.payload.authority
    (PlanPayment.input z.recd.message z.recd.plan).left
    (PlanPayment.input z.recd.message z.recd.plan).right qty num
  have read : EffectTape.read q.data.tape = some z.snapshot.data :=
    EffectTape.read_iff.mpr ⟨z.snapshot.typed,matched.journal.bound.bare⟩
  have offer : ArchiveBinding.Submitted (ArchiveJournal.specialize
      (TransitionReceipt.origin (DeployArchivePayment.request q r) z.snapshot.data z.product)
        (DeployArchiveJournal.store (.complete r)) cost) :=
    original q cost z r (ArchiveBinding.submitted verified)
  have exactSeg := TransitionReceipt.exact_segment (q := DeployArchivePayment.request q r)
    made.built read offer
  refine ⟨seen,auth,purpose.trans purpose',?_,
    ⟨exactSeg.offered,exactSeg.parsed,exactSeg.context,exactSeg.unique⟩,
    b,found,item,entry,fields,out,amount,?_⟩
  · rw [← item]
    exact amount.stored
  apply TransitionReceipt.updates made.built checked.full checked.chronology checked.effect checked.entry
  exact bothPorts q cost z r fields out (TransitionReceipt.selected verified)

omit [DecidableEq P] in
theorem authorized {σ : Type} (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (calls : Oracle.Table)
    {cfg ptr tls state}
    (made : Computed xs q cost policy count z)
    (matched : Match c lim r (install q cost z) cost (tape z.snapshot))
    (seen : Row q cost z d)
    (ok : ChargedSelection.execute v p h code f (decoder (budget cfg) ptr tls)
      (submission (install q cost z) r cost) calls = some (d,state)) :
    Authorized v h q cost z d := by
  have narrow := scopes made
  let b := submission (base q z) r cost
  have run : PlanPayment.materialize b (census q cost z) (initial q z) = some z.recd := made.run
  have payment : ChargedSelection.execute v p h code f (decoder (budget cfg) ptr tls)
      (PlanPayment.request b (census q cost z) z.recd) calls = some (d,state) := ok
  have obs := FundedSelection.observed v p h code f calls payment
  have gen := PlanPayment.generated run
  have call := TransferDispatch.bound v h gen narrow obs
  have target : b.ctx.selection.tape.entry.hash = z.snapshot.context.2.hash :=
    congrArg SourceAdmission.Entry.hash matched.journal.same
  have ext := ExecutorEntry.bound (w := z.snapshot.initial.world) gen seen.authenticated obs target
  obtain ⟨admitted,ready,rows⟩ := PlanPayment.principal v p h code f calls run narrow payment
  have perm := permission made seen
  have keys := DeployPlanKeys.keys made.run
    (z.snapshot.initial.width q.signedBytes z.recd.message)
  exact ⟨SignatureRoute.bound seen.authenticated,ext,ExecutorMemo.bound ext,InitialGate.verified call,
    call,perm.1,perm.2,ready,keys.1,keys.2,admitted,rows,routed made⟩

#print axioms captured
#print axioms published
#print axioms authorized
end
end Fastpq.Security.DeployLedgerExecution
