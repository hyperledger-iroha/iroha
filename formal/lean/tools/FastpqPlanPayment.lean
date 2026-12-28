import FastpqLedgerPayment
import FastpqFundedStatement

/-! Construct the complete transfer request from the signed transaction
and a recorded execution of the registered ISI. Neither the caller's old
path dictionary nor its leaf hash function is used. The generation step
is a specification of the producer and the independent admission predicate.
TODO: relate the initial world, remaining entry census, caller inputs and
full tape to the node and prove the native producer and verifier paths. -/
namespace Fastpq.Security.PlanPayment
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open TransferBridge (asset decode inspect fits)
open FundedStatement (Census Input Output Ready)
open FundedSelection (Observed fields)
open IteratorExecution (Request)
open AuthenticatedExecution (Evidence)
open NoritoProof (Bytes)
open FieldRealization FixedAirInputs
open ComputedPayment (budget)
open PaymentChildren (decoder)
set_option maxHeartbeats 2000000
set_option maxRecDepth 16384
noncomputable section

def subject (x : PayloadWire.Fields) : AccountId := ⟨TransactionAuth.actorId x.authority⟩
def original (x : PayloadWire.Fields) := decode (TransferWire.project x.call).source
def recipient (x : PayloadWire.Fields) : AccountId := ⟨(TransferWire.project x.call).destination⟩
def execute (x : PayloadWire.Fields) :=
  inspect (subject x) (original x) (recipient x) (TransferWire.project x.call).quantity

def input (x : PayloadWire.Fields) (m : Plan) : Input :=
  ⟨⟨x.call.source,x.call.definition,(asset m.source).scope⟩,
    ⟨x.call.destination,x.call.definition,(asset m.destination).scope⟩,m.amount,
    m.delta.beforeSource,m.delta.afterSource,m.delta.beforeDestination,m.delta.afterDestination⟩

structure Record where
  message : PayloadWire.Fields
  plan : Plan
  finalWorld : W
  output : Output

def materialize (q : Request) (c : Census) (w : W) : Option Record := do
  let x ← fields q.signedBytes
  let (plan,post) ← ((execute x).run w).toOption
  let o ← FundedStatement.prepare c (input x plan)
  return ⟨x,plan,post,o⟩

def request (q : Request) (c : Census) (r : Record) :=
  FundedStatement.install q c (input r.message r.plan) r.output

def context (c : Census) (r : Record) : TransferBridge.Context :=
  ⟨fun _ => FundedStatement.identifier c,fun k =>
      if k = r.plan.source then r.output.entry.first.path else r.output.entry.second.path,
    FundedDictionary.commitment r.output.table⟩

structure Generated (q : Request) (c : Census) (w : W) (r : Record) : Prop where
  wire : fields q.signedBytes = some r.message
  handler : (execute r.message).run w = .ok (r.plan,r.finalWorld)
  prepared : FundedStatement.prepare c (input r.message r.plan) = some r.output

theorem generated {q c w r} (pass : materialize q c w = some r) : Generated q c w r := by
  obtain ⟨x,wire,rest⟩ := Option.bind_eq_some_iff.mp pass
  obtain ⟨⟨plan,post⟩,ran,rest⟩ := Option.bind_eq_some_iff.mp rest
  obtain ⟨o,prep,h⟩ := Option.bind_eq_some_iff.mp rest
  cases h
  refine ⟨wire,?_,prep⟩
  cases hs : (execute x).run w with
  | error err => simp [hs,Except.toOption] at ran
  | ok v => simp [hs,Except.toOption] at ran; exact congrArg Except.ok ran

private theorem bind_ok {r : Except Err α} {f : α → Except Err β} {x : β} :
    (r >>= f) = .ok x ↔ ∃ y, r = .ok y ∧ f y = .ok x := by
  cases r <;> simp [Bind.bind,Except.bind]

