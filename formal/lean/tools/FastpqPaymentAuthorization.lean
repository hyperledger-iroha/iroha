import FastpqPaymentSchedule

/-! Identify the debit and credit by reading the two paths from the
submitted statement. A bare source can acquire a scope during routing.
The independent admission check must authorize the key at the actual
debit path. Replaying the same transaction against a different snapshot
need not give the same path dictionary. -/
namespace Fastpq.Security.PaymentAuthorization
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
open ChargedSelection (context)
open PaymentChildren (decoder)
open ComputedPayment (budget)
open TransactionAuth (actorId)
open TransferPolicy (Asset Allowed)
set_option maxHeartbeats 1100000
set_option maxRecDepth 12288
noncomputable section

/-- Resolve the two paths taken directly from the candidate. The dictionary
is the ledger input for this execution. No injectivity of leaf hashes is used. -/
structure AtPaths (x : TransferAdmission.Request) (stmt : SmtFixedRows.Statement)
    (d : Evidence) : Prop where
  actor : actorId d.tx.payload.authority = x.actor
  instruction : d.tx.payload.instructions = [.transfer d.action]
  debit : x.key (stmt.updates 0).path = some x.source
  credit : x.key (stmt.updates 1).path = some x.destination
  aliasing : (stmt.updates 0).path = (stmt.updates 1).path ↔ x.source = x.destination
  owner : d.action.source.account = x.source.account
  definition : d.action.source.definition = x.source.definition
  scope : d.action.source.scope ≠ none → d.action.source = x.source
  recipient : d.action.destination = x.destination.account
  quantity : d.action.quantity = EffectSelection.amount x.entry.amount
  permission : Allowed x.world (actorId d.tx.payload.authority) x.source
  applied : EffectExecution.applyEntry x.before x.entry = some (TransferAdmission.afterState x)

variable {reader : ChargedPayment.Decoder} {c : PaymentInput.Context}
  {raw : Bytes} {src : StatementBinding.Source} {d : Evidence}

private theorem underlying (ok : ChargedPayment.admit reader c raw src = some d) :
    PaymentInput.admit c raw src = some d := by
  have admitted := (ChargedPayment.exact_gate.mp ok).2
  rw [StrictSource.admit_eq] at admitted
  exact admitted

theorem paths (ok : ChargedPayment.admit reader c raw src = some d) :
    AtPaths c.request src.fixed.statement d := by
  have accepted := underlying ok
  obtain ⟨_,g⟩ := (PaymentInput.exact_gate ..).mp accepted
  have gate := (Bool.and_eq_true ..).mp g.2.2.1.1.2
  obtain ⟨allowed,matched,applied⟩ := (TransferAdmission.gate_iff ..).mp gate.2
  obtain ⟨_,_,stmt,_,_,_,debit,credit,aliasing,_⟩ := matched
  have binding := (EffectSelection.binding_iff ..).mp ((Bool.and_eq_true ..).mp gate.1).2
  obtain ⟨_,_,_,_,_,_,_,_,_,owner,defn,scope,toAccount,qty⟩ := binding
  obtain ⟨_,_,_,_,_,_,_,_,ins,actor,_⟩ := PaymentInput.authenticated accepted
  rw [stmt]
  refine ⟨actor,ins,debit,credit,aliasing,owner,defn,?_,toAccount,qty,?_,applied⟩
  · intro explicit
    exact Asset.mk.injEq .. |>.mpr ⟨owner,defn,scope.resolve_left explicit⟩
  · rw [actor]
    exact allowed

/-- Two independent states can supply different permission proofs for the
same debit. Agreement at the two used paths suffices to identify both keys. -/
theorem same_keys {x y stmt d'} (left : AtPaths x stmt d) (right : AtPaths y stmt d')
    (keys : ∀ i : Fin 2, x.key (stmt.updates i).path = y.key (stmt.updates i).path) :
    x.source = y.source ∧ x.destination = y.destination :=
  ⟨Option.some.inj (left.debit.symm.trans ((keys 0).trans right.debit)),
    Option.some.inj (left.credit.symm.trans ((keys 1).trans right.credit))⟩

