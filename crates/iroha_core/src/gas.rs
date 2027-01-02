//! Deterministic gas metering for native ISI execution.
//!
//! This module provides a minimal, stable cost model for native instructions,
//! including `Executable::Instructions` and explicit instruction items inside
//! `Executable::Batch`. It assigns a base cost per instruction family and adds
//! small dynamic components for payload sizes (e.g., JSON values).
//!
//! Goals
//! - Deterministic across peers and hardware.
//! - Independent of WSV contents (only instruction payloads are considered),
//!   with one named exception outside the per-instruction schedule: the
//!   controller record a transaction writes for its single-key authority at the
//!   start of execution, which depends on whether the authority has a record
//!   (`specs/account_id_commitment.md` section 7.1, write 3), and the records
//!   `AddSignatory`, `RemoveSignatory`, `SetAccountQuorum` and
//!   `FinalizeAccountRecovery` compute from State (write 4, open item 21).
//!   Both are transaction-level executor charges priced by
//!   `account_controller_record_gas`.
//! - Conservative but simple to reason about.
//!
//! Non-goals
//! - Perfect proportionality to runtime wall-clock. Costs are calibrated to be
//!   monotonic with payload sizes and relative complexity.
use crate::zk::VerificationRefusal;
use crate::zk::verification_attempt::{codec_attempt, completed_result};
use iroha_config::parameters::actual::ConfidentialGas as ActualConfidentialGas;
use iroha_data_model::{
    account::AccountController, isi as dm_isi, isi::InstructionBox, proof::ProofAttachment,
    zk::OpenVerifyEnvelope,
};
use ivm::gas::native::{
    BASE_BURN, BASE_CUSTOM, BASE_GRANT, BASE_MINT, BASE_REGISTER, BASE_REGISTER_SMART_CONTRACT,
    BASE_REVOKE, BASE_SET_KV, BASE_UNREGISTER, KAIGI_RECORD_READ_ESCROW,
    OWNERSHIP_TRANSFER_SURCHARGE, PEER_REGISTRATION_SURCHARGE, PER_BYTE_JSON,
    TRIGGER_REGISTRATION_SURCHARGE,
};
use norito::{
    codec::{Decode as _, Encode as _},
    decode_canonical,
};
use std::borrow::Borrow;
/// Per-instruction family base costs.
/// Chosen to be small compared to the default per-block gas limit.
// Tuned to target a simple fee envelope:
// - Typical SetKeyValue with small JSON: ~128 gas.
// - Ordinary Register/Unregister variants: ~200/150 gas; account/domain lifecycle
//   variants add bounded state-validation escrows where required.
// - Transfer/Mint/Burn: ~180/150/150 gas.
/// Fixed native charge for one asset or NFT transfer, also quoted before VM host dispatch.
pub(crate) const BASE_TRANSFER: u64 = ivm::gas::NATIVE_TRANSFER_GAS;
const BASE_REMOVE_KV: u64 = 48;
const BASE_EXECUTE_TRIGGER: u64 = 220;
const BASE_UPGRADE: u64 = 2_000;
const BASE_LOG: u64 = 8;
const BASE_REGISTER_PIN_MANIFEST: u64 = BASE_REGISTER;
const BASE_KAIGI_CREATE: u64 = 420;
const BASE_KAIGI_JOIN: u64 = 180;
const BASE_KAIGI_LEAVE: u64 = 150;
const BASE_KAIGI_END: u64 = 220;
const BASE_KAIGI_USAGE: u64 = 240;
const BASE_KAIGI_RELAY_MANIFEST: u64 = 220;
/// Calibrated gas for one bounded pass over a native Kaigi metadata value.
///
/// V1 independently caps each value at 1 MiB. Charging raw bytes as gas would make bounded Kaigi
/// lifecycle operations exceed the shipped 1.68M block limit, so the schedule prices one complete
/// parse/validation pass as a 32 Ki-gas work unit while retaining proportional pass counts.
const KAIGI_METADATA_READ_ESCROW: u64 = KAIGI_RECORD_READ_ESCROW;
/// Worst-case bounded work for two independent retained Kaigi metadata reads.
const KAIGI_RELAY_STATE_READ_ESCROW: u64 = KAIGI_METADATA_READ_ESCROW.saturating_mul(2);
/// Worst-case bounded work for loading and replacing one retained Kaigi record.
///
/// This reserves one record unit for the initial decode and two for the deep
/// scrubbed clone plus checked serialization/canonicalization. Native execution
/// reuses dependency information and therefore does not perform a second decode.
const KAIGI_RECORD_MUTATION_ESCROW: u64 = KAIGI_RECORD_READ_ESCROW.saturating_mul(3);
/// Conservative per-row charge for bounded, fail-closed indexed registry validation.
const PER_KAIGI_RELAY_REGISTRY_ENTRY_SCAN: u64 = 32;
const BASE_KAIGI_RELAY_REGISTER: u64 = BASE_REGISTER
    + (iroha_data_model::kaigi::KAIGI_RELAY_REGISTRY_MAX_ENTRIES_V1 as u64)
        * PER_KAIGI_RELAY_REGISTRY_ENTRY_SCAN;
const BASE_KAIGI_RELAY_UNREGISTER: u64 = BASE_UNREGISTER;
const BASE_KAIGI_RELAY_HEALTH: u64 = 180;
/// Loading, checking and replacing the header of a typed Kaigi call, one roster page of at most
/// 256 members and the few seat rows of one member.
const KAIGI_SESSION_ESCROW: u64 = 4 * 1024;
/// Removing one seat row of a closed typed Kaigi call.
const PER_KAIGI_SEAT_REMOVAL: u64 = 32;
/// One pass over the retained rekey history to find the present account of a member or host.
const KAIGI_LINEAGE_ESCROW: u64 = 4 * 1024;
/// Checking the Ed25519 signature of one usage voucher.
const KAIGI_VOUCHER_SIGNATURE: u64 = 2_000;
const BASE_KAIGI_JOIN_ZK: u64 = 1_520;
const BASE_KAIGI_LEAVE_ZK: u64 = 1_520;
const BASE_KAIGI_USAGE_ZK: u64 = 1_180;
/// Reading one retained validator registration or stake position.
const PER_STAKING_ROW: u64 = 8;
/// Validators of a lane that every staking charge covers. A charge is part of each block that
/// paid it, so this number is written here and does not follow a default of the configuration.
const STAKING_LANE_VALIDATORS: u64 = 32;
/// Every staking operation settles due activations, released exits and closed registrations
/// first: three passes over a lane's registrations at the covered validator capacity.
const STAKING_LIFECYCLE_ESCROW: u64 = 3 * PER_STAKING_ROW * STAKING_LANE_VALIDATORS;
/// One pass over a validator's positions at the default share capacity of an authored genesis.
const STAKING_POSITIONS_ESCROW: u64 = 256 * PER_STAKING_ROW;
/// Checking one BLS12-381 peer signature or proof of possession: two pairings and a hash to
/// the curve, sixteen times the Ed25519 check priced by `KAIGI_VOUCHER_SIGNATURE`.
const STAKING_PEER_SIGNATURE: u64 = 16 * KAIGI_VOUCHER_SIGNATURE;
const BASE_SEALED_COMMITMENT: u64 = 96;
/// Base cost for hashing, dispatching, and recording a Parliament instruction.
const BASE_PARLIAMENT: u64 = 1_000;
/// Cost per canonical encoded Parliament instruction byte.
const PER_BYTE_PARLIAMENT: u64 = 5;
/// Fixed charge for one bounded cryptographic proof suite.
const PARLIAMENT_PROOF_UNIT: u64 = 250_000;
/// Fixed charge for one bounded timed-OVN registration proof verification.
const PARLIAMENT_REGISTRATION_VERIFY: u64 = 750_000;
/// Fixed charge for verifying one anonymous Parliament credential registration proof
/// (`pi_reg`, 160,148 bytes on the candidate row).
const PARLIAMENT_ANONYMOUS_REGISTRATION_VERIFY: u64 = 750_000;
/// Fixed charge for a bounded timed-OVN ballot OR-proof chunk verification.
const PARLIAMENT_BALLOT_OR_VERIFY: u64 = 750_000;
/// Fixed charge for validating a final threshold release.
const PARLIAMENT_RELEASE_VERIFY: u64 = 250_000;
/// Fixed charge for opening and bounded-decoding the timed-OVN aggregate.
const PARLIAMENT_AGGREGATE_OPEN: u64 = 250_000;
/// Cost per canonical public record inspected from committed lifecycle state.
const PER_PARLIAMENT_CACHED_RECORD: u64 = 500;
// Stock weights use one native Transfer (180 gas) as the unit of work.
// The optimised stock_instruction_timings benchmark measured 91.8 µs per
// transfer. See docs/source/stock_replay.md for the fit and its limits.
/// Read, check and rewrite one session record without its roster and race.
const BASE_GAME_STEP: u64 = 75;
/// Account, gameplay key, admission data and certificate signature of one driver.
const GAME_DRIVER: u64 = 48;
/// Verify one gameplay signature.
const GAME_SIGNATURE: u64 = 125;
/// One driver's controls for this many ticks cost one unit to replay.
const STOCK_REPLAY_TICKS_PER_GAS: u64 = 14;
/// One driver's controls for this many ticks cost one unit to read, hash and write
/// back with the stored record.
const STOCK_RECORD_TICKS_PER_GAS: u64 = 12;
/// Check that every possible number of winners divides the pool exactly.
const GAME_PAYOUT_CASE: u64 = 16;
/// Encode and hash this many bytes of an instruction for one unit.
const GAME_BYTES_PER_GAS: u64 = 64;
/// An item or resource admission reads its own policy, attestation and ownership.
const GAME_ITEM_STEP: u64 = 32_000;
const STOCK_MAX_DRIVERS: u64 = iroha_data_model::execution_proofs::RACE_MAX_PLAYERS_V1 as u64;
const STOCK_MAX_TICKS: u64 = iroha_data_model::execution_proofs::RACE_MAX_TICKS_V1 as u64;

/// Rewrite the record of `drivers` whose race has reached `tick`.
fn game_record_gas(drivers: u64, tick: u64) -> u64 {
    let slot_ticks = drivers.saturating_mul(tick.min(STOCK_MAX_TICKS));
    BASE_GAME_STEP
        .saturating_add(drivers.saturating_mul(GAME_DRIVER))
        .saturating_add(slot_ticks.div_ceil(STOCK_RECORD_TICKS_PER_GAS))
}

/// Settlement reads the race state that the ledger already computed. It hashes the
/// retained record and pays each award. The declared result fixes the number of
/// drivers, ticks and awards. The ledger compares that result, and refuses a record
/// longer than the declared race, before it hashes the race.
fn stock_settlement_gas(settlement: &dm_isi::game::SettleStockSessionV1) -> u64 {
    let outcome = &settlement.outcome;
    let drivers =
        iroha_data_model::execution_proofs::RaceResultV1::decode(&mut outcome.result.as_slice())
            .map_or(STOCK_MAX_DRIVERS, |result| result.standings.len() as u64)
            .min(STOCK_MAX_DRIVERS);
    // Every stake goes back when nobody wins.
    let awards = match outcome.winner_slots.len() as u64 {
        0 => drivers,
        winners => winners,
    };
    game_record_gas(drivers, u64::from(outcome.terminal_tick))
        .saturating_add(awards.saturating_mul(BASE_TRANSFER))
        .saturating_add((settlement.encode().len() as u64).div_ceil(GAME_BYTES_PER_GAS))
}

/// Charge for one step of a session, or `None` for every other instruction.
fn game_step_gas(instr: &InstructionBox) -> Option<u64> {
    let any = instr.as_any();
    // The instruction does not name the roster, so a step pays for the largest one.
    let lobby = game_record_gas(STOCK_MAX_DRIVERS, 0);
    let race = |tick| game_record_gas(STOCK_MAX_DRIVERS, u64::from(tick));
    let longest = game_record_gas(STOCK_MAX_DRIVERS, STOCK_MAX_TICKS);
    if let Some(settlement) = any.downcast_ref::<dm_isi::game::SettleStockSessionV1>() {
        return Some(stock_settlement_gas(settlement));
    }
    if let Some(publication) = any.downcast_ref::<dm_isi::game::CommitStockCheckpointV1>() {
        // One replay from the grid, every signature and the rewritten record.
        let signed = &publication.checkpoint;
        let frontier = publication
            .frontier
            .as_ref()
            .map_or(0, |frontier| frontier.signatures.len());
        let signatures = signed.signatures.len().saturating_add(frontier) as u64;
        let slot_ticks = signed.replay.len() as u64;
        return Some(
            game_record_gas(signed.signatures.len() as u64, 0)
                .saturating_add(slot_ticks.div_ceil(STOCK_REPLAY_TICKS_PER_GAS))
                .saturating_add(slot_ticks.div_ceil(STOCK_RECORD_TICKS_PER_GAS))
                .saturating_add(signatures.saturating_mul(GAME_SIGNATURE)),
        );
    }
    if let Some(session) = any.downcast_ref::<dm_isi::game::OpenGameSessionV1>() {
        let seats = u64::from(session.manifest.max_participants.min(32));
        let payout_cases = if session.stake.is_zero() {
            0
        } else {
            seats * (seats + 1) / 2
        };
        return Some(
            BASE_GAME_STEP
                .saturating_add(BASE_REGISTER)
                .saturating_add(payout_cases.saturating_mul(GAME_PAYOUT_CASE))
                .saturating_add((session.encode().len() as u64).div_ceil(GAME_BYTES_PER_GAS)),
        );
    }
    if let Some(join) = any.downcast_ref::<dm_isi::game::JoinGameSessionV1>() {
        return Some(if join.resources.is_empty() {
            lobby + GAME_SIGNATURE + BASE_TRANSFER
        } else {
            GAME_ITEM_STEP
        });
    }
    if any.is::<dm_isi::game::StakeGameItemV1>() {
        return Some(GAME_ITEM_STEP);
    }
    if any.is::<dm_isi::game::StartGameSessionV1>() {
        return Some(lobby);
    }
    // An unstarted lobby returns every stake.
    if any.is::<dm_isi::game::ExpireGameSessionV1>() {
        return Some(
            lobby + BASE_TRANSFER * iroha_data_model::game::GAME_MAX_PARTICIPANTS_V1 as u64,
        );
    }
    if let Some(commit) = any.downcast_ref::<dm_isi::game::CommitGameInputsV1>() {
        return Some(race(commit.input.start_tick) + GAME_SIGNATURE);
    }
    if let Some(reveal) = any.downcast_ref::<dm_isi::game::RevealGameInputsV1>() {
        return Some(race(reveal.reveal.start_tick));
    }
    if any.is::<dm_isi::game::ChallengeGameSessionV1>() {
        return Some(longest + GAME_SIGNATURE);
    }
    if any.is::<dm_isi::game::AdvanceGameDeadlineV1>() {
        return Some(longest);
    }
    if any.is::<dm_isi::game::ClaimGamePayoutV1>() {
        return Some(longest + BASE_TRANSFER);
    }
    None
}
/// Default gas charged for a single confidential proof verification before any other factors.
pub const DEFAULT_ZK_GAS_BASE_VERIFY: u64 = 250_000;
/// Default gas multiplier per public input exposed by a confidential proof.
pub const DEFAULT_ZK_GAS_PER_PUBLIC_INPUT: u64 = 2_000;
/// Default gas multiplier per byte of the confidential proof payload.
pub const DEFAULT_ZK_GAS_PER_PROOF_BYTE: u64 = 5;
/// Default gas multiplier per nullifier consumed by the transaction.
pub const DEFAULT_ZK_GAS_PER_NULLIFIER: u64 = 300;
/// Default gas multiplier per commitment created by the transaction.
pub const DEFAULT_ZK_GAS_PER_COMMITMENT: u64 = 500;
/// Base cost of an SCCP instruction: bounded SCCP World reads and writes (`specs/sccp.md` §4).
const BASE_SCCP: u64 = BASE_REGISTER;
/// Verification base of one source-chain light-client proof (the source chain's consensus
/// signatures), matching the default ZK verification base.
const SCCP_LIGHT_CLIENT_VERIFY: u64 = DEFAULT_ZK_GAS_BASE_VERIFY;
/// Light-client proof bytes per gas unit (decoding and hashing). A maximal 8 MiB source proof
/// stays below the shipped 1 680 000 block gas limit.
const SCCP_PROOF_BYTES_PER_GAS: u64 = 8;
/// Public inputs of an AXT FASTPQ statement: data space, slot, old and new roots, permission
/// root and transaction set.
const FASTPQ_AXT_PUBLIC_INPUTS: u64 = 6;
/// FASTPQ proof bytes per gas unit. The verifier decodes and Merkle-hashes these bytes, the
/// work SCCP light-client proof bytes are priced for, so they use the same rate. The ZK
/// schedule's per-proof-byte rate is set for small SNARK proofs: at that rate an ordinary
/// 500 KB FASTPQ proof alone would exceed the shipped 1 680 000 block gas limit.
const FASTPQ_PROOF_BYTES_PER_GAS: u64 = 8;
/// Per byte of SCCP payload or recipient data hashed and stored.
const PER_BYTE_SCCP: u64 = 1;
const PER_BYTE_PIN_MANIFEST: u64 = 1;
const PER_BYTE_SEALED_COMMITMENT: u64 = 1;
/// Base gas of one controller record write (`world.account_controllers`,
/// `specs/account_id_commitment.md` section 7.1): the key-value write `BASE_SET_KV`.
pub(crate) const BASE_ACCOUNT_CONTROLLER_RECORD: u64 = 64;
/// Gas per byte of the canonical controller one record write stores, the rate of
/// `PER_BYTE_JSON` and `PER_BYTE_SEALED_COMMITMENT`.
pub(crate) const PER_BYTE_ACCOUNT_CONTROLLER_RECORD: u64 = 1;
const PER_BYTE_KAIGI_RELAY_DESCRIPTOR: u64 = 1;
const PER_KAIGI_RELAY_HOP: u64 = 16;
/// Verification gas schedule of the protocol default ZK validity policy.
///
/// Block execution never reads this constant: it meters with the schedule
/// frozen in the block's ZK settings (`StateBlock::zk`). A chain that commits
/// no `zk_validity_policy_v1` parameter runs under exactly these rates.
pub const DEFAULT_ZK_GAS: ActualConfidentialGas = ActualConfidentialGas {
    proof_base: DEFAULT_ZK_GAS_BASE_VERIFY,
    per_public_input: DEFAULT_ZK_GAS_PER_PUBLIC_INPUT,
    per_proof_byte: DEFAULT_ZK_GAS_PER_PROOF_BYTE,
    per_nullifier: DEFAULT_ZK_GAS_PER_NULLIFIER,
    per_commitment: DEFAULT_ZK_GAS_PER_COMMITMENT,
};

