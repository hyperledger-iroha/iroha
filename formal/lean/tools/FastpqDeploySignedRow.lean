import FastpqDeployArchivePayment

/-! A selected proof frame and the original transfer effect. The dense
source index identifies the tape. The iterator register gives a second,
independent index inside the tape. Recover both from the admitted input,
then compare the original balances, amount and routed ports with the
signed instruction and the statement's two updates. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionEffectV1 {
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn compact_statements(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::for (index, ports) in self.pairs.as_slice().iter().enumerate() {
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn segment_context(
namespace Fastpq.Security.DeploySignedRow
open NoritoProof (Bytes)
open DeployArchiveRead (Full Tape)
open DeployArchivePayment (Match submission)
open IteratorExecution (Request)
open AuthenticatedExecution (Evidence)
open FundedTape (Effect Limits)
open FieldRealization FixedAirInputs
open EffectSelection (expected amount)
open TransactionAuth (actorId)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000
noncomputable section

/-- Facts that depend only on the payment admission, independently of
the physical representation of the recovered tape. -/
structure Signed (q : Request) (d : Evidence) : Prop where
  signed : PaymentInput.extract q.signedBytes = some d.tx
  call : d.tx.payload.instructions = [.transfer d.action]
  authenticated : PaymentInput.Authenticated q.ctx q.signedBytes d
  paths : PaymentAuthorization.AtPaths q.ctx.request q.candidate.source.fixed.statement d
  statement : q.candidate.source.fixed.statement = TransferAdmission.statement q.ctx.request
  kind : q.ctx.request.entry.kind = .transfer
  index : d.index = q.ctx.index
  leaf : d.origin.leaf = q.offered
  normalized : d.origin.tape = q.ctx.selection.tape
  number : d.ordinal = q.ctx.ordinal
  position : d.ordinal.toNat = q.position
  row : q.ctx.selection.tape.effects[q.position]? =
    some (expected q.ctx.selection q.ctx.ordinal q.ctx.request)

private theorem paths {c : PaymentInput.Context} {raw src d}
    (pass : PaymentInput.admit c raw src = some d) :
    PaymentAuthorization.AtPaths c.request src.fixed.statement d ∧
    src.fixed.statement = TransferAdmission.statement c.request ∧
    c.request.entry.kind = .transfer := by
  obtain ⟨_,g⟩ := (PaymentInput.exact_gate ..).mp pass
  have gate := (Bool.and_eq_true ..).mp g.2.2.1.1.2
  obtain ⟨allowed,matched,applied⟩ := (TransferAdmission.gate_iff ..).mp gate.2
  obtain ⟨_,_,stmt,kind,_,_,debit,credit,aliasing,_⟩ := matched
  have binding := (EffectSelection.binding_iff ..).mp ((Bool.and_eq_true ..).mp gate.1).2
  obtain ⟨_,_,_,_,_,_,_,_,_,owner,defn,scope,toAccount,qty⟩ := binding
  obtain ⟨_,_,_,_,_,_,_,_,ins,actor,_⟩ := PaymentInput.authenticated pass
  refine ⟨?_,stmt,kind⟩
  rw [stmt]
  refine ⟨actor,ins,debit,credit,aliasing,owner,defn,?_,toAccount,qty,?_,applied⟩
  · intro explicit
    exact TransferPolicy.Asset.mk.injEq .. |>.mpr ⟨owner,defn,scope.resolve_left explicit⟩
  · rw [actor]
    exact allowed

variable {σ : Type} {v : Verifier.Profile Base Extension} {p : Bytes}
  {h : StatementVerifier.Program} {code : RustLib.Failure → Fin 13 → Nat}
  {f : VerifierReport.Event → σ} {q : Request} {calls : Oracle.Table}
  {a : IteratorExecution.Prepared} {t : IteratorAdmission.Prepared}
  {d : Evidence} {state : BundleWork.State}

theorem signed (verified : IteratorExecution.Verified v p h code f q calls a t d state) :
    Signed q d := by
  have gate := verified.batch.admitted
  unfold IteratorBatch.payment at gate
  have pass := ((BundleAdmission.exact_gate _ _ _ _ _ _ _ _ _ _ _ _ _ a.input.mapped d).mp gate).1
  obtain ⟨wire,call,eq⟩ := PaymentInput.recovered ((PaymentInput.exact_gate ..).mp pass).1
  have auth : PaymentInput.Authenticated a.input.ctx a.input.signedBytes d := by
    simpa only [PaymentInput.Authenticated,EffectSelection.expected,ManifestEvidence.install,
      BundleSelection.canonical,IteratorAdmission.context,LedgerReplay.install] using
      PaymentInput.authenticated pass
  have ix := congrArg AuthenticatedExecution.Evidence.index eq
  have leaf := congrArg (fun e => e.origin.leaf) eq
  have normalized := congrArg (fun e => e.origin.tape) eq
  simp only [PaymentInput.evidence,PaymentDigest.install,PaymentDigest.parameters,
    SignatureInput.install,ManifestEvidence.install,BundleSelection.canonical,
    IteratorAdmission.context,LedgerReplay.install,verified.ctx] at ix leaf normalized
  have num : d.ordinal = a.input.ctx.ordinal := verified.batch.bound.selection.evidence
  obtain ⟨atPaths,same,kind⟩ := paths pass
  simp only [ManifestEvidence.install,BundleSelection.canonical,IteratorAdmission.context,
    LedgerReplay.install,IteratorAdmission.submission,BundleSelection.source,
    verified.ctx,verified.candidate] at atPaths same kind
  rw [verified.ctx] at num auth
  rw [verified.signedBytes] at wire auth
  have pos := verified.batch.bound.ordinal.trans verified.position
  have atRow := auth.choose_spec.2.2.2.2.2.2.2.2.2
  rw [← num,pos] at atRow
  rw [num] at atRow
  exact ⟨wire,call,auth,atPaths,same,kind,ix,leaf.trans (ArchiveBinding.submitted verified).2.1.symm,
    normalized,num,pos,atRow⟩

/-- In addition to the ordinal, recover the actual proof slice, the
successful receipt and the stored root at that very index. -/
theorem receipt (verified : IteratorExecution.Verified v p h code f q calls a t d state) :
    t.args.ordinal.toNat = d.ordinal.toNat ∧ d.ordinal.toNat = q.position ∧
    ∃ bs recpt, t.wire.frames[q.position]? = some bs ∧
      BundleVerify.enter .effect a.input.slide t.args (IteratorAdmission.memory a.input t.wire) =
        some (bs,a.input.limits) ∧
      Implementation.decision v p h (BundleAdmission.submission
        (IteratorAdmission.submission a.input t) bs a.input.limits) calls = some recpt ∧
      state.roots[q.position]? = some recpt.1 := by
  obtain ⟨bs,atPos,supplied⟩ := verified.batch.bound.proof
  obtain ⟨wire,recpt,hit,ok,root⟩ := verified.batch.root
  cases Option.some.inj (hit.symm.trans atPos)
  rw [verified.position] at atPos root
  exact ⟨verified.batch.bound.register.trans verified.batch.bound.ordinal.symm,
    verified.batch.bound.ordinal.trans verified.position,_,recpt,atPos,supplied,ok,root⟩

structure Selected (q : Request) (cost : Limits) (tape : Tape) (d : Evidence)
    (item : Effect) : Prop extends Signed q d where
  hit : tape.effects[q.position]? = some item
  ordinal : item.ordinal = d.ordinal
  valid : FundedBinding.valid item = true
  authority : item.authority = q.ctx.selection.authority (actorId d.tx.payload.authority)
  purpose : item.purpose = q.ctx.selection.purpose (actorId d.tx.payload.authority)
    q.ctx.request.source q.ctx.request.destination q.ctx.request.entry.amount
  entry : ∃ o, FundedTape.prepare tape.effects cost = some o ∧
    o.rows[q.position]? = some q.ctx.request.entry ∧
    FundedTape.derive tape.effects o.table item = some q.ctx.request.entry ∧
    EffectExecution.check q.ctx.request.entry = true
  transfer : ∃ tok l r v, item.op = .transfer tok l tok r v ∧ l.definition = r.definition ∧
    q.ctx.request.source = l.project ∧ q.ctx.request.destination = r.project ∧
    d.action.quantity = v.amount.raw ∧
    amount q.ctx.request.entry.first.before = v.before₀.raw ∧
    amount q.ctx.request.entry.first.afterValue = v.after₀.raw ∧
    amount q.ctx.request.entry.second.before = v.before₁.raw ∧
    amount q.ctx.request.entry.second.afterValue = v.after₁.raw

variable {P : Type} {c : DeployArchiveRecord.Context P}
  {lim : DeployArchiveRecord.Limits} {r : Full} {cost : Limits} {tape : Tape}

theorem original (matched : Match c lim r q cost tape) (pass : Signed q d) :
    ∃ item, Selected q cost tape d item := by
  obtain ⟨o,e,built,get,_,ord,auth,purp,row,derive,check,ports⟩ :=
    DeployArchiveJournal.selected matched.journal pass.row
  have valid := matched.journal.bound.committed.valid.2 e (List.mem_of_getElem? get)
  have transfer : e.op.kind = .transfer :=
    (FundedSlice.addresses derive).2.1.symm.trans pass.kind
  refine ⟨e,pass,get,ord.symm.trans pass.number.symm,valid,?_,?_,
    ⟨o,built,row,derive,check⟩,?_⟩
  · rw [pass.paths.actor]
    exact auth.symm
  · rw [pass.paths.actor]
    exact purp.symm
  · cases op : e.op <;> simp only [op,FundedTape.Op.kind,reduceCtorEq] at transfer
    rename_i tok l tok' r vals
    obtain ⟨rfl,defn,prep⟩ := FundedSlice.transfer built get op row
    obtain ⟨left,right⟩ := ports _ _ _ _ _ op
    obtain ⟨amountEq,rest⟩ := (FundedStatement.ready prep).values
    exact ⟨tok,l,r,vals,rfl,defn,left,right,pass.paths.quantity.trans amountEq,rest⟩

theorem selected (matched : Match c lim r q cost tape)
    (verified : IteratorExecution.Verified v p h code f (submission q r cost) calls a t d state) :
    ∃ item, Selected q cost tape d item := by
  have s := signed verified
  exact original matched ⟨s.signed,s.call,s.authenticated,s.paths,s.statement,s.kind,s.index,
    s.leaf,s.normalized,s.number,s.position,s.row⟩

/-- Index both recovered arrays with the evidence itself. The transaction
entry number is never used as an effect ordinal. -/
theorem indices {item : Effect} (matched : Match c lim r q cost tape)
    (sel : Selected q cost tape d item) :
    r.tapes[d.index]? = some tape ∧ r.leaves[d.index]? = some d.origin.leaf ∧
      tape.effects[d.ordinal.toNat]? = some item ∧
      d.origin.tape.effects[d.ordinal.toNat]? =
        some (expected q.ctx.selection q.ctx.ordinal q.ctx.request) := by
  rw [sel.index,sel.leaf,sel.position,sel.normalized]
  obtain ⟨hit,leaf⟩ := DeployArchiveRecord.entry_iff.mp matched.entry
  exact ⟨hit,leaf,sel.hit,sel.row⟩

theorem charged {reader} (matched : Match c lim r q cost tape)
    (ok : ChargedSelection.execute v p h code f reader (submission q r cost) calls = some (d,state)) :
    ∃ item, Selected q cost tape d item := by
  obtain ⟨_,_,_,_,verified⟩ := IteratorExecution.verified _ _ _ _ _ _ _
    ((ChargedSelection.exact_gate ..).mp ok).2
  exact selected matched verified

#print axioms signed
#print axioms receipt
#print axioms original
#print axioms selected
#print axioms indices
#print axioms charged
end
end Fastpq.Security.DeploySignedRow
