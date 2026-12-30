import FastpqDeployLedgerArchive
import FastpqDeploySignedRow
import FastpqTransitionReceipt
import FastpqUserPurpose
import FastpqSignedAmount
import FastpqInitialGate
import FastpqSignatureRoute
import FastpqExecutorMemo

/-! Compare the signed handler with the captured transfer. The replay
computes the posted transitions and the instruction plan independently.
It never tests that the handler's balances equal the selected effect.
Admission fixes that equality at both ports and at all five quantities.
TODO: prove the Rust capture calls and the initial store implement these
two computations on a common runtime state. -/
namespace Fastpq.Security.DeployLedgerExecution
open DeployLedgerArchive (Snapshot pick tape)
open DeployArchivePayment (submission Match)
open DeployArchiveRead (Full)
open FundedTape (Limits)
open IteratorExecution (Request)
open AuthenticatedExecution (Evidence)
open TransitionMaterial (Product)
open FieldRealization FixedAirInputs
open PaymentChildren (decoder)
open ComputedPayment (budget)
set_option maxHeartbeats 2800000
set_option maxRecDepth 16384
noncomputable section

structure Result where
  snapshot : Snapshot
  product : Product
  item : FundedTape.Effect
  recd : PlanPayment.Record

def census (q : Request) (cost : Limits) (z : Result) :=
  FundedTape.census z.snapshot.data.effects q.ctx.ordinal.toNat z.item cost

def initial (q : Request) (z : Result) :=
  ExecutorEntry.enter z.snapshot.initial.world q.signedBytes

def replay (xs : List Snapshot) (q : Request) (cost : Limits)
    (policy : TransitionLimits.Limits) (count : UInt64) : Option Result := do
  let s ← pick xs q.offered.entry.hash
  let prod ← TransitionMaterial.generate q.offered s.data cost policy count
  let e ← s.data.effects[q.ctx.ordinal.toNat]?
  let c := FundedTape.census s.data.effects q.ctx.ordinal.toNat e cost
  let recd ← PlanPayment.materialize q c (ExecutorEntry.enter s.initial.world q.signedBytes)
  return ⟨s,prod,e,recd⟩

def fees (q : Request) : TransferBridge.Custody :=
  let f := q.ctx.origin.origin.funded
  ⟨f.fees.privateSponsorship,FundedPayment.vault f⟩

/-- Compute the permission view from the handler's initial state. Keep
the submitted bytes, witness statement, selection and actor independent. -/
def base (q : Request) (z : Result) : Request :=
  let world := TransferBridge.policy (fees q) (initial q z) z.recd.plan.source
  let p := z.product
  let s := TransitionMaterial.build q.offered z.snapshot.data p
  {q with ctx := {q.ctx with
    request := {q.ctx.request with world := world}
    selection := {q.ctx.selection with
      inputs := s.inputs.inputs, oldRoot := FundedLeaf.limbs p.roots.oldRoot
      newRoot := FundedLeaf.limbs p.roots.newRoot
      intermediate := p.roots.intermediate.map FundedLeaf.limbs
      ordering := s.ordering, rows := s.transitions.map TransitionWire.body
      authority := FundedAuthority.authority, purpose := UserPurpose.purpose}}}

