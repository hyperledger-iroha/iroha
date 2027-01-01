import Iroha.Isi.Privacy.Protocol

/-! Governance schedules are written at the incoming block height. The block-start activation
pass is a different transition. A pending retention decrease constrains intervening insertions. -/
namespace Iroha.Isi.Privacy

/-- A governed table publication after its ordered, read-only preflight. -/
def governedWrite {σ : Type} (ctx : σ → BlockCtx) (who : AccountId)
    (checks : World σ → List (Bool × Err)) (after : World σ → σ) : Prog σ Unit := do
  ensureGovernance ctx who
  let w ← view
  checkAll (checks w)
  setFam (after w)

theorem governedCheck_ok {σ : Type} (ctx : σ → BlockCtx) (a : AccountId)
    (w m : World σ) (u : Unit) : (ensureGovernance ctx a).run w = .ok (u,m) ↔
    Governed ctx a w ∧ m = w := by
  cases u
  exact ensureGovernance_ok_iff .. 

theorem governedWrite_ok {σ : Type} (ctx : σ → BlockCtx) (who : AccountId)
    (checks : World σ → List (Bool × Err)) (after : World σ → σ) (w w' : World σ) :
    (governedWrite ctx who checks after).run w = .ok ((), w') ↔
    Governed ctx who w ∧ (∀ g ∈ checks w, g.1 = true) ∧ w' = {w with fam := after w} := by
  isi_ok [governedWrite, governedCheck_ok, checkAll_ok]

theorem governedWrite_within {σ : Type} (ctx : σ → BlockCtx) (who : AccountId)
    (checks : World σ → List (Bool × Err)) (after : World σ → σ) :
    (governedWrite ctx who checks after).Within Effects.tables := by
  unfold governedWrite
  effects [ensureGovernance_within, checkAll_within]

namespace Consensus

def positiveBound (v cap : Nat) : Bool := decide (0 < v ∧ v ≤ cap)

def valid (l : Limits) : Bool :=
  let proofCap := 9 * 1024 * 1024
  let statementCap := 256 * 1024
  let frameCap := proofCap + statementCap + 512
  positiveBound l.maxActionsPerTx 1 && positiveBound l.maxActionsPerBlock 2 &&
  positiveBound l.maxProofBytesPerAction proofCap && positiveBound l.maxActionBytes frameCap &&
  positiveBound l.maxBytesPerTx frameCap && positiveBound l.maxBytesPerBlock (16*1024*1024 - 64*1024) &&
  positiveBound l.maxStatementBytesPerTx statementCap && positiveBound l.maxNullifiersPerAction 8 &&
  positiveBound l.maxCommitmentsPerAction 8 && positiveBound l.retainedRootCount 2048 &&
  decide (l.maxActionsPerTx ≤ l.maxActionsPerBlock ∧ l.maxProofBytesPerAction ≤ l.maxActionBytes ∧
    l.maxActionBytes ≤ l.maxBytesPerTx ∧ l.maxBytesPerTx ≤ l.maxBytesPerBlock ∧
    l.maxStatementBytesPerTx ≤ l.maxActionBytes)

structure Policy where
  current : Limits
  pending : Option (Pending Limits)
  deriving DecidableEq

def Policy.retention (p : Policy) : Nat :=
  min p.current.retainedRootCount ((p.pending.map (·.next.retainedRootCount)).getD p.current.retainedRootCount)

def updateValid (cur : Limits) (u : Pending Limits) : Bool :=
  u.future && valid cur && valid u.next && cur != u.next

def Policy.valid (p : Policy) : Bool :=
  Consensus.valid p.current && (p.pending.all (updateValid p.current))

/-- In the validated root-key grammar the only unanchored history is Bootle revocation.
The finite list is the iteration of the root table's keys. -/
def retentionFits (roots : List RootKey) (cap : Nat) : Bool :=
  cap != 0 && roots.all RootKey.valid && roots.all fun k =>
    k.group.role != .revocation ||
      decide ((roots.filter (fun r => r.group == k.group)).length ≤ cap)

structure State where
  ctx : BlockCtx
  policy : Policy
  roots : List RootKey

def proposal (s : State) (e : Nat) (limits : Limits) : Pending Limits := ⟨s.ctx.height, e, limits⟩

def checks (e : Nat) (l : Limits) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  [(s.policy.valid, .policy), (s.policy.pending.isNone, .alreadyExists),
   (updateValid s.policy.current (proposal s e l), .policy),
   (retentionFits s.roots l.retainedRootCount, .policy)]

def after (e : Nat) (l : Limits) (w : World State) : State :=
  { w.fam with policy.pending := some (proposal w.fam e l) }

def exec (a : AccountId) (e : Nat) (l : Limits) : Prog State Unit :=
  governedWrite State.ctx a (checks e l) (after e l)

theorem ok_iff (a : AccountId) (e : Nat) (l : Limits) (w w' : World State) :
    (exec a e l).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
    (∀ g ∈ checks e l w, g.1 = true) ∧ w' = {w with fam := after e l w} :=
  governedWrite_ok .. 

theorem within (a : AccountId) (e : Nat) (l : Limits) : (exec a e l).Within Effects.tables :=
  governedWrite_within _ _ _ _

theorem authority (h : (exec a e l).run w = .ok ((), w')) : Governed State.ctx a w :=
  ((ok_iff ..).1 h).1

theorem future_effective (h : (exec a e l).run w = .ok ((), w')) :
    w.fam.ctx.height < e ∧ w'.fam.policy.current = w.fam.policy.current ∧
    w'.fam.policy.pending = some ⟨w.fam.ctx.height, e, l⟩ := by
  obtain ⟨_, hg, rfl⟩ := (ok_iff ..).1 h
  have hv := hg (updateValid w.fam.policy.current (proposal w.fam e l), .policy) (by simp [checks])
  simp only [updateValid, Bool.and_eq_true, Pending.future, decide_eq_true_eq, proposal] at hv
  exact ⟨hv.1.1.1.2.2.1, rfl, rfl⟩

inductive Reachable (start : World State) : World State → Prop
  | initial : Reachable start start
  | schedule : Reachable start w → (exec a e l).run w = .ok ((), w') → Reachable start w'

/-- Until the distinct block-start activation pass, every schedule preserves active limits. -/
theorem reachable_current (h : Reachable start w) : w.fam.policy.current = start.fam.policy.current := by
  induction h with
  | initial => rfl
  | schedule _ hs ih => exact (future_effective hs).2.1.trans ih

isi "iroha.privacy.schedule_consensus_policy_update.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SchedulePrivacyConsensusPolicyUpdateV1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(", "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(", "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(", "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {", "crates/iroha_data_model/src/privacy/policy.rs::impl PrivacyConsensusPolicyUpdateV1", "crates/iroha_data_model/src/privacy/policy.rs::impl PrivacyConsensusLimitsV1", "crates/iroha_data_model/src/privacy/policy.rs::impl PrivacyConsensusPolicyV1", "crates/iroha_core_privacy/src/privacy_state.rs::pub fn validate_unanchored_privacy_root_retention_v1"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [future_effective]

end Consensus
end Iroha.Isi.Privacy