private theorem identities {w s t q k} (ok : checkMovement w s t q = .ok k) :
    k.1.account = s.account ∧ k.1.definition = s.definition ∧
    k.2.account = t.account ∧ k.2.definition = t.definition := by
  simp only [checkMovement,bind_ok] at ok
  obtain ⟨⟨u,v⟩,selected,body⟩ := ok
  simp only [Pure.pure,Except.pure,Except.ok.injEq] at body
  repeat' obtain ⟨_,_,body⟩ := body
  simp only [Routing.transferKeys,bind_ok,Pure.pure,Except.pure,Except.ok.injEq] at selected
  obtain ⟨_,_,_,_,_,sr,_,_,_,tr,pair⟩ := selected
  cases pair
  exact ⟨(Routing.resolve_preserves_identity sr).1,(Routing.resolve_preserves_identity sr).2,
    Routing.resolve_preserves_identity tr⟩

theorem endpoints {q c w r} (made : Generated q c w r) :
    r.plan.source.account = (original r.message).account ∧
    r.plan.destination.account = recipient r.message ∧
    r.plan.source.definition = (original r.message).definition ∧
    r.plan.destination.definition = (original r.message).definition := by
  obtain ⟨_,_,_,_,prep,_⟩ := (TransferBridge.inspect_ok ..).mp made.handler
  obtain ⟨_,_,⟨s,t⟩,_,_,_,checked,_,_,finish⟩ := prep
  obtain ⟨movement,_⟩ := (routedMovement_ok ..).mp checked
  obtain ⟨a,b,d,e⟩ := identities movement
  obtain ⟨left,right,_⟩ := prepared_endpoints finish
  rw [left,right]
  exact ⟨a,d,b,e⟩

theorem ports {q c w r} (made : Generated q c w r) :
    (input r.message r.plan).left.project = asset r.plan.source ∧
    (input r.message r.plan).right.project = asset r.plan.destination := by
  obtain ⟨a,b,d,e⟩ := endpoints made
  constructor
  · apply (TransferPolicy.Asset.mk.injEq ..).mpr
    exact ⟨congrArg AccountId.id a.symm,congrArg AssetDefId.id d.symm,rfl⟩
  · apply (TransferPolicy.Asset.mk.injEq ..).mpr
    exact ⟨congrArg AccountId.id b.symm,congrArg AssetDefId.id e.symm,rfl⟩

theorem assignment {q c w r} (made : Generated q c w r)
    (narrow : fits r.plan.source ∧ fits r.plan.destination) :
    (r.output.entry.first.path = r.output.entry.second.path ↔ r.plan.source = r.plan.destination) ∧
    r.output.entry.first.path = (context c r).path r.plan.source ∧
    r.output.entry.second.path = (context c r).path r.plan.destination ∧
    LedgerPayment.Aligned (request q c r) (context c r) r.plan := by
  have ready := FundedStatement.ready made.prepared
  obtain ⟨left,right⟩ := ports made
  have aliasing := ready.aliasing
  rw [← GrantLookup.key_eq,left,right] at aliasing
  have same : r.output.entry.first.path = r.output.entry.second.path ↔
      r.plan.source = r.plan.destination := by
    rw [aliasing]
    exact ⟨fun h => (TransferBridge.decode_asset _ narrow.1).symm.trans
      ((congrArg decode h).trans (TransferBridge.decode_asset _ narrow.2)),congrArg asset⟩
  have debit : r.output.entry.first.path = (context c r).path r.plan.source := by simp [context]
  have credit : r.output.entry.second.path = (context c r).path r.plan.destination := by
    simp only [context]
    split
    · rename_i eq
      exact (same.mpr eq.symm).symm
    · rfl
  refine ⟨same,debit,credit,?_⟩
  intro k member
  simp only [List.mem_cons,List.not_mem_nil,or_false] at member
  rcases member with rfl | rfl
  · rw [← debit,← left]
    exact ready.debit
  · rw [← credit,← right]
    exact ready.credit

/-- Both executions decode exactly the payload used by the generator. -/
theorem same_call {q c w r d} (made : Generated q c w r) (obs : Observed (request q c r) d) :
    LedgerPayment.actor d = subject r.message ∧ LedgerPayment.source d = original r.message ∧
    LedgerPayment.receiver d = recipient r.message ∧
    d.action.quantity = (TransferWire.project r.message.call).quantity := by
  obtain ⟨who,call⟩ := FundedSelection.decoded obs (x := r.message) made.wire
  unfold LedgerPayment.actor LedgerPayment.source LedgerPayment.receiver
  rw [who,call]
  exact ⟨rfl,rfl,rfl,rfl⟩

