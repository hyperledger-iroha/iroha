import ParliamentUpgrade.ActivationRust

/-! Generated from the State block-start entry points and world-transition call. -/
-- Rust: crates/iroha_core/src/state.rs::self.block_with_pristine_stage(curr_block, |block| {
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn block_with_pristine_stage<
-- Rust: crates/iroha_core/src/state.rs::fn block_with_owned_start_stages<
-- Rust: crates/iroha_core/src/state.rs::fn block_with_owned_start_stages_with_carrier<
-- Rust: crates/iroha_core/src/state.rs::fn apply_block_start_world_transitions<
-- Rust: crates/iroha_core/src/state.rs::pub fn block_height(&self) -> u64
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub(crate) fn activation_committee(
-- Rust: crates/iroha_core/src/state/state_block_construction.rs::pub(super) fn construct_acquired_block<
-- Rust: crates/iroha_core/src/state/recorded_carrier_scope.rs::pub(crate) fn block_with_recorded_pristine_carrier_stage<
-- Rust: crates/iroha_data_model/src/block/header.rs::pub const fn creation_time(
-- Rust: crates/iroha_data_model/src/block/mod.rs::pub fn header(&self) -> BlockHeader
-- Rust: crates/iroha_model_base/src/peer.rs::pub fn public_key(
-- Rust: crates/iroha_core/src/state/block_hashes_admission.rs::pub enum StateBlockStartError<

namespace ParliamentUpgrade.BlockStart
open Iroha.Isi.Runtime.ChangeSets (Attestation Record)

def millis (n : Nat) : Nat := if n < 2^64 then n else 2^64 - 1

/-- Height is read after due public-lane activation. The validated Ready slot
supplies peers in canonical order. Each peer projects to its stored public key. -/
def block (height createdMs : UInt64) (peers : List P) (key : P → Nat)
    (verify : Attestation → Bool) : Upgrade.Block :=
  ⟨height.toNat, millis createdMs.toNat, peers.map key, verify⟩

/-- Explicit observations of the preceding State phases and the transaction after
activation. The prefix includes acquisition, pristine work, the Parliament pass
and confidential transitions. The rows and the partial Ready-slot lookup observe
the same World transaction. The suffix includes containment expiry,
migrations, remaining World work, locks, oracle and privacy work and after-start. -/
structure Inputs (P W E : Type) where
  height : UInt64
  createdMs : UInt64
  rows : List Record
  committeeAt : UInt64 → Except E (List P)
  world : W

/-- Expired rows still lapse in activate_due. Only rows in a valid window can be ready. -/
def needsCommittee (rows : List Record) (height : UInt64) : Bool :=
  rows.any fun r => r.status == .scheduled && ActivationRust.inWindow r height.toNat

def activationPeers (input : Inputs P W E) : Except E (List P) :=
  if needsCommittee input.rows input.height then input.committeeAt input.height else .ok []

inductive Error (S E : Type) where
  | storage (original : S)
  | other (reason : E)
  deriving DecidableEq

def run (before : Except (Error S E) (Inputs P W E)) (key : P → Nat)
    (verify : Attestation → Bool) (activate : Upgrade.Block → W → Except S W)
    (after : W → Except (Error S E) R) : Except (Error S E) R := do
  let input ← before
  let peers ← (activationPeers input).mapError Error.other
  let b := block input.height input.createdMs peers key verify
  let staged ← (activate b input.world).mapError Error.storage
  after staged

end ParliamentUpgrade.BlockStart
