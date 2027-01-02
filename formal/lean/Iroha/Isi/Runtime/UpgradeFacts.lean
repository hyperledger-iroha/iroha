import Iroha.Isi.Runtime.Upgrade

/-! An executor upgrade never adds a right and never touches a consensus-owned parameter. Two gaps:
the owned set misses the signed handshake metadata and the runtime governance policies, and any
account's live obligation blocks every upgrade. -/

namespace Iroha.Isi.Runtime.Upgrade

theorem prune_holds {names : List String} {z : Authz} {who : AccountId} {p : Perm}
    (h : (prune names z).holds who p = true) : z.holds who p = true ∧ p.name ∈ names := by
  unfold Authz.holds at *
  simp only [prune, Bool.or_eq_true, List.contains_iff_mem, List.mem_filter, List.any_eq_true] at h ⊢
  rcases h with ⟨h1, h2⟩ | ⟨r, hr, h⟩
  · exact ⟨Or.inl h1, h2⟩
  · cases hp : z.rolePerms r with
    | none => simp [hp] at h
    | some ps =>
      simp only [hp, Option.map_some, List.contains_iff_mem, List.mem_filter] at h
      exact ⟨Or.inr ⟨r, hr, by simpa [hp] using h.1⟩, h.2⟩

/-- No escalation: every right held afterwards was held before, and a supplied data model keeps only
the permissions it declares. -/
theorem upgrade_no_escalation {e pre a raw} {w w' : World State} (h : (upgrade e pre a raw).run w = .ok ((), w'))
    (who : AccountId) (p : Perm) (hp : w'.authz.holds who p = true) : w.authz.holds who p = true := by
  obtain ⟨m, _, rfl⟩ := (upgrade_ok ..).1 h
  cases m with
  | none => exact hp
  | some x => exact (prune_holds hp).1

theorem kept_unowned {pre : String → Bool} {s : State} {m : Model} {id : String} {v : Nat}
    (h : lookup (kept pre s m) id = some v) : owned pre s id = false := by
  unfold lookup at h
  rw [Option.map_eq_some_iff] at h
  obtain ⟨x, hx, _⟩ := h
  have mem := List.mem_of_find?_eq_some hx
  have eq : x.1 = id := by simpa using List.find?_some hx
  simp only [kept, List.mem_filter, Bool.not_eq_true'] at mem
  rw [← eq]; exact mem.2

/-- Consensus-owned parameters survive every upgrade unchanged. -/
theorem upgrade_keeps_owned {e pre a raw} {w w' : World State} (h : (upgrade e pre a raw).run w = .ok ((), w'))
    (id : String) (o : owned pre w.fam id = true) : w'.fam.custom id = w.fam.custom id := by
  obtain ⟨m, _, rfl⟩ := (upgrade_ok ..).1 h
  cases m with
  | none => rfl
  | some x =>
    show reconcile pre w.fam x id = _
    unfold reconcile
    cases hk : lookup (kept pre w.fam x) id with
    | some v => rw [kept_unowned hk] at o; cases o
    | none => simp [o]

/-- Migration preserves both the absence of an operator and a genesis-selected account. -/
theorem upgrade_keeps_sccp_operator {e pre a raw} {w w' : World State} (h : (upgrade e pre a raw).run w = .ok ((), w')) :
    w'.fam.custom "sccp_test_network_operator" = w.fam.custom "sccp_test_network_operator" := by
  apply upgrade_keeps_owned h
  have member : fixedNames.contains "sccp_test_network_operator" = true := by decide
  simp only [owned, member, Bool.true_or]

