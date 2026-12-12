//! Local staging on the validator's already-open and qualified Inrou store.

use std::{
    collections::BTreeSet,
    io::{self, Read},
    net::Shutdown,
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use iroha_data_model::account::address::AccountAddress;
use iroha_fs::PrivateDirectory;
use sorafs_car::{FilePlan, streaming_input::MAX_STREAMING_INPUT_BYTES};
use sorafs_manifest::{
    MAX_MANIFEST_ENCODED_BYTES,
    operator_preseed::{
        OperatorPreseedSessionReceiptV1,
        live::{LivePreseedChannel, LivePreseedRequestV1},
    },
};

use super::ingest::{LivePreseedArtifact, ingest_live_preseed};
use crate::store::StorageBackend;

const AUTHORIZE_TIMEOUT: Duration = Duration::from_secs(30);
const SESSION_TIMEOUT: Duration = Duration::from_secs(3600);

fn preflight_space(
    backend: &StorageBackend,
    receipt: &OperatorPreseedSessionReceiptV1,
    available: u64,
) -> Result<(), String> {
    // Every artifact needs anonymous staging space, even on an idempotent retry.
    // Only new manifests need another copy in the persistent store.
    let mut staging = 0_u64;
    let mut additional = 0_u64;
    for artifact in &receipt.artifacts {
        if artifact.content_length > MAX_STREAMING_INPUT_BYTES {
            return Err("live preseed artifact exceeds the streaming input limit".into());
        }
        let mut digest = [0; 32];
        hex::decode_to_slice(&artifact.manifest_digest_blake3, &mut digest)
            .map_err(|err| err.to_string())?;
        // Inventory validation already bounds the sum by the store capacity.
        staging += artifact.content_length;
        if backend.manifest_by_digest(&digest).is_none() {
            additional += artifact.content_length;
        }
    }
    if additional > backend.available_capacity()
        || staging
            .checked_add(additional)
            .is_none_or(|total| total > available)
    {
        return Err("insufficient space for live preseed staging and storage".into());
    }
    Ok(())
}

/// Serve one same-user, single-store upload from the host's private listener.
///
/// The caller authenticates the socket peer and serializes sessions. The configured
/// validator must sign this connection's challenge. No bytes enter storage until
/// the complete bounded batch and terminal EOF have been verified. A lost reply
/// can be recovered by retrying the same release.
///
/// # Errors
/// A framing, authority, storage or publication failure suppresses the receipt.
/// Already durable content is retained for retry.
#[allow(clippy::too_many_arguments)]
pub fn serve_session(
    stream: &mut UnixStream,
    backend: &StorageBackend,
    network_id: &str,
    validator: &str,
    peer: &str,
    max_capacity_bytes: u64,
    max_manifests: usize,
    publish: impl FnOnce(BTreeSet<[u8; 32]>) -> Result<(), String>,
    cancelled: impl Fn() -> bool,
) -> Result<(), String> {
    let started = Instant::now();
    stream
        .set_nonblocking(false)
        .map_err(|err| err.to_string())?;
    let account = AccountAddress::parse_encoded(validator, None)
        .and_then(|address| address.to_account_id())
        .map_err(|err| format!("invalid live preseed validator: {err}"))?;
    let key = account
        .try_signatory()
        .ok_or("live preseed requires a single validator key")?;
    let challenge: [u8; 32] = rand::random();
    let (receipt, members) = {
        let mut channel = LivePreseedChannel::new(stream, started + AUTHORIZE_TIMEOUT, &cancelled);
        channel.send(&challenge)?;
        let request: LivePreseedRequestV1 = channel.receive()?;
        request.verify(&challenge, network_id, key)?
    };
    let [target] = receipt.targets.as_slice() else {
        return Err("live preseed requires one store".into());
    };
    if target.validator_account_id != validator
        || target.peer_id != peer
        || Some(target.store_root.as_str()) != backend.root_dir().to_str()
        || receipt.max_capacity_bytes != max_capacity_bytes
        || receipt.artifacts.len() > max_manifests
    {
        return Err("live preseed destination differs from the configured host".into());
    }
    let root = PrivateDirectory::open(backend.root_dir()).map_err(|err| err.to_string())?;
    preflight_space(
        backend,
        &receipt,
        root.available_bytes().map_err(|err| err.to_string())?,
    )?;
    let deadline = started + SESSION_TIMEOUT;
    let mut channel = LivePreseedChannel::new(stream, deadline, &cancelled);
    channel.send(&challenge)?;
    let mut batch = Vec::with_capacity(members.len());
    for (expected, files) in receipt.artifacts.iter().zip(members) {
        let manifest = channel.read_frame(MAX_MANIFEST_ENCODED_BYTES)?;
        if blake3::hash(&manifest).to_hex().as_str() != expected.manifest_digest_blake3 {
            return Err("live preseed manifest differs from the authorized release".into());
        }
        root.revalidate().map_err(|err| err.to_string())?;
        let mut payload =
            tempfile::tempfile_in(backend.root_dir()).map_err(|err| err.to_string())?;
        let length = io::copy(
            &mut channel.by_ref().take(expected.content_length),
            &mut payload,
        )
        .map_err(|err| format!("stage live preseed payload: {err}"))?;
        if length != expected.content_length {
            return Err("truncated live preseed payload".into());
        }
        let files = files
            .into_iter()
            .map(|file| FilePlan {
                path: file.path,
                size: file.size,
                first_chunk: 0,
                chunk_count: 0,
            })
            .collect();
        batch.push(LivePreseedArtifact::prepare(
            manifest,
            files,
            payload,
            expected,
            max_capacity_bytes,
        )?);
    }
    channel.require_eof()?;
    root.revalidate().map_err(|err| err.to_string())?;
    if cancelled() || Instant::now() >= deadline {
        return Err("live preseed stopped before storage admission".into());
    }
    let qualified = ingest_live_preseed(backend, &receipt, &mut batch, max_manifests)?;
    publish(qualified)?;
    channel.send(&receipt)?;
    stream
        .shutdown(Shutdown::Write)
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests;
