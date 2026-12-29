//! Unsigned bytes from an isolated, *already executed* first current State.
//!
//! The commissioning statement needs a target payload digest before the
//! commissioned journal or snapshot writer can be opened. This reader never
//! opens those stores. It checks the original archive, both ordinary current
//! certificates and the cold publication on a disposable State. It cannot
//! produce votes, install an execution tip or publish a recovery generation.

mod encoding;
#[cfg(test)]
mod tests;

use super::{
    CapturedStateSnapshot, EmergencyFastSnapshotManifestV1, SNAPSHOT_FAST_MANIFEST_VERSION,
    geometry_checkpoint_from_snapshot, snapshot_bundle_auth_digest, taira_snapshot_maximum,
    validate_snapshot_json_resources,
};
use crate::{
    state::{NativeExecutionTip, State, taira_successor::cold::SnapshotNeeds},
    sumeragi::finality::pq::archive::PqArchivedDecisionV1,
};
use iroha_config::parameters::actual::SnapshotResourcePolicy;
use iroha_crypto::{HashOf, Signature};
use iroha_data_model::{
    NetworkId,
    block::{BlockHeader, consensus::SumeragiRootScope},
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        KeyedStateRoot, SumeragiFinalityProof, VerifiedSumeragiBlock,
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::{
            TairaEncodingBoundaryV1, TairaOriginV1, TairaSourceAnchorV1,
            migration::{FOUNDATION_BLOCK, FOUNDATION_HEIGHT},
        },
    },
};
use iroha_fs::PrivateDirectory;
use norito::codec::Encode as _;
use sha2::{Digest, Sha256};
use std::num::NonZeroUsize;

/// Independently authenticated inputs retained by the validator. Neither
/// directory contains a signer. The source bytes stay on the custody host.
pub struct TairaCandidateInputs<'a> {
    /// Original, independently reviewed F, A, A+1 identifiers and results.
    pub pins: TairaEncodingBoundaryV1,
    /// One original predecessor proof at each height 1 through A.
    pub archive: &'a PrivateDirectory,
    /// Full native decisions A+1 and A+2 in a distinct private directory.
    pub current: &'a PrivateDirectory,
    /// Original signed payload at A, without the bundle metadata.
    pub source_payload: &'a [u8],
    /// SHA-256 from the independently verified backup.
    pub source_sha256: [u8; 32],
    /// Original snapshot signatures in the archive's finalizing committee order.
    pub source_signatures: &'a [[u8; 96]; 4],
    /// Independently reconstructed post-publication root at A.
    pub source_world: KeyedStateRoot,
}

/// Immutable unsigned bytes and commitments, for private pre-commissioning
/// comparison only. Cold restore under the final commission is still required.
pub struct TairaCandidateSnapshot {
    payload: String,
    digest: [u8; 32],
    published: KeyedStateRoot,
}

impl TairaCandidateSnapshot {
    /// Exact target.snapshot payload. Contains private ledger data.
    #[must_use]
    pub fn payload(&self) -> &[u8] {
        self.payload.as_bytes()
    }

    /// SHA-256 of the exact payload for the migration statement.
    #[must_use]
    pub fn sha256(&self) -> [u8; 32] {
        self.digest
    }

    /// Cold target.world publication, also certified by A+2.
    #[must_use]
    pub fn published(&self) -> KeyedStateRoot {
        self.published
    }
}

/// A refusal never reports payload contents, keys or private paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TairaCandidateError {
    /// Wrong network, live store, missing independent pins or unsafe directory.
    #[error("invalid isolated Taira candidate inputs")]
    Inputs,
    /// Missing or invalid original snapshot proof, archive or foundation.
    #[error("unverified Taira predecessor")]
    Source,
    /// The signature of one validator does not belong to the original snapshot. The seats count
    /// from 1, in the order of the committee that finalized A.
    #[error("the original snapshot signature of seat {seat} is wrong")]
    SourceSignature {
        /// The first seat with a wrong signature.
        seat: usize,
    },
    /// Missing current certificate, illegal continuity or wrong native tip.
    #[error("unverified Taira successor pair")]
    Successors,
    /// The State was unavailable or changed, or did not fit the configured bound.
    #[error("cannot capture bounded original Taira State")]
    Capture,
    /// The published State did not reproduce the two certified commitments.
    #[error("Taira execution or publication differs from native evidence")]
    Publication,
}

use TairaCandidateError as Error;
type Result<T> = std::result::Result<T, Error>;