/-- A migration neither installs, replaces nor removes the trigger registration list. -/
theorem upgrade_keeps_trigger_registrars {e pre a raw} {w w' : World State}
    (h : (upgrade e pre a raw).run w = .ok ((), w')) :
    w'.fam.custom "trigger_registration_policy_v1" = w.fam.custom "trigger_registration_policy_v1" := by
  apply upgrade_keeps_owned h
  have member : fixedNames.contains "trigger_registration_policy_v1" = true := by decide
  simp only [owned, member, Bool.true_or]

/-- No live obligation is stranded by a replacement. -/
theorem upgrade_idle {e pre a raw} {w w' : World State} (h : (upgrade e pre a raw).run w = .ok ((), w')) :
    live w.fam = false := by
  obtain ⟨_, ok, _⟩ := (upgrade_ok ..).1 h; exact ok.idle

inductive Step (e : Env) (pre : String → Bool) : World State → World State → Prop
  | upgrade {w w' a raw} : (upgrade e pre a raw).run w = .ok ((), w') → Step e pre w w'
  /-- Anything else that keeps permissions: blocks, parameters, obligations. -/
  | other {w : World State} {t} : Step e pre w { w with fam := t }

theorem reach_no_escalation {e pre} {w w' : World State} (h : Reach (Step e pre) w w') (who : AccountId) (p : Perm)
    (hp : w'.authz.holds who p = true) : w.authz.holds who p = true := by
  induction h with
  | refl => exact hp
  | next _ st ih =>
    cases st with
    | upgrade q => exact ih (upgrade_no_escalation q who p hp)
    | other => exact ih hp

/-! ## Counterexamples -/

section Examples

def exEnv : Env :=
  { loads := fun _ => true, admits := fun _ => true,
    migrate := fun _ _ _ _ => some (some ⟨true, [("consensus_handshake_meta", 99),
      ("runtime_emergency_panel_v1", 98), ("runtime_upgrade_policy_v1", 97)], ["CanUpgradeExecutor"], 0⟩) }

def exState : State :=
  { initialGenesis := false, deferred := false, nowMs := 1000, custody := false, registered := [],
    executor := none, defaults := [], declared := ["CanUpgradeExecutor"], schema := 0,
    custom := fun id => if id = "consensus_handshake_meta" then some 1
      else if id = "runtime_emergency_panel_v1" then some 2
      else if id = "runtime_upgrade_policy_v1" then some 3 else none,
    founded := false, recognized := [], sorafs := some false, fuel := 1, memory := 1 }

def noPrefix : String → Bool := fun _ => false

def exWorld (s : State) : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩,
   ⟨fun a => if a = ⟨1⟩ then [canUpgrade] else [], fun _ => [], fun _ => none⟩, s⟩

/-- The signed handshake metadata (the root scope `SetParameter` treats as immutable after genesis)
and the runtime governance policies are replaced by the data model of an executor upgrade, without
`SetParameter`'s validation. -/
theorem upgrade_parameter_counterexample : ∃ w', (upgrade exEnv noPrefix ⟨1⟩ 5).run (exWorld exState) = .ok ((), w') ∧
    exState.custom "consensus_handshake_meta" = some 1 ∧ w'.fam.custom "consensus_handshake_meta" = some 99 ∧
    exState.custom "runtime_emergency_panel_v1" = some 2 ∧ w'.fam.custom "runtime_emergency_panel_v1" = some 98 ∧
    exState.custom "runtime_upgrade_policy_v1" = some 3 ∧ w'.fam.custom "runtime_upgrade_policy_v1" = some 97 := by
  refine ⟨_, (upgrade_ok ..).2 ⟨_, ⟨by decide, rfl, rfl, rfl, rfl, ?_⟩, rfl⟩, by decide, by decide, by decide,
    by decide, by decide, by decide⟩
  intro x hx; cases hx; decide

/-- Any account can hold a registered obligation, and one live row refuses every upgrade. -/
theorem upgrade_blocked_counterexample (e : Env) (pre : String → Bool) (a : AccountId) (raw : Nat) (w : World State)
    (expires : Nat) (row : (expires, true) ∈ w.fam.registered) (lives : w.fam.nowMs < expires) (w' : World State) :
    (upgrade e pre a raw).run w ≠ .ok ((), w') := by
  intro h
  have i := upgrade_idle h
  have : live w.fam = true := by
    simp only [live, Bool.or_eq_true, List.any_eq_true, Bool.and_eq_true, decide_eq_true_eq]
    exact Or.inr ⟨_, row, rfl, lives⟩
  rw [this] at i; cases i

end Examples

isi "iroha.upgrade" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Upgrade {",
    "crates/iroha_core/src/executor.rs::pub fn migrate(",
    "crates/iroha_core/src/state.rs::pub fn apply_executor_data_model(",
    "crates/iroha_core/src/state.rs::fn prepare_parameters_from_executor(",
    "crates/iroha_core/src/state.rs::pub(crate) fn is_consensus_owned_custom_parameter(",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const PRIVATE_SWAP: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const SCCP: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const SCCP_TESTNETS: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const SORAFS_RELIABILITY: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const CITIZEN_REFERENDA: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const SCCP_CITIZEN_REFERENDA: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const SCCP_TESTNETS_CITIZEN_REFERENDA: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const SCCP_TESTNETS_PRIVATE_PAYMENTS: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const SCCP_TESTNETS_PRIVATE_PAYMENTS_POLLS_TOKENS: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const SCCP_TESTNETS_PRIVATE_PAYMENTS_MLDSA_POLLS_TOKENS: Recipe",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const SCCP_TOKEN_REGISTRATION: Addition",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const NPOS_ELECTION: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const STAKING_COMMISSION: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const AXT_SOURCE_RECEIPTS: Recipe",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::pub const LOCAL_TIME_IRONWOOD_PARAMETER:",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const LOCAL_TIME_IRONWOOD: Recipe",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const NPOS_ELECTION: Addition",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const STAKING_COMMISSION: Addition",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const RUNTIME_LIFECYCLE: Addition",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const NATIVE_AMX_CAPTURE: Addition",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::const RECIPES",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::pub(crate) fn names_global_foundation(",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::fn validate_foundation_ownership(",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::fn build_local_time_ironwood(",
    "crates/iroha_core/src/runtime/catalog/global_foundation.rs::pub(super) fn compile_global_foundations(",
    "crates/iroha_core/src/runtime/lifecycle_activation.rs::pub(crate) fn owns_global_foundation(",
    "crates/iroha_core/src/runtime/lifecycle_activation.rs::fn globally_founded(",
    "crates/iroha_core/src/runtime/lifecycle_activation.rs::fn originally_published("]
  model := upgrade
  characterization := [upgrade_ok]
  effects := [upgrade_within]
  authority := [upgrade_authority]
  invariant := [upgrade_no_escalation, upgrade_keeps_owned, upgrade_keeps_sccp_operator,
    upgrade_keeps_trigger_registrars, upgrade_idle]
  property := [upgrade_parameter_counterexample, upgrade_blocked_counterexample]

end Iroha.Isi.Runtime.Upgrade