/// Return whether every gas component fits within the shared block limit.
///
/// Components are subtracted from the remaining budget in order so arithmetic
/// overflow cannot turn an over-limit sum into an accepted saturated value. A
/// zero block limit retains the existing meaning of an unlimited budget.
#[must_use]
pub(crate) fn gas_components_fit_block_limit(
    block_limit: u64,
    components: impl IntoIterator<Item = u64>,
) -> bool {
    if block_limit == 0 {
        return true;
    }
    let mut remaining = block_limit;
    for gas in components {
        if gas > remaining {
            return false;
        }
        remaining -= gas;
    }
    true
}

/// Set the telemetry gauges to the schedule a block charges: operators see the
/// committed schedule, never a configured one. Metering does not read the gauges.
pub(crate) fn publish_confidential_gas_gauges(schedule: &ActualConfidentialGas) {
    if crate::status::replay_observations_are_isolated() {
        return;
    }
    #[cfg(feature = "telemetry")]
    if let Some(metrics) = iroha_telemetry::metrics::global() {
        metrics.set_confidential_gas_schedule(schedule);
    }
    #[cfg(not(feature = "telemetry"))]
    let _ = schedule;
}
/// Gas of one controller record write: [`BASE_ACCOUNT_CONTROLLER_RECORD`] plus
/// [`PER_BYTE_ACCOUNT_CONTROLLER_RECORD`] per byte of `controller`'s canonical Norito
/// encoding (`specs/account_id_commitment.md` section 7.1, writes 2 to 4).
#[must_use]
pub(crate) fn account_controller_record_gas(controller: &AccountController) -> u64 {
    let encoded_len = u64::try_from(controller.encode().len()).unwrap_or(u64::MAX);
    BASE_ACCOUNT_CONTROLLER_RECORD
        .saturating_add(PER_BYTE_ACCOUNT_CONTROLLER_RECORD.saturating_mul(encoded_len))
}
/// Deterministic cost for storing a sealed transaction commitment.
#[must_use]
pub fn meter_sealed_transaction_commitment(encoded_len: usize) -> u64 {
    let encoded_len = u64::try_from(encoded_len).unwrap_or(u64::MAX);
    BASE_SEALED_COMMITMENT.saturating_add(PER_BYTE_SEALED_COMMITMENT.saturating_mul(encoded_len))
}
fn ipa_public_input_count(
    attachment: &ProofAttachment,
) -> Result<Option<u64>, VerificationRefusal> {
    let backend = attachment.backend.as_str();
    if crate::zk::verifier_backend_registry_tag_v1(backend)
        != Some(iroha_data_model::zk::BackendTag::NativePipaRPasta)
        || attachment.proof.bytes.len()
            > iroha_config::parameters::defaults::zk::pipa_r::MAX_ENVELOPE_BYTES
    {
        return Ok(None);
    }
    let Some(env) = completed_result(codec_attempt(
        || decode_canonical::<OpenVerifyEnvelope>(&attachment.proof.bytes),
        |error| error,
    ))?
    else {
        return Ok(None);
    };
    let Some(columns) =
        completed_result(crate::zk::native_pipa_r::public_instances(backend, &env))?
    else {
        return Ok(None);
    };
    Ok(columns
        .first()
        .and_then(|column| u64::try_from(column.len()).ok()))
}
fn gas_for_proof_attachment(
    attachment: &ProofAttachment,
    nullifiers: usize,
    commitments: usize,
    zk_gas: &ActualConfidentialGas,
) -> Result<u64, VerificationRefusal> {
    let mut gas = zk_gas.proof_base;
    let proof_bytes = u64::try_from(attachment.proof.bytes.len()).unwrap_or(u64::MAX);
    gas = gas.saturating_add(zk_gas.per_proof_byte.saturating_mul(proof_bytes));
    if let Some(public_inputs) = ipa_public_input_count(attachment)? {
        gas = gas.saturating_add(zk_gas.per_public_input.saturating_mul(public_inputs));
    }
    let nullifiers_u64 = u64::try_from(nullifiers).unwrap_or(u64::MAX);
    let commitments_u64 = u64::try_from(commitments).unwrap_or(u64::MAX);
    gas = gas.saturating_add(zk_gas.per_nullifier.saturating_mul(nullifiers_u64));
    gas = gas.saturating_add(zk_gas.per_commitment.saturating_mul(commitments_u64));
    Ok(gas)
}
/// Quote the same proof work for the instruction total and its confidential subtotal.
/// Each V1 relation has one fixed-width instance column. Count newly recorded
/// commitments and nullifiers only, even when a proof also opens a stored commitment.
fn gas_for_kaigi_proof_verification(instr: &InstructionBox, zk_gas: &ActualConfidentialGas) -> u64 {
    use kaigi_zk::{
        authorization_v1::KAIGI_AUTHORIZATION_INSTANCE_ROWS_V1 as AUTH_ROWS,
        usage_v1::KAIGI_USAGE_INSTANCE_ROWS_V1 as USAGE_ROWS,
    };

    let any = instr.as_any();
    let (proof, rows, nullifiers, commitments) =
        if let Some(create) = any.downcast_ref::<dm_isi::kaigi::CreateKaigi>() {
            (create.proof.as_deref(), AUTH_ROWS, 1, 1)
        } else if let Some(join) = any.downcast_ref::<dm_isi::kaigi::JoinKaigi>() {
            (join.proof.as_deref(), AUTH_ROWS, 1, 1)
        } else if let Some(leave) = any.downcast_ref::<dm_isi::kaigi::LeaveKaigi>() {
            (leave.proof.as_deref(), AUTH_ROWS, 1, 0)
        } else if let Some(end) = any.downcast_ref::<dm_isi::kaigi::EndKaigi>() {
            (end.proof.as_deref(), AUTH_ROWS, 1, 0)
        } else if let Some(usage) = any.downcast_ref::<dm_isi::kaigi::RecordKaigiUsage>() {
            (usage.proof.as_deref(), USAGE_ROWS, 0, 1)
        } else {
            return 0;
        };
    let Some(proof) = proof else {
        return 0;
    };
    let public_inputs = u64::try_from(rows).unwrap_or(u64::MAX);
    let proof_bytes = u64::try_from(proof.len()).unwrap_or(u64::MAX);
    zk_gas
        .proof_base
        .saturating_add(zk_gas.per_public_input.saturating_mul(public_inputs))
        .saturating_add(zk_gas.per_proof_byte.saturating_mul(proof_bytes))
        .saturating_add(zk_gas.per_nullifier.saturating_mul(nullifiers))
        .saturating_add(zk_gas.per_commitment.saturating_mul(commitments))
}
/// Verification gas of an AXT FASTPQ proof blob under the executing block's schedule `zk_gas`:
/// one proof base, the statement's public inputs, and the blob's bytes at
/// [`FASTPQ_PROOF_BYTES_PER_GAS`].
fn gas_for_fastpq_axt_proof(
    proof_blob: &iroha_data_model::nexus::ProofBlob,
    zk_gas: &ActualConfidentialGas,
) -> u64 {
    let proof_bytes = u64::try_from(proof_blob.payload.len()).unwrap_or(u64::MAX);
    zk_gas
        .proof_base
        .saturating_add(
            zk_gas
                .per_public_input
                .saturating_mul(FASTPQ_AXT_PUBLIC_INPUTS),
        )
        .saturating_add(proof_bytes.div_ceil(FASTPQ_PROOF_BYTES_PER_GAS))
}
fn gas_for_register_pin_manifest(manifest_bytes: usize) -> u64 {
    BASE_REGISTER_PIN_MANIFEST.saturating_add(
        PER_BYTE_PIN_MANIFEST.saturating_mul(u64::try_from(manifest_bytes).unwrap_or(u64::MAX)),
    )
}
fn parliament_encoded_input_gas(encoded_len: usize) -> u64 {
    BASE_PARLIAMENT.saturating_add(
        PER_BYTE_PARLIAMENT.saturating_mul(u64::try_from(encoded_len).unwrap_or(u64::MAX)),
    )
}

fn kaigi_create_record_gas(create: &dm_isi::kaigi::CreateKaigi) -> u64 {
    KAIGI_RECORD_READ_ESCROW.saturating_add(
        PER_BYTE_JSON.saturating_mul(u64::try_from(create.call.encode().len()).unwrap_or(u64::MAX)),
    )
}

/// The proof work of one anonymous credential registration: one proof suite and its
/// verification. Rebuilding the election's ledger is bounded by the jury's seats and
/// alternates and is small beside it.
const fn parliament_anonymous_registration_proof_gas() -> u64 {
    PARLIAMENT_PROOF_UNIT.saturating_add(PARLIAMENT_ANONYMOUS_REGISTRATION_VERIFY)
}

/// Gas of an anonymous credential registration: its encoded bytes and its proof work, charged
/// whether or not the registration is accepted.
fn gas_for_parliament_credential_registration(
    registration: &iroha_data_model::governance::anonymous_ballot::RegisterParliamentCredentialV1,
) -> u64 {
    parliament_encoded_input_gas(registration.encode().len())
        .saturating_add(parliament_anonymous_registration_proof_gas())
}

fn parliament_max_cached_record_gas() -> u64 {
    PER_PARLIAMENT_CACHED_RECORD.saturating_mul(
        u64::try_from(iroha_crypto::timed_ovn::TIMED_OVN_MAX_PARTICIPANTS_V1).unwrap_or(u64::MAX),
    )
}

fn parliament_transition_confidential_work_gas(
    transition: &dm_isi::governance::ParliamentLifecycleTransitionV1,
) -> u64 {
    use dm_isi::governance::ParliamentLifecycleTransitionV1 as Transition;

    match transition {
        Transition::RegisterBallotParticipant(_) => {
            PARLIAMENT_PROOF_UNIT.saturating_add(PARLIAMENT_REGISTRATION_VERIFY)
        }
        Transition::FreezeTimedOvnCorpus(_) => {
            PARLIAMENT_PROOF_UNIT.saturating_add(PARLIAMENT_BALLOT_OR_VERIFY)
        }
        Transition::FinalizeOpenedBallot(_) => {
            PARLIAMENT_RELEASE_VERIFY.saturating_add(PARLIAMENT_AGGREGATE_OPEN)
        }
        Transition::ConsumeSortitionPulseBatch(_) | Transition::BeginBallotOpeningBatch(_) => {
            PARLIAMENT_PROOF_UNIT
        }
        _ => 0,
    }
}

fn parliament_transition_cached_work_gas(
    transition: &dm_isi::governance::ParliamentLifecycleTransitionV1,
) -> u64 {
    use dm_isi::governance::ParliamentLifecycleTransitionV1 as Transition;

    match transition {
        Transition::RegisterBallotParticipant(_)
        | Transition::CloseBallotRegistration(_)
        | Transition::RecordBallotDropout(_)
        | Transition::FreezeBallotSurvivors(_)
        | Transition::FinalizeOpenedBallot(_) => parliament_max_cached_record_gas(),
        Transition::FreezeTimedOvnCorpus(payload) => PER_PARLIAMENT_CACHED_RECORD
            .saturating_mul(u64::try_from(payload.ballot_records.len()).unwrap_or(u64::MAX)),
        _ => 0,
    }
}