fn read(dir: &PrivateDirectory, height: u64, error: Error) -> Result<SumeragiFinalityProof> {
    PqArchivedDecisionV1::read_staged_taira(dir, height).map_err(|_| error)
}

fn check_directories(archive: &PrivateDirectory, current: &PrivateDirectory) -> Result<()> {
    if archive.identity().map_err(|_| Error::Inputs)?
        == current.identity().map_err(|_| Error::Inputs)?
    {
        return Err(Error::Inputs);
    }
    for dir in [archive, current] {
        dir.revalidate().map_err(|_| Error::Inputs)?;
        if dir
            .read_optional("INCOMPLETE", 1)
            .map_err(|_| Error::Inputs)?
            .is_some()
        {
            return Err(Error::Inputs);
        }
    }
    Ok(())
}

fn check_pins(pins: &TairaEncodingBoundaryV1) -> Result<()> {
    if pins.foundation_block.as_ref() != &FOUNDATION_BLOCK
        || pins.network.as_bytes() != &TAIRA_NETWORK_ID_V1
    {
        return Err(Error::Inputs);
    }
    pins.validate(pins.network, FOUNDATION_HEIGHT, pins.foundation_block)
        .map_err(|_| Error::Inputs)
}

// The original policy is signed by the source validators. The new release's
// genesis-policy function must never select a replacement for that digest.
fn original_manifest(
    network_id: NetworkId,
    height: u64,
    block: HashOf<BlockHeader>,
    size: u64,
) -> Result<Vec<u8>> {
    let mut policy = [0; 32];
    hex::decode_to_slice(
        "0c55e052733d028f5452a1f5c1ece4a74ed9db76051d7f2a9a91033f3dcf4fb7",
        &mut policy,
    )
    .map_err(|_| Error::Source)?;
    Ok(EmergencyFastSnapshotManifestV1 {
        version: SNAPSHOT_FAST_MANIFEST_VERSION,
        payload_len: size,
        chain_id: TAIRA_CHAIN_ID_V1.parse().map_err(|_| Error::Source)?,
        network_id,
        committed_height: height,
        tip_hash: Some(block),
        sccp_policy_hash: policy,
    }
    .encode())
}

fn check_source(input: &TairaCandidateInputs<'_>, anchor: &TairaSourceAnchorV1) -> Result<()> {
    let pins = &input.pins;
    if anchor.network_id() != pins.network
        || anchor.genesis_hash() != pins.network.into_genesis_hash()
        || anchor.height() != pins.last_archived
        || anchor.block_hash() != pins.archived_block
        || anchor.result() != pins.archived_result
    {
        return Err(Error::Source);
    }
    verify_source_signatures(
        anchor,
        input.source_payload.len(),
        input.source_sha256,
        input.source_signatures,
    )
}

/// Verify the four signatures of the original snapshot at A.
///
/// This needs no new block, so a seat asks before the order. [`capture`] asks again with the same
/// lines, after both new blocks exist. No later step can repair a wrong signature.
///
/// `source_length` and `source_sha256` belong to the original payload. The signatures stand in the
/// order of the committee that finalized A.
///
/// # Errors
/// Refuses a committee that does not have four seats, and names the first seat whose signature is
/// damaged, swapped, made with another key or made for another snapshot.
pub fn verify_source_signatures(
    anchor: &TairaSourceAnchorV1,
    source_length: usize,
    source_sha256: [u8; 32],
    signatures: &[[u8; 96]; 4],
) -> std::result::Result<(), TairaCandidateError> {
    let committee = anchor.committee();
    if anchor.commitment().schedule.current.mode != ConsensusMode::Npos
        || committee.len() != signatures.len()
    {
        return Err(Error::Source);
    }
    let size = u64::try_from(source_length).map_err(|_| Error::Source)?;
    let manifest = original_manifest(
        anchor.network_id(),
        anchor.height(),
        anchor.block_hash(),
        size,
    )?;
    let digest = snapshot_bundle_auth_digest(&source_sha256, &manifest);
    for (index, (member, bytes)) in committee.iter().zip(signatures).enumerate() {
        let wrong = Error::SourceSignature { seat: index + 1 };
        Signature::try_from_bytes(bytes)
            .map_err(|_| wrong)?
            .verify(member.validator.public_key(), &digest)
            .map_err(|_| wrong)?;
    }
    Ok(())
}

