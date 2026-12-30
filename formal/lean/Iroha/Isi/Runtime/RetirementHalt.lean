import Iroha.Isi.Runtime.RetirementReach

/-! Registering new work over a retired implementation stops block production.

Implementation 21 answers wire 200 and was disabled by governance, with its binding kept. Nothing
needs it, so anyone retires it. Implementation 11 answers the unrestricted wire 100 and declares
that it may invoke interface 20 (wire 200). Any account then registers an obligation whose terminal
effect is wire 100: only the terminal definitions are checked for restrictions, and the captured
closure contains 21. The next block start finds a required definition with a retirement receipt and
refuses the block. -/

namespace Iroha.Isi.Runtime.Obligation

section Example

def haltEnv : Env :=
  { fuel := 40, named := fun _ => false, contractWire := 0, lifecycleAbi := 0,
    subjectOf := fun _ => ⟨0⟩, maxDefinitions := 100, retained := fun _ _ _ => true }

def haltDefs (d : Nat) : Option Def :=
  if d < 3 then some ⟨.other, []⟩
  else if d = 10 then some ⟨.interface 100, []⟩
  else if d = 11 then some ⟨.implementation true, [10, 20]⟩
  else if d = 20 then some ⟨.interface 200, []⟩
  else if d = 21 then some ⟨.implementation true, [20]⟩
  else none

def haltIds : List Nat := [0, 1, 2, 10, 11, 20, 21]

def haltSelection : Selection :=
  ⟨0, 1, 2, [], [10, 11, 20, 21], [⟨100, 10, 11⟩, ⟨200, 20, 21⟩], [(21, ⟨.disabled, 5⟩)]⟩

def haltRow (d : Nat) : Option Row :=
  if d = 21 then some ⟨2, some 4, some 5, none⟩
  else if haltIds.contains d then some ⟨2, some 100, none, none⟩ else none

def haltState : State :=
  { height := 100, nowMs := 1000, canonical := haltSelection, executing := haltSelection,
    defs := haltDefs, records := fun _ => none, lifecycles := fun _ => none, instances := fun _ => none,
    subjects := fun _ => none, pendingHook := fun _ => false, manifests := fun _ => none,
    retirementService := true, retirementStorage := true, rows := haltRow, custody := some [],
    floors := [(50, 900)] }

/-- No account holds any permission or role. -/
def haltWorld (s : State) : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩, ⟨fun _ => [], fun _ => [], fun _ => none⟩, s⟩

def haltRequest : Request := ⟨none, .escrow, 2000, [⟨some 100, false, false, 1⟩]⟩
def anyone : AccountId := ⟨7⟩

def retiredState : State := retireAfter 21 haltState
def registeredState : State := registerAfter haltEnv anyone haltRequest (haltWorld retiredState)

theorem halt_retire : (retire haltEnv haltIds [anyone] anyone 21).run (haltWorld haltState) =
    .ok ((), haltWorld retiredState) := by
  rw [retire, update_ok]
  exact ⟨by decide, rfl⟩

theorem halt_register : (register haltEnv anyone haltRequest).run (haltWorld retiredState) =
    .ok ((), haltWorld registeredState) := by
  rw [register, update_ok]
  exact ⟨by decide, rfl⟩

/-- Two permissionless instructions, and no block can start any more while the registration lives. -/
theorem retire_halt_counterexample :
    (retire haltEnv haltIds [anyone] anyone 21).run (haltWorld haltState) = .ok ((), haltWorld retiredState) ∧
    blockStart haltEnv [anyone] { retiredState with height := 101, nowMs := 1001 } = true ∧
    (register haltEnv anyone haltRequest).run (haltWorld retiredState) = .ok ((), haltWorld registeredState) ∧
    blockStart haltEnv [anyone] { registeredState with height := 101, nowMs := 1001 } = false ∧
    blockStart haltEnv [anyone] { registeredState with height := 102, nowMs := 1999 } = false :=
  ⟨halt_retire, by decide, halt_register, by decide, by decide⟩

theorem register_halt_counterexample :
    (∀ g ∈ captureGuards haltEnv haltDefs haltSelection [100] 100, g.1 = true) ∧
    (register haltEnv anyone haltRequest).run (haltWorld retiredState) = .ok ((), haltWorld registeredState) ∧
    (∃ r q, retiredState.rows 21 = some r ∧ r.receipt = some q) ∧
    blockStart haltEnv [anyone] { registeredState with height := 101, nowMs := 1001 } = false :=
  ⟨by decide, halt_register, ⟨_, _, rfl, rfl⟩, by decide⟩

/-- Governance excluded identity 30 on a root that never published it: a history row, no descriptor. -/
def identityState : State :=
  { haltState with rows := fun d => if d = 30 then some ⟨2, none, some 5, none⟩ else haltRow d }

