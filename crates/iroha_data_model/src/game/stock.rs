//! Wire commitments shared by Stock validators, independent relayers and wallets.
use iroha_crypto::Hash;
use norito::codec::Encode;
use sha3::{Digest, Sha3_384};

use super::{GameAdmissionBodyV1, ReplayGameSessionV1, SignedStockCheckpointV1};

/// Exact Stock release descriptor and ordered SHA3-384 source inventory.
/// Checked by `scripts/check_stock_replay_profile.py` against the workspace.
pub const STOCK_PROFILE_DESCRIPTOR_V1: &[u8] = include_bytes!("stock_profile_v1.txt");

fn identifier(bytes: &[u8]) -> Hash {
    let mut id = [0; 32];
    id.copy_from_slice(&Sha3_384::digest(bytes)[..32]);
    id[31] |= 1;
    Hash::from_marked_bytes(id).expect("identifier marker was just set")
}

/// Native Stock replay profile. This is separate from the portable SCR1 protocol.
#[must_use]
pub fn stock_replay_profile_id_v1() -> Hash {
    identifier(STOCK_PROFILE_DESCRIPTOR_V1)
}

/// The Stock application namespace.
#[must_use]
pub fn stock_application_id_v1() -> Hash {
    identifier(b"sora-cars/iroha/stock/v1")
}

/// Full-width message signed by every original gameplay key. Signatures themselves
/// are excluded. Field lengths are unsigned little-endian octet counts.
#[must_use]
pub fn stock_checkpoint_message_v1(
    session: &ReplayGameSessionV1,
    signed: &SignedStockCheckpointV1,
) -> [u8; 48] {
    let mut digest = Sha3_384::new();
    digest.update(b"sora-cars/iroha/stock/checkpoint/v1\0");
    for field in [
        session.network_id.encode().as_slice(),
        session.manifest.encode().as_slice(),
        GameAdmissionBodyV1::from_replay_session(session)
            .encode()
            .as_slice(),
        signed.checkpoint.encode().as_slice(),
        signed.replay.as_slice(),
    ] {
        digest.update((field.len() as u64).to_le_bytes());
        digest.update(field);
    }
    digest.finalize().into()
}

/// The entire canonical, externally selected pre-settlement record is the source.
/// No part of the record is supplied or overridden by a settlement submitter.
#[must_use]
pub fn stock_source_commitment_v1(session: &ReplayGameSessionV1) -> [u8; 52] {
    let mut digest = Sha3_384::new();
    digest.update(b"sora-cars/iroha/stock/source/v1\0");
    digest.update(session.encode());
    let mut bytes = [0; 52];
    bytes[..4].copy_from_slice(b"SCP1");
    bytes[4..].copy_from_slice(&digest.finalize());
    bytes
}

/// Message for an additional validator witness over an authenticated World row.
/// The keys are ordered pairs of consensus and ML-DSA-65 public keys from the
/// independently pinned validator roster. No consensus vote signs this domain.
#[must_use]
pub fn stock_state_witness_v1(
    session: &ReplayGameSessionV1,
    height: u64,
    core_hash: &[u8; 32],
    result_hash: &[u8; 32],
    keys: &[(iroha_crypto::PublicKey, iroha_crypto::PublicKey)],
) -> [u8; 48] {
    let mut digest = Sha3_384::new();
    digest.update(b"sora-cars/iroha/stock/finalized-state/v1\0");
    digest.update(height.to_le_bytes());
    digest.update(core_hash);
    digest.update(result_hash);
    digest.update(stock_source_commitment_v1(session));
    digest.update(keys.to_vec().encode());
    digest.finalize().into()
}