/-- Decode the very same versioned bytes in two successful contexts. The
framed submission fixes the effect ordinal even when the two collectors,
budget owners, allocation decisions and environments differ. -/
theorem unique {reader' c' d'}
    (left : ChargedPayment.admit reader c raw src = some d)
    (right : ChargedPayment.admit reader' c' raw src = some d') :
    d.tx = d'.tx ∧ d.action = d'.action ∧ c.request.actor = c'.request.actor ∧
    c.selection.tape.entry.hash = c'.selection.tape.entry.hash ∧
    EffectSelection.batch d.origin = EffectSelection.batch d'.origin ∧ d.ordinal = d'.ordinal := by
  obtain ⟨l,gl⟩ := (PaymentInput.exact_gate ..).mp (underlying left)
  obtain ⟨r,gr⟩ := (PaymentInput.exact_gate ..).mp (underlying right)
  obtain ⟨wire,ins,_⟩ := PaymentInput.recovered l
  obtain ⟨wire',ins',_⟩ := PaymentInput.recovered r
  have tx := Option.some.inj (wire.symm.trans wire')
  rw [tx,ins'] at ins
  obtain ⟨_,a,_,_,_,_,_,hash,_,actor,_⟩ := PaymentInput.authenticated (underlying left)
  obtain ⟨_,b,_,_,_,_,_,hash',_,actor',_⟩ := PaymentInput.authenticated (underlying right)
  cases Option.some.inj (a.symm.trans b)
  rw [tx] at actor
  have same := AuthenticatedExecution.same_segment gl.2.2.1.1.2 gr.2.2.1.1.2
  exact ⟨tx,TransactionAuth.Instruction.transfer.inj (List.cons.inj ins.symm).1,
    actor.symm.trans actor',hash.symm.trans hash',
    same⟩

theorem submitted {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : IteratorExecution.Request) (calls : Oracle.Table)
    {cfg ptr s state}
    (ok : ChargedSelection.execute v p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state)) :
    ∃ a t ds, IteratorExecution.Verified v p h code f q calls a t d state ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      AtPaths (context a t).request q.candidate.source.fixed.statement d ∧
      d.ordinal.toNat = q.position ∧
      LocatedPayment.EveryWitness v h q a t d ∧
      PaymentSchedule.schedule (q.signedBytes.drop 1) = some ds ∧
      ComputedPayment.balances cfg ptr s q.signedBytes =
        (SignatureCharge.balances s).map
          (RecordDebit.applyBill (ComputedPayment.asBill (CompoundDebit.total ds))) := by
  obtain ⟨read,pass⟩ := (ChargedSelection.exact_gate ..).mp ok
  obtain ⟨a,t,verified,_⟩ := ProcessPlacement.executed v p h code f q calls pass
  have admitted := ChargedSelection.selected v p h code f _ q calls read verified
  have read' := (PaymentRefinement.readable (ComputedPayment.agree cfg)).mp read
  have planned := ChargedSelection.selected v p h code f _ q calls read' verified
  obtain ⟨_,ds,_,_,scheduled,_,paid⟩ :=
    PaymentSchedule.balances read (PaymentEvidence.bound planned)
  refine ⟨a,t,ds,verified,PaymentEvidence.bound admitted,?_,
    verified.batch.bound.ordinal.trans verified.position,?_,scheduled,paid⟩
  · rw [← verified.candidate]
    have same := paths admitted
    exact same
  · intro sheet cols rows
    rw [← verified.candidate] at rows
    exact (ChargedPayment.witness (prog := h.code) (sheet := sheet)
      (v := v) (cols := cols) admitted rows).2

end
end Fastpq.Security.PaymentAuthorization
