import FastpqPaymentAuthorization
import FastpqFundedDictionary

/-! Project the independent admission checks from the charged verifier result.
The caller frame changes during iterator execution. The fixed statement,
signed message, quantities and committed paths survive that change. -/
namespace Fastpq.Security.FundedSelection
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
open PaymentChildren (decoder)
open ComputedPayment (budget)
open IteratorExecution (Request)
set_option maxHeartbeats 1700000
set_option maxRecDepth 16384
noncomputable section

structure Observed (q : Request) (d : Evidence) : Prop where
  signed : PaymentInput.extract q.signedBytes = some d.tx
  call : d.tx.payload.instructions = [.transfer d.action]
  updates : q.candidate.source.fixed.statement.updates =
    EffectExecution.pair q.ctx.request.hash q.ctx.request.entry
  chronological : EffectExecution.applyEntry q.ctx.request.before q.ctx.request.entry =
    some (TransferAdmission.afterState q.ctx.request)
  paths : PaymentAuthorization.AtPaths q.ctx.request q.candidate.source.fixed.statement d

theorem observed {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (calls : Oracle.Table)
    {q : Request} {cfg ptr tls state d}
    (ok : ChargedSelection.execute v p h raw f (decoder (budget cfg) ptr tls)
      q calls = some (d,state)) : Observed q d := by
  obtain ⟨read,pass⟩ := (ChargedSelection.exact_gate ..).mp ok
  obtain ⟨a,t,verified,_⟩ := ProcessPlacement.executed v p h raw f q calls pass
  have adm := ChargedSelection.selected v p h raw f _ q calls read verified
  have paths := PaymentAuthorization.paths adm
  have underlying := (ChargedPayment.exact_gate.mp adm).2
  rw [StrictSource.admit_eq] at underlying
  obtain ⟨get,g⟩ := (PaymentInput.exact_gate ..).mp underlying
  obtain ⟨signed,call,_⟩ := PaymentInput.recovered get
  have gate := (Bool.and_eq_true ..).mp g.2.2.1.1.2
  obtain ⟨_,matched,_⟩ := (TransferAdmission.gate_iff ..).mp gate.2
  have upd := congrArg SmtFixedRows.Statement.updates matched.2.2.1
  change PaymentAuthorization.AtPaths a.input.ctx.request a.input.candidate.source.fixed.statement d at paths
  change a.input.candidate.source.fixed.statement.updates =
    EffectExecution.pair a.input.ctx.request.hash a.input.ctx.request.entry at upd
  rw [verified.candidate,verified.ctx] at paths upd
  exact ⟨signed,call,upd,paths.applied,paths⟩

/-- Extract the typed fields before preparing the independent ledger input. -/
def fields (bs : Bytes) : Option PayloadWire.Fields := do
  let e ← SignedWire.decode bs
  PayloadWire.parse e.payload

theorem decoded {q d} (ok : Observed q d) {x} (read : fields q.signedBytes = some x) :
    d.tx.payload.authority = x.authority ∧ d.action = TransferWire.project x.call := by
  obtain ⟨e,wire,parse⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨e',wire',other⟩ := Option.bind_eq_some_iff.mp ok.signed
  cases Option.some.inj (wire.symm.trans wire')
  obtain ⟨y,dec,eq⟩ := Option.bind_eq_some_iff.mp other
  have decoded : PayloadWire.decode e.payload = some (PayloadWire.project x) :=
    Option.map_eq_some_iff.mpr ⟨x,parse,rfl⟩
  cases Option.some.inj (decoded.symm.trans dec)
  have signed := Option.some.inj eq
  have instr := ok.call
  rw [← signed] at instr ⊢
  exact ⟨rfl,(TransactionAuth.Instruction.transfer.inj (List.cons.inj instr).1).symm⟩

end
end Fastpq.Security.FundedSelection
