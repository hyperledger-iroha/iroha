import Iroha.Isi.Privacy.SettlementGovernance

/-! Governed policy rotation, including the idempotent branch checked before comparison with
the previous digest. A successful replacement keeps the pool frontier and its provenance. A
rotation that is not an exact retry is refused at the height of a receipt, ordinary or priced, that
applied a leg to the pool (`receiptLegs`; the priced half is `priced_completion_on_note_pool_at_v1`). -/

namespace Iroha.Isi.Privacy.Settlement

def rotationChecks (c : Crypto) (s : State) (expected : Nat) (g : Governance) : List (Bool × Err) :=
  [(instructionFields g && expected != 0 && expected != g.current.digest, .malformed),
   (admittedNow c s, .policy), (routeActive s g.key.route, .policy),
   (g.key.route.incarnation != 1 && g.key.id != 0, .malformed),
   (!s.registeredPools.contains g.key, .policy), (g.validFields, .malformed),
   (decide (1 < s.ctx.height) && g.current.activation == s.ctx.height && g.current.active s.ctx.height, .policy)]

def exactRetry (current g : Governance) (p : Pool) : Bool :=
  {current with prior := []} == g && p.governance == g.current.digest

def rotationBody (c : Crypto) (s : State) (expected : Nat) (g cur : Governance)
    (p : Pool) : Option State := do
  if !cur.valid then none else
  if exactRetry cur g p then some s else
  if cur.current.number ≥ u64Max || cur.current.digest != expected then none else
  if cur.version != g.version || cur.key != g.key || cur.asset != g.asset ||
      cur.current.audit == g.current.audit || cur.current.epoch ≥ g.current.epoch ||
      cur.current.digest == g.current.digest || g.current.number != cur.current.number + 1 ||
      !cur.current.active (s.ctx.height-1) || p.key != cur.key || p.governance != cur.current.digest ||
      s.receiptLegs.any (fun (h,ks) => h == s.ctx.height && ks.contains g.key) then none else
  let successor := {g with prior := cur.prior ++ [cur.current]}
  if !successor.valid then none else
  let rotated := {p with governance := g.current.digest}
  if !p.valid c || g.current.digest == 1 || !rotated.valid c then none else
  some {s with governance := putRow s.governance g.key (some successor)
               pools := putRow s.pools g.key (some rotated)}

def rotate (c : Crypto) (a : AccountId) (expected : Nat) (payload : Governance) : Prog State Unit := do
  ensureGovernance State.ctx a
  let s := (← view).fam
  let g := {payload with prior := []}
  checkAll (rotationChecks c s expected g)
  let current ← expect (s.governance g.key) .notFound
  let pool ← expect (s.pools g.key) .notFound
  setFam (← expect (rotationBody c s expected g current pool) .policy)

