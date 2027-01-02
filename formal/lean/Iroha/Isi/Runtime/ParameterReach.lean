import Iroha.Isi.Runtime.ParameterCustom

/-! Parameter histories after genesis: the clock policy, the chain parameters and the governance clock
stay mutually coherent, heaps stay inside the ABI window, and the genesis constants never move. -/

namespace Iroha.Isi.Runtime.Parameters

inductive Step (e : Env) (dflt : Clock) : World State → World State → Prop
  | sumeragi {w w' a k v} : (setSumeragi e dflt a k v).run w = .ok ((), w') → Step e dflt w w'
  | block {w w' a p} : (setBlock e a p).run w = .ok ((), w') → Step e dflt w w'
  | transaction {w w' a k v} : (setTransaction e a k v).run w = .ok ((), w') → Step e dflt w w'
  | contract {w w' a k v} : (setContract e a k v).run w = .ok ((), w') → Step e dflt w w'
  | executor {w w' a k v} : (setExecutor e a k v).run w = .ok ((), w') → Step e dflt w w'
  | custom {w w' a id p} : (setCustom e a id p).run w = .ok ((), w') → Step e dflt w w'
  /-- A later block: the height grows and only block-local observations change. -/
  | next {w : World State} {h us pt tt fs} : w.fam.height ≤ h → Step e dflt w { w with fam := { w.fam with
      height := h, uploads := us, pipelineTriggers := pt, timeTriggers := tt, feeScope := fs, candidate := none, authenticatedGlobalInput := false } }

/-- Coherence of one post-genesis parameter state. -/
structure Sound (e : Env) (dflt : Clock) (s : State) : Prop where
  later : 2 ≤ s.height
  clock : clockPolicy s.sumeragi.dueLag s.sumeragi.drift s.sumeragi.cadence = true
  chain : chainOk s.sumeragi = true
  governance : ∃ c, committedClock e dflt s = some c ∧ clockOk c s.sumeragi.drift s.sumeragi.cadence = true
  heap : s.contract .memory ≤ heapMax ∧ s.executor .memory ≤ heapMax

