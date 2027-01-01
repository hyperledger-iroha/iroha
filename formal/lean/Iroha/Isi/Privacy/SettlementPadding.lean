import Iroha.Isi.Privacy.SettlementRotation

/-!
# Governed private settlement capsule padding

These are the two handlers selected by the padding addition. The original selection has its
own, unchanged catalog entries. Reuse its instruction guards and pure planners, then check the
separate public revision table before publishing either table. The mask is the result of the
authenticated parameter read *after* due updates at the executing height. Failure to resolve
it permits no write. Correct selection and parameter resolution are premises.
-/

namespace Iroha.Isi.Privacy.Settlement.Padding

/-- Bit positions of KiB4, KiB16, KiB64 and KiB256 respectively. -/
abbrev Class := Fin 4

structure Row where
  revision : Revision
  padding : Class
  deriving DecidableEq

structure State where
  base : Settlement.State
  /-- True only for a complete root selection of the padding addition. -/
  selected : Bool
  rows : PoolKey × Nat → Option Row
  maskAt : Nat → Option Nat

def State.ctx (s : State) := s.base.ctx

def permitted (s : State) (pad : Class) : Bool :=
  (s.maskAt s.ctx.height).any fun mask => mask.testBit pad.val

/-- The previous revision and every prior revision must already have a matching row.
A rotation cannot fill a gap by guessing an earlier restricted policy's class. -/
def covered (s : State) (g : Governance) : Bool :=
  (g.prior ++ [g.current]).all fun r =>
    (s.rows (g.key, r.number)).any fun row => row.revision == r

/-- An unchanged plan checks the stored class but never consults today's admission mask.
A write plan can only add a fresh row. Both tables are published together. -/
def publish (s : State) (next : Settlement.State) (g : Governance) (pad : Class)
    (retry : Bool) : Option State :=
  let k := (g.key, g.current.number)
  let row : Row := ⟨g.current, pad⟩
  if retry then
    if s.rows k == some row then some s else none
  else if (s.rows k).isSome || !permitted s pad then none
  else some {s with base := next, rows := putRow s.rows k (some row)}

theorem publish_idempotent {s next g pad out}
    (h : publish s next g pad true = some out) :
    out = s ∧ s.rows (g.key, g.current.number) = some ⟨g.current, pad⟩ := by
  simp [publish] at h
  exact ⟨h.2.symm, h.1⟩

theorem publish_applied {s next g pad out}
    (h : publish s next g pad false = some out) :
    permitted s pad = true ∧ out.base = next ∧
    out.rows (g.key, g.current.number) = some ⟨g.current, pad⟩ ∧
    ∀ k r, s.rows k = some r → out.rows k = some r := by
  simp [publish] at h
  obtain ⟨⟨free, allowed⟩, rfl⟩ := h
  refine ⟨allowed, rfl, by simp [putRow], ?_⟩
  intro k r old
  by_cases same : k = (g.key, g.current.number)
  · subst k
    simp [old] at free
  · simpa [putRow, same] using old

theorem class_substitution_refused {s : State} {g : Governance} {old pad : Class}
    (present : s.rows (g.key, g.current.number) = some ⟨g.current, old⟩) (different : old ≠ pad)
    (next : Settlement.State) (retry : Bool) : publish s next g pad retry = none := by
  cases retry <;> simp [publish, present, different]

