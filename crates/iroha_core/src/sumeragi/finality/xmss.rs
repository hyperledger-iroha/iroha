//! Auxiliary proofs for browser readers of committed Global history.
//!
//! Only a local publisher can populate the archive. Reads have no access to
//! private custody, a signing operation or a prover. Never infer authority
//! from a cache hit. Clients reconstruct the entire statement from finality.

use std::{io, path::Path};

use iroha_data_model::NetworkId;
use iroha_fs::PrivateDirectory;

#[cfg(feature = "xmss-finality")]
mod validator;
#[cfg(feature = "xmss-finality")]
pub use validator::{AttestationV1, ValidatorV1, publish_batch};

/// The limit is also enforced by the FASTPQ receiver before transcript parsing.
pub const MAX_PROOF_BYTES: usize = 1 << 20;
/// Only non-genesis commits have XMSS witnesses.
pub const MAX_BATCH: usize = 256;
const DIRECTORY: &str = "xmss-public-v1";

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