/-- Anyone finalizes that exclusion. The receipt names no needed height, and the root still holds
no descriptor of the excluded code. -/
theorem retire_unpublished_witness :
    haltDefs 30 = none ∧
    (retire haltEnv (30 :: haltIds) [anyone] anyone 30).run (haltWorld identityState) =
      .ok ((), haltWorld (retireAfter 30 identityState)) ∧
    ((retireAfter 30 identityState).rows 30).any
      (fun r => r.receipt.any (fun q => q.lastRequired.isNone && q.excludedAt == 100)) = true := by
  refine ⟨by decide, ?_, by decide⟩
  rw [retire, update_ok]
  exact ⟨by decide, rfl⟩

/-- Without a governed exclusion an unpublished identity has no row, and finalization is refused. -/
theorem retire_unpublished_needs_exclusion :
    haltState.rows 31 = none ∧
    ∀ w', (retire haltEnv haltIds [anyone] anyone 31).run (haltWorld haltState) ≠ .ok ((), w') := by
  refine ⟨by decide, fun w' h => ?_⟩
  obtain ⟨r, _, hr, _⟩ := retire_authority h
  rw [show (haltWorld haltState).fam.rows 31 = none from by decide] at hr
  cases hr

end Example

isi "iroha.runtime.retirement.finalize.v1" where
  rust := ["crates/iroha_core/src/runtime/retirement/producer.rs::impl Execute for RetireRuntimeDefinitionV1 {",
    "crates/iroha_core/src/runtime/retirement/producer.rs::fn selected_needed(",
    "crates/iroha_core/src/runtime/retirement/producer.rs::pub(crate) fn validate_persistence(",
    "crates/iroha_core/src/runtime/retirement/producer.rs::pub(crate) fn record_block(",
    "crates/iroha_core/src/runtime/native_amx_capture.rs::pub(super) fn retirement_pins(",
    "crates/iroha_core/src/runtime/native_amx_capture.rs::fn validate_owners(",
    "crates/iroha_core/src/runtime/obligations.rs::pub(crate) fn required_definitions(",
    "crates/iroha_data_model/src/runtime/obligation.rs::pub fn closure(",
    "crates/iroha_data_model/src/runtime/obligation.rs::fn walk_dependencies<"]
  model := retire
  characterization := [retire_ok]
  effects := [retire_within]
  authority := [retire_authority, retire_permissionless]
  invariant := [retire_receipt, retire_retires, retire_keeps_retired, missing_custody_refuses]
  property := [retire_halt_counterexample, retire_unpublished_witness, retire_unpublished_needs_exclusion]

isi "iroha.runtime.obligation.register.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/runtime_obligation.rs::impl Execute for RegisterRuntimeObligationV1 {",
    "crates/iroha_core/src/runtime/obligations/registry.rs::pub(crate) fn register(",
    "crates/iroha_core/src/runtime/obligations/registry.rs::fn contract_owner(",
    "crates/iroha_data_model/src/runtime/obligation.rs::pub fn check_registration(",
    "crates/iroha_data_model/src/runtime/obligation.rs::pub fn terminal_effects(",
    "crates/iroha_data_model/src/runtime/obligation.rs::pub fn capture(",
    "crates/iroha_data_model/src/runtime/obligation.rs::fn capture_roots<",
    "crates/iroha_core/src/smartcontracts/ivm/host_profile.rs::pub(crate) fn ensure_new_capture(",
    "crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn fetch_contract_lifecycle_binding"]
  model := register
  characterization := [register_ok]
  effects := [register_within]
  authority := [register_authority]
  invariant := [register_sound, register_unperformed]
  property := [register_bounds, register_halt_counterexample]

isi "iroha.runtime.obligation.complete.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/runtime_obligation.rs::impl Execute for CompleteRuntimeObligationV1 {",
    "crates/iroha_core/src/runtime/obligations/registry.rs::pub(crate) fn complete(",
    "crates/iroha_core/src/runtime/obligations/registry.rs::fn contract_owner("]
  model := complete
  characterization := [complete_ok]
  effects := [complete_within]
  authority := [complete_authority]
  invariant := [complete_once, complete_sound]

isi "iroha.runtime.obligation.contract.register.v1" / "Native" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/runtime_obligation.rs::impl Execute for iroha_data_model::isi::runtime_obligation::RegisterContractRuntimeObligationV1 {"]
  model := registerContractNative
  refusal := [native_refused]
  effects := [native_within]

isi "iroha.runtime.obligation.contract.register.v1" / "AuthenticatedFrame" where
  rust := ["crates/iroha_core/src/runtime/obligations/registry.rs::pub(crate) fn register_contract(",
    "crates/iroha_core/src/executor.rs::return crate::runtime::obligations::registry::register_contract(",
    "crates/iroha_core/src/runtime/obligations/registry.rs::fn contract_owner("]
  model := registerContract
  characterization := [registerContract_ok]
  effects := [registerContract_within]
  authority := [registerContract_authority, registerContract_needs_frame]
  invariant := [registerContract_sound]

end Iroha.Isi.Runtime.Obligation
