import Fastpq.Security.TransferPolicy
import Fastpq.Security.StatementBinding

/-! Composition of the independent user-debit rule, exact statement
comparison, two quantity checks and a particular witness. This is a
specification of the conjunction, not a new Rust verifier entry point.
The caller supplies the resolved, authenticated transfer and ledger view. -/

-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_user_numeric_asset_source_authority(
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn bound_statement(
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn segment_context(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn check_effect_arithmetic(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_preparation.rs::fn chronology(
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<

namespace Fastpq.Security.TransferAdmission
open FieldRealization FixedAirInputs SmtFixedRows EffectExecution QuantityWords
open TransferPolicy (Asset Allowed)
open LedgerRows (Columns Trace Witness liftDigest old fresh)
noncomputable section
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

/-- An independent input for an ordinary user transfer. The two key
lookups refer to the allocated paths, including the source scope. -/
structure Request where
  world : TransferPolicy.World
  actor : Nat
  source : Asset
  destination : Asset
  key : UInt32 → Option Asset
  incarnation : Nat
  before : State
  entry : Entry
  hash : UInt32 → Units → Digest
  roots : AirEvaluator.Statement
  identity : NoritoProof.Bytes
  context : NoritoProof.Bytes

def statement (x : Request) : Statement := ⟨x.roots,pair x.hash x.entry⟩

def afterState (x : Request) : State :=
  put (put x.before x.entry.first) x.entry.second

def Matched (x : Request) (s : StatementBinding.Source) : Prop :=
  s.identity = x.identity ∧ s.caller = some x.context ∧
  s.fixed.statement = statement x ∧
  x.entry.kind = .transfer ∧ x.entry.asset = x.incarnation ∧
  x.source.definition = x.destination.definition ∧
  x.key x.entry.first.path = some x.source ∧
  x.key x.entry.second.path = some x.destination ∧
  (x.entry.first.path = x.entry.second.path ↔ x.source = x.destination) ∧
  0 < units x.entry.amount

/-- Compare the actual framed fields. The expected identity and context
come from the source, never from parsing the candidate. -/
def gate (x : Request) (s : StatementBinding.Source) : Bool :=
  let e := x.entry
  TransferPolicy.check x.world x.actor x.source &&
    decide (s.identity = x.identity) &&
    decide (s.payload = StatementBinding.statement (statement x) (some x.context)) &&
    decide (e.kind = .transfer) && decide (e.asset = x.incarnation) &&
    decide (x.source.definition = x.destination.definition) &&
    decide (x.key e.first.path = some x.source) &&
    decide (x.key e.second.path = some x.destination) &&
    decide (e.first.path = e.second.path ↔ x.source = x.destination) &&
    decide (0 < units e.amount) && EffectExecution.check e &&
    decide (x.before e.first.path = e.first.before) &&
    decide (put x.before e.first e.second.path = e.second.before)

theorem gate_iff (x : Request) (s : StatementBinding.Source) :
    gate x s = true ↔ Allowed x.world x.actor x.source ∧ Matched x s ∧
      applyEntry x.before x.entry = some (afterState x) := by
  have payload : s.payload = StatementBinding.statement (statement x) (some x.context) ↔
      s.fixed.statement = statement x ∧ s.caller = some x.context := by
    constructor
    · exact StatementBinding.statement_eq
    · rintro ⟨h,k⟩; rw [StatementBinding.Source.payload,h,k]
  have applied : applyEntry x.before x.entry = some (afterState x) ↔
      EffectExecution.check x.entry = true ∧ x.before x.entry.first.path = x.entry.first.before ∧
      put x.before x.entry.first x.entry.second.path = x.entry.second.before := by
    unfold applyEntry afterState
    split <;> simp_all
  simp only [gate,Bool.and_eq_true,decide_eq_true_eq,TransferPolicy.check_iff,
    payload,Matched,applied,and_assoc]
  exact and_congr Iff.rfl (and_congr Iff.rfl (and_left_comm))

def Ports (x : Request) (w : Trace) : Prop :=
  let a := x.entry.first
  let b := x.entry.second
  old w 0 = liftDigest (x.hash a.path (x.before a.path)) ∧
  fresh w 0 = liftDigest (x.hash a.path (put x.before a a.path)) ∧
  old w 32768 = liftDigest (x.hash b.path (put x.before a b.path)) ∧
  fresh w 32768 = liftDigest (x.hash b.path (afterState x b.path)) ∧
  old w 32767 = liftDigest x.roots.oldRoot ∧
  old w 65535 = fresh w 32767 ∧ fresh w 65535 = liftDigest x.roots.newRoot

variable {v : Verifier.Profile Base Extension} {p : AirEvaluator.Program n}
  {sheet : ConcreteAir.Sheet} {s : StatementBinding.Source} {r : Columns} {x : Request}

theorem ports (accepted : gate x s = true) (air : Witness v p sheet s.fixed.statement r) :
    Ports x (LedgerRows.project v s.fixed.statement r) := by
  obtain ⟨_,matched,exec⟩ := (gate_iff x s).mp accepted
  obtain ⟨_,first,second,_⟩ := applied exec
  obtain ⟨run⟩ := LedgerRows.all_runs (s := s.fixed) air
  have ha := LedgerRows.leaves run 0
  have hb := LedgerRows.leaves run 1
  have table : s.fixed.statement.updates = pair x.hash x.entry :=
    congrArg Statement.updates matched.2.2.1
  have roots : s.fixed.statement.roots = x.roots :=
    congrArg Statement.roots matched.2.2.1
  rw [table] at ha hb
  unfold Ports
  dsimp only
  refine ⟨?_,?_,?_,?_,?_,?_,?_⟩
  · rw [first]; exact ha.1
  · simp only [put,if_true]; exact ha.2
  · rw [second]; exact hb.1
  · simp only [afterState,put,if_true]; exact hb.2
  · rw [LedgerRows.prior_root run (.inl rfl),LedgerRows.startAt run 32767 (by decide),roots]
    rfl
  · rw [LedgerRows.prior_root run (.inr rfl)]
    exact LedgerRows.startAt run 65535 (by decide)
  · rw [LedgerRows.final_root run,roots]

/-- This relation keeps the supplied witness. The execution, its exact
ordered quantities, debit permission and tree ports all use one request. -/
def Corresponds (x : Request) (v : Verifier.Profile Base Extension) (p : AirEvaluator.Program n)
    (sheet : ConcreteAir.Sheet) (s : StatementBinding.Source) (r : Columns) : Prop :=
  Witness v p sheet s.fixed.statement r ∧ Allowed x.world x.actor x.source ∧ Matched x s ∧
  applyEntry x.before x.entry = some (afterState x) ∧
  Effects.Valid (view x.entry) ∧
  Effects.balanceChange (view x.entry) = Effects.supplyChange (view x.entry) ∧
  Ports x (LedgerRows.project v s.fixed.statement r)

theorem every_witness :
    gate x s = true ∧ Witness v p sheet s.fixed.statement r ↔ Corresponds x v p sheet s r := by
  constructor
  · rintro ⟨g,w⟩
    obtain ⟨who,agree,exec⟩ := (gate_iff x s).mp g
    have valid := (applied exec).1
    exact ⟨w,who,agree,exec,valid,Effects.balance_change_eq_supply_change valid,ports g w⟩
  · rintro ⟨w,who,agree,exec,_⟩
    exact ⟨(gate_iff x s).mpr ⟨who,agree,exec⟩,w⟩

theorem pointwise (g : gate x s = true) :
    ConcreteAir.Pointwise v p sheet s.fixed.statement ↔ ∃ r, Corresponds x v p sheet s r := by
  rw [LedgerRows.witness_iff]
  exact exists_congr fun _ => (and_iff_right g).symm.trans every_witness

theorem self (g : gate x s = true) (same : x.source = x.destination) :
    ∀ k, units (afterState x k) = units (x.before k) := by
  obtain ⟨_,h,exec⟩ := (gate_iff x s).mp g
  obtain ⟨_,_,_,tag,_,_,_,_,paths,_⟩ := h
  exact self_transfer exec tag (paths.mpr same).symm

end
end Fastpq.Security.TransferAdmission