fn authenticated_pair(
    input: &TairaCandidateInputs<'_>,
    hashes: &[HashOf<BlockHeader>],
) -> Result<(TairaSourceAnchorV1, VerifiedSumeragiBlock, KeyedStateRoot)> {
    let pins = &input.pins;
    pins.check_prefix(hashes).map_err(|_| Error::Source)?;
    if u64::try_from(hashes.len()).ok() != pins.last_archived.checked_add(1) {
        return Err(Error::Source);
    }
    let mut history = TairaOriginV1::authenticate(&read(input.archive, 1, Error::Source)?)
        .map_err(|_| Error::Source)?
        .into_history();
    let mut anchor = None;
    for (index, hash) in hashes[..hashes.len() - 1].iter().enumerate().skip(1) {
        let height = u64::try_from(index + 1).map_err(|_| Error::Source)?;
        let proof = read(input.archive, height, Error::Source)?;
        if proof.block_header.hash() != *hash {
            return Err(Error::Source);
        }
        if height == pins.last_archived {
            anchor = Some(
                history
                    .advance_with_source_anchor(&proof)
                    .map_err(|_| Error::Source)?,
            );
        } else {
            history.advance(&proof).map_err(|_| Error::Source)?;
        }
    }
    let anchor = anchor.ok_or(Error::Source)?;
    check_source(input, &anchor)?;
    let current = pins.last_archived.checked_add(1).ok_or(Error::Inputs)?;
    let successor = current.checked_add(1).ok_or(Error::Inputs)?;
    let first = pins
        .advance_first_current(
            &mut history,
            &read(input.current, current, Error::Successors)?,
        )
        .map_err(|_| Error::Successors)?;
    let second = history
        .advance_current(&read(input.current, successor, Error::Successors)?)
        .map_err(|_| Error::Successors)?;
    second
        .verify_immediate_global_successor_of(&first, pins.network, TAIRA_CHAIN_ID_V1)
        .map_err(|_| Error::Successors)?;
    for block in [&first, &second] {
        let schedule = &block.commitment().schedule;
        if schedule.current.mode != ConsensusMode::Npos
            || schedule
                .boundary
                .as_ref()
                .is_some_and(|entry| entry.next.mode != ConsensusMode::Npos)
        {
            return Err(Error::Successors);
        }
    }
    if first.commitment().execution.parent_world_state_root != input.source_world {
        return Err(Error::Publication);
    }
    Ok((
        anchor,
        first,
        second.commitment().execution.parent_world_state_root,
    ))
}

fn check_tip(
    tip: NativeExecutionTip,
    header: BlockHeader,
    core: [u8; 32],
    result: [u8; 32],
) -> Result<()> {
    if tip.height() != header.height().get()
        || tip.iroha_hash() != header.hash()
        || tip.root_scope() != SumeragiRootScope::Global
        || u128::from(tip.creation_time_ms()) != header.creation_time().as_millis()
        || tip.core_hash().0 != core
        || tip.result().0 != result
    {
        return Err(Error::Successors);
    }
    Ok(())
}

fn checked_geometry(
    snapshot: &CapturedStateSnapshot,
    policy: SnapshotResourcePolicy,
) -> Result<(super::DurableSnapshotGeometryCheckpoint, SnapshotNeeds)> {
    let identity = &snapshot.identity;
    let bytes = snapshot.json.as_bytes();
    identity.validate_bytes(bytes).map_err(|_| Error::Capture)?;
    let summary = validate_snapshot_json_resources(bytes, policy).map_err(|_| Error::Capture)?;
    if !summary.has_space_directory_manifests || summary.block_hash_count != Some(identity.height) {
        return Err(Error::Capture);
    }
    let geometry = geometry_checkpoint_from_snapshot(bytes).map_err(|_| Error::Capture)?;
    if geometry.chain_id != identity.chain_id
        || geometry.network_id != identity.network_id
        || usize::try_from(geometry.height).ok() != Some(identity.height)
        || geometry.block_hash != identity.tip
        || geometry.sccp_policy_hash != identity.sccp_policy_hash
        || !geometry
            .native_tip
            .matches_original(identity.native_tip, identity.native_tip_undo)
    {
        return Err(Error::Capture);
    }
    Ok((geometry, summary.needs(bytes.len())))
}

/// Whether this is a State of the original network in a disposable store.
fn isolated(state: &State) -> bool {
    state.kura().is_temporary_staging()
        && !state.kura().emergency_fast_startup_enabled()
        && state.chain_id_ref().as_str() == TAIRA_CHAIN_ID_V1
        && state.network_id_ref().as_bytes() == &TAIRA_NETWORK_ID_V1
}