theorem committedClock_congr {e : Env} {dflt : Clock} {s t : State} (h : t.custom clockId = s.custom clockId) :
    committedClock e dflt t = committedClock e dflt s := by
  unfold committedClock
  have h' : t.custom "governance_clock_v1" = s.custom "governance_clock_v1" := h
  rw [h']

theorem sumeragi_sound {e dflt a k v} {w w' : World State} (sd : Sound e dflt w.fam)
    (h : (setSumeragi e dflt a k v).run w = .ok ((), w')) : Sound e dflt w'.fam := by
  have hg : w.fam.height ≠ 1 := by have := sd.later; omega
  obtain ⟨c1, c2, _, c4, _⟩ := setSumeragi_sound hg h
  obtain ⟨_, g, rfl⟩ := (setSumeragi_ok ..).1 h
  refine ⟨sd.later, c1, c2, ?_, sd.heap⟩
  obtain ⟨c, hc, ok⟩ := sd.governance
  refine ⟨c, hc, ?_⟩
  by_cases hk : k = .drift
  · subst hk
    have := g ((committedClock e dflt w.fam).any (fun x => clockOk x v w.fam.sumeragi.cadence), .policy)
      (by simp [sumeragiGuards])
    simpa [hc] using this
  · have : (withSumeragi w.fam k v).sumeragi.drift = w.fam.sumeragi.drift := by cases k <;> first | rfl | exact absurd rfl hk
    rw [this, c4]; exact ok

theorem block_sound {e dflt a p} {w w' : World State} (sd : Sound e dflt w.fam)
    (h : (setBlock e a p).run w = .ok ((), w')) : Sound e dflt w'.fam := by
  obtain ⟨_, _, rfl⟩ := (setBlock_ok ..).1 h
  cases p <;> exact ⟨sd.later, sd.clock, sd.chain, sd.governance, sd.heap⟩

theorem transaction_sound {e dflt a k v} {w w' : World State} (sd : Sound e dflt w.fam)
    (h : (setTransaction e a k v).run w = .ok ((), w')) : Sound e dflt w'.fam := by
  obtain ⟨_, _, rfl⟩ := (setTransaction_ok ..).1 h
  exact ⟨sd.later, sd.clock, sd.chain, sd.governance, sd.heap⟩

theorem contract_sound {e dflt a k v} {w w' : World State} (sd : Sound e dflt w.fam)
    (h : (setContract e a k v).run w = .ok ((), w')) : Sound e dflt w'.fam := by
  have m := setContract_heap sd.heap.1 h
  obtain ⟨_, _, _, rfl⟩ := (setContract_ok ..).1 h
  exact ⟨sd.later, sd.clock, sd.chain, sd.governance, m, sd.heap.2⟩

theorem executor_sound {e dflt a k v} {w w' : World State} (sd : Sound e dflt w.fam)
    (h : (setExecutor e a k v).run w = .ok ((), w')) : Sound e dflt w'.fam := by
  have m := setExecutor_heap sd.heap.2 h
  obtain ⟨_, _, _, rfl⟩ := (setExecutor_ok ..).1 h
  exact ⟨sd.later, sd.clock, sd.chain, sd.governance, sd.heap.1, m⟩

theorem custom_sound {e dflt a id p} {w w' : World State} (sd : Sound e dflt w.fam)
    (h : (setCustom e a id p).run w = .ok ((), w')) : Sound e dflt w'.fam := by
  have hg : w.fam.height ≠ 1 := by have := sd.later; omega
  have hs := (setCustom_handshake hg h).2.2
  obtain ⟨_, g, _, rfl⟩ := (setCustom_ok ..).1 h
  refine ⟨sd.later, by rw [hs]; exact sd.clock, by rw [hs]; exact sd.chain, ?_, sd.heap⟩
  rw [hs]
  by_cases hc : id = clockId
  · subst hc
    have := g ((e.clock p).any (fun c => clockOk c w.fam.sumeragi.drift w.fam.sumeragi.cadence), .policy)
      (by simp [classGuards, clockGuards])
    rw [Option.any_eq_true] at this
    obtain ⟨c, h1, h2⟩ := this
    refine ⟨c, ?_, h2⟩
    have st : stored e clockId p w.fam = p := by simp [stored, clockId, settlementId]
    have : (withCustom e clockId p w.fam).custom "governance_clock_v1" = some p := by
      show put w.fam.custom clockId (some (stored e clockId p w.fam)) clockId = some p
      rw [put_self, st]
    unfold committedClock
    rw [this]; exact h1
  · obtain ⟨c, h1, h2⟩ := sd.governance
    have hc' : clockId ≠ id := fun q => hc q.symm
    exact ⟨c, by rw [committedClock_congr (s := w.fam) (by simp [withCustom, put_ne hc'])]; exact h1, h2⟩

theorem step_sound {e dflt} {w w' : World State} (sd : Sound e dflt w.fam) (st : Step e dflt w w') :
    Sound e dflt w'.fam := by
  cases st with
  | sumeragi h => exact sumeragi_sound sd h
  | block h => exact block_sound sd h
  | transaction h => exact transaction_sound sd h
  | contract h => exact contract_sound sd h
  | executor h => exact executor_sound sd h
  | custom h => exact custom_sound sd h
  | next hh => exact ⟨Nat.le_trans sd.later hh, sd.clock, sd.chain, sd.governance, sd.heap⟩

theorem reach_sound {e dflt} {w w' : World State} (h : Reach (Step e dflt) w w') (sd : Sound e dflt w.fam) :
    Sound e dflt w'.fam := h.invariant (P := fun w => Sound e dflt w.fam) step_sound sd

/-- The gates that read a strict policy never meet a malformed one in a reachable state. -/
theorem reach_policies_readable {e dflt} {w w' : World State} (h : Reach (Step e dflt) w w')
    (readable : PoliciesReadable e w.fam) : PoliciesReadable e w'.fam := by
  refine h.invariant (P := fun w => PoliciesReadable e w.fam) ?_ readable
  intro v v' before step
  cases step with
  | sumeragi h => obtain ⟨_, _, rfl⟩ := (setSumeragi_ok ..).1 h; exact before
  | block h => rename_i p; obtain ⟨_, _, rfl⟩ := (setBlock_ok ..).1 h; cases p <;> exact before
  | transaction h => obtain ⟨_, _, rfl⟩ := (setTransaction_ok ..).1 h; exact before
  | contract h => obtain ⟨_, _, _, rfl⟩ := (setContract_ok ..).1 h; exact before
  | executor h => obtain ⟨_, _, _, rfl⟩ := (setExecutor_ok ..).1 h; exact before
  | custom h => exact setCustom_policies_readable before h
  | next _ => exact before

/-- After genesis no custom parameter installs the trigger registration list or takes it away. -/
theorem setCustom_registrars_kept {e a id p} {w w' : World State} (later : 2 ≤ w.fam.height)
    (h : (setCustom e a id p).run w = .ok ((), w')) : w'.fam.height = w.fam.height ∧
      (committedRegistrars e w'.fam = .absent ↔ committedRegistrars e w.fam = .absent) := by
  constructor
  · obtain ⟨_, _, _, rfl⟩ := (setCustom_ok ..).1 h; rfl
  · by_cases same : id = registrarsId
    · subst same
      obtain ⟨slot, l, now, _⟩ := setCustom_registrars h
      have was : committedRegistrars e w.fam ≠ .absent := slot.resolve_left (by omega)
      simp [now, was]
    · rw [setCustom_registrars_other same h]

/-- After genesis a network without the trigger registration list never gets one, and a network with the
list never loses it. Only an account with `CanSetParameters` replaces its value. -/
theorem reach_registrars {e dflt} {w w' : World State} (h : Reach (Step e dflt) w w') (later : 2 ≤ w.fam.height) :
    committedRegistrars e w'.fam = .absent ↔ committedRegistrars e w.fam = .absent := by
  have keep : 2 ≤ w'.fam.height ∧
      (committedRegistrars e w'.fam = .absent ↔ committedRegistrars e w.fam = .absent) := by
    refine h.invariant (P := fun v => 2 ≤ v.fam.height ∧
      (committedRegistrars e v.fam = .absent ↔ committedRegistrars e w.fam = .absent)) ?_ ⟨later, Iff.rfl⟩
    intro v v' before step
    cases step with
    | sumeragi h => obtain ⟨_, _, rfl⟩ := (setSumeragi_ok ..).1 h; exact before
    | block h => rename_i p; obtain ⟨_, _, rfl⟩ := (setBlock_ok ..).1 h; cases p <;> exact before
    | transaction h => obtain ⟨_, _, rfl⟩ := (setTransaction_ok ..).1 h; exact before
    | contract h => obtain ⟨_, _, _, rfl⟩ := (setContract_ok ..).1 h; exact before
    | executor h => obtain ⟨_, _, _, rfl⟩ := (setExecutor_ok ..).1 h; exact before
    | custom h =>
      obtain ⟨height, list⟩ := setCustom_registrars_kept before.1 h
      exact ⟨height ▸ before.1, list.trans before.2⟩
    | next hh => exact ⟨Nat.le_trans before.1 hh, before.2⟩
  exact keep.2

isi "iroha.set_parameter" / "Sumeragi" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/sumeragi/schedule.rs::pub fn validate_parameter_change(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/keepalive.rs::pub(crate) fn checked_clock_parameters(",
    "crates/iroha_data_model/src/parameter/system.rs::pub fn validate_due_work_clock_policy(",
    "crates/iroha_sumeragi/src/pacemaker.rs::pub fn validate_chain(",
    "crates/iroha_core/src/governance/parliament_anonymous/schedule/latency.rs::pub(crate) fn preserve_sccp_service(",
    "crates/iroha_core/src/governance/parliament_anonymous/schedule/latency.rs::fn check_continuity(",
    "crates/iroha_core/src/state/parameter_publication.rs::fn prepare_parameter_change_with_events(",
    "crates/iroha_core/src/state/parameter_publication.rs::pub(crate) fn install_parameter_change("]
  model := setSumeragi
  characterization := [setSumeragi_ok]
  effects := [setSumeragi_within]
  authority := [setSumeragi_authority]
  invariant := [setSumeragi_sound, sumeragi_sound, setSumeragi_service]
  property := [setSumeragi_layout_counterexample]

isi "iroha.set_parameter" / "Block" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/state/output_capacity.rs::pub(crate) fn validate_execution_output_parameter("]
  model := setBlock
  characterization := [setBlock_ok]
  effects := [setBlock_within]
  authority := [setBlock_authority]
  invariant := [setBlock_fixed, block_sound]

isi "iroha.set_parameter" / "Transaction" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {"]
  model := setTransaction
  characterization := [setTransaction_ok]
  effects := [setTransaction_within]
  authority := [setTransaction_authority]
  invariant := [setTransaction_frame, transaction_sound]

isi "iroha.set_parameter" / "SmartContract" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/smartcontracts/isi/world/parameter_validation.rs::pub(super) fn validate_ivm_heap_parameter("]
  model := setContract
  characterization := [setContract_ok]
  effects := [setContract_within]
  authority := [setContract_authority]
  invariant := [setContract_heap, contract_sound]

isi "iroha.set_parameter" / "Executor" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/smartcontracts/isi/world/parameter_validation.rs::pub(super) fn validate_ivm_heap_parameter("]
  model := setExecutor
  characterization := [setExecutor_ok]
  effects := [setExecutor_within]
  authority := [setExecutor_authority]
  invariant := [setExecutor_heap, executor_sound]

isi "iroha.set_parameter" / "Custom" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/state/parliament_candidate_testing.rs::pub(crate) fn consume_parliament_candidate_testing_parameter(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::pub(crate) fn admit_test_network_operator(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::pub(crate) fn admit_parameter(",
    "crates/iroha_data_model/src/parameter/trigger_registration.rs::pub fn registrars(",
    "crates/iroha_core/src/state/network_policy_routes.rs::pub(crate) fn for_transaction(",
    "crates/iroha_data_model/src/parameter/sccp_operator.rs::pub fn account_id(",
    "crates/iroha_data_model/src/account/address.rs::pub(crate) fn parse_precharged_i105(",
    "crates/iroha_core/src/smartcontracts/isi/world/parameter_validation.rs::pub(super) fn prepare_private_settlement_parameter(",
    "crates/iroha_core/src/smartcontracts/isi/world/parameter_validation.rs::pub(super) fn validate_protected_contract_namespaces_parameter(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn decode_protected_contract_namespaces(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub fn validate_protected_contract_namespaces(",
    "crates/iroha_core/src/runtime/checkpoint.rs::pub(crate) fn admit_parameter(",
    "crates/iroha_core/src/runtime/committed_policy.rs::pub(crate) fn admit_parameter(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_pending_contract_uploads_against_cap(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_alias_dataspace_bootstrap_grant(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_hijiri_parameters(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_da_ingest_admission_policy(",
    "crates/iroha_core/src/governance/parliament_anonymous/schedule/latency.rs::pub(crate) fn preserve_sccp_service(",
    "crates/iroha_core/src/governance/parliament_anonymous/schedule/latency.rs::fn check_continuity(",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn voting_upgrade(",
    "crates/iroha_data_model/src/block/header.rs::pub const fn is_genesis(",
    "crates/iroha_data_model/src/sumeragi_finality/genesis/xmss.rs::pub const XMSS_PARAMETER_ID_V1:",
    "crates/iroha_data_model/src/sumeragi_finality/genesis/xmss.rs::const WIDTH:",
    "crates/iroha_data_model/src/sumeragi_finality/genesis/xmss.rs::const MAX_SEATS:",
    "crates/iroha_data_model/src/sumeragi_finality/genesis/xmss.rs::fn validate(",
    "crates/iroha_data_model/src/sumeragi_finality/genesis/xmss.rs::pub fn decode_xmss_parameter_v1(",
    "crates/iroha_data_model/src/sumeragi/epoch/voting_upgrade.rs::pub fn from_custom_parameter(",
    "crates/iroha_data_model/src/sumeragi/epoch/voting_upgrade.rs::fn validate(&self)",
    "crates/iroha_data_model/src/sumeragi/epoch/voting_upgrade.rs::pub fn validate_publication(",
    "crates/iroha_core/src/state/parameter_publication.rs::fn prepare_parameter_change_with_events(",
    "crates/iroha_core/src/state/parameter_publication.rs::fn refuse_privacy_pool_reserves(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn backs_privacy_pool(",
    "crates/iroha_core/src/state/asset_uid_enrollment.rs::pub fn require_active_beneficial_with_owner("]
  model := setCustom
  characterization := [setCustom_ok]
  effects := [setCustom_within]
  authority := [setCustom_authority]
  invariant := [custom_sound, setCustom_handshake, setCustom_npos, setCustom_reserved, setCustom_operator_once,
    setCustom_fees_preserve_identity, setCustom_xmss_genesis, setCustom_pq_genesis,
    setCustom_voting_order, setCustom_service, setCustom_policy, setCustom_policies_readable,
    setCustom_staking_custody, setCustom_pool_reserves, setCustom_registrars, setCustom_registrars_other,
    setCustom_registrars_kept]

end Iroha.Isi.Runtime.Parameters
