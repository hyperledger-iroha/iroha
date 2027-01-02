//! Auxiliary proofs for browser readers of committed Global history.
//!
//! Only a local publisher can populate the archive. Reads have no access to
//! private custody, a signing operation or a prover. Never infer authority
//! from a cache hit. Clients reconstruct the entire statement from finality.

use std::{io, path::Path};

use iroha_data_model::NetworkId;
use iroha_fs::PrivateDirectory;

/// Public share messages are independent of the consensus and SCCP wires.
pub const MAX_PACKET_BYTES: usize = 8192;
/// Retain ingress credit until a directly authenticated share is processed.
pub type Ingress = (
    iroha_model_base::peer::PeerId,
    std::sync::Arc<Vec<u8>>,
    iroha_p2p::peer::message::PeerMessageRetentionGuard,
);
/// A full queue drops replaceable traffic. Outstanding shares are requested again.
pub type Sender = tokio::sync::mpsc::Sender<Ingress>;
#[cfg(feature = "xmss-finality")]
pub mod live;

#[cfg(feature = "xmss-finality")]
mod validator;
#[cfg(feature = "xmss-finality")]
pub use validator::{AttestationV1, ValidatorV1, publish_batch};

/// The limit is also enforced by the FASTPQ receiver before transcript parsing.
pub const MAX_PROOF_BYTES: usize = 1 << 20;
/// Only non-genesis commits have XMSS witnesses.
pub const MAX_BATCH: usize = 256;
const DIRECTORY: &str = "xmss-public-v1";
const SHARES: &str = "xmss-shares-v1";
/// Kura inventory includes auxiliary public proofs and published seat shares.
pub(crate) const ARCHIVES: [&str; 2] = [DIRECTORY, SHARES];
const RETIRED: &str = "retired";

/// Resolve the private seat directory independently of the Kura data being replayed.
///
/// # Errors
/// The store must have a final name and an explicit parent.
pub fn issuer_path(store: &Path, explicit: Option<&Path>) -> io::Result<std::path::PathBuf> {
    if let Some(dir) = explicit {
        if dir.as_os_str().is_empty() || dir.starts_with(store) || store.starts_with(dir) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        return Ok(dir.to_owned());
    }
    let parent = store
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or(io::ErrorKind::InvalidInput)?;
    if store.file_name().is_none() || store.file_name() == Some("xmss-issuer-v1".as_ref()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(parent.join("xmss-issuer-v1"))
}

/// Permanently refuse signing from a declared restored or cloned enrollment.
/// Available on builds without the prover so a recovery binary cannot miss it.
///
/// # Errors
/// Unsafe custody and incomplete durable retirement are startup failures.
pub fn retire_on_restore(store: &Path, explicit: Option<&Path>) -> io::Result<()> {
    let path = issuer_path(store, explicit)?;
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(_) => {}
    }
    let dir = PrivateDirectory::open(path)?;
    let owner = dir.open_existing_lock("issuer.lock")?;
    owner.try_lock().map_err(io::Error::from)?;
    dir.require_same_lock("issuer.lock", &owner)?;
    if dir.read_optional(RETIRED, 1)?.is_none() {
        dir.write_atomic(RETIRED, &[1], iroha_fs::PublishMode::CreateNew)?;
    }
    dir.sync()?;
    dir.require_same_lock("issuer.lock", &owner)
}

/// Return whether an inclusive proof interval fits one V1 statement.
#[must_use]
pub fn valid_range(first: u64, last: u64) -> bool {
    first >= 2 && first <= last && last <= 1u64 << 31 && last - first < MAX_BATCH as u64
}

fn proof_name(network: NetworkId, first: u64, last: u64) -> io::Result<String> {
    if !valid_range(first, last) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(format!(
        "{}-{first}-{last}.proof",
        hex::encode(network.as_bytes())
    ))
}

/// Read a completed proof from the requested network's local public archive.
/// Numeric selectors are validated before any filesystem access.
///
/// # Errors
/// Missing, malformed or unsafe storage is unavailable. Never synthesize a
/// proof for a missing interval or silently substitute a different range.
pub fn read_proof(root: &Path, network: NetworkId, first: u64, last: u64) -> io::Result<Vec<u8>> {
    let name = proof_name(network, first, last)?;
    let archive = PrivateDirectory::open(&root.join(DIRECTORY))?;
    let bytes = archive.read(name, MAX_PROOF_BYTES)?;
    if bytes.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installer_can_keep_issuer_outside_reset_storage() {
        let seat = Path::new("/data/validator-0/storage");
        let configured = Path::new("/data/attempt/xmss/validator-0/xmss-issuer-v1");
        assert_eq!(issuer_path(seat, Some(configured)).unwrap(), configured);
        assert_eq!(
            issuer_path(seat, None).unwrap(),
            seat.with_file_name("xmss-issuer-v1")
        );
        assert!(issuer_path(seat, Some(&seat.join("issuer"))).is_err());
    }

    #[test]
    fn only_bounded_successor_intervals_have_proofs() {
        assert!(valid_range(2, 2));
        assert!(valid_range(2, 257));
        assert!(valid_range(1 << 31, 1 << 31));
        for (first, last) in [
            (1, 2),
            (0, 0),
            (3, 2),
            (2, 258),
            (2, u64::MAX),
            (u64::MAX, u64::MAX),
            (1 << 31, (1 << 31) + 1),
        ] {
            assert!(!valid_range(first, last));
        }
    }
}