/// The text of a State, the identities in it, and what its reader must allow.
struct Written {
    snapshot: CapturedStateSnapshot,
    geometry: super::DurableSnapshotGeometryCheckpoint,
    needs: SnapshotNeeds,
}

fn write(state: &State, maximum: NonZeroUsize, policy: SnapshotResourcePolicy) -> Result<Written> {
    let snapshot =
        encoding::bounded(state, taira_snapshot_maximum(maximum)).map_err(|_| Error::Capture)?;
    let (geometry, needs) = checked_geometry(&snapshot, policy)?;
    Ok(Written {
        snapshot,
        geometry,
        needs,
    })
}

/// Write and check the State at A as [`capture`] later writes and checks the State at A+1, and
/// return what a reader must allow.
///
/// A seat asks this before the order, with its own depth, string and blob limits. To learn the
/// counts also when its other limits are too small, it gives `NonZeroUsize::MAX` for `maximum`,
/// `max_decode_items` and `max_transient_bytes`, and compares the counts itself.
///
/// The text is dropped. Beside the State this needs memory for about twice the length of the
/// text: the World is written once by itself and then copied without the members that this State
/// does not have. While the copy grows, an allocator that moves it needs a third text.
///
/// # Errors
/// Refuses the same State as [`capture`]: another network, a live store, a member that the encoder
/// cannot write, more text than `maximum` or 4 GiB, a limit of `policy`, and a text that does not
/// name the blocks of the State.
pub fn rehearse(
    state: &State,
    maximum: NonZeroUsize,
    policy: SnapshotResourcePolicy,
) -> std::result::Result<SnapshotNeeds, TairaCandidateError> {
    if !isolated(state) {
        return Err(Error::Inputs);
    }
    write(state, maximum, policy).map(|written| written.needs)
}

/// Whether the original snapshot has a length that this change takes.
///
/// No node reads that file, so the settings of a seat do not count here.
fn source_length(bytes: usize) -> bool {
    bytes != 0 && bytes <= taira_snapshot_maximum(NonZeroUsize::MAX)
}

/// Capture the typed State after the isolated executor has actually published
/// A+1. The proof for A+2 is supplied independently. No migration signature,
/// installed commission, live Kura or caller-provided target bytes are needed.
///
/// `maximum` and `policy` are `snapshot.max_payload_bytes` and `snapshot.resources` of the seat
/// that will read this candidate. A maximum above 4 GiB counts as 4 GiB.
///
/// # Errors
/// Requires the original signed snapshot, exact archive, two valid current
/// decisions, original execution and undo, and an unchanged keyed publication.
/// The candidate does not confer any right to vote, publish or activate it.
pub fn capture(
    state: &State,
    input: &TairaCandidateInputs<'_>,
    maximum: NonZeroUsize,
    policy: SnapshotResourcePolicy,
) -> std::result::Result<TairaCandidateSnapshot, TairaCandidateError> {
    check_pins(&input.pins)?;
    // `check_pins` has compared the network of the pins with the same constant.
    if !isolated(state)
        || !source_length(input.source_payload.len())
        || input.source_world.0 == [0; 32]
    {
        return Err(Error::Inputs);
    }
    check_directories(input.archive, input.current)?;
    if <[u8; 32]>::from(Sha256::digest(input.source_payload)) != input.source_sha256 {
        return Err(Error::Source);
    }
    let generation = state.state_view_generation();
    let Written {
        snapshot, geometry, ..
    } = write(state, maximum, policy)?;
    let (anchor, first, certified) = authenticated_pair(input, &geometry.block_hashes)?;
    let tip = snapshot.identity.native_tip.ok_or(Error::Successors)?;
    let previous = snapshot
        .identity
        .native_tip_undo
        .flatten()
        .ok_or(Error::Successors)?;
    check_tip(
        previous,
        anchor.header(),
        anchor.core_hash(),
        anchor.result(),
    )?;
    check_tip(tip, first.header(), first.core_hash().0, first.result().0)?;
    let published = state
        .verify_taira_candidate_roots(
            previous,
            tip,
            first.header(),
            input.source_world,
            first.commitment().execution.world_state_root,
        )
        .map_err(|_| Error::Publication)?;
    if published != certified || published == input.source_world || published.0 == [0; 32] {
        return Err(Error::Publication);
    }
    check_directories(input.archive, input.current)?;
    let digest = Sha256::digest(snapshot.json.as_bytes()).into();
    if digest == input.source_sha256 || state.state_view_generation() != generation {
        return Err(Error::Capture);
    }
    Ok(TairaCandidateSnapshot {
        payload: snapshot.json,
        digest,
        published,
    })
}