theorem rotate_ok (c : Crypto) (a : AccountId) (e : Nat) (p : Governance) (w w' : World State) :
    (rotate c a e p).run w = .ok ((),w') ↔
      Governed State.ctx a w ∧
      (∀ q ∈ rotationChecks c w.fam e {p with prior := []}, q.1 = true) ∧
      ∃ current, w.fam.governance p.key = some current ∧
      ∃ pool, w.fam.pools p.key = some pool ∧
      ∃ s, rotationBody c w.fam e {p with prior := []} current pool = some s ∧
        w' = {w with fam := s} := by
  isi_ok [rotate, governed_ok, checkAll_ok]

theorem rotate_effects (c : Crypto) (a : AccountId) (e : Nat) (p : Governance) :
    (rotate c a e p).Within Effects.tables := by
  unfold rotate
  effects [ensureGovernance_within, checkAll_within]

theorem rotate_authority {c a e p w w'} (h : (rotate c a e p).run w = .ok ((),w')) :
    Governed State.ctx a w := ((rotate_ok ..).1 h).1

private theorem body_result {c s e g cur p s'} (h : rotationBody c s e g cur p = some s') :
    s'.origins = s.origins ∧
      (s' = s ∨ (g.current.number = cur.current.number+1 ∧
        (s'.pools g.key).map Pool.frontier = some p.frontier ∧
        (s'.governance g.key).map Governance.prior = some (cur.prior ++ [cur.current]))) := by
  unfold rotationBody at h
  dsimp only at h
  repeat' first | split at h | contradiction
  all_goals cases h
  · exact ⟨rfl, Or.inl rfl⟩
  · refine ⟨rfl, Or.inr ⟨?_, by simp [putRow], by simp [putRow]⟩⟩
    simp_all

theorem rotate_revision {c a e g w w'} (h : (rotate c a e g).run w = .ok ((),w')) :
    w' = w ∨ ∃ cur p, w.fam.governance g.key = some cur ∧ w.fam.pools g.key = some p ∧
      g.current.number = cur.current.number + 1 ∧
      (w'.fam.pools g.key).map Pool.frontier = some p.frontier ∧
      (w'.fam.governance g.key).map Governance.prior = some (cur.prior ++ [cur.current]) := by
  obtain ⟨_, _, cur, hc, p, hp, s, hs, rfl⟩ := (rotate_ok ..).1 h
  rcases (body_result hs).2 with rfl | hx
  · exact Or.inl rfl
  · exact Or.inr ⟨cur,p,hc,hp,hx⟩

isi "iroha.private_settlement.rotate_pool_policy.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::impl Execute for RotatePrivateSettlementPoolPolicyV1", "crates/iroha_data_model/src/isi/private_settlement.rs::impl RotatePrivateSettlementPoolPolicyV1", "crates/iroha_core/src/state.rs::pub(crate) fn rotate_private_settlement_pool_policy_v1(", "crates/iroha_core/src/private_settlement/global_state.rs::pub(crate) fn pool_output_lock_range_v1(", "crates/iroha_core/src/state.rs::fn ensure_private_settlement_admitted_v1(", "crates/iroha_core/src/state.rs::fn ensure_private_settlement_route_active_v1(", "crates/iroha_core/src/private_settlement/global_state.rs::pub fn plan_private_settlement_pool_rotation_v1(", "crates/iroha_data_model/src/nexus/private_settlement/context/governance.rs::pub fn validate_public_lineage(", "crates/iroha_core/src/private_settlement/state.rs::impl PrivateSettlementPoolStateExtV1 for PrivateSettlementPoolStateV1", "crates/iroha_core/src/private_settlement/state.rs::impl PrivateSettlementPoolGovernanceExtV1 for PrivateSettlementPoolGovernanceProjectionV1",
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
  invariant := [rotate_revision]

/-- Every run of pool activation and rotation retains all published origin rows. -/
inductive GovernedSteps : World State → World State → Prop where
  | refl (w) : GovernedSteps w w
  | activation {w m n c a g cs} : GovernedSteps w m →
      (activate c a g cs).run m = .ok ((),n) → GovernedSteps w n
  | rotation {w m n c a e g} : GovernedSteps w m →
      (rotate c a e g).run m = .ok ((),n) → GovernedSteps w n

private theorem bootstrap_retains {c s g cs s'} (h : bootstrapPlan c s g cs = some s')
    {k o} (hk : s.origins k = some o) : s'.origins k = some o := by
  unfold bootstrapPlan at h
  simp only [Option.ite_none_left_eq_some, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_, f, _, _, h⟩ := h
  cases hg : s.governance g.key with
  | some existing =>
    simp only [hg, Option.ite_none_right_eq_some, Option.some.injEq] at h
    exact h.2 ▸ hk
  | none =>
    simp only [hg, Option.ite_none_left_eq_some, Option.some.injEq] at h
    obtain ⟨free, rfl⟩ := h
    by_cases same : k = (g.key, 1, (Pool.mk 1 g.key g.current.digest 1 (c.root f) f).root)
    · subst same
      simp [hk] at free
    · simpa [putRow, same] using hk

theorem reachable_origins {w w' : World State} (h : GovernedSteps w w')
    {k o} (hk : w.fam.origins k = some o) : w'.fam.origins k = some o := by
  induction h with
  | refl => exact hk
  | activation _ run ih =>
    obtain ⟨_, _, s, hs, rfl⟩ := (activate_ok ..).1 run
    exact bootstrap_retains hs ih
  | rotation _ run ih =>
    obtain ⟨_, _, _, _, _, _, s, hs, rfl⟩ := (rotate_ok ..).1 run
    exact (body_result hs).1 ▸ ih

end Iroha.Isi.Privacy.Settlement