/-- The application and the public updates are consequences of admission.
The five normalized amounts and both paths come from preparing the plan.
This discharges the separate replay and alignment hypotheses. -/
theorem replay {q c w r d} (made : Generated q c w r)
    (narrow : fits r.plan.source ∧ fits r.plan.destination)
    (obs : Observed (request q c r) d) :
    LedgerPayment.replay (request q c r) d (context c r) w = true ∧
    (∀ m post, (inspect (LedgerPayment.actor d) (LedgerPayment.source d)
      (LedgerPayment.receiver d) d.action.quantity).run w = .ok (m,post) →
        LedgerPayment.Aligned (request q c r) (context c r) m) := by
  obtain ⟨who,src,dst,qty⟩ := same_call made obs
  obtain ⟨aliasing,debit,credit,aligned⟩ := assignment made narrow
  have ready := FundedStatement.ready made.prepared
  obtain ⟨a,b,e,f⟩ := endpoints made
  have run : (inspect (LedgerPayment.actor d) (LedgerPayment.source d)
      (LedgerPayment.receiver d) d.action.quantity).run w = .ok (r.plan,r.finalWorld) := by
    rw [who,src,dst,qty]
    exact made.handler
  constructor
  · apply TransferBridge.replay_iff.mpr
    refine ⟨r.plan,r.finalWorld,_,run,?_,ready.transfer,obs.chronological,obs.updates⟩
    rw [src,dst]
    exact ⟨a,b,e,f,ready.asset,debit,credit,aliasing,ready.values⟩
  · intro m post taken
    cases (Prod.mk.inj (Except.ok.inj (run.symm.trans taken))).1
    exact aligned

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (calls : Oracle.Table)

/-- The four witness leaves now use the actual key and quantity preimages. -/
def Rows (q : Request) (c : Census) (r : Record) : Prop :=
  let stmt := q.candidate.source.fixed.statement
  let e := r.output.entry
  let args := input r.message r.plan
  let debit := FundedLeaf.commit (PortKey.encode c.incarnation args.left)
  let credit := FundedLeaf.commit (PortKey.encode c.incarnation args.right)
  ∀ sheet cols, LedgerRows.Witness v h.code sheet stmt cols →
    let trace := LedgerRows.project v stmt cols
    Nonempty (LedgerRows.Run stmt trace) ∧
    LedgerRows.old trace 0 = LedgerRows.liftDigest (debit e.first.before) ∧
    LedgerRows.fresh trace 0 = LedgerRows.liftDigest (debit e.first.afterValue) ∧
    LedgerRows.old trace 32768 = LedgerRows.liftDigest (credit e.second.before) ∧
    LedgerRows.fresh trace 32768 = LedgerRows.liftDigest (credit e.second.afterValue) ∧
    LedgerRows.old trace 32767 = LedgerRows.liftDigest stmt.roots.oldRoot ∧
    LedgerRows.old trace 65535 = LedgerRows.fresh trace 32767 ∧
    LedgerRows.fresh trace 65535 = LedgerRows.liftDigest stmt.roots.newRoot

theorem every {q c w r} (made : Generated q c w r)
    (narrow : fits r.plan.source ∧ fits r.plan.destination)
    (rows : LedgerPayment.Rows v h (request q c r) (context c r) r.plan) :
    Rows v h q c r := by
  obtain ⟨_,debit,credit,_⟩ := assignment made narrow
  have ready := FundedStatement.ready made.prepared
  intro sheet cols witness
  obtain ⟨run,a,b,x,y,rest⟩ := rows sheet cols witness
  rw [← debit] at a b
  rw [← credit] at x y
  simp only [context,request,FundedStatement.install,ready.leftHash,ready.rightHash] at a b x y
  exact ⟨run,a,b,x,y,rest⟩