theorem base_eq (q : Request) (z : Result) :
    let world := TransferBridge.policy (fees q) (initial q z) z.recd.plan.source
    let q' := {q with ctx := {q.ctx with request := {q.ctx.request with world := world}}}
    base q z = FundedAuthority.specialize (UserPurpose.specialize
      (TransitionReceipt.origin q' z.snapshot.data z.product)) := by
  simp only [base,FundedAuthority.specialize,UserPurpose.specialize,TransitionReceipt.origin]

def install (q : Request) (cost : Limits) (z : Result) :=
  PlanPayment.request (base q z) (census q cost z) z.recd

structure Computed (xs : List Snapshot) (q : Request) (cost : Limits)
    (policy : TransitionLimits.Limits) (count : UInt64) (z : Result) : Prop where
  picked : pick xs q.offered.entry.hash = some z.snapshot
  built : TransitionMaterial.Made q.offered z.snapshot.data cost policy count z.product
  hit : z.snapshot.data.effects[q.ctx.ordinal.toNat]? = some z.item
  run : PlanPayment.materialize (base q z) (census q cost z) (initial q z) = some z.recd

variable {xs : List Snapshot} {q : Request} {cost : Limits} {z : Result}
    {policy : TransitionLimits.Limits} {count : UInt64} {d : Evidence}

theorem replay_iff : replay xs q cost policy count = some z ↔ Computed xs q cost policy count z := by
  constructor
  · intro ok
    obtain ⟨s,atKey,next⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨prod,gen,next⟩ := Option.bind_eq_some_iff.mp next
    obtain ⟨item,hit,next⟩ := Option.bind_eq_some_iff.mp next
    obtain ⟨recd,run,eq⟩ := Option.bind_eq_some_iff.mp next
    cases eq
    exact ⟨atKey,TransitionMaterial.generate_iff.mp gen,hit,run⟩
  · intro ok
    refine Option.bind_eq_some_iff.mpr ⟨_,ok.picked,Option.bind_eq_some_iff.mpr
      ⟨_,TransitionMaterial.generate_iff.mpr ok.built,Option.bind_eq_some_iff.mpr
      ⟨_,ok.hit,Option.bind_eq_some_iff.mpr ⟨z.recd,?_,rfl⟩⟩⟩⟩
    exact ok.run

abbrev Row (q : Request) (cost : Limits) (z : Result) (d : Evidence) :=
  DeploySignedRow.Selected (install q cost z) cost (tape z.snapshot) d z.item

theorem scopes (made : Computed xs q cost policy count z) :
    TransferBridge.fits z.recd.plan.source ∧ TransferBridge.fits z.recd.plan.destination := by
  apply DeployPlanKeys.narrow made.run
  exact z.snapshot.initial.width q.signedBytes z.recd.message

/-- A checked nested ordinal selects the handler's own entry. -/
theorem row {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
    {lim : DeployArchiveRecord.Limits} {r : Full}
    (made : Computed xs q cost policy count z)
    (matched : Match c lim r (install q cost z) cost (tape z.snapshot))
    (signed : DeploySignedRow.Signed (install q cost z) d) :
    Row q cost z d := by
  obtain ⟨item,seen⟩ := DeploySignedRow.original matched signed
  have pos : (install q cost z).position = q.ctx.ordinal.toNat :=
    signed.position.symm.trans (congrArg UInt32.toNat signed.number)
  have hit := seen.hit
  rw [pos] at hit
  cases Option.some.inj (hit.symm.trans made.hit)
  exact seen

/-- Injectivity of the port encoding and the exact unit conversion are
enough. Equality of digests alone would not give equality of these inputs. -/
theorem inputs (made : Computed xs q cost policy count z) (seen : Row q cost z d) :
    FundedOrigin.read z.item.op = some (PlanPayment.input z.recd.message z.recd.plan) := by
  obtain ⟨tok,l,r,v,op,_,left,right,qty,a,b,c,e⟩ := seen.transfer
  have gen := PlanPayment.generated made.run
  obtain ⟨amount,u,w,y,h⟩ := (FundedStatement.ready gen.prepared).values
  have num := seen.paths.quantity.symm.trans qty
  rw [op]
  apply congrArg some
  change FundedTape.input l r v = _
  have eq : ∀ x y : FundedStatement.Input,
      x.left.project = y.left.project → x.right.project = y.right.project →
      x.quantity = y.quantity → x.debitBefore = y.debitBefore →
      x.debitAfter = y.debitAfter → x.creditBefore = y.creditBefore →
      x.creditAfter = y.creditAfter → x = y := by
    intro x y hl hr
    cases x;cases y
    exact fun n g j k m => (FundedStatement.Input.mk.injEq ..).mpr
      ⟨GrantLookup.key_eq.mp hl,GrantLookup.key_eq.mp hr,n,g,j,k,m⟩
  exact eq _ _ left.symm right.symm (num.symm.trans amount)
    (a.symm.trans u) (b.symm.trans w) (c.symm.trans y) (e.symm.trans h)

theorem permission (made : Computed xs q cost policy count z) (seen : Row q cost z d) :
    TransferBridge.clear (fees q) z.recd.plan.source = true ∧
    Iroha.Isi.Asset.Numeric.sourceAuthority (initial q z) (LedgerPayment.actor d)
      z.recd.plan.source = true := by
  have perm := (TransferPolicy.check_iff ..).mpr seen.paths.permission
  have left := (PlanPayment.ports (PlanPayment.generated made.run)).1
  change TransferPolicy.check (TransferBridge.policy (fees q) (initial q z) z.recd.plan.source)
    (LedgerPayment.actor d).id (PlanPayment.input z.recd.message z.recd.plan).left.project = true at perm
  rw [left,TransferBridge.policy_check] at perm
  exact (Bool.and_eq_true ..).mp perm

/-- Derive the full choice, chronology, comparison of fields and selected
ordinal. None is an independent input to this theorem. -/
theorem choice {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
    {lim : DeployArchiveRecord.Limits} {r : Full}
    (made : Computed xs q cost policy count z)
    (matched : Match c lim r (install q cost z) cost (tape z.snapshot))
    (seen : Row q cost z d) :
    ∃ b, FundedBinding.choose (base q z) z.snapshot.data.effects cost = some b ∧
      b.effect = z.item ∧ b.entry = z.recd.output.entry ∧
      b.input = PlanPayment.input z.recd.message z.recd.plan ∧
      b.output = z.recd.output := by
  obtain ⟨o,built,align⟩ := matched.journal.aligned
  obtain rfl := Option.some.inj (built.symm.trans made.built.prepared)
  obtain ⟨h,hist⟩ := made.built.chronology
  obtain ⟨_,prepared,atRow,_⟩ := seen.entry
  obtain rfl := Option.some.inj (prepared.symm.trans made.built.prepared)
  have pos : (install q cost z).position = q.ctx.ordinal.toNat :=
    seen.position.symm.trans (congrArg UInt32.toNat seen.number)
  rw [pos] at atRow
  let b : FundedOrigin.Choice := ⟨z.product.out,h,z.item,
    PlanPayment.input z.recd.message z.recd.plan,z.recd.output.entry⟩
  have found : FundedBinding.choose (base q z) z.snapshot.data.effects cost = some b := by
    have ok := List.all_eq_true.mpr made.built.typed.2
    have hAlign : FundedOrigin.align z.snapshot.data.effects z.product.out.rows
        (base q z).ctx.selection.tape.effects = true := align
    unfold FundedBinding.choose FundedOrigin.select
    simp only [ok,↓reduceIte]
    change (do
      let u ← FundedTape.prepare z.snapshot.data.effects cost
      let y ← FundedHistory.chronology (FundedTrace.trace u)
      if !(FundedOrigin.align z.snapshot.data.effects u.rows (base q z).ctx.selection.tape.effects)
        then none else
        let e ← z.snapshot.data.effects[q.ctx.ordinal.toNat]?
        let x ← FundedOrigin.read e.op
        let a ← u.rows[q.ctx.ordinal.toNat]?
        return FundedOrigin.Choice.mk u y e x a) = some b
    simp only [made.built.prepared,hist,hAlign,Option.bind_eq_bind,Option.bind_some,
      Bool.not_true,Bool.false_eq_true,↓reduceIte,made.hit,inputs made seen,atRow]
    rfl
  have prepared := (FundedBinding.checked found).prepared
  have plan := (PlanPayment.generated made.run).prepared
  exact ⟨b,found,rfl,rfl,rfl,Option.some.inj (prepared.symm.trans plan)⟩

#print axioms base_eq
#print axioms scopes
#print axioms replay_iff
#print axioms row
#print axioms inputs
#print axioms permission
#print axioms choice
end
end Fastpq.Security.DeployLedgerExecution