theorem governed_ok (a : AccountId) (w w' : World State) (u : Unit) :
    (ensureGovernance State.ctx a).run w = .ok (u, w') ↔ Governed State.ctx a w ∧ w' = w := by
  cases u
  exact ensureGovernance_ok_iff ..

def activate (c : Crypto) (a : AccountId) (payload : Governance) (cs : List Nat)
    (pad : Class) : Prog State Unit := do
  ensureGovernance State.ctx a
  let s := (← view).fam
  let g := {payload with prior := []}
  checkAll (activationChecks c s.base g cs)
  require s.selected .policy
  let next ← expect (bootstrapPlan c s.base g cs) .policy
  setFam (← expect (publish s next g pad (s.base.governance g.key).isSome) .policy)

theorem activate_ok (c a g cs pad w w') :
    (activate c a g cs pad).run w = .ok ((), w') ↔
      Governed State.ctx a w ∧
      (∀ q ∈ activationChecks c w.fam.base {g with prior := []} cs, q.1 = true) ∧
      w.fam.selected = true ∧
      ∃ next, bootstrapPlan c w.fam.base {g with prior := []} cs = some next ∧
      ∃ out, publish w.fam next {g with prior := []} pad
        (w.fam.base.governance g.key).isSome = some out ∧ w' = {w with fam := out} := by
  isi_ok [activate, governed_ok, checkAll_ok]

theorem activate_effects (c a g cs pad) : (activate c a g cs pad).Within Effects.tables := by
  unfold activate
  effects [ensureGovernance_within, checkAll_within]

theorem activate_authority (h : (activate c a g cs pad).run w = .ok ((), w')) :
    Governed State.ctx a w ∧ w.fam.selected = true :=
  ⟨((activate_ok ..).1 h).1, ((activate_ok ..).1 h).2.2.1⟩

theorem activate_idempotent (h : (activate c a g cs pad).run w = .ok ((), w'))
    (retry : (w.fam.base.governance g.key).isSome = true) :
    w' = w ∧ w.fam.rows (g.key, g.current.number) = some ⟨g.current, pad⟩ := by
  obtain ⟨_, _, _, _, _, out, pub, rfl⟩ := (activate_ok ..).1 h
  rw [retry] at pub
  obtain ⟨rfl, row⟩ := publish_idempotent pub
  exact ⟨rfl, row⟩

theorem activate_applied (h : (activate c a g cs pad).run w = .ok ((), w'))
    (fresh : w.fam.base.governance g.key = none) :
    permitted w.fam pad = true ∧
    w'.fam.base.governance g.key = some {g with prior := []} ∧
    w'.fam.rows (g.key, g.current.number) = some ⟨g.current, pad⟩ := by
  obtain ⟨_, _, _, next, plan, out, pub, rfl⟩ := (activate_ok ..).1 h
  rw [fresh] at pub
  obtain ⟨yes, base, row, _⟩ := publish_applied pub
  refine ⟨yes, ?_, row⟩
  change out.base.governance g.key = _
  rw [base]
  unfold bootstrapPlan at plan
  simp only [Option.ite_none_left_eq_some, Option.bind_eq_bind, Option.bind_eq_some_iff, fresh,
    Option.some.injEq] at plan
  obtain ⟨_, _, _, _, _, rfl⟩ := plan
  simp [putRow]

def rotate (c : Crypto) (a : AccountId) (e : Nat) (payload : Governance) (pad : Class) :
    Prog State Unit := do
  ensureGovernance State.ctx a
  let s := (← view).fam
  let g := {payload with prior := []}
  checkAll (rotationChecks c s.base e g)
  require s.selected .policy
  let cur ← expect (s.base.governance g.key) .notFound
  let pool ← expect (s.base.pools g.key) .notFound
  let next ← expect (rotationBody c s.base e g cur pool) .policy
  -- The original planner's retry branch compares only the replacement.
  let retry := exactRetry cur g pool
  require (if retry then cur.prior.getLast?.map Revision.digest == some e else covered s cur) .policy
  setFam (← expect (publish s next g pad retry) .policy)

theorem rotate_ok (c a e g pad w w') :
    (rotate c a e g pad).run w = .ok ((), w') ↔
      Governed State.ctx a w ∧
      (∀ q ∈ rotationChecks c w.fam.base e {g with prior := []}, q.1 = true) ∧
      w.fam.selected = true ∧
      ∃ cur, w.fam.base.governance g.key = some cur ∧
      ∃ pool, w.fam.base.pools g.key = some pool ∧
      ∃ next, rotationBody c w.fam.base e {g with prior := []} cur pool = some next ∧
      (if exactRetry cur {g with prior := []} pool then
        cur.prior.getLast?.map Revision.digest == some e else covered w.fam cur) = true ∧
      ∃ out, publish w.fam next {g with prior := []} pad
        (exactRetry cur {g with prior := []} pool) = some out ∧ w' = {w with fam := out} := by
  isi_ok [rotate, governed_ok, checkAll_ok]

theorem rotate_effects (c a e g pad) : (rotate c a e g pad).Within Effects.tables := by
  unfold rotate
  effects [ensureGovernance_within, checkAll_within]

theorem rotate_authority (h : (rotate c a e g pad).run w = .ok ((), w')) :
    Governed State.ctx a w ∧ w.fam.selected = true :=
  ⟨((rotate_ok ..).1 h).1, ((rotate_ok ..).1 h).2.2.1⟩

theorem rotate_idempotent (h : (rotate c a e g pad).run w = .ok ((), w'))
    (current : w.fam.base.governance g.key = some cur)
    (head : w.fam.base.pools g.key = some pool)
    (retry : exactRetry cur {g with prior := []} pool = true) :
    w' = w ∧ w.fam.rows (g.key, g.current.number) = some ⟨g.current, pad⟩ ∧
    cur.prior.getLast?.map Revision.digest = some e := by
  obtain ⟨_, _, _, _, hc, _, hp, _, _, prior, out, pub, rfl⟩ := (rotate_ok ..).1 h
  cases Option.some.inj (current.symm.trans hc)
  cases Option.some.inj (head.symm.trans hp)
  simp only [retry, ↓reduceIte, beq_iff_eq] at prior
  rw [retry] at pub
  obtain ⟨rfl, row⟩ := publish_idempotent pub
  exact ⟨rfl, row, prior⟩

theorem rotate_applied (h : (rotate c a e g pad).run w = .ok ((), w'))
    (current : w.fam.base.governance g.key = some cur)
    (head : w.fam.base.pools g.key = some pool)
    (fresh : exactRetry cur {g with prior := []} pool = false) :
    permitted w.fam pad = true ∧
    w'.fam.base.governance g.key = some {g with prior := cur.prior ++ [cur.current]} ∧
    w'.fam.rows (g.key, g.current.number) = some ⟨g.current, pad⟩ ∧
    ∀ k r, w.fam.rows k = some r → w'.fam.rows k = some r := by
  obtain ⟨_, _, _, _, hc, _, hp, next, plan, _, out, pub, rfl⟩ := (rotate_ok ..).1 h
  cases Option.some.inj (current.symm.trans hc)
  cases Option.some.inj (head.symm.trans hp)
  rw [fresh] at pub
  obtain ⟨yes, base, row, retained⟩ := publish_applied pub
  refine ⟨yes, ?_, row, retained⟩
  change out.base.governance g.key = _
  rw [base]
  unfold rotationBody at plan
  simp only [fresh, Bool.false_eq_true, ↓reduceIte] at plan
  repeat' first | split at plan | contradiction
  cases plan
  simp [putRow]

/-- The replaced revision remains identifiable by all its fields and its own padding class,
even if the new mask forbids that class. -/
theorem rotate_archive (h : (rotate c a e g pad).run w = .ok ((), w'))
    (current : w.fam.base.governance g.key = some cur)
    (head : w.fam.base.pools g.key = some pool)
    (fresh : exactRetry cur {g with prior := []} pool = false) :
    ∃ old, w.fam.rows (cur.key, cur.current.number) = some ⟨cur.current, old⟩ ∧
      w'.fam.rows (cur.key, cur.current.number) = some ⟨cur.current, old⟩ := by
  have preserved := (rotate_applied h current head fresh).2.2.2
  obtain ⟨_, _, _, _, hc, _, hp, _, _, coverage, _⟩ := (rotate_ok ..).1 h
  cases Option.some.inj (current.symm.trans hc)
  cases Option.some.inj (head.symm.trans hp)
  simp only [fresh, Bool.false_eq_true, ↓reduceIte] at coverage
  have found := List.all_eq_true.mp coverage cur.current (by simp)
  simp only [Option.any_eq_true, beq_iff_eq] at found
  obtain ⟨⟨r, old⟩, hr, rfl⟩ := found
  exact ⟨old, hr, preserved _ _ hr⟩

theorem activate_same_class (h : (activate c a g cs pad).run w = .ok ((), w'))
    (present : w.fam.rows (g.key, g.current.number) = some ⟨g.current, old⟩) : old = pad := by
  obtain ⟨_, _, _, next, _, _, pub, _⟩ := (activate_ok ..).1 h
  apply Classical.byContradiction
  intro different
  rw [class_substitution_refused (g := {g with prior := []}) present different next] at pub
  contradiction

theorem rotate_same_class (h : (rotate c a e g pad).run w = .ok ((), w'))
    (present : w.fam.rows (g.key, g.current.number) = some ⟨g.current, old⟩) : old = pad := by
  obtain ⟨_, _, _, _, _, _, _, next, _, _, _, pub, _⟩ := (rotate_ok ..).1 h
  apply Classical.byContradiction
  intro different
  rw [class_substitution_refused (g := {g with prior := []}) present different next] at pub
  contradiction

isi "iroha.private_settlement.activate_padded_pool.v1" where
  rust := [
    "crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::impl Execute for ActivatePaddedPrivateSettlementPoolV1",
    "crates/iroha_data_model/src/isi/private_settlement/padding.rs::pub struct ActivatePaddedPrivateSettlementPoolV1",
    "crates/iroha_core/src/state.rs::pub(crate) fn bootstrap_padded_private_settlement_pool_v1(",
    "crates/iroha_core/src/runtime/catalog/private_settlement_padding.rs::pub(crate) fn private_settlement_padding_enabled(",
    "crates/iroha_core/src/state/private_settlement_padding.rs::pub(super) fn ensure_private_settlement_padding_allowed_v1(",
    "crates/iroha_core/src/state/private_settlement_padding.rs::pub(super) fn check_private_settlement_padding_retry_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement/context/governance.rs::pub fn current_public_revision(",
    "crates/iroha_data_model/src/nexus/private_settlement/padding.rs::pub struct PrivateSettlementPaddingRevisionV1",
    "crates/iroha_core/src/state.rs::fn private_settlement_policy_v1(",
    "crates/iroha_core/src/private_settlement/policy.rs::pub fn read(",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::impl PrivateSettlementValidityLimitsV1",
    "crates/iroha_core/src/state.rs::fn ensure_private_settlement_admitted_v1(",
    "crates/iroha_core/src/state.rs::fn ensure_private_settlement_route_active_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn plan_private_settlement_pool_bootstrap_v1(",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := activate
  characterization := [activate_ok]
  effects := [activate_effects]
  authority := [activate_authority]
  invariant := [activate_applied, activate_idempotent, activate_same_class]

isi "iroha.private_settlement.rotate_padded_pool_policy.v1" where
  rust := [
    "crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::impl Execute for RotatePaddedPrivateSettlementPoolPolicyV1",
    "crates/iroha_data_model/src/isi/private_settlement/padding.rs::pub struct RotatePaddedPrivateSettlementPoolPolicyV1",
    "crates/iroha_core/src/state.rs::pub(crate) fn rotate_padded_private_settlement_pool_policy_v1(",
    "crates/iroha_core/src/runtime/catalog/private_settlement_padding.rs::pub(crate) fn private_settlement_padding_enabled(",
    "crates/iroha_core/src/state/private_settlement_padding.rs::pub(super) fn ensure_private_settlement_padding_allowed_v1(",
    "crates/iroha_core/src/state/private_settlement_padding.rs::pub(super) fn check_private_settlement_padding_retry_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement/context/governance.rs::pub fn current_public_revision(",
    "crates/iroha_data_model/src/nexus/private_settlement/padding.rs::pub struct PrivateSettlementPaddingRevisionV1",
    "crates/iroha_core/src/state.rs::fn private_settlement_policy_v1(",
    "crates/iroha_core/src/private_settlement/policy.rs::pub fn read(",
    "crates/iroha_data_model/src/privacy/private_settlement_policy.rs::impl PrivateSettlementValidityLimitsV1",
    "crates/iroha_core/src/state.rs::fn ensure_private_settlement_admitted_v1(",
    "crates/iroha_core/src/state.rs::fn ensure_private_settlement_route_active_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn plan_private_settlement_pool_rotation_v1(",
    "crates/iroha_core/src/private_swap/planner.rs::pub(crate) fn priced_completion_on_note_pool_at_v1<",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance",
    "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(",
    "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(",
    "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := rotate
  characterization := [rotate_ok]
  effects := [rotate_effects]
  authority := [rotate_authority]
  invariant := [rotate_applied, rotate_idempotent, rotate_archive, rotate_same_class]

end Iroha.Isi.Privacy.Settlement.Padding