/-- Ledger conclusion without any dynamic loader input. -/
theorem principal {q c w r cfg ptr tls state d}
    (made : materialize q c w = some r)
    (narrow : fits r.plan.source ∧ fits r.plan.destination)
    (ok : ChargedSelection.execute v p h raw f (decoder (budget cfg) ptr tls)
      (request q c r) calls = some (d,state)) :
    (∃ x y, TransferBridge.Admitted (context c r) (LedgerPayment.actor d) (LedgerPayment.source d)
      (LedgerPayment.receiver d) d.action.quantity w r.output.entry r.plan r.finalWorld x y) ∧
    Ready c (input r.message r.plan) r.output ∧ Rows v h q c r := by
  have gen := generated made
  have obs := FundedSelection.observed v p h raw f calls ok
  have run := (replay gen narrow obs).1
  obtain ⟨m,post,x,y,ad⟩ := TransferBridge.authorized run
  obtain ⟨who,src,dst,qty⟩ := same_call gen obs
  have record := ad.recorded
  rw [who,src,dst,qty] at record
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj (Except.ok.inj (gen.handler.symm.trans record))
  exact ⟨⟨x,y,ad⟩,FundedStatement.ready gen.prepared,
    every v h gen narrow (LedgerPayment.every v h run ad)⟩

open IteratorMapping (Process)
open IteratorFixups (File Imports)
open ProcessPlacement (pick base)

/-- One set of signed bytes, one initial world and one entry census.
The result uses the very plan and output world returned by materialize,
independently of the choice of AIR witness. -/
theorem submitted {q c w r cfg ptr tls state d}
    (made : materialize q c w = some r)
    (narrow : fits r.plan.source ∧ fits r.plan.destination)
    (ok : ChargedSelection.execute v p h raw f (decoder (budget cfg) ptr tls)
      (request q c r) calls = some (d,state))
    (file : File) (prior : Process) (links : Imports) (checked : IteratorFixups.accepts file = true) :
    let req := request q c r
    ∃ a t x y,
      IteratorExecution.Verified v p h raw f req calls a t d state ∧
      PaymentEvidence.Bound (budget cfg) ptr tls (ChargedSelection.context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths req.ctx.request q.candidate.source.fixed.statement d ∧
      d.ordinal.toNat = q.position ∧ LocatedPayment.EveryWitness v h req a t d ∧
      TransferBridge.Admitted (context c r) (LedgerPayment.actor d) (LedgerPayment.source d)
        (LedgerPayment.receiver d) d.action.quantity w r.output.entry r.plan r.finalWorld x y ∧
      Ready c (input r.message r.plan) r.output ∧
      req.ctx.request.source = asset r.plan.source ∧
      req.ctx.request.destination = asset r.plan.destination ∧ Rows v h q c r ∧
      (BoundPayment.Reserved a.input t → BoundPayment.Loaded v p h raw f req calls
        file prior links a t d state (base (pick a.input t 0))) := by
  have gen := generated made
  have obs := FundedSelection.observed v p h raw f calls ok
  obtain ⟨run,alloc⟩ := replay gen narrow obs
  obtain ⟨a,t,m,post,x,y,verified,bound,paths,index,wit,ad,left,right,rows,loaded⟩ :=
    LedgerPayment.submitted v p h raw f calls ok run alloc file prior links checked
  obtain ⟨who,src,dst,qty⟩ := same_call gen obs
  have record := ad.recorded
  rw [who,src,dst,qty] at record
  obtain ⟨rfl,rfl⟩ := Prod.mk.inj (Except.ok.inj (gen.handler.symm.trans record))
  exact ⟨a,t,x,y,verified,bound,paths,index,wit,ad,FundedStatement.ready gen.prepared,
    left,right,every v h gen narrow rows,loaded⟩

end
end Fastpq.Security.PlanPayment
#print axioms Fastpq.Security.PlanPayment.generated
#print axioms Fastpq.Security.PlanPayment.endpoints
#print axioms Fastpq.Security.PlanPayment.ports
#print axioms Fastpq.Security.PlanPayment.assignment
#print axioms Fastpq.Security.PlanPayment.same_call
#print axioms Fastpq.Security.PlanPayment.replay
#print axioms Fastpq.Security.PlanPayment.every
#print axioms Fastpq.Security.PlanPayment.principal
#print axioms Fastpq.Security.PlanPayment.submitted
