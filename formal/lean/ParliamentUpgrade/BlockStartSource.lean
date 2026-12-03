import ParliamentUpgrade.ActivationRust

/-! Generated from the State block-start entry points and world-transition call. -/
-- Rust: crates/iroha_core/src/state.rs::self.block_with_pristine_stage(curr_block, |block| {
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn block_with_pristine_stage<
-- Rust: crates/iroha_core/src/state.rs::fn block_with_owned_start_stages<
-- Rust: crates/iroha_core/src/state.rs::fn block_with_owned_start_stages_with_carrier<
-- Rust: crates/iroha_core/src/state.rs::fn apply_block_start_world_transitions<
-- Rust: crates/iroha_core/src/state/state_block_construction.rs::pub(super) fn construct_acquired_block<
-- Rust: crates/iroha_core/src/state/recorded_carrier_scope.rs::pub(crate) fn block_with_recorded_pristine_carrier_stage<
-- Rust: crates/iroha_data_model/src/block/header.rs::pub const fn creation_time(
-- Rust: crates/iroha_data_model/src/block/mod.rs::pub fn header(&self) -> BlockHeader
-- Rust: crates/iroha_model_base/src/peer.rs::pub fn public_key(
-- Rust: crates/iroha_core/src/state/block_hashes_admission.rs::pub enum StateBlockStartError<

namespace ParliamentUpgrade.BlockStart
open Iroha.Isi.Runtime.ChangeSets (Attestation)

def millis (n : Nat) : Nat := if n < 2^64 then n else 2^64 - 1

/-- Height is read after due public-lane activation. Time and topology are read
at the world-transition call. A peer identifier projects to its stored public key. -/
def block (height createdMs : UInt64) (peers : List P) (key : P → Nat)
    (digest : List Nat → Option Nat) (verify : Attestation → Bool) : Upgrade.Block :=
  let committee := peers.map key
  ⟨height.toNat, millis createdMs.toNat, committee, digest committee, verify⟩

/-- Explicit observations of the preceding State phases and the transaction after
activation. The prefix includes acquisition, pristine work, the Parliament pass
and confidential transitions. Its returned height, time, peers and World denote
the values read at their actual sites. The suffix includes containment expiry,
migrations, remaining World work, locks, oracle and privacy work and after-start. -/
structure Inputs (P W : Type) where
  height : UInt64
  createdMs : UInt64
  peers : List P
  world : W

inductive Error (S E : Type) where
  | storage (original : S)
  | other (reason : E)
  deriving DecidableEq

def run (before : Except (Error S E) (Inputs P W)) (key : P → Nat) (digest : List Nat → Option Nat)
    (verify : Attestation → Bool) (activate : Upgrade.Block → W → Except S W)
    (after : W → Except (Error S E) R) : Except (Error S E) R := do
  let input ← before
  let b := block input.height input.createdMs input.peers key digest verify
  let staged ← (activate b input.world).mapError Error.storage
  after staged

end ParliamentUpgrade.BlockStart
