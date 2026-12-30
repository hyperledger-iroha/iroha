import Iroha.Isi.Custody.EscrowNumericIdentity
import Iroha.Isi.Custody.EscrowNumericPrepare

/-! Consume the typed native escrow plan and record its precise transfer occurrence.
All four modes exclude retail payment recording and private-pool allowances. Speculative
local quantity-proof witnesses follow the shared Asset transcript model's boundary.
The alignment test records the required agreement of Rust's prepared absolute writes with
a Core movement at consumption, as in Asset.Numeric.principal. -/
namespace Iroha.Isi.Custody.EscrowNumeric
open Iroha.Isi.Asset
open Iroha.Isi.Asset.Numeric

def checks (w : W) (m : Mode) (p : Plan) : Except Err (List Uid.Usage) := do
  noPrivate w p.source
  enrollment w m p.source p.destination
  let rows ← Uid.prepareMovements w.fam.uid w.fam.activity w.ledger w.fam.maintenance.now
    [⟨p.source,p.destination,p.amount,m.activity⟩]
  let same := p.source == p.destination
  let after := if same then p.delta.afterDestination else p.delta.afterSource
  reserveFloor w.fam.custody w.ledger p.source after
  assignable w.ledger p.source after
  if !same then assignable w.ledger p.destination p.delta.afterDestination
  return rows

def consume (m : Mode) (p : Plan) : Prog Numeric.State Unit := do
  read (fun w => current w p)
  settle p.source
  settle p.destination
  let w ← view
  let rows ← readResult (checks w m p)
  require (aligned w.ledger p) .policy
  move p.source p.destination p.amount
  modifyFam (applyIndices w.ledger p rows)
  observe p.source
  if p.source != p.destination then observe p.destination
  persistPlan p

def Mode.tag : Mode → String
  | .funding => "native-escrow-funding"
  | _ => "native-escrow-retained"

def execute (m : Mode) (a : AccountId) (s t : AssetKey) (q : Nat) (i : Identity) :
    Prog Numeric.State Unit := do
  let p ← prepare m a s t q
  let h ← read (callIdentity i m.tag a [(p.source,p.destination,p.amount)])
  Transcript.wrap transcriptLens maintenanceLens a h [p.toTranscript] (consume m p)

def Success (m : Mode) (a : AccountId) (s t : AssetKey) (q : Nat) (i : Identity)
    (w v : W) : Prop :=
  ∃ p n, Prepared m a s t q w n p ∧ ∃ h,
    callIdentity i m.tag a [(p.source,p.destination,p.amount)] n = .ok h ∧
    Transcript.Wrapped transcriptLens maintenanceLens a h [p.toTranscript] (consume m p) n () v

theorem execute_ok {m a s t q i w v} :
    (execute m a s t q i).run w = .ok ((),v) ↔ Success m a s t q i w v := by
  isi_ok [execute,Success,prepare_ok,read_ok,Transcript.wrap_ok]

private theorem persist_within (p : Plan) : (persistPlan p).Within Effects.transfers := by
  unfold persistPlan
  cases p.controlAfter <;> cases p.retail <;>
    effects [updateControl_within Effects.transfers rfl rfl, mutate_within Effects.transfers rfl]

theorem consume_within (m p) : (consume m p).Within Effects.transfers := by
  unfold consume
  effects [read_within,settle_within Effects.transfers rfl rfl,readResult_within,
    observe_within Effects.transfers rfl,persist_within]

theorem execute_within (m a s t q i) : (execute m a s t q i).Within Effects.transfers := by
  unfold execute
  effects [prepare_within,read_within,fun a h ds body => Transcript.wrap_within transcriptLens
    maintenanceLens a h ds body Effects.transfers rfl,consume_within]

theorem execute_conservation {m a s t q i w v} (h : (execute m a s t q i).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (execute_within ..).supply_eq rfl rfl rfl h

end Iroha.Isi.Custody.EscrowNumeric