fn gas_for_parliament_transition(
    instruction: &dm_isi::governance::SubmitParliamentLifecycleTransitionV1,
) -> u64 {
    parliament_encoded_input_gas(instruction.encode().len())
        .saturating_add(parliament_transition_confidential_work_gas(
            &instruction.transition,
        ))
        .saturating_add(parliament_transition_cached_work_gas(
            &instruction.transition,
        ))
}
fn sccp_byte_gas(bytes: usize, per_unit: u64, bytes_per_unit: u64) -> u64 {
    let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
    per_unit.saturating_mul(bytes.div_ceil(bytes_per_unit))
}
fn sccp_proof_gas(proof_bytes: usize) -> u64 {
    SCCP_LIGHT_CLIENT_VERIFY.saturating_add(sccp_byte_gas(proof_bytes, 1, SCCP_PROOF_BYTES_PER_GAS))
}
/// Gas of the public-lane staking instructions (`specs/nexus_public_lanes.md` §2.8), or `None`
/// for any other instruction. State cannot be read here, so each charge covers the operation's
/// passes over bounded tables at their default capacity.
fn staking_instruction_gas(any: &dyn core::any::Any) -> Option<u64> {
    use dm_isi::staking;
    let settled = BASE_CUSTOM.saturating_add(STAKING_LIFECYCLE_ESCROW);
    if any.is::<staking::ActivatePublicLaneValidator>()
        || any.is::<staking::ExitPublicLaneValidator>()
        || any.is::<staking::SchedulePublicLaneUnbond>()
    {
        return Some(settled);
    }
    if any.is::<staking::RegisterPublicLaneValidator>()
        || any.is::<staking::FinalizePublicLaneUnbond>()
    {
        return Some(settled.saturating_add(BASE_TRANSFER));
    }
    if any.is::<staking::BondPublicLaneStake>() || any.is::<staking::SlashPublicLaneValidator>() {
        return Some(
            settled
                .saturating_add(BASE_TRANSFER)
                .saturating_add(STAKING_POSITIONS_ESCROW),
        );
    }
    if any.is::<staking::RebindPublicLaneValidatorPeer>() {
        return Some(settled.saturating_add(STAKING_PEER_SIGNATURE));
    }
    if any.is::<staking::RegisterPublicLaneCandidate>() {
        // The new peer proves possession of its key and signs the registration.
        return Some(
            settled
                .saturating_add(BASE_TRANSFER)
                .saturating_add(STAKING_PEER_SIGNATURE.saturating_mul(2)),
        );
    }
    if any.is::<staking::ClaimPublicLaneRewards>() {
        return Some(BASE_CUSTOM.saturating_add(BASE_TRANSFER));
    }
    None
}
/// Verification base of one native privacy proof. A failed proof reserves nothing of the block
/// budget for privacy actions, so its gas alone limits how many of them one block can make every
/// validator check. One Orchard or Ironwood check takes 25 ms of an Apple M3 core, valid or not,
/// and always covers two actions. 33 of them fit into a block of 50 000 000 gas. A higher base
/// would not leave room for the largest proof in the shipped block of 1 680 000 gas.
const PRIVACY_PROOF_VERIFY: u64 = 1_500_000;
/// Privacy proof bytes per gas unit (decoding and hashing).
const PRIVACY_PROOF_BYTES_PER_GAS: u64 = 64;
fn privacy_proof_gas(proof_bytes: usize) -> u64 {
    PRIVACY_PROOF_VERIFY.saturating_add(sccp_byte_gas(proof_bytes, 1, PRIVACY_PROOF_BYTES_PER_GAS))
}
/// Gas of the SCCP v1 instructions (`specs/sccp.md` §4), proportional to their proof work and
/// payload bytes, or `None` for any other instruction.
fn sccp_instruction_gas(any: &dyn core::any::Any) -> Option<u64> {
    use dm_isi::sccp;
    if any.is::<sccp::AcceptSccpPausePanelSeatV1>() || any.is::<sccp::EndorseSccpFastPauseV1>() {
        return Some(BASE_SCCP);
    }
    if any.is::<sccp::FundSccpReconciliationV1>() || any.is::<sccp::RegisterSccpTokenV1>() {
        return Some(BASE_SCCP.saturating_add(BASE_TRANSFER));
    }
    if let Some(rotation) = any.downcast_ref::<sccp::ProveSccpRotationV1>() {
        let witness_bytes = if rotation.anchor.is_some() {
            14 * 32
        } else {
            0
        };
        return Some(
            BASE_SCCP
                .saturating_add(sccp_proof_gas(rotation.proof.len()))
                .saturating_add(sccp_byte_gas(221 + 32 + witness_bytes, PER_BYTE_SCCP, 1)),
        );
    }
    if let Some(record) = any.downcast_ref::<sccp::RecordSccpMessage>() {
        return Some(
            BASE_SCCP
                .saturating_add(BASE_TRANSFER)
                .saturating_add(sccp_byte_gas(record.recipient.len(), PER_BYTE_SCCP, 1)),
        );
    }
    if let Some(inbound) = any.downcast_ref::<sccp::SubmitSccpInboundMessageV1>() {
        return Some(
            BASE_SCCP
                .saturating_add(sccp_proof_gas(inbound.proof.len()))
                .saturating_add(sccp_byte_gas(inbound.payload.len(), PER_BYTE_SCCP, 1)),
        );
    }
    if let Some(forged) = any.downcast_ref::<sccp::ProveSccpForgedMintV1>() {
        return Some(
            BASE_SCCP
                .saturating_add(sccp_proof_gas(forged.proof.source.len()))
                .saturating_add(sccp_byte_gas(forged.proof.payload.len(), PER_BYTE_SCCP, 1)),
        );
    }
    if let Some(void) = any.downcast_ref::<sccp::SubmitSccpOutboundVoidV1>() {
        return Some(BASE_SCCP.saturating_add(sccp_proof_gas(void.proof.len())));
    }
    if let Some(advance) = any.downcast_ref::<sccp::AdvanceSccpLightClientV1>() {
        return Some(BASE_SCCP.saturating_add(sccp_proof_gas(advance.advance.len())));
    }
    if let Some(report) = any.downcast_ref::<sccp::ReportSccpLightClientEquivocationV1>() {
        return Some(
            BASE_SCCP
                .saturating_add(sccp_proof_gas(report.a.len()))
                .saturating_add(sccp_proof_gas(report.b.len())),
        );
    }
    if let Some(evidence) = any.downcast_ref::<sccp::SubmitSccpForgeryEvidenceV1>() {
        // Fee exemption does not waive the native aggregate-signature verification
        // or the optional fixed-depth anchor proof's decoding and hashing work.
        let anchor_bytes = evidence.anchor.as_ref().map_or(0, |anchor| {
            anchor.core_hash.len()
                + anchor.result.len()
                + anchor
                    .path
                    .iter()
                    .map(|sibling| sibling.len())
                    .sum::<usize>()
        });
        let bytes = evidence.qc.len()
            + evidence.header.len()
            + evidence.aggregate_signature.len()
            + anchor_bytes;
        return Some(BASE_SCCP.saturating_add(sccp_proof_gas(bytes)));
    }
    if any.downcast_ref::<sccp::SettleSccpV1>().is_some() {
        // A settlement releases escrow and may register its recipient implicitly.
        return Some(
            BASE_SCCP
                .saturating_add(BASE_TRANSFER)
                .saturating_add(BASE_REGISTER),
        );
    }
    if any.downcast_ref::<sccp::InitializeSccpV1>().is_some() {
        return Some(BASE_SCCP);
    }
    None
}
/// Compute gas for a single instruction using a simple schedule.
///
/// `zk_gas` is the verification gas schedule of the block that executes the
/// instruction (the block's frozen ZK settings). It prices proof-bearing
/// instructions; every other cost is a constant of the release.
///
/// # Errors
/// Returns the original local verifier refusal when native proof metadata could
/// not be read. No completed price is produced for that attempt.
#[allow(clippy::too_many_lines)]
pub fn meter_instruction(
    instr: &InstructionBox,
    zk_gas: &ActualConfidentialGas,
) -> Result<u64, VerificationRefusal> {
    let any = instr.as_any();
    // Individual transfers are metered during both admission and execution.
    if let Some(xfer) = any.downcast_ref::<dm_isi::transfer::TransferBox>() {
        return Ok(match xfer {
            dm_isi::transfer::TransferBox::AssetDefinition(_)
            | dm_isi::transfer::TransferBox::Domain(_) => {
                BASE_TRANSFER + OWNERSHIP_TRANSFER_SURCHARGE
            }
            dm_isi::transfer::TransferBox::Asset(_) | dm_isi::transfer::TransferBox::Nft(_) => {
                BASE_TRANSFER
            }
        });
    }
    if let Some(verify) = any.downcast_ref::<dm_isi::zk::VerifyProof>() {
        return gas_for_proof_attachment(&verify.attachment, 0, 0, zk_gas);
    }
    if let Some(ballot) = any.downcast_ref::<dm_isi::zk::SubmitBallot>() {
        return gas_for_proof_attachment(&ballot.ballot_proof, 1, 0, zk_gas);
    }
    if let Some(finalize) = any.downcast_ref::<dm_isi::zk::FinalizeElection>() {
        return gas_for_proof_attachment(&finalize.tally_proof, 0, 0, zk_gas);
    }
    Ok(meter_instruction_without_proof_attachment(instr, zk_gas))
}
fn meter_instruction_without_proof_attachment(
    instr: &InstructionBox,
    zk_gas: &ActualConfidentialGas,
) -> u64 {
    // Helper to compute JSON-like payload size when present.
    // Use the canonical JSON string length without re-encoding to avoid
    // extra allocations during metering. `Json` stores a normalized string,
    // so measuring its length yields a deterministic size signal.
    fn json_len(j: &iroha_primitives::json::Json) -> usize {
        j.get().len()
    }
    // Downcast by visiting known grouped enums first, then concrete types.
    // Unclassified instructions use the fixed first-release base cost.
    let any = instr.as_any();
    // Native game charges reserve bounded record traversal and crypto before execution.
    if let Some(gas) = game_step_gas(instr) {
        return gas;
    }
    if let Some(proof) = any.downcast_ref::<dm_isi::game::SettleGameSessionV1>() {
        return 250_000_u64
            .saturating_add((proof.proof.proof_bytes.len() as u64).saturating_mul(5));
    }
    if let Some(proof) = any.downcast_ref::<dm_isi::game::VerifyExecutionProofV1>() {
        return 250_000_u64
            .saturating_add((proof.proof.proof_bytes.len() as u64).saturating_mul(5));
    }
    if any.is::<dm_isi::game::RegisterExecutionProofProfileV1>() {
        return 32_000;
    }
    if let Some(submission) = any.downcast_ref::<dm_isi::privacy::SubmitPrivacyIronwoodProofV1>() {
        return privacy_proof_gas(submission.envelope.proof.as_bytes().len());
    }
    if let Some(submission) = any.downcast_ref::<dm_isi::privacy::SubmitPrivacyProofV1>() {
        return privacy_proof_gas(submission.envelope.proof.bytes().as_bytes().len());
    }
    if let Some(checkpoint) = any.downcast_ref::<dm_isi::game::CommitGameCheckpointV1>() {
        return 40_000_u64.saturating_add((checkpoint.encode().len() as u64).saturating_mul(5));
    }
    // Register
    if let Some(reg) = any.downcast_ref::<dm_isi::register::RegisterBox>() {
        return match reg {
            dm_isi::register::RegisterBox::Peer(_) => BASE_REGISTER + PEER_REGISTRATION_SURCHARGE,
            // Write 2: the controller the registration reveals, from its payload.
            dm_isi::register::RegisterBox::Account(register) => BASE_REGISTER
                .saturating_add(KAIGI_RECORD_READ_ESCROW)
                .saturating_add(
                    register
                        .object
                        .controller()
                        .map_or(0, account_controller_record_gas),
                ),
            dm_isi::register::RegisterBox::Domain(register) => {
                let allowlist_bytes = register
                    .object
                    .metadata
                    .iter()
                    .find(|(key, _)| key.as_ref() == "kaigi_relay_allowlist")
                    .map_or(0, |(_, value)| {
                        u64::try_from(json_len(value)).unwrap_or(u64::MAX)
                    });
                BASE_REGISTER.saturating_add(PER_BYTE_JSON.saturating_mul(allowlist_bytes))
            }
            dm_isi::register::RegisterBox::AssetDefinition(_)
            | dm_isi::register::RegisterBox::Nft(_)
            | dm_isi::register::RegisterBox::Role(_) => BASE_REGISTER,
            dm_isi::register::RegisterBox::Trigger(_) => {
                BASE_REGISTER + TRIGGER_REGISTRATION_SURCHARGE
            }
        };
    }
    // Unregister
    if let Some(unreg) = any.downcast_ref::<dm_isi::register::UnregisterBox>() {
        return match unreg {
            dm_isi::register::UnregisterBox::Account(_)
            | dm_isi::register::UnregisterBox::Domain(_) => {
                BASE_UNREGISTER.saturating_add(KAIGI_RECORD_READ_ESCROW)
            }
            dm_isi::register::UnregisterBox::Peer(_)
            | dm_isi::register::UnregisterBox::AssetDefinition(_)
            | dm_isi::register::UnregisterBox::Nft(_)
            | dm_isi::register::UnregisterBox::Role(_)
            | dm_isi::register::UnregisterBox::Trigger(_) => BASE_UNREGISTER,
        };
    }
    if let Some(batch) = any.downcast_ref::<dm_isi::transfer::TransferAssetBatch>() {
        let count = u64::try_from(batch.entries().len()).unwrap_or(u64::MAX);
        return BASE_TRANSFER.saturating_mul(count);
    }
    // Mint / Burn
    if let Some(mint) = any.downcast_ref::<dm_isi::mint_burn::MintBox>() {
        return match mint {
            dm_isi::mint_burn::MintBox::Asset(_) => BASE_MINT,
            dm_isi::mint_burn::MintBox::TriggerRepetitions(_) => BASE_MINT / 2,
        };
    }
    if let Some(burn) = any.downcast_ref::<dm_isi::mint_burn::BurnBox>() {
        return match burn {
            dm_isi::mint_burn::BurnBox::Asset(_) => BASE_BURN,
            dm_isi::mint_burn::BurnBox::TriggerRepetitions(_) => BASE_BURN / 2,
        };
    }
    // Key-value
    if let Some(kv) = any.downcast_ref::<dm_isi::SetKeyValueBox>() {
        let sz = match kv {
            dm_isi::SetKeyValueBox::Domain(i) => json_len(&i.value),
            dm_isi::SetKeyValueBox::Account(i) => json_len(&i.value),
            dm_isi::SetKeyValueBox::AssetDefinition(i) => json_len(&i.value),
            dm_isi::SetKeyValueBox::Nft(i) => json_len(&i.value),
            dm_isi::SetKeyValueBox::Trigger(i) => json_len(&i.value),
        } as u64;
        return BASE_SET_KV + PER_BYTE_JSON.saturating_mul(sz);
    }
    if any.downcast_ref::<dm_isi::RemoveKeyValueBox>().is_some() {
        return BASE_REMOVE_KV;
    }
    // Permissions
    if any.downcast_ref::<dm_isi::GrantBox>().is_some() {
        return BASE_GRANT;
    }
    if any.downcast_ref::<dm_isi::RevokeBox>().is_some() {
        return BASE_REVOKE;
    }
    // Misc
    if let Some(et) = any.downcast_ref::<dm_isi::ExecuteTrigger>() {
        let args_len = json_len(&et.args) as u64;
        return BASE_EXECUTE_TRIGGER + PER_BYTE_JSON.saturating_mul(args_len);
    }
    if any.downcast_ref::<dm_isi::Upgrade>().is_some() {
        return BASE_UPGRADE;
    }
    if let Some(log) = any.downcast_ref::<dm_isi::Log>() {
        // Charge per message length (stored as String)
        return BASE_LOG + (log.msg.len() as u64);
    }
    if let Some(custom) = any.downcast_ref::<dm_isi::CustomInstruction>() {
        let sz = json_len(&custom.payload) as u64;
        return BASE_CUSTOM + PER_BYTE_JSON.saturating_mul(sz);
    }
    // Account controller and primary-alias lifecycle instructions can validate one retained,
    // indexed Kaigi metadata value before rejecting a rekey or relay-home move. Reserve that
    // bounded read even when a particular execution does not need it; metering must remain
    // independent of world state. `ReplaceAccountController` carries its new controller, so
    // its record write (write 4) is instruction gas; the other rekeys compute the controller
    // from State and pay its record write as a transaction-level charge (open item 21).
    if let Some(replace) = any.downcast_ref::<dm_isi::account_recovery::ReplaceAccountController>()
    {
        return BASE_CUSTOM
            .saturating_add(KAIGI_RECORD_READ_ESCROW)
            .saturating_add(account_controller_record_gas(&replace.new_controller));
    }
    if any.downcast_ref::<dm_isi::AddSignatory>().is_some()
        || any.downcast_ref::<dm_isi::RemoveSignatory>().is_some()
        || any.downcast_ref::<dm_isi::SetAccountQuorum>().is_some()
        || any
            .downcast_ref::<dm_isi::account_recovery::FinalizeAccountRecovery>()
            .is_some()
        || any
            .downcast_ref::<dm_isi::alias_setup::CompareAndSetPrimaryAccountAlias>()
            .is_some()
    {
        return BASE_CUSTOM.saturating_add(KAIGI_RECORD_READ_ESCROW);
    }
    if let Some(create) = any.downcast_ref::<dm_isi::kaigi::CreateKaigi>() {
        let relay_gas = create
            .call
            .relay_manifest
            .as_ref()
            .map_or(0, kaigi_relay_manifest_gas);
        return BASE_KAIGI_CREATE
            .saturating_add(gas_for_kaigi_proof_verification(instr, zk_gas))
            .saturating_add(relay_gas)
            .saturating_add(kaigi_create_record_gas(create));
    }
    if let Some(join) = any.downcast_ref::<dm_isi::kaigi::JoinKaigi>() {
        let is_privacy = join.commitment.is_some()
            || join.nullifier.is_some()
            || join.roster_root.is_some()
            || join.proof.is_some();
        if is_privacy {
            return BASE_KAIGI_JOIN_ZK
                .saturating_add(KAIGI_RECORD_MUTATION_ESCROW)
                .saturating_add(gas_for_kaigi_proof_verification(instr, zk_gas));
        }
        return BASE_KAIGI_JOIN.saturating_add(KAIGI_RECORD_MUTATION_ESCROW);
    }
    if let Some(leave) = any.downcast_ref::<dm_isi::kaigi::LeaveKaigi>() {
        let is_privacy = leave.commitment.is_some()
            || leave.nullifier.is_some()
            || leave.roster_root.is_some()
            || leave.proof.is_some();
        if is_privacy {
            return BASE_KAIGI_LEAVE_ZK
                .saturating_add(KAIGI_RECORD_MUTATION_ESCROW)
                .saturating_add(gas_for_kaigi_proof_verification(instr, zk_gas));
        }
        return BASE_KAIGI_LEAVE.saturating_add(KAIGI_RECORD_MUTATION_ESCROW);
    }
    if any.is::<dm_isi::kaigi::EndKaigi>() {
        return BASE_KAIGI_END
            .saturating_add(KAIGI_RECORD_MUTATION_ESCROW)
            .saturating_add(gas_for_kaigi_proof_verification(instr, zk_gas));
    }
    if let Some(usage) = any.downcast_ref::<dm_isi::kaigi::RecordKaigiUsage>() {
        let is_privacy = usage.usage_commitment.is_some() || usage.proof.is_some();
        if is_privacy {
            return BASE_KAIGI_USAGE_ZK
                .saturating_add(KAIGI_RECORD_MUTATION_ESCROW)
                .saturating_add(gas_for_kaigi_proof_verification(instr, zk_gas));
        }
        return BASE_KAIGI_USAGE.saturating_add(KAIGI_RECORD_MUTATION_ESCROW);
    }
    if let Some(update) = any.downcast_ref::<dm_isi::kaigi::SetKaigiRelayManifest>() {
        let manifest_gas = update
            .relay_manifest
            .as_ref()
            .map_or(0, kaigi_relay_manifest_gas);
        return BASE_KAIGI_RELAY_MANIFEST
            .saturating_add(KAIGI_RECORD_MUTATION_ESCROW)
            .saturating_add(manifest_gas);
    }
    if let Some(register) = any.downcast_ref::<dm_isi::kaigi::RegisterKaigiRelay>() {
        let key_bytes = u64::try_from(register.relay.hpke_public_key.len()).unwrap_or(u64::MAX);
        return BASE_KAIGI_RELAY_REGISTER
            .saturating_add(KAIGI_RELAY_STATE_READ_ESCROW)
            .saturating_add(PER_BYTE_KAIGI_RELAY_DESCRIPTOR.saturating_mul(key_bytes));
    }
    if any
        .downcast_ref::<dm_isi::kaigi::UnregisterKaigiRelay>()
        .is_some()
    {
        return BASE_KAIGI_RELAY_UNREGISTER.saturating_add(KAIGI_RELAY_STATE_READ_ESCROW);
    }
    if let Some(report) = any.downcast_ref::<dm_isi::kaigi::ReportKaigiRelayHealth>() {
        let notes_bytes = report
            .notes
            .as_ref()
            .map_or(0, |notes| u64::try_from(notes.len()).unwrap_or(u64::MAX));
        return BASE_KAIGI_RELAY_HEALTH
            .saturating_add(KAIGI_RELAY_STATE_READ_ESCROW)
            .saturating_add(PER_BYTE_JSON.saturating_mul(notes_bytes));
    }
    if any.is::<dm_isi::kaigi_session::PruneKaigiV1>() {
        return KAIGI_SESSION_ESCROW.saturating_add(
            PER_KAIGI_SEAT_REMOVAL
                .saturating_mul(iroha_data_model::kaigi::session::KAIGI_PRUNE_SEATS_V1 as u64),
        );
    }
    if any.is::<dm_isi::kaigi_session::SetKaigiMediaKeyV1>()
        || any.is::<dm_isi::kaigi_session::SetKaigiTariffV1>()
    {
        return KAIGI_SESSION_ESCROW.saturating_add(KAIGI_LINEAGE_ESCROW);
    }
    if any.is::<dm_isi::kaigi_session::FundKaigiUsageV1>()
        || any.is::<dm_isi::kaigi_session::RefundKaigiUsageV1>()
    {
        return BASE_TRANSFER
            .saturating_add(KAIGI_SESSION_ESCROW)
            .saturating_add(KAIGI_LINEAGE_ESCROW);
    }
    if any.is::<dm_isi::kaigi_session::ClaimKaigiUsageV1>() {
        return BASE_TRANSFER
            .saturating_add(KAIGI_SESSION_ESCROW)
            .saturating_add(KAIGI_LINEAGE_ESCROW)
            .saturating_add(KAIGI_VOUCHER_SIGNATURE);
    }
    if any
        .downcast_ref::<dm_isi::smart_contract_code::RegisterSmartContractCode>()
        .is_some()
        || any.is::<iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1>()
    {
        return BASE_REGISTER_SMART_CONTRACT;
    }
    if let Some(register) = any.downcast_ref::<dm_isi::sorafs::RegisterPinManifest>() {
        return gas_for_register_pin_manifest(register.manifest_payload.len());
    }
    if let Some(create) =
        any.downcast_ref::<dm_isi::governance::CreateParliamentGovernanceAttemptV1>()
    {
        return parliament_encoded_input_gas(create.encode().len());
    }
    if let Some(transition) =
        any.downcast_ref::<dm_isi::governance::SubmitParliamentLifecycleTransitionV1>()
    {
        return gas_for_parliament_transition(transition);
    }
    if let Some(registration) = any.downcast_ref::<
        iroha_data_model::governance::anonymous_ballot::RegisterParliamentCredentialV1,
    >() {
        return gas_for_parliament_credential_registration(registration);
    }
    // An anonymous attempt's creation and its account-signed transitions cost their encoded
    // bytes, as their baseline counterparts do: none verifies a proof.
    if let Some(create) = any.downcast_ref::<
        iroha_data_model::governance::anonymous_ballot::CreateAnonymousParliamentAttemptV1,
    >() {
        return parliament_encoded_input_gas(create.encode().len());
    }
    if let Some(transition) = any.downcast_ref::<
        iroha_data_model::governance::anonymous_ballot::SubmitAnonymousParliamentTransitionV1,
    >() {
        return parliament_encoded_input_gas(transition.encode().len());
    }
    if let Some(request) =
        any.downcast_ref::<dm_isi::producer_finance::ExecuteEconomicOperationV1>()
    {
        return parliament_encoded_input_gas(request.encode().len());
    }
    // A citizen referendum stores its title and question, so it pays for its encoded bytes.
    if let Some(create) =
        any.downcast_ref::<dm_isi::citizen_referendum::CreateCitizenReferendumV1>()
    {
        return parliament_encoded_input_gas(create.encode().len());
    }
    if let Some(gas) = sccp_instruction_gas(any) {
        return gas;
    }
    if let Some(gas) = staking_instruction_gas(any) {
        return gas;
    }
    if let Some(allocation) =
        any.downcast_ref::<dm_isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation>()
    {
        return BASE_REGISTER
            .saturating_add(gas_for_fastpq_axt_proof(&allocation.proof_blob, zk_gas));
    }
    // Unclassified instructions have a fixed first-release cost. Avoid encoding
    // the full instruction here: the retired per-byte factor was zero, so that
    // allocation and traversal could not affect the charged gas.
    BASE_CUSTOM
}
fn kaigi_relay_manifest_gas(manifest: &iroha_data_model::kaigi::KaigiRelayManifest) -> u64 {
    manifest.hops.iter().fold(0_u64, |total, hop| {
        let key_bytes = u64::try_from(hop.hpke_public_key.len()).unwrap_or(u64::MAX);
        total
            .saturating_add(PER_KAIGI_RELAY_HOP)
            .saturating_add(KAIGI_RELAY_STATE_READ_ESCROW)
            .saturating_add(PER_BYTE_KAIGI_RELAY_DESCRIPTOR.saturating_mul(key_bytes))
    })
}
/// Compute gas for a sequence of instructions under the verification gas
/// schedule `zk_gas` of the executing block.
///
/// # Errors
/// Returns the original local refusal from any instruction before producing a total.
pub fn meter_instructions(
    instructions: &[InstructionBox],
    zk_gas: &ActualConfidentialGas,
) -> Result<u64, VerificationRefusal> {
    meter_instruction_iter(instructions.iter(), zk_gas)
}

/// Meter borrowed instructions in source order without collecting a batch.
///
/// # Errors
/// Returns the first local refusal, even if the running total already saturated.
pub(crate) fn meter_instruction_iter<'a>(
    mut instructions: impl Iterator<Item = &'a InstructionBox>,
    zk_gas: &ActualConfidentialGas,
) -> Result<u64, VerificationRefusal> {
    instructions.try_fold(0_u64, |total, instruction| {
        Ok(total.saturating_add(meter_instruction(instruction, zk_gas)?))
    })
}
/// Return the portion of the gas schedule attributed to confidential ISIs,
/// priced by the verification gas schedule `zk_gas` of the executing block.
///
/// # Errors
/// Returns the original local refusal if proof metadata cannot be read.
pub fn confidential_gas_cost(
    instr: &InstructionBox,
    zk_gas: &ActualConfidentialGas,
) -> Result<u64, VerificationRefusal> {
    let any = instr.as_any();
    if let Some(verify) = any.downcast_ref::<dm_isi::zk::VerifyProof>() {
        return gas_for_proof_attachment(&verify.attachment, 0, 0, zk_gas);
    }
    if let Some(ballot) = any.downcast_ref::<dm_isi::zk::SubmitBallot>() {
        return gas_for_proof_attachment(&ballot.ballot_proof, 1, 0, zk_gas);
    }
    if let Some(finalize) = any.downcast_ref::<dm_isi::zk::FinalizeElection>() {
        return gas_for_proof_attachment(&finalize.tally_proof, 0, 0, zk_gas);
    }
    Ok(confidential_gas_cost_without_proof_attachment(
        instr, zk_gas,
    ))
}
fn confidential_gas_cost_without_proof_attachment(
    instr: &InstructionBox,
    zk_gas: &ActualConfidentialGas,
) -> u64 {
    let any = instr.as_any();
    if let Some(transition) =
        any.downcast_ref::<dm_isi::governance::SubmitParliamentLifecycleTransitionV1>()
    {
        return parliament_transition_confidential_work_gas(&transition.transition);
    }
    if any.is::<iroha_data_model::governance::anonymous_ballot::RegisterParliamentCredentialV1>() {
        return parliament_anonymous_registration_proof_gas();
    }
    if let Some(allocation) =
        any.downcast_ref::<dm_isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation>()
    {
        return gas_for_fastpq_axt_proof(&allocation.proof_blob, zk_gas);
    }
    gas_for_kaigi_proof_verification(instr, zk_gas)
}
/// Return the saturating confidential-gas total for an instruction sequence.
///
/// # Errors
/// Returns the first original unfinished quote instead of a partial total.
pub(crate) fn sum_confidential_gas_costs<I>(
    instructions: I,
    zk_gas: &ActualConfidentialGas,
) -> Result<u64, VerificationRefusal>
where
    I: IntoIterator,
    I::Item: Borrow<InstructionBox>,
{
    instructions
        .into_iter()
        .try_fold(0_u64, |total, instruction| {
            Ok(total.saturating_add(confidential_gas_cost(instruction.borrow(), zk_gas)?))
        })
}
#[cfg(test)]
mod tests {
    use super::*;
    use iroha_model_base::domain::DomainId;

    #[test]
    fn stock_charges_follow_the_work_and_fit_shipped_gas() {
        use iroha_crypto::{Algorithm, Hash, HashOf, Signature};
        use iroha_data_model::{
            NetworkId,
            block::BlockHeader,
            execution_proofs::{
                ExecutionProofEnvelopeV1, ExecutionPublicInputsV1, RaceResultV1, RaceStandingV1,
            },
            game::{
                GameCheckpointV1, GameCommitmentSetV1, GameOutcomeV1, GameSlotSignatureV1,
                SignedStockCheckpointV1, stock_replay_profile_id_v1,
            },
            isi::game::{CommitStockCheckpointV1, SettleGameSessionV1},
        };
        let id = Hash::new(b"stock gas fixture");
        let signatures: Vec<_> = (0..8)
            .map(|slot| GameSlotSignatureV1 {
                slot,
                signature: Signature::from_bytes(&vec![
                    1;
                    Algorithm::MlDsa.signature_payload_len()
                ]),
            })
            .collect();
        let checkpoint = GameCheckpointV1 {
            session_id: id,
            epoch: 0,
            tick: 8094,
            transcript_root: id,
            state_root: id,
            terminal: false,
        };
        let frontier = GameCommitmentSetV1 {
            session_id: id,
            epoch: 0,
            start_tick: checkpoint.tick,
            parent_transcript_root: id,
            commitments: vec![id; 8],
            signatures: signatures.clone(),
        };
        let signed = SignedStockCheckpointV1 {
            checkpoint,
            signatures,
            replay: vec![0; checkpoint.tick as usize * 8],
        };
        let publication: InstructionBox =
            CommitStockCheckpointV1::new(id, signed, Some(frontier)).into();
        let proposal = ExecutionProofEnvelopeV1 {
            version: 1,
            profile_id: stock_replay_profile_id_v1(),
            proof_bytes: vec![0; 52],
            statement: ExecutionPublicInputsV1 {
                network_id: NetworkId::from_genesis_hash(
                    HashOf::<BlockHeader>::from_untyped_unchecked(id),
                ),
                session_id: id,
                manifest_hash: id,
                roster_hash: id,
                dispute_root: id,
                transcript_root: id,
                outcome_hash: id,
            },
        };
        let outcome = GameOutcomeV1 {
            terminal_tick: 8100,
            winner_slots: vec![0],
            result: vec![],
        };
        let original: InstructionBox =
            SettleGameSessionV1::new(id, proposal.clone(), outcome.clone()).into();
        assert_eq!(
            meter_instruction(&original, &DEFAULT_ZK_GAS).unwrap(),
            250_000 + 52 * 5
        );
        let settle = |drivers: u8, terminal_tick: u32, winners: u8| {
            let winner_slots = (0..winners).collect::<Vec<_>>();
            let result = RaceResultV1 {
                ticks: terminal_tick,
                standings: (0..drivers)
                    .map(|slot| RaceStandingV1 {
                        slot,
                        finish_tick: Some(terminal_tick),
                        dnf_tick: None,
                        progress_mm: 6_000_000,
                    })
                    .collect(),
                winners: winner_slots.clone(),
            }
            .encode();
            let settlement: InstructionBox = dm_isi::game::SettleStockSessionV1::new(
                id,
                proposal.clone(),
                GameOutcomeV1 {
                    terminal_tick,
                    winner_slots,
                    result,
                },
            )
            .into();
            meter_instruction(&settlement, &DEFAULT_ZK_GAS).unwrap()
        };
        // Keep the original 1,980-gas ceiling independently of the network tariff.
        for ticks in [2_520, 4_116, 5_364] {
            assert!(settle(2, ticks, 1) <= 1_980, "{}", settle(2, ticks, 1));
        }
        // More drivers, ticks or awards cost more. A refund pays every driver.
        assert!(settle(3, 2_520, 1) > settle(2, 2_520, 1));
        assert!(settle(2, 2_526, 1) > settle(2, 2_520, 1));
        assert!(settle(2, 2_520, 2) > settle(2, 2_520, 1) + BASE_TRANSFER - 1);
        // One tick of controls need not fill a whole charged unit.
        assert_eq!(game_record_gas(2, 1), game_record_gas(2, 0) + 1);
        let largest = settle(8, 8_100, 0);
        assert!(largest >= game_record_gas(8, 8_100) + 8 * BASE_TRANSFER);
        // A result that does not decode pays for the largest roster.
        let garbled: InstructionBox =
            dm_isi::game::SettleStockSessionV1::new(id, proposal.clone(), outcome).into();
        assert!(
            meter_instruction(&garbled, &DEFAULT_ZK_GAS).unwrap()
                >= game_record_gas(8, 8_100) + BASE_TRANSFER
        );
        let publish = meter_instruction(&publication, &DEFAULT_ZK_GAS).unwrap();
        assert_eq!(
            publish,
            game_record_gas(8, 0)
                + 16 * GAME_SIGNATURE
                + (8_094_u64 * 8).div_ceil(STOCK_REPLAY_TICKS_PER_GAS)
                + (8_094_u64 * 8).div_ceil(STOCK_RECORD_TICKS_PER_GAS)
        );
        assert!(publish < 1_680_000 && largest < 1_680_000);

        // Steps without a declared tick reserve the longest race.
        let advance: InstructionBox = dm_isi::game::AdvanceGameDeadlineV1::new(id).into();
        assert_eq!(
            meter_instruction(&advance, &DEFAULT_ZK_GAS).unwrap(),
            game_record_gas(8, 8_100)
        );
        let reveal = |start_tick| {
            let reveal: InstructionBox = dm_isi::game::RevealGameInputsV1 {
                reveal: iroha_data_model::game::GameInputRevealV1 {
                    session_id: id,
                    epoch: 0,
                    start_tick,
                    slot: 0,
                    payload: vec![0; 12],
                    salt: id,
                },
            }
            .into();
            meter_instruction(&reveal, &DEFAULT_ZK_GAS).unwrap()
        };
        assert_eq!(reveal(0), game_record_gas(8, 0));
        assert_eq!(
            reveal(8_094),
            reveal(0) + (8_094_u64 * 8).div_ceil(STOCK_RECORD_TICKS_PER_GAS)
        );
        assert_eq!(reveal(u32::MAX), reveal(8_100));
    }

    #[test]
    fn account_controller_record_gas_is_base_plus_canonical_bytes() {
        let key = iroha_crypto::KeyPair::random().public_key().clone();
        let controller = AccountController::single(key);
        let len = u64::try_from(controller.encode().len()).expect("length fits");
        assert_eq!(BASE_ACCOUNT_CONTROLLER_RECORD, BASE_SET_KV);
        assert_eq!(
            account_controller_record_gas(&controller),
            BASE_ACCOUNT_CONTROLLER_RECORD + PER_BYTE_ACCOUNT_CONTROLLER_RECORD * len
        );
    }

    #[test]
    fn register_account_meters_the_revealed_controller_record() {
        let key = iroha_crypto::KeyPair::random().public_key().clone();
        let controller = AccountController::single(key);
        let bare = iroha_data_model::account::NewAccount::new(
            controller
                .account_id()
                .expect("a single key has its commitment"),
        );
        let revealed = bare.clone().with_controller(Some(controller.clone()));
        let bare_gas = meter_instruction(
            &dm_isi::register::Register::account(bare).into(),
            &DEFAULT_ZK_GAS,
        )
        .expect("meter bare registration");
        let revealed_gas = meter_instruction(
            &dm_isi::register::Register::account(revealed).into(),
            &DEFAULT_ZK_GAS,
        )
        .expect("meter revealing registration");
        assert_eq!(bare_gas, BASE_REGISTER + KAIGI_RECORD_READ_ESCROW);
        assert_eq!(
            revealed_gas,
            bare_gas + account_controller_record_gas(&controller)
        );
    }

    #[test]
    fn replace_account_controller_meters_its_payload_record_and_signatory_rekeys_do_not() {
        let old = iroha_crypto::KeyPair::random().public_key().clone();
        let new = iroha_crypto::KeyPair::random().public_key().clone();
        let account = iroha_data_model::account::AccountId::new(old.clone());
        let controller = AccountController::single(new.clone());
        let replace: InstructionBox = dm_isi::account_recovery::ReplaceAccountController {
            account: account.clone(),
            new_controller: controller.clone(),
        }
        .into();
        assert_eq!(
            meter_instruction(&replace, &DEFAULT_ZK_GAS).expect("meter replace"),
            BASE_CUSTOM + KAIGI_RECORD_READ_ESCROW + account_controller_record_gas(&controller)
        );
        let add: InstructionBox = dm_isi::AddSignatory {
            account,
            signatory: new,
        }
        .into();
        assert_eq!(
            meter_instruction(&add, &DEFAULT_ZK_GAS).expect("meter add signatory"),
            BASE_CUSTOM + KAIGI_RECORD_READ_ESCROW
        );
    }

    #[test]
    fn two_schedules_meter_independently_in_one_process() {
        use iroha_data_model::{isi::zk::VerifyProof, proof::VerifyingKeyId};
        // The schedule is an argument, not process state: two blocks with
        // different committed policies are metered side by side.
        let changed = ActualConfidentialGas {
            proof_base: DEFAULT_ZK_GAS.proof_base + 1,
            per_public_input: DEFAULT_ZK_GAS.per_public_input + 2,
            per_proof_byte: DEFAULT_ZK_GAS.per_proof_byte + 3,
            per_nullifier: DEFAULT_ZK_GAS.per_nullifier + 4,
            per_commitment: DEFAULT_ZK_GAS.per_commitment + 5,
        };
        let fixture = native_framing_fixture_envelope(
            crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
            [0u8; 32],
        );
        let proof_box = fixture.proof_box("pipa-r/pasta");
        let attachment = ProofAttachment::new_ref(
            proof_box.backend.clone(),
            proof_box,
            VerifyingKeyId::new("pipa-r/pasta", "vk-two-schedules"),
        );
        let proof_bytes = attachment.proof.bytes.len() as u64;
        let public_inputs = super::ipa_public_input_count(&attachment)
            .expect("gas attempt must complete in this fixture")
            .expect("native public column");
        assert_eq!(public_inputs, 9);
        let instruction: InstructionBox = VerifyProof::new(attachment).into();
        let under_default = meter_instruction(&instruction, &DEFAULT_ZK_GAS)
            .expect("gas attempt must complete in this fixture");
        let under_changed = meter_instruction(&instruction, &changed)
            .expect("gas attempt must complete in this fixture");
        assert_eq!(
            under_changed - under_default,
            1 + 2 * public_inputs + 3 * proof_bytes
        );
        // Metering under one schedule leaves the other unchanged.
        assert_eq!(
            meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            under_default
        );
        assert_eq!(
            confidential_gas_cost(&instruction, &changed)
                .expect("gas attempt must complete in this fixture"),
            under_changed
        );
        // An instruction without a proof costs the same under every schedule.
        let (account, _) = gen_account_in("wonderland");
        let plain = InstructionBox::from(SetKeyValueBox::from(SetKeyValue::account(
            account,
            "k".parse().expect("valid name"),
            Json::new("v"),
        )));
        assert_eq!(
            meter_instruction(&plain, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            meter_instruction(&plain, &changed).expect("gas attempt must complete in this fixture")
        );
        assert_eq!(
            confidential_gas_cost(&plain, &changed)
                .expect("gas attempt must complete in this fixture"),
            0
        );
    }
    #[test]
    fn block_gas_component_fit_is_overflow_safe() {
        assert!(gas_components_fit_block_limit(0, [u64::MAX, 1]));
        assert!(gas_components_fit_block_limit(u64::MAX, [u64::MAX]));
        assert!(!gas_components_fit_block_limit(u64::MAX, [u64::MAX, 1]));
        assert!(!gas_components_fit_block_limit(u64::MAX, [u64::MAX - 1, 2]));
        assert!(gas_components_fit_block_limit(10, [3, 7]));
        assert!(!gas_components_fit_block_limit(10, [3, 8]));
    }
    use crate::{
        kura::Kura, query::store::LiveQueryStore, state::State,
        zk::test_utils::native_framing_fixture_envelope,
    };
    use iroha_config::parameters::actual as cfg;
    use iroha_data_model::governance::types::{
        BallotAttemptId, GovernanceAttemptId, PARLIAMENT_TIMED_OVN_BALLOT_CHUNK_MAX_RECORDS_V1,
    };
    use iroha_data_model::prelude::*;
    use iroha_model_base::metadata::Metadata;
    use iroha_primitives::json::Json;
    use iroha_test_samples::gen_account_in;
    fn sample_account() -> AccountId {
        gen_account_in("wonderland").0
    }
    /// A vault allocation pays for verifying its FASTPQ proof under the block's committed
    /// schedule: one proof base and six public inputs, plus the blob's bytes at the hashing
    /// rate rather than the schedule's per-proof-byte rate. The receipt reports that
    /// verification share as confidential gas, and a maximal blob still fits a shipped block.
    #[test]
    fn fee_sponsor_vault_allocation_meters_its_fastpq_proof_with_the_committed_schedule() {
        use iroha_data_model::{
            isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation,
            nexus::{MAX_AXT_PROOF_BLOB_PAYLOAD_BYTES, ProofBlob},
        };
        use iroha_model_base::topology::DataSpaceId;

        const SHIPPED_BLOCK_GAS_LIMIT: u64 = 1_680_000;

        let owner = sample_account();
        let allocation = |proof_bytes: usize| -> InstructionBox {
            RegisterVerifiedFeeSponsorVaultAllocation {
                program_id: FeeSponsorProgramId::new(
                    owner.clone(),
                    "gas".parse().expect("program name"),
                ),
                program_revision: 1,
                asset_definition_id: AssetDefinitionId::derive_from_components(
                    DomainId::try_new("wonderland", "universal").expect("valid domain id"),
                    "xor".parse().expect("asset name"),
                ),
                verified_allocation: 1_u32.into(),
                source_dataspace_id: DataSpaceId::UNIVERSAL,
                source_height: 1,
                source_state_root: iroha_crypto::Hash::new(b"gas-source"),
                expires_at_height: 2,
                lease_id: iroha_crypto::Hash::new(b"gas-lease"),
                manifest_root: [1; 32],
                proof_blob: ProofBlob {
                    payload: vec![0xA5; proof_bytes],
                    expiry_slot: None,
                },
            }
            .into()
        };
        let schedule = ActualConfidentialGas {
            proof_base: 1_337,
            per_public_input: 41,
            per_proof_byte: 17,
            per_nullifier: 43,
            per_commitment: 47,
        };
        let meter = |instruction: &InstructionBox, zk_gas: &ActualConfidentialGas| {
            meter_instruction(instruction, zk_gas).expect("gas attempt must complete")
        };

        let instruction = allocation(1_000);
        let expected_proof_gas = 1_337 + 41 * 6 + 1_000_u64.div_ceil(8);
        assert_eq!(
            meter(&instruction, &schedule),
            BASE_REGISTER + expected_proof_gas
        );
        assert_eq!(
            confidential_gas_cost(&instruction, &schedule).expect("gas attempt must complete"),
            expected_proof_gas
        );
        // Proof bytes cost one gas per started eight-byte unit, whatever `per_proof_byte` says.
        assert_eq!(
            meter(&allocation(1_001), &schedule) - meter(&instruction, &schedule),
            1
        );
        assert_eq!(
            meter(&allocation(1_008), &schedule),
            meter(&allocation(1_001), &schedule)
        );
        let other_byte_rate = ActualConfidentialGas {
            per_proof_byte: 1,
            ..schedule
        };
        assert_eq!(
            meter(&instruction, &other_byte_rate),
            meter(&instruction, &schedule)
        );
        // The committed base and public-input rates move the price.
        let raised = ActualConfidentialGas {
            proof_base: schedule.proof_base + 1,
            per_public_input: schedule.per_public_input + 1,
            ..schedule
        };
        assert_eq!(
            meter(&instruction, &raised) - meter(&instruction, &schedule),
            1 + 6
        );
        // A maximal blob under the protocol default fits a block of the shipped limit.
        let maximal = meter(
            &allocation(MAX_AXT_PROOF_BLOB_PAYLOAD_BYTES),
            &DEFAULT_ZK_GAS,
        );
        assert_eq!(
            maximal,
            BASE_REGISTER
                + DEFAULT_ZK_GAS_BASE_VERIFY
                + 6 * DEFAULT_ZK_GAS_PER_PUBLIC_INPUT
                + 262_144
        );
        assert!(maximal < SHIPPED_BLOCK_GAS_LIMIT);
    }
    #[test]
    fn set_kv_scales_with_value_length() {
        let id = sample_account();
        let small = SetKeyValue::account(id.clone(), "k".parse().unwrap(), Json::new("v"));
        let big = SetKeyValue::account(id, "k".parse().unwrap(), Json::new("v".repeat(256)));
        let g_small = meter_instruction(
            &InstructionBox::from(SetKeyValueBox::from(small)),
            &DEFAULT_ZK_GAS,
        )
        .expect("gas attempt must complete in this fixture");
        let g_big = meter_instruction(
            &InstructionBox::from(SetKeyValueBox::from(big)),
            &DEFAULT_ZK_GAS,
        )
        .expect("gas attempt must complete in this fixture");
        assert!(g_big > g_small);
    }
    #[test]
    fn domain_registration_gas_accounts_for_kaigi_allowlist_bytes() {
        use iroha_data_model::kaigi::{KaigiRelayAllowlist, kaigi_relay_allowlist_key};

        let key = kaigi_relay_allowlist_key().expect("allowlist metadata key");
        let small_value = Json::try_new(KaigiRelayAllowlist::default()).expect("small allowlist");
        let mut large_allowlist = KaigiRelayAllowlist::default();
        for _ in 0..32 {
            large_allowlist.allowed_relays.insert(sample_account());
        }
        let large_value = Json::try_new(large_allowlist).expect("large allowlist");
        let make_registration = |name: &str, value: Json| {
            let mut metadata = Metadata::default();
            metadata.insert(key.clone(), value);
            InstructionBox::from(Register::domain(
                Domain::new(DomainId::try_new(name, "universal").expect("valid domain id"))
                    .with_metadata(metadata),
            ))
        };
        let small = make_registration("small-allowlist-gas", small_value.clone());
        let large = make_registration("large-allowlist-gas", large_value.clone());
        assert_eq!(
            meter_instruction(&small, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_REGISTER
                + u64::try_from(small_value.as_ref().len()).expect("JSON length fits u64")
        );
        assert_eq!(
            meter_instruction(&large, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_REGISTER
                + u64::try_from(large_value.as_ref().len()).expect("JSON length fits u64")
        );
        assert!(
            meter_instruction(&large, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture")
                > meter_instruction(&small, &DEFAULT_ZK_GAS)
                    .expect("gas attempt must complete in this fixture")
        );
    }
    #[test]
    fn mint_and_transfer_have_nonzero_costs() {
        let a = sample_account();
        let def: AssetDefinitionId =
            iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal").unwrap(),
                "xor".parse().unwrap(),
            );
        let mint =
            dm_isi::mint_burn::Mint::asset_quantity(1u64, AssetId::of(def.clone(), a.clone()));
        let xfer = dm_isi::transfer::Transfer::asset_quantity(AssetId::of(def, a.clone()), 1u64, a);
        let g_mint = meter_instruction(
            &InstructionBox::from(dm_isi::mint_burn::MintBox::from(mint)),
            &DEFAULT_ZK_GAS,
        )
        .expect("gas attempt must complete in this fixture");
        let g_xfer = meter_instruction(
            &InstructionBox::from(dm_isi::transfer::TransferBox::from(xfer)),
            &DEFAULT_ZK_GAS,
        )
        .expect("gas attempt must complete in this fixture");
        assert!(g_mint > 0);
        assert_eq!(g_xfer, BASE_TRANSFER);
    }
    #[test]
    fn sealed_commitment_cost_is_nonzero_and_size_sensitive() {
        let small = meter_sealed_transaction_commitment(32);
        let large = meter_sealed_transaction_commitment(256);
        assert!(small > 0);
        assert!(large > small);
    }
    #[test]
    fn pin_manifest_registration_gas_scales_with_manifest_bytes() {
        let small = InstructionBox::from(dm_isi::sorafs::RegisterPinManifest::new(
            vec![0; 1],
            None,
            None,
        ));
        let large = InstructionBox::from(dm_isi::sorafs::RegisterPinManifest::new(
            vec![0; 4096],
            None,
            None,
        ));
        let small = meter_instruction(&small, &DEFAULT_ZK_GAS)
            .expect("gas attempt must complete in this fixture");
        let large = meter_instruction(&large, &DEFAULT_ZK_GAS)
            .expect("gas attempt must complete in this fixture");
        assert_eq!(small, BASE_REGISTER_PIN_MANIFEST + 1);
        assert_eq!(large, BASE_REGISTER_PIN_MANIFEST + 4096);
        assert_eq!(large - small, 4095);
    }
    #[test]
    fn batch_meter_sums_items() {
        let a = sample_account();
        let def: AssetDefinitionId =
            iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal").unwrap(),
                "rose".parse().unwrap(),
            );
        let r = dm_isi::register::Register::asset_definition({
            let __asset_definition_id = def.clone();
            AssetDefinition::numeric(
                __asset_definition_id.clone(),
                "rose".to_owned(),
                iroha_data_model::asset::AssetBalancePolicy::Global,
                None,
            )
        });
        let m = dm_isi::mint_burn::Mint::asset_quantity(10u64, AssetId::of(def, a));
        let v = vec![
            InstructionBox::from(dm_isi::register::RegisterBox::from(r)),
            InstructionBox::from(dm_isi::mint_burn::MintBox::from(m)),
        ];
        let sum_inline = v
            .iter()
            .map(|instruction| {
                meter_instruction(instruction, &DEFAULT_ZK_GAS)
                    .expect("gas attempt must complete in this fixture")
            })
            .sum::<u64>();
        assert_eq!(
            sum_inline,
            meter_instructions(&v, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture")
        );
        let borrowed = [Some(&v[0]), None, Some(&v[1])].into_iter().flatten();
        assert_eq!(
            meter_instruction_iter(borrowed, &DEFAULT_ZK_GAS).unwrap(),
            sum_inline
        );
        assert_eq!(
            meter_instruction_iter(std::iter::empty(), &DEFAULT_ZK_GAS).unwrap(),
            0
        );
    }
    #[test]
    fn batch_meter_saturates_governed_kaigi_proof_costs() {
        use iroha_data_model::{
            isi::kaigi::CreateKaigi,
            kaigi::{KaigiId, NewKaigi},
        };

        let saturating = ActualConfidentialGas {
            proof_base: u64::MAX,
            per_public_input: 0,
            per_proof_byte: 0,
            per_nullifier: 0,
            per_commitment: 0,
        };
        let call_id = KaigiId::new(
            DomainId::try_new("kaigi-gas", "universal").expect("valid domain id"),
            "saturated-batch".parse().expect("valid call name"),
        );
        let make_instruction = || {
            InstructionBox::from(CreateKaigi {
                call: NewKaigi::with_defaults(call_id.clone(), sample_account()),
                commitment: None,
                nullifier: None,
                roster_root: None,
                proof: Some(Vec::new()),
            })
        };
        let instructions = [make_instruction(), make_instruction()];
        assert_eq!(
            meter_instruction(&instructions[0], &saturating)
                .expect("gas attempt must complete in this fixture"),
            u64::MAX
        );
        assert_eq!(
            meter_instructions(&instructions, &saturating)
                .expect("gas attempt must complete in this fixture"),
            u64::MAX
        );
        assert_eq!(
            super::sum_confidential_gas_costs(instructions.iter(), &saturating)
                .expect("gas attempt must complete in this fixture"),
            u64::MAX,
            "queued confidential-gas accounting must saturate too"
        );
    }
    #[test]
    fn batch_meter_saturates_on_overflow() {
        use iroha_data_model::{isi::zk::VerifyProof, proof::VerifyingKeyId};

        let saturating = ActualConfidentialGas {
            proof_base: u64::MAX,
            per_public_input: 0,
            per_proof_byte: 0,
            per_nullifier: 0,
            per_commitment: 0,
        };
        let fixture = native_framing_fixture_envelope(
            crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
            [0_u8; 32],
        );
        let proof_box = fixture.proof_box("pipa-r/pasta");
        let attachment = ProofAttachment::new_ref(
            proof_box.backend.clone(),
            proof_box,
            VerifyingKeyId::new("pipa-r/pasta", "vk-batch-overflow"),
        );
        let instruction: InstructionBox = VerifyProof::new(attachment).into();
        let gas = meter_instructions(&[instruction.clone(), instruction], &saturating)
            .expect("gas attempt must complete in this fixture");

        assert_eq!(gas, u64::MAX);
    }
    #[test]
    fn unclassified_instruction_has_fixed_cost() {
        let instruction = InstructionBox::from(dm_isi::SetParameter::new(
            iroha_data_model::parameter::Parameter::Sumeragi(
                iroha_data_model::parameter::system::SumeragiParameter::MaxClockDriftMs(1),
            ),
        ));
        assert_eq!(
            meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_CUSTOM
        );
    }
    #[test]
    fn staking_instructions_pay_for_their_passes_transfers_and_signatures() {
        use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, SignatureOf};
        use iroha_data_model::{
            NetworkId,
            isi::staking::{
                ActivatePublicLaneValidator, BondPublicLaneStake, ClaimPublicLaneRewards,
                ExitPublicLaneValidator, FinalizePublicLaneUnbond,
                PublicLaneCandidateAuthorization, PublicLanePeerBindingAuthorization,
                RebindPublicLaneValidatorPeer, RegisterPublicLaneCandidate,
                RegisterPublicLaneValidator, SchedulePublicLaneUnbond, SlashPublicLaneValidator,
            },
            nexus::{
                PublicLaneFeeRewardClaimV1, PublicLaneMonetaryBondV1, PublicLaneMonetaryPlanV1,
                PublicLaneMonetaryPreconditionV1, PublicLaneMonetaryRegistrationV1,
                PublicLaneMonetaryScopeV1, PublicLaneRewardClaimPlanV1,
            },
        };
        use iroha_model_base::{metadata::Metadata, peer::PeerId, topology::LaneId};
        use iroha_primitives::numeric::Quantity;

        let lane = LaneId::SINGLE;
        let key = KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519);
        let account = iroha_data_model::account::AccountId::new(key.public_key().clone());
        let bls = KeyPair::from_seed(vec![0x52; 32], Algorithm::BlsNormal);
        let peer = PeerId::from(bls.public_key().clone());
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"staking gas network",
        )));
        let asset = iroha_data_model::asset::AssetId::new(
            iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
                .parse()
                .expect("network XOR"),
            account.clone(),
        );
        let plan = |precondition| PublicLaneMonetaryPlanV1 {
            network_scope: PublicLaneMonetaryScopeV1::Network(network),
            valid_until_height: 9,
            source_asset: asset.clone(),
            destination_asset: asset.clone(),
            amount: Quantity::one(),
            precondition,
        };
        let registration = RegisterPublicLaneValidator::new(
            lane,
            account.clone(),
            peer.clone(),
            account.clone(),
            Quantity::one(),
            Metadata::default(),
            plan(PublicLaneMonetaryPreconditionV1::Registration(
                PublicLaneMonetaryRegistrationV1 {
                    activation_height: 5,
                },
            )),
        );
        let bonding = plan(PublicLaneMonetaryPreconditionV1::Bond(
            PublicLaneMonetaryBondV1 {
                activation_height: 5,
                peer_id: peer.clone(),
            },
        ));
        let settled = BASE_CUSTOM + STAKING_LIFECYCLE_ESCROW;
        // The table of `specs/nexus_public_lanes.md` §2.8, in its order and in numbers.
        assert_eq!(
            [
                BASE_CUSTOM + BASE_TRANSFER,
                settled,
                settled + BASE_TRANSFER,
                settled + BASE_TRANSFER + STAKING_POSITIONS_ESCROW,
                settled + STAKING_PEER_SIGNATURE,
                settled + BASE_TRANSFER + 2 * STAKING_PEER_SIGNATURE,
            ],
            [308, 896, 1_076, 3_124, 32_896, 65_076]
        );
        let default_capacity = iroha_config::parameters::defaults::nexus::staking::MAX_VALIDATORS;
        assert!(u64::from(default_capacity.get()) <= STAKING_LANE_VALIDATORS);
        let cases: Vec<(InstructionBox, u64)> = vec![
            (
                ActivatePublicLaneValidator {
                    lane_id: lane,
                    validator: account.clone(),
                }
                .into(),
                settled,
            ),
            (
                ExitPublicLaneValidator {
                    lane_id: lane,
                    validator: account.clone(),
                    release_at_ms: 1,
                }
                .into(),
                settled,
            ),
            (
                SchedulePublicLaneUnbond {
                    lane_id: lane,
                    validator: account.clone(),
                    staker: account.clone(),
                    request_id: Hash::new(b"request"),
                    amount: Quantity::one(),
                    release_at_ms: 1,
                }
                .into(),
                settled,
            ),
            (registration.clone().into(), settled + BASE_TRANSFER),
            (
                FinalizePublicLaneUnbond {
                    lane_id: lane,
                    validator: account.clone(),
                    staker: account.clone(),
                    request_id: Hash::new(b"request"),
                    monetary_plan: bonding.clone(),
                }
                .into(),
                settled + BASE_TRANSFER,
            ),
            (
                BondPublicLaneStake {
                    lane_id: lane,
                    validator: account.clone(),
                    staker: account.clone(),
                    amount: Quantity::one(),
                    metadata: Metadata::default(),
                    monetary_plan: bonding.clone(),
                }
                .into(),
                settled + BASE_TRANSFER + STAKING_POSITIONS_ESCROW,
            ),
            (
                SlashPublicLaneValidator {
                    lane_id: lane,
                    validator: account.clone(),
                    offence_height: 1,
                    slash_id: Hash::new(b"slash"),
                    amount: Quantity::one(),
                    reason_code: "test".to_owned(),
                    metadata: Metadata::default(),
                    monetary_plan: bonding,
                }
                .into(),
                settled + BASE_TRANSFER + STAKING_POSITIONS_ESCROW,
            ),
            (
                RebindPublicLaneValidatorPeer::new(
                    lane,
                    account.clone(),
                    peer.clone(),
                    SignatureOf::<PublicLanePeerBindingAuthorization>::from_signature(
                        iroha_crypto::Signature::from_bytes(&[1; 48]),
                    ),
                )
                .into(),
                settled + STAKING_PEER_SIGNATURE,
            ),
            (
                RegisterPublicLaneCandidate {
                    registration,
                    activation_height: 5,
                    proof_of_possession: vec![1; 48],
                    peer_signature: SignatureOf::<PublicLaneCandidateAuthorization>::from_signature(
                        iroha_crypto::Signature::from_bytes(&[1; 48]),
                    ),
                }
                .into(),
                settled + BASE_TRANSFER + 2 * STAKING_PEER_SIGNATURE,
            ),
            (
                ClaimPublicLaneRewards {
                    lane_id: lane,
                    account: account.clone(),
                    claim_plan: PublicLaneRewardClaimPlanV1 {
                        network_scope: PublicLaneMonetaryScopeV1::Network(network),
                        valid_until_height: 9,
                        fee_claim: PublicLaneFeeRewardClaimV1 {
                            lifecycle_seal: [1; 32],
                            beneficiary_id: account.clone(),
                            beneficiary_revision: 0,
                            source_asset: asset.clone(),
                            destination_asset: asset.clone(),
                            amount: Quantity::one(),
                            expected_claim_sequence: 0,
                        },
                    },
                }
                .into(),
                BASE_CUSTOM + BASE_TRANSFER,
            ),
        ];
        for (instruction, expected) in cases {
            assert_eq!(
                meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                    .expect("gas attempt must complete in this fixture"),
                expected,
                "{instruction:?}"
            );
            assert!(expected > BASE_CUSTOM);
        }
    }
    fn parliament_corpus_instruction(
        record_count: usize,
    ) -> dm_isi::governance::SubmitParliamentLifecycleTransitionV1 {
        dm_isi::governance::SubmitParliamentLifecycleTransitionV1 {
            governance_attempt_id: GovernanceAttemptId::new([0x31; 32]),
            transition: dm_isi::governance::ParliamentLifecycleTransitionV1::FreezeTimedOvnCorpus(
                dm_isi::governance::ParliamentFreezeTimedOvnCorpusV1 {
                    ballot_attempt_id: BallotAttemptId::new([0x32; 32]),
                    ballot_records: vec![
                        vec![0x33; crate::governance::timed_ovn::TIMED_OVN_BALLOT_RECORD_BYTES_V1];
                        record_count
                    ],
                },
            ),
        }
    }
    #[test]
    fn parliament_attempt_creation_uses_encoded_input_schedule() {
        let create = dm_isi::governance::CreateParliamentGovernanceAttemptV1 {
            proposal: iroha_data_model::governance::types::ProposalKind::DeployContract(
                iroha_data_model::governance::types::DeployContractProposal {
                    proposal_operator: sample_account(),
                    contract_address:
                        "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw"
                            .parse()
                            .expect("parse gas fixture contract address"),
                    code_hash: iroha_data_model::governance::types::ContractCodeHash::new(
                        [0x35; 32],
                    ),
                    abi_hash: iroha_data_model::governance::types::ContractAbiHash::new([0x36; 32]),
                    abi_version: 1_u16.into(),
                    manifest_provenance: None,
                },
            ),
            attempt_sequence: 0,
        };
        let expected = parliament_encoded_input_gas(create.encode().len());
        let instruction = InstructionBox::from(create);
        assert_eq!(
            meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            expected
        );
        assert_eq!(
            confidential_gas_cost(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            0
        );
    }
    #[test]
    fn parliament_transition_gas_is_explicit_and_saturating() {
        let transition = dm_isi::governance::SubmitParliamentLifecycleTransitionV1 {
            governance_attempt_id: GovernanceAttemptId::new([0x34; 32]),
            transition: dm_isi::governance::ParliamentLifecycleTransitionV1::CompleteQualification,
        };
        let expected = parliament_encoded_input_gas(transition.encode().len());
        let instruction = InstructionBox::from(transition);
        assert_eq!(
            meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            expected
        );
        assert!(expected > BASE_CUSTOM);
        let maximum_host_length = parliament_encoded_input_gas(usize::MAX);
        let expected_maximum_host_length = BASE_PARLIAMENT.saturating_add(
            PER_BYTE_PARLIAMENT.saturating_mul(u64::try_from(usize::MAX).unwrap_or(u64::MAX)),
        );
        assert_eq!(maximum_host_length, expected_maximum_host_length);
        if usize::BITS == u64::BITS {
            assert_eq!(maximum_host_length, u64::MAX);
        }
    }
    #[test]
    fn a_citizen_referendum_pays_for_every_byte_it_stores() {
        let gas = |question: String| {
            let create = dm_isi::citizen_referendum::CreateCitizenReferendumV1 {
                referendum_id: "park-hours".to_owned(),
                title: "Park hours".to_owned(),
                question,
                details_digest: None,
                start_height: 10,
                end_height: 20,
            };
            let expected = parliament_encoded_input_gas(create.encode().len());
            let instruction = InstructionBox::from(create);
            assert_eq!(
                meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                    .expect("gas attempt must complete in this fixture"),
                expected
            );
            expected
        };
        let short = gas("Open the park at six?".to_owned());
        assert!(short > BASE_CUSTOM);
        assert!(gas("x".repeat(2_000)) > short);
    }
    #[test]
    fn anonymous_credential_registration_pays_for_its_bytes_and_proof() {
        use iroha_data_model::governance::{
            anonymous_ballot::{
                CredentialCommitmentV1, CredentialRegistrationV1, RegisterParliamentCredentialV1,
                RegistrationAuthorizationV1, RegistrationProofBytesV1,
            },
            types::BodyElectionAttemptId,
        };
        let registration = RegisterParliamentCredentialV1 {
            governance_attempt_id: GovernanceAttemptId::new([0x38; 32]),
            election_attempt_id: BodyElectionAttemptId::new([0x39; 32]),
            registration: CredentialRegistrationV1 {
                commitment: CredentialCommitmentV1::new([0x3a; 128]),
                authorization: RegistrationAuthorizationV1::new([0x3b; 64]),
                proof: RegistrationProofBytesV1::new(vec![0x3c; RegistrationProofBytesV1::LENGTH])
                    .expect("fixed-length proof bytes"),
            },
        };
        let proof_work = PARLIAMENT_PROOF_UNIT + PARLIAMENT_ANONYMOUS_REGISTRATION_VERIFY;
        let expected = parliament_encoded_input_gas(registration.encode().len()) + proof_work;
        let instruction = InstructionBox::from(registration);
        assert_eq!(
            meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            expected
        );
        // Every proof byte is paid for, beside the fixed verification charge.
        assert!(
            expected
                > PER_BYTE_PARLIAMENT * u64::try_from(RegistrationProofBytesV1::LENGTH).unwrap()
                    + proof_work
        );
        assert_eq!(
            confidential_gas_cost(&instruction, &DEFAULT_ZK_GAS)
                .expect("confidential gas attempt must complete in this fixture"),
            proof_work
        );
    }
    #[test]
    fn timed_ovn_registration_gas_covers_proof_and_max_committed_roster_scan() {
        let transition = dm_isi::governance::SubmitParliamentLifecycleTransitionV1 {
            governance_attempt_id: GovernanceAttemptId::new([0x37; 32]),
            transition:
                dm_isi::governance::ParliamentLifecycleTransitionV1::RegisterBallotParticipant(
                    dm_isi::governance::ParliamentRegisterBallotParticipantV1 {
                        ballot_attempt_id: BallotAttemptId::new([0x38; 32]),
                        registration_record: vec![
                            0x39;
                            crate::governance::timed_ovn::TIMED_OVN_REGISTRATION_RECORD_BYTES_V1
                        ],
                    },
                ),
        };
        let expected = parliament_encoded_input_gas(transition.encode().len())
            .saturating_add(PARLIAMENT_PROOF_UNIT)
            .saturating_add(PARLIAMENT_REGISTRATION_VERIFY)
            .saturating_add(parliament_max_cached_record_gas());
        let instruction = InstructionBox::from(transition);
        assert_eq!(
            meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            expected
        );
        assert_eq!(
            confidential_gas_cost(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            PARLIAMENT_PROOF_UNIT + PARLIAMENT_REGISTRATION_VERIFY
        );
        assert!(expected <= 1_680_000);
    }
    #[test]
    fn maximum_timed_ovn_chunk_fits_standard_default_genesis_block_gas_limit() {
        let transition =
            parliament_corpus_instruction(PARLIAMENT_TIMED_OVN_BALLOT_CHUNK_MAX_RECORDS_V1);
        let encoded = transition.encode().len();
        let expected = parliament_encoded_input_gas(encoded)
            .saturating_add(PARLIAMENT_PROOF_UNIT)
            .saturating_add(PARLIAMENT_BALLOT_OR_VERIFY)
            .saturating_add(
                PER_PARLIAMENT_CACHED_RECORD.saturating_mul(
                    u64::try_from(PARLIAMENT_TIMED_OVN_BALLOT_CHUNK_MAX_RECORDS_V1)
                        .expect("chunk bound fits u64"),
                ),
            );
        let instruction = InstructionBox::from(transition);
        assert_eq!(
            meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            expected
        );
        assert_eq!(
            confidential_gas_cost(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            PARLIAMENT_PROOF_UNIT + PARLIAMENT_BALLOT_OR_VERIFY
        );
        assert!(
            expected <= 1_680_000,
            "a maximum valid timed-OVN chunk must fit the standard default-genesis block gas limit"
        );
    }
    #[test]
    fn timed_ovn_chunk_gas_is_monotonic_in_record_count() {
        let one = InstructionBox::from(parliament_corpus_instruction(1));
        let maximum = InstructionBox::from(parliament_corpus_instruction(
            PARLIAMENT_TIMED_OVN_BALLOT_CHUNK_MAX_RECORDS_V1,
        ));
        assert!(
            meter_instruction(&maximum, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture")
                > meter_instruction(&one, &DEFAULT_ZK_GAS)
                    .expect("gas attempt must complete in this fixture")
        );
    }
    #[test]
    fn transfer_batch_gas_matches_entry_sum() {
        let from = sample_account();
        let to = sample_account();
        let def: AssetDefinitionId =
            iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal").unwrap(),
                "xor".parse().unwrap(),
            );
        let entry_a = dm_isi::transfer::TransferAssetBatchEntry::new(
            from.clone(),
            to.clone(),
            def.clone(),
            1u64,
        );
        let entry_b = dm_isi::transfer::TransferAssetBatchEntry::new(
            from.clone(),
            to.clone(),
            def.clone(),
            2u64,
        );
        let batch = dm_isi::transfer::TransferAssetBatch::new(vec![entry_a, entry_b]);
        let batch_gas = meter_instruction(&InstructionBox::from(batch), &DEFAULT_ZK_GAS)
            .expect("gas attempt must complete in this fixture");
        let t1 = dm_isi::transfer::Transfer::asset_quantity(
            AssetId::of(def.clone(), from.clone()),
            1u64,
            to.clone(),
        );
        let t2 = dm_isi::transfer::Transfer::asset_quantity(AssetId::of(def, from), 2u64, to);
        let expected = meter_instruction(
            &InstructionBox::from(dm_isi::transfer::TransferBox::from(t1)),
            &DEFAULT_ZK_GAS,
        )
        .expect("gas attempt must complete in this fixture")
        .saturating_add(
            meter_instruction(
                &InstructionBox::from(dm_isi::transfer::TransferBox::from(t2)),
                &DEFAULT_ZK_GAS,
            )
            .expect("gas attempt must complete in this fixture"),
        );
        assert_eq!(batch_gas, expected);
    }
    #[test]
    fn calibration_bench_gas_snapshot() {
        let (authority, _) = gen_account_in("wonderland");
        let role_id: RoleId = "bench_role".parse().unwrap();
        let trigger_id: TriggerId = "bench_trg".parse().unwrap();
        let bench_domain: DomainId = DomainId::try_new("bench", "universal").unwrap();
        let register_domain: InstructionBox =
            dm_isi::register::Register::domain(Domain::new(bench_domain.clone())).into();
        let register_account: InstructionBox =
            dm_isi::register::Register::account(Account::new(authority.clone())).into();
        let asset_definition_id: AssetDefinitionId =
            iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal").unwrap(),
                "xor".parse().unwrap(),
            );
        let register_asset_definition: InstructionBox =
            dm_isi::register::Register::asset_definition({
                let __asset_definition_id = asset_definition_id.clone();
                AssetDefinition::numeric(
                    __asset_definition_id.clone(),
                    "xor".to_owned(),
                    iroha_data_model::asset::AssetBalancePolicy::Global,
                    None,
                )
            })
            .into();
        let set_account_kv: InstructionBox =
            dm_isi::SetKeyValue::account(authority.clone(), "k".parse().unwrap(), Json::new("v"))
                .into();
        let grant_account_role: InstructionBox =
            dm_isi::Grant::account_role(role_id.clone(), authority.clone()).into();
        let revoke_account_role: InstructionBox =
            dm_isi::Revoke::account_role(role_id.clone(), authority.clone()).into();
        let execute_trigger: InstructionBox =
            dm_isi::ExecuteTrigger::new(trigger_id.clone()).into();
        let asset_id = AssetId::of(asset_definition_id.clone(), authority.clone());
        let mint_asset: InstructionBox =
            dm_isi::mint_burn::Mint::asset_quantity(1_u32, asset_id.clone()).into();
        let transfer_asset: InstructionBox =
            dm_isi::transfer::Transfer::asset_quantity(asset_id, 1_u32, authority.clone()).into();
        let cases = [
            ("RegisterDomain", register_domain, 200),
            (
                "RegisterAccount",
                register_account,
                BASE_REGISTER + KAIGI_RECORD_READ_ESCROW,
            ),
            ("RegisterAssetDef", register_asset_definition, 200),
            ("SetAccountKV_small", set_account_kv, 67),
            ("GrantAccountRole", grant_account_role, 96),
            ("RevokeAccountRole", revoke_account_role, 96),
            ("ExecuteTrigger_empty_args", execute_trigger, 222),
            ("MintAsset", mint_asset, 150),
            ("TransferAsset", transfer_asset, 180),
        ];
        let mut total = 0_u64;
        for (label, instr, expected) in &cases {
            let expected = *expected;
            let gas = meter_instruction(instr, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture");
            assert_eq!(
                gas, expected,
                "{label} gas mismatch (got {gas}, expected {expected})"
            );
            total += gas;
        }
        let expected_total: u64 = cases.iter().map(|(_, _, expected)| *expected).sum();
        assert_eq!(total, expected_total);
    }
    #[test]
    fn verify_proof_gas_matches_schedule() {
        use iroha_data_model::{isi::zk::VerifyProof, proof::VerifyingKeyId};
        let schedule = DEFAULT_ZK_GAS;
        let fixture = native_framing_fixture_envelope(
            crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
            [0u8; 32],
        );
        let proof_box = fixture.proof_box("pipa-r/pasta");
        let attachment = ProofAttachment::new_ref(
            proof_box.backend.clone(),
            proof_box,
            VerifyingKeyId::new("pipa-r/pasta", "vk-gas"),
        );
        let proof_bytes = attachment.proof.bytes.len() as u64;
        let public_inputs = super::ipa_public_input_count(&attachment)
            .expect("gas attempt must complete in this fixture")
            .expect("native public column");
        let instruction: InstructionBox = VerifyProof::new(attachment).into();
        let gas = meter_instruction(&instruction, &DEFAULT_ZK_GAS)
            .expect("gas attempt must complete in this fixture");
        assert_eq!(public_inputs, 9);
        let expected = schedule.proof_base
            + schedule.per_public_input.saturating_mul(public_inputs)
            + schedule.per_proof_byte.saturating_mul(proof_bytes);
        assert_eq!(gas, expected);
        assert_eq!(
            confidential_gas_cost(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            expected
        );
    }
    #[test]
    fn kaigi_proof_gas_uses_every_governed_schedule_dimension() {
        use iroha_data_model::{
            isi::kaigi::{CreateKaigi, EndKaigi, JoinKaigi, LeaveKaigi, RecordKaigiUsage},
            kaigi::{KaigiId, KaigiPrivacyMode, NewKaigi},
        };

        let schedule = ActualConfidentialGas {
            proof_base: 1_337,
            per_public_input: 41,
            per_proof_byte: 17,
            per_nullifier: 43,
            per_commitment: 47,
        };

        let call_id = KaigiId::new(
            DomainId::try_new("kaigi-gas", "universal").expect("valid domain id"),
            "private-call".parse().expect("valid call name"),
        );
        let mut call = NewKaigi::with_defaults(call_id.clone(), sample_account());
        call.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
        let proof = vec![0xA5; 8];
        let proof_len = u64::try_from(proof.len()).expect("fixture proof length fits u64");
        let expected_create_proof_gas = schedule
            .proof_base
            .saturating_add(schedule.per_public_input.saturating_mul(25))
            .saturating_add(schedule.per_nullifier)
            .saturating_add(schedule.per_commitment)
            .saturating_add(schedule.per_proof_byte.saturating_mul(proof_len));
        let expected_end_proof_gas = schedule
            .proof_base
            .saturating_add(schedule.per_public_input.saturating_mul(25))
            .saturating_add(schedule.per_nullifier)
            .saturating_add(schedule.per_proof_byte.saturating_mul(proof_len));
        let expected_usage_proof_gas = schedule
            .proof_base
            .saturating_add(schedule.per_public_input.saturating_mul(21))
            .saturating_add(schedule.per_commitment)
            .saturating_add(schedule.per_proof_byte.saturating_mul(proof_len));

        let create: InstructionBox = CreateKaigi {
            call: call.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: Some(proof.clone()),
        }
        .into();
        assert_eq!(
            meter_instruction(&create, &schedule)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_CREATE
                .saturating_add(expected_create_proof_gas)
                .saturating_add(kaigi_create_record_gas(
                    create
                        .as_any()
                        .downcast_ref::<CreateKaigi>()
                        .expect("CreateKaigi instruction"),
                ))
        );
        assert_eq!(
            confidential_gas_cost(&create, &schedule)
                .expect("gas attempt must complete in this fixture"),
            expected_create_proof_gas
        );

        let longer_create: InstructionBox = CreateKaigi {
            call: call.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: Some(vec![0xA5; proof.len() + 1]),
        }
        .into();
        assert_eq!(
            meter_instruction(&longer_create, &schedule)
                .expect("gas attempt must complete in this fixture")
                - meter_instruction(&create, &schedule)
                    .expect("gas attempt must complete in this fixture"),
            schedule.per_proof_byte
        );

        let participant = sample_account();
        let join: InstructionBox = JoinKaigi {
            call_id: call_id.clone(),
            participant: participant.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: Some(proof.clone()),
        }
        .into();
        assert_eq!(
            meter_instruction(&join, &schedule).expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_JOIN_ZK
                .saturating_add(KAIGI_RECORD_MUTATION_ESCROW)
                .saturating_add(expected_create_proof_gas)
        );
        assert_eq!(
            confidential_gas_cost(&join, &schedule)
                .expect("gas attempt must complete in this fixture"),
            expected_create_proof_gas
        );

        let leave: InstructionBox = LeaveKaigi {
            call_id: call_id.clone(),
            participant,
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: Some(proof.clone()),
        }
        .into();
        assert_eq!(
            meter_instruction(&leave, &schedule)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_LEAVE_ZK
                .saturating_add(KAIGI_RECORD_MUTATION_ESCROW)
                .saturating_add(expected_end_proof_gas)
        );
        assert_eq!(
            confidential_gas_cost(&leave, &schedule)
                .expect("gas attempt must complete in this fixture"),
            expected_end_proof_gas
        );

        let end: InstructionBox = EndKaigi {
            call_id: call_id.clone(),
            ended_at_ms: None,
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: Some(proof.clone()),
        }
        .into();
        assert_eq!(
            meter_instruction(&end, &schedule).expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_END
                .saturating_add(KAIGI_RECORD_MUTATION_ESCROW)
                .saturating_add(expected_end_proof_gas)
        );
        assert_eq!(
            confidential_gas_cost(&end, &schedule)
                .expect("gas attempt must complete in this fixture"),
            expected_end_proof_gas
        );

        let usage: InstructionBox = RecordKaigiUsage {
            call_id,
            duration_ms: 1,
            billed_gas: 1,
            usage_commitment: None,
            proof: Some(proof),
        }
        .into();
        assert_eq!(
            meter_instruction(&usage, &schedule)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_USAGE_ZK
                .saturating_add(KAIGI_RECORD_MUTATION_ESCROW)
                .saturating_add(expected_usage_proof_gas)
        );
        assert_eq!(
            confidential_gas_cost(&usage, &schedule)
                .expect("gas attempt must complete in this fixture"),
            expected_usage_proof_gas
        );

        assert_eq!(
            sum_confidential_gas_costs([&create, &join, &leave, &end, &usage], &schedule)
                .expect("batch gas quote"),
            2 * expected_create_proof_gas + 2 * expected_end_proof_gas + expected_usage_proof_gas
        );

        let proofless_create: InstructionBox = CreateKaigi {
            call,
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into();
        let expected_create_record_gas = kaigi_create_record_gas(
            proofless_create
                .as_any()
                .downcast_ref::<CreateKaigi>()
                .expect("CreateKaigi instruction"),
        );
        assert_eq!(
            meter_instruction(&proofless_create, &schedule)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_CREATE.saturating_add(expected_create_record_gas)
        );
        assert_eq!(
            confidential_gas_cost(&proofless_create, &schedule)
                .expect("gas attempt must complete in this fixture"),
            0
        );
    }
    #[test]
    fn kaigi_relay_gas_scales_with_bounded_descriptor_payloads() {
        use iroha_data_model::{
            isi::kaigi::{
                CreateKaigi, RegisterKaigiRelay, ReportKaigiRelayHealth, SetKaigiRelayManifest,
                UnregisterKaigiRelay,
            },
            kaigi::{
                KaigiId, KaigiRelayHealthStatus, KaigiRelayHop, KaigiRelayManifest,
                KaigiRelayRegistration, NewKaigi,
            },
        };

        let relay = sample_account();
        let call_id = KaigiId::new(
            DomainId::try_new("kaigi-relay-gas", "universal").expect("valid domain id"),
            "relay-call".parse().expect("valid call name"),
        );
        let manifest = KaigiRelayManifest {
            hops: vec![KaigiRelayHop {
                relay_id: relay.clone(),
                hpke_public_key: vec![1, 2, 3],
                weight: 1,
            }],
            expiry_ms: 1,
        };
        let mut call = NewKaigi::with_defaults(call_id.clone(), sample_account());
        call.relay_manifest = Some(manifest.clone());
        let create: InstructionBox = CreateKaigi {
            call,
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into();
        let create_ref = create
            .as_any()
            .downcast_ref::<CreateKaigi>()
            .expect("CreateKaigi instruction");
        assert_eq!(
            meter_instruction(&create, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_CREATE
                + kaigi_create_record_gas(create_ref)
                + KAIGI_RELAY_STATE_READ_ESCROW
                + PER_KAIGI_RELAY_HOP
                + 3
        );
        let set: InstructionBox = SetKaigiRelayManifest {
            call_id: call_id.clone(),
            relay_manifest: Some(manifest),
        }
        .into();
        assert_eq!(
            meter_instruction(&set, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_RELAY_MANIFEST
                + KAIGI_RECORD_MUTATION_ESCROW
                + KAIGI_RELAY_STATE_READ_ESCROW
                + PER_KAIGI_RELAY_HOP
                + 3
        );

        let register: InstructionBox = RegisterKaigiRelay {
            relay: KaigiRelayRegistration {
                relay_id: relay.clone(),
                hpke_public_key: vec![1, 2, 3],
                bandwidth_class: 1,
            },
        }
        .into();
        assert_eq!(
            meter_instruction(&register, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_RELAY_REGISTER + KAIGI_RELAY_STATE_READ_ESCROW + 3
        );

        let unregister: InstructionBox = UnregisterKaigiRelay {
            relay_id: relay.clone(),
        }
        .into();
        assert_eq!(
            meter_instruction(&unregister, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_RELAY_UNREGISTER + KAIGI_RELAY_STATE_READ_ESCROW
        );

        let health: InstructionBox = ReportKaigiRelayHealth {
            call_id,
            relay_id: relay,
            status: KaigiRelayHealthStatus::Healthy,
            reported_at_ms: 0,
            notes: Some("abc".to_owned()),
        }
        .into();
        assert_eq!(
            meter_instruction(&health, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_RELAY_HEALTH + KAIGI_RELAY_STATE_READ_ESCROW + 3
        );
    }
    #[test]
    fn kaigi_record_gas_reserves_bounded_work_and_create_input_bytes() {
        use iroha_data_model::{
            isi::kaigi::{
                CreateKaigi, EndKaigi, JoinKaigi, LeaveKaigi, RecordKaigiUsage,
                ReportKaigiRelayHealth, SetKaigiRelayManifest,
            },
            kaigi::{KaigiId, KaigiRelayHealthStatus, NewKaigi},
        };

        assert_eq!(
            KAIGI_RECORD_MUTATION_ESCROW,
            KAIGI_RECORD_READ_ESCROW.saturating_mul(3)
        );
        assert_eq!(
            KAIGI_RELAY_STATE_READ_ESCROW,
            KAIGI_METADATA_READ_ESCROW.saturating_mul(2)
        );
        let host = sample_account();
        let participant = sample_account();
        let call_id = KaigiId::new(
            DomainId::try_new("kaigi-record-gas", "universal").expect("valid domain id"),
            "bounded-call".parse().expect("valid call name"),
        );
        let short_call = NewKaigi::with_defaults(call_id.clone(), host.clone());
        let short_create: InstructionBox = CreateKaigi {
            call: short_call.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into();
        let mut long_call = short_call;
        long_call.title = Some("meter every Kaigi call input byte".repeat(32));
        long_call.description = Some("including descriptions and metadata".repeat(32));
        long_call.metadata.insert(
            "metered".parse().expect("valid metadata key"),
            Json::new("metadata bytes".repeat(32)),
        );
        let long_create: InstructionBox = CreateKaigi {
            call: long_call,
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into();
        assert!(
            meter_instruction(&long_create, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture")
                > meter_instruction(&short_create, &DEFAULT_ZK_GAS)
                    .expect("gas attempt must complete in this fixture"),
            "larger title/description input must increase CreateKaigi gas"
        );

        let join: InstructionBox = JoinKaigi {
            call_id: call_id.clone(),
            participant: participant.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into();
        assert_eq!(
            meter_instruction(&join, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_JOIN + KAIGI_RECORD_MUTATION_ESCROW
        );
        let leave: InstructionBox = LeaveKaigi {
            call_id: call_id.clone(),
            participant,
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into();
        assert_eq!(
            meter_instruction(&leave, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_LEAVE + KAIGI_RECORD_MUTATION_ESCROW
        );
        let end: InstructionBox = EndKaigi {
            call_id: call_id.clone(),
            ended_at_ms: None,
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        }
        .into();
        assert_eq!(
            meter_instruction(&end, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_END + KAIGI_RECORD_MUTATION_ESCROW
        );
        let usage: InstructionBox = RecordKaigiUsage {
            call_id: call_id.clone(),
            duration_ms: 1,
            billed_gas: 1,
            usage_commitment: None,
            proof: None,
        }
        .into();
        assert_eq!(
            meter_instruction(&usage, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_USAGE + KAIGI_RECORD_MUTATION_ESCROW
        );
        for instruction in [&short_create, &join, &leave, &end, &usage] {
            assert_eq!(
                confidential_gas_cost(instruction, &DEFAULT_ZK_GAS).expect("proofless quote"),
                0
            );
        }
        let manifest: InstructionBox = SetKaigiRelayManifest {
            call_id: call_id.clone(),
            relay_manifest: None,
        }
        .into();
        assert_eq!(
            meter_instruction(&manifest, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_RELAY_MANIFEST + KAIGI_RECORD_MUTATION_ESCROW
        );
        let health: InstructionBox = ReportKaigiRelayHealth {
            call_id,
            relay_id: host,
            status: KaigiRelayHealthStatus::Healthy,
            reported_at_ms: 0,
            notes: None,
        }
        .into();
        assert_eq!(
            meter_instruction(&health, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_KAIGI_RELAY_HEALTH + KAIGI_RELAY_STATE_READ_ESCROW
        );
    }
    #[test]
    fn proofless_kaigi_max_paths_fit_shipped_block_gas() {
        use iroha_data_model::{
            isi::kaigi::{
                CreateKaigi, EndKaigi, JoinKaigi, LeaveKaigi, RecordKaigiUsage, RegisterKaigiRelay,
                ReportKaigiRelayHealth, SetKaigiRelayManifest, UnregisterKaigiRelay,
            },
            kaigi::{
                KAIGI_RECORD_MAX_JSON_BYTES_V1, KAIGI_RELAY_HPKE_PUBLIC_KEY_MAX_BYTES_V1,
                KAIGI_RELAY_MANIFEST_MAX_HOPS_V1, KaigiId, KaigiRecord, KaigiRelayHealthStatus,
                KaigiRelayHop, KaigiRelayManifest, KaigiRelayRegistration, NewKaigi,
            },
        };

        const SHIPPED_BLOCK_GAS_LIMIT: u64 = 1_680_000;

        let host = sample_account();
        let participant = sample_account();
        let call_id = KaigiId::new(
            DomainId::try_new("kaigi-shipped-gas", "universal").expect("valid domain id"),
            "max-proofless".parse().expect("valid call name"),
        );
        let manifest = KaigiRelayManifest {
            hops: (0..KAIGI_RELAY_MANIFEST_MAX_HOPS_V1)
                .map(|index| KaigiRelayHop {
                    relay_id: sample_account(),
                    hpke_public_key: vec![
                        u8::try_from(index).expect("hop index fits u8");
                        KAIGI_RELAY_HPKE_PUBLIC_KEY_MAX_BYTES_V1
                    ],
                    weight: 1,
                })
                .collect(),
            expiry_ms: u64::MAX,
        };
        let mut call = NewKaigi::with_defaults(call_id.clone(), host.clone());
        call.relay_manifest = Some(manifest.clone());
        let fixed_record_len = Json::try_new(KaigiRecord::from_new(&call, 0))
            .expect("bounded fixed record")
            .as_ref()
            .len();
        let description_len = KAIGI_RECORD_MAX_JSON_BYTES_V1
            .checked_sub(fixed_record_len.saturating_add(128))
            .expect("maximum relay manifest leaves room for a description");
        call.description = Some("x".repeat(description_len));
        let near_limit_record = Json::try_new(KaigiRecord::from_new(&call, 0))
            .expect("near-limit protocol-valid record");
        assert!(near_limit_record.as_ref().len() <= KAIGI_RECORD_MAX_JSON_BYTES_V1);
        assert!(
            near_limit_record.as_ref().len() > KAIGI_RECORD_MAX_JSON_BYTES_V1 - 512,
            "fixture must exercise the record byte ceiling"
        );

        let relay_id = manifest.hops[0].relay_id.clone();
        let cases: [(&str, InstructionBox); 9] = [
            (
                "create with eight-hop near-limit record",
                CreateKaigi {
                    call,
                    commitment: None,
                    nullifier: None,
                    roster_root: None,
                    proof: None,
                }
                .into(),
            ),
            (
                "join",
                JoinKaigi {
                    call_id: call_id.clone(),
                    participant: participant.clone(),
                    commitment: None,
                    nullifier: None,
                    roster_root: None,
                    proof: None,
                }
                .into(),
            ),
            (
                "leave",
                LeaveKaigi {
                    call_id: call_id.clone(),
                    participant,
                    commitment: None,
                    nullifier: None,
                    roster_root: None,
                    proof: None,
                }
                .into(),
            ),
            (
                "end",
                EndKaigi {
                    call_id: call_id.clone(),
                    ended_at_ms: None,
                    commitment: None,
                    nullifier: None,
                    roster_root: None,
                    proof: None,
                }
                .into(),
            ),
            (
                "usage",
                RecordKaigiUsage {
                    call_id: call_id.clone(),
                    duration_ms: 1,
                    billed_gas: 1,
                    usage_commitment: None,
                    proof: None,
                }
                .into(),
            ),
            (
                "set eight-hop manifest",
                SetKaigiRelayManifest {
                    call_id: call_id.clone(),
                    relay_manifest: Some(manifest),
                }
                .into(),
            ),
            (
                "register maximum-size relay descriptor",
                RegisterKaigiRelay {
                    relay: KaigiRelayRegistration {
                        relay_id: relay_id.clone(),
                        hpke_public_key: vec![0xA5; KAIGI_RELAY_HPKE_PUBLIC_KEY_MAX_BYTES_V1],
                        bandwidth_class: 1,
                    },
                }
                .into(),
            ),
            (
                "unregister relay",
                UnregisterKaigiRelay {
                    relay_id: relay_id.clone(),
                }
                .into(),
            ),
            (
                "report health with maximum character count",
                ReportKaigiRelayHealth {
                    call_id,
                    relay_id,
                    status: KaigiRelayHealthStatus::Healthy,
                    reported_at_ms: 0,
                    notes: Some("🦀".repeat(512)),
                }
                .into(),
            ),
        ];
        for (label, instruction) in cases {
            let gas = meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture");
            assert!(
                gas < SHIPPED_BLOCK_GAS_LIMIT,
                "proofless {label} costs {gas}, exceeding shipped block gas {SHIPPED_BLOCK_GAS_LIMIT}"
            );
        }
        // Proof-bearing variants add the configured proof schedule and may intentionally require a
        // higher operator-selected block budget; this test only covers proofless native bounds.
    }
    #[test]
    fn account_lifecycle_changes_reserve_kaigi_dependency_reads() {
        use core::num::NonZeroU16;
        use iroha_data_model::{
            account::rekey::AccountAlias,
            isi::account_recovery::{FinalizeAccountRecovery, ReplaceAccountController},
            isi::alias_setup::CompareAndSetPrimaryAccountAlias,
        };
        use iroha_model_base::topology::DataSpaceId;

        let account = sample_account();
        let replacement_signatory = gen_account_in("wonderland").1.public_key().clone();
        let replacement = AccountController::single(replacement_signatory.clone());
        let expected = BASE_CUSTOM.saturating_add(KAIGI_RECORD_READ_ESCROW);
        let controller_changes = [
            InstructionBox::from(dm_isi::AddSignatory::new(
                account.clone(),
                replacement_signatory.clone(),
            )),
            InstructionBox::from(dm_isi::RemoveSignatory::new(
                account.clone(),
                replacement_signatory,
            )),
            InstructionBox::from(dm_isi::SetAccountQuorum::new(
                account.clone(),
                NonZeroU16::new(1).expect("nonzero quorum"),
            )),
            InstructionBox::from(FinalizeAccountRecovery {
                request_generation: std::num::NonZeroU64::MIN,
                alias: AccountAlias::domainless(
                    "gas-recovery".parse().expect("valid account alias"),
                    DataSpaceId::UNIVERSAL,
                ),
            }),
            InstructionBox::from(CompareAndSetPrimaryAccountAlias::new(
                account.clone(),
                None,
                None,
            )),
        ];
        for instruction in controller_changes {
            assert_eq!(
                meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                    .expect("gas attempt must complete in this fixture"),
                expected
            );
        }
        // `ReplaceAccountController` carries its new controller, so its record write is
        // instruction gas on top of the same base (write 4, open item 21).
        let replace: InstructionBox = ReplaceAccountController {
            account: account.clone(),
            new_controller: replacement.clone(),
        }
        .into();
        assert_eq!(
            meter_instruction(&replace, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            expected.saturating_add(account_controller_record_gas(&replacement))
        );

        let unregister_account: InstructionBox = Unregister::account(account).into();
        assert_eq!(
            meter_instruction(&unregister_account, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_UNREGISTER + KAIGI_RECORD_READ_ESCROW
        );
        let unregister_domain: InstructionBox = Unregister::domain(
            DomainId::try_new("gas-unregister", "universal").expect("valid domain id"),
        )
        .into();
        assert_eq!(
            meter_instruction(&unregister_domain, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_UNREGISTER + KAIGI_RECORD_READ_ESCROW
        );
        let unregister_role: InstructionBox =
            Unregister::role(RoleId::new("gas-role".parse().expect("valid role name"))).into();
        assert_eq!(
            meter_instruction(&unregister_role, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            BASE_UNREGISTER
        );
    }
    #[test]
    fn proof_public_input_gas_rejects_alternate_norito_layout() {
        use iroha_data_model::proof::VerifyingKeyId;
        let fixture = native_framing_fixture_envelope(
            crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
            [0u8; 32],
        );
        let envelope = norito::decode_canonical::<OpenVerifyEnvelope>(&fixture.proof_bytes)
            .expect("fixture proof envelope is canonical");
        let canonical_attachment = ProofAttachment::new_ref(
            "pipa-r/pasta".into(),
            fixture.proof_box("pipa-r/pasta"),
            VerifyingKeyId::new("pipa-r/pasta", "vk-canonical-gas"),
        );
        assert_eq!(
            super::ipa_public_input_count(&canonical_attachment)
                .expect("gas attempt must complete in this fixture"),
            Some(9)
        );
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let alternate_bytes = {
            let _guard = norito::core::DecodeFlagsGuard::enter(alternate_flags);
            norito::to_bytes(&envelope).expect("encode alternate-layout proof envelope")
        };
        assert_ne!(alternate_bytes, fixture.proof_bytes);
        assert!(
            norito::decode_from_bytes::<OpenVerifyEnvelope>(&alternate_bytes).is_ok(),
            "ordinary Norito must accept its advertised alternate layout"
        );
        let alternate_attachment = ProofAttachment::new_ref(
            "pipa-r/pasta".into(),
            iroha_data_model::proof::ProofBox::new("pipa-r/pasta".into(), alternate_bytes),
            VerifyingKeyId::new("pipa-r/pasta", "vk-alternate-gas"),
        );
        assert_eq!(
            super::ipa_public_input_count(&alternate_attachment)
                .expect("gas attempt must complete in this fixture"),
            None,
            "non-canonical envelopes must not supply consensus-visible gas metadata"
        );
    }
    #[test]
    fn state_configured_gas_schedule_updates_metering() {
        use iroha_data_model::{isi::zk::VerifyProof, proof::VerifyingKeyId};
        let world = crate::state::World::new();
        let kura = Kura::blank_kura_for_testing();
        let query = LiveQueryStore::start_test();
        let mut state = State::new(world, kura, query);
        let mut zk_cfg = state.installed_zk().clone();
        zk_cfg.gas = cfg::ConfidentialGas {
            proof_base: 777_000,
            per_public_input: 3_131,
            per_proof_byte: 29,
            per_nullifier: 47,
            per_commitment: 59,
        };
        state
            .set_zk(zk_cfg.clone())
            .expect("empty state accepts gas test configuration");
        let fixture = native_framing_fixture_envelope(
            crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
            [0u8; 32],
        );
        let proof_box = fixture.proof_box("pipa-r/pasta");
        let attachment = iroha_data_model::proof::ProofAttachment::new_ref(
            proof_box.backend.clone(),
            proof_box,
            VerifyingKeyId::new("pipa-r/pasta", "vk-config-gas"),
        );
        let proof_bytes = attachment.proof.bytes.len() as u64;
        let public_inputs = ipa_public_input_count(&attachment)
            .expect("gas attempt must complete in this fixture")
            .expect("fixture exposes native public inputs");
        for backend in [
            "halo2/ipa/orchard",
            "halo2/ipa:production-ready",
            "halo2/ipa: KZG",
            "halo2/ipa:Mock-Proof",
            "halo2/unknown-native-v1",
        ] {
            let rejected_proof = iroha_data_model::proof::ProofBox::new(
                backend.to_owned(),
                attachment.proof.bytes.clone(),
            );
            let rejected_attachment = iroha_data_model::proof::ProofAttachment::new_ref(
                backend.to_owned(),
                rejected_proof,
                VerifyingKeyId::new(backend, "vk-config-gas-rejected"),
            );
            assert_eq!(
                ipa_public_input_count(&rejected_attachment)
                    .expect("gas attempt must complete in this fixture"),
                None,
                "non-registry backend {backend} must not be decoded for gas metadata"
            );
        }
        let verify_instr: InstructionBox = VerifyProof::new(attachment.clone()).into();
        // Metering reads the schedule of the State's frozen settings, passed
        // by the caller; no process-wide value exists.
        let view = state.view();
        let verify_gas = meter_instruction(&verify_instr, &view.zk.gas)
            .expect("gas attempt must complete in this fixture");
        let expected_verify = zk_cfg.gas.proof_base
            + zk_cfg.gas.per_public_input.saturating_mul(public_inputs)
            + zk_cfg.gas.per_proof_byte.saturating_mul(proof_bytes);
        assert_eq!(verify_gas, expected_verify);
        assert_ne!(
            verify_gas,
            meter_instruction(&verify_instr, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture")
        );
    }
    #[test]
    fn confidential_gas_cost_zero_for_non_confidential_instr() {
        let account = sample_account();
        let asset: AssetDefinitionId =
            iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal").unwrap(),
                "xor".parse().unwrap(),
            );
        let mint =
            dm_isi::mint_burn::Mint::asset_quantity(1u64, AssetId::of(asset, account.clone()));
        let instr = InstructionBox::from(dm_isi::mint_burn::MintBox::from(mint));
        assert_eq!(
            confidential_gas_cost(&instr, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture"),
            0
        );
    }
    /// A failed proof reserves nothing else, so the gas of a block has to limit how many of them
    /// every validator checks in vain.
    #[test]
    fn private_payment_gas_limits_the_proofs_of_a_block() {
        let (orchard, ironwood, _) =
            crate::runtime::catalog::tests::privacy_resolution_instructions();
        for submission in [orchard, ironwood] {
            let gas = meter_instruction(&submission, &DEFAULT_ZK_GAS).expect("classified");
            assert!(gas >= PRIVACY_PROOF_VERIFY);
            // The block gas limits of public Taira and of the shipped configuration.
            assert!(50_000_000 / gas <= 33, "{gas}");
            assert!(gas <= 1_680_000, "{gas}");
        }
        let largest = iroha_data_model::privacy::TAIRA_PRIVACY_MAX_PROOF_BYTES_PER_ACTION_V1;
        assert!(privacy_proof_gas(largest as usize) <= 1_680_000);
    }

    #[test]
    fn sccp_gas_grows_with_native_proof_work_and_fits_the_block() {
        use crate::smartcontracts::isi::sccp::test_support::SampleInstructions as I;
        use iroha_data_model::sccp::{
            inbound::{SCCP_SOURCE_PROOF_MAX_BYTES_V1, SccpSourceProofBytesV1},
            light_client::{
                SCCP_LC_ADVANCE_MAX_BYTES_V1, SCCP_LC_EVIDENCE_MAX_BYTES_V1, SccpLcAdvanceBytesV1,
                SccpLcEvidenceBytesV1,
            },
        };
        const SHIPPED_BLOCK_GAS_LIMIT: u64 = 1_680_000;
        let gas = |instruction: InstructionBox| {
            meter_instruction(&instruction, &DEFAULT_ZK_GAS)
                .expect("gas attempt must complete in this fixture")
        };
        for instruction in I::all() {
            assert!(gas(instruction.clone()) >= BASE_SCCP, "{instruction:?}");
            assert!(gas(instruction.clone()) < SHIPPED_BLOCK_GAS_LIMIT);
            assert_eq!(
                confidential_gas_cost(&instruction, &DEFAULT_ZK_GAS)
                    .expect("gas attempt must complete in this fixture"),
                0
            );
        }
        assert_eq!(
            I::all().len(),
            14,
            "the complete current SCCP instruction surface"
        );
        // Registration pays its fee with one transfer.
        assert_eq!(gas(I::register_token().into()), BASE_SCCP + BASE_TRANSFER);
        assert_eq!(gas(I::initialize().into()), BASE_SCCP);
        let mut forgery = dm_isi::sccp::SubmitSccpForgeryEvidenceV1 {
            qc: [0; 116],
            header: [0; 221],
            aggregate_signature: [0; 96],
            anchor: None,
        };
        let unanchored = gas(forgery.clone().into());
        assert!(unanchored >= SCCP_LIGHT_CLIENT_VERIFY);
        forgery.anchor = Some(iroha_data_model::sccp::native::SccpAnchorWitnessV1 {
            core_hash: [1; 32],
            result: [2; 32],
            path: [[3; 32]; iroha_data_model::sccp::native::SCCP_ANCHOR_PATH_DEPTH_V1],
        });
        let anchored = gas(forgery.into());
        assert!(anchored > unanchored);
        assert!(anchored < SHIPPED_BLOCK_GAS_LIMIT);
        let record = |bytes: usize| {
            let mut record = I::record();
            record.recipient = vec![1; bytes];
            gas(record.into())
        };
        assert!(record(36) > record(20));
        let inbound = |bytes: usize| {
            let mut inbound = I::inbound();
            inbound.proof = SccpSourceProofBytesV1::new(vec![1; bytes]).expect("bounded proof");
            gas(inbound.into())
        };
        assert!(inbound(1_024) >= SCCP_LIGHT_CLIENT_VERIFY);
        assert!(inbound(1_024 * 1_024) > inbound(1_024));
        assert!(inbound(SCCP_SOURCE_PROOF_MAX_BYTES_V1) < SHIPPED_BLOCK_GAS_LIMIT);
        let inbound_payload = |bytes: usize| {
            let mut inbound = I::inbound();
            inbound.payload = vec![2; bytes];
            gas(inbound.into())
        };
        assert!(inbound_payload(512) > inbound_payload(64));
        let forged = |source_bytes: usize, payload_bytes: usize| {
            let mut forged = I::forged_mint();
            forged.proof.source = SccpSourceProofBytesV1::new(vec![1; source_bytes])
                .expect("bounded finalized proof");
            forged.proof.payload =
                iroha_data_model::sccp::reconciliation::SccpForgedMintPayloadV1::new(
                    vec![2; payload_bytes],
                )
                .expect("bounded payload preimage");
            gas(forged.into())
        };
        assert!(forged(1_024, 64) >= SCCP_LIGHT_CLIENT_VERIFY);
        assert!(forged(1_024, 4_096) > forged(1_024, 64));
        assert!(forged(1_024 * 1_024, 64) > forged(1_024, 64));
        assert!(forged(SCCP_SOURCE_PROOF_MAX_BYTES_V1, 4_096) < SHIPPED_BLOCK_GAS_LIMIT);
        let void = |bytes: usize| {
            let mut void = I::void();
            void.proof = SccpSourceProofBytesV1::new(vec![1; bytes]).expect("bounded proof");
            gas(void.into())
        };
        assert!(void(4_096) > void(64));
        let advance = |bytes: usize| {
            let mut advance = I::advance();
            advance.advance = SccpLcAdvanceBytesV1::new(vec![1; bytes]).expect("bounded advance");
            gas(advance.into())
        };
        assert!(advance(4_096) > advance(64));
        assert!(advance(SCCP_LC_ADVANCE_MAX_BYTES_V1) < SHIPPED_BLOCK_GAS_LIMIT);
        let equivocation = |bytes: usize| {
            let evidence = || SccpLcEvidenceBytesV1::new(vec![1; bytes]).expect("bounded evidence");
            let mut report = I::equivocation();
            report.a = evidence();
            report.b = evidence();
            gas(report.into())
        };
        assert!(equivocation(4_096) > equivocation(64));
        assert!(equivocation(64) >= 2 * SCCP_LIGHT_CLIENT_VERIFY);
        assert!(equivocation(SCCP_LC_EVIDENCE_MAX_BYTES_V1) < SHIPPED_BLOCK_GAS_LIMIT);
    }
}

#[cfg(test)]
mod native_pipa_r_gas_tests {
    use super::*;

    #[test]
    fn native_gas_counts_exact_public_column_and_rejects_metadata_substitution() {
        use iroha_data_model::{
            proof::{ProofBox, VerifyingKeyId},
            zk::{BackendTag, NativePipaRProofV1},
        };
        let backend = "pipa-r/pasta";
        for (circuit, rows) in [
            (
                "pipa-r/pasta/kaigi-usage-v1",
                crate::zk::native_pipa_r::relation("pipa-r/pasta", "pipa-r/pasta/kaigi-usage-v1")
                    .unwrap()
                    .instance_rows(),
            ),
            ("pipa-r/pasta/confidential-transfer-v1", 9),
            ("pipa-r/pasta/confidential-unshield-full-v1", 8),
            ("pipa-r/pasta/confidential-unshield-change-v1", 9),
        ] {
            let kind = crate::zk::native_pipa_r::relation(backend, circuit).unwrap();
            assert_eq!(kind.instance_rows(), rows);
            // Gas inspection validates framing and arity. These zero transcript bytes
            // are intentionally not a cryptographic proof and are never verified.
            let payload = NativePipaRProofV1 {
                public_inputs: vec![[0; 32]; kind.instance_rows()],
                proof: vec![0; kind.proof_length().unwrap()],
            };
            let mut envelope = OpenVerifyEnvelope {
                backend: BackendTag::NativePipaRPasta,
                circuit_id: circuit.into(),
                vk_hash: [1; 32],
                public_inputs: crate::zk::native_pipa_r::public_schema(kind).to_vec(),
                proof_bytes: norito::encode_canonical(&payload).unwrap(),
                aux: Vec::new(),
            };
            let inspect = |envelope: &OpenVerifyEnvelope, backend: &str| {
                let proof =
                    ProofBox::new(backend.into(), norito::encode_canonical(envelope).unwrap());
                let attachment = ProofAttachment::new_ref(
                    backend.into(),
                    proof,
                    VerifyingKeyId::new(backend, "gas-count"),
                );
                ipa_public_input_count(&attachment)
                    .expect("gas attempt must complete in this fixture")
            };
            assert_eq!(
                inspect(&envelope, backend),
                Some(u64::try_from(kind.instance_rows()).unwrap())
            );
            assert_eq!(inspect(&envelope, "halo2/pasta/kaigi-usage-v1"), None);
            envelope.public_inputs.push(0);
            assert_eq!(inspect(&envelope, backend), None);
            envelope.public_inputs.pop();
            envelope.backend = BackendTag::Stark;
            assert_eq!(inspect(&envelope, backend), None);
        }
    }
}

#[cfg(test)]
mod original_refusal_tests {
    use super::*;
    #[test]
    fn original_gas_refusal_never_becomes_a_discount_and_input_retries() {
        let fixture = crate::zk::test_utils::native_confidential_fixture_envelope();
        let backend = crate::zk::ZK_BACKEND_NATIVE_PIPA_R;
        let proof = fixture.proof_box(backend);
        let attachment = ProofAttachment::new_ref(
            backend.into(),
            proof,
            iroha_data_model::proof::VerifyingKeyId::new(backend, "gas-original"),
        );
        let bytes = attachment.proof.bytes.clone();
        let instruction: InstructionBox = dm_isi::zk::VerifyProof::new(attachment.clone()).into();
        let expected = meter_instruction(&instruction, &DEFAULT_ZK_GAS).unwrap();
        let confidential = confidential_gas_cost(&instruction, &DEFAULT_ZK_GAS).unwrap();
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let refused = norito::with_decode_limits_scope(limits, || {
            meter_instruction(&instruction, &DEFAULT_ZK_GAS)
        })
        .unwrap_err();
        let original = refused.decode_refusal().unwrap().clone();
        assert!(matches!(
            original.resource_error(),
            norito::core::DecodeResourceError::TotalAllocationExceeded { limit: 0, .. }
        ));
        norito::with_decode_limits_scope(limits, || {
            assert_eq!(refused.decode_refusal(), Some(&original));
            let mut pending = [&instruction, &instruction].into_iter();
            let refusal = meter_instruction_iter(&mut pending, &DEFAULT_ZK_GAS).unwrap_err();
            // The first row incurs the same charge in a fresh budget scope.
            // Only a clone of a retained refusal shares its original identity.
            let batch_refusal = refusal.decode_refusal().unwrap();
            assert_eq!(batch_refusal.resource_error(), original.resource_error());
            assert_ne!(batch_refusal, &original);
            assert_eq!(pending.len(), 1, "stop at the first refusal");
            assert!(
                meter_instructions(std::slice::from_ref(&instruction), &DEFAULT_ZK_GAS)
                    .unwrap_err()
                    .decode_refusal()
                    .is_some()
            );
            assert!(
                confidential_gas_cost(&instruction, &DEFAULT_ZK_GAS)
                    .unwrap_err()
                    .decode_refusal()
                    .is_some()
            );
            assert!(
                sum_confidential_gas_costs(std::slice::from_ref(&instruction), &DEFAULT_ZK_GAS)
                    .unwrap_err()
                    .decode_refusal()
                    .is_some()
            );
        });
        assert_eq!(
            meter_instruction(&instruction, &DEFAULT_ZK_GAS).unwrap(),
            expected
        );
        assert_eq!(
            confidential_gas_cost(&instruction, &DEFAULT_ZK_GAS).unwrap(),
            confidential
        );
        assert_eq!(attachment.proof.bytes, bytes);
        let mut malformed = attachment;
        malformed.proof.bytes = vec![0, 1, 2];
        assert_eq!(
            norito::with_decode_limits_scope(limits, || ipa_public_input_count(&malformed))
                .unwrap(),
            None
        );
    }
}
