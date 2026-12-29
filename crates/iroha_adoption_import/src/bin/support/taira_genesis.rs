//! Read and authenticate the original Taira genesis proof supplied by the operator.

use std::path::Path;

use iroha_crypto::Hash;
use iroha_data_model::sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaOriginV1};
use sha2::{Digest, Sha256};

use super::Result;

const NAME: &str = "1.norito";
const LEN: usize = 116_072;
const SHA256: &str = "b352b7478c8e120052c29d78802dd61ffbf557cece93ff4421cc05cd31a422a0";
pub(super) const ORIGIN: &str = "4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91";

/// Pin the entire file before decoding any operator-supplied bytes.
pub(super) fn read(proof_dir: &Path) -> Result<TairaOriginV1> {
    if proof_dir.as_os_str().is_empty() {
        return Err("expected a nonempty PROOF_DIR".into());
    }
    let bytes = iroha_fs::read_regular(proof_dir.join(NAME), LEN)?;
    if bytes.len() != LEN || hex::encode(Sha256::digest(bytes.as_slice())) != SHA256 {
        return Err("wrong Taira genesis proof length or SHA-256".into());
    }
    authenticate(&bytes)
}

fn authenticate(bytes: &[u8]) -> Result<TairaOriginV1> {
    let proof: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))?;
    if norito::encode_canonical(&proof)? != bytes {
        return Err("noncanonical Taira genesis proof".into());
    }
    let origin = TairaOriginV1::authenticate(&proof)?;
    if hex::encode(<[u8; 32]>::from(Hash::from(proof.block_header.hash()))) != ORIGIN
        || origin.validators().len() != 4
    {
        return Err("wrong Taira genesis or validator count".into());
    }
    Ok(origin)
}

#[cfg(test)]
pub(super) fn archive() -> std::path::PathBuf {
    std::env::var_os("TAIRA_MIGRATION_INPUT_DIR")
        .filter(|dir| !dir.is_empty())
        .expect("set TAIRA_MIGRATION_INPUT_DIR to the authenticated archive")
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rejects_missing_nonregular_and_inexact_genesis() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let file = root.join(NAME);
        assert!(read(Path::new("")).is_err());
        assert!(read(&root).is_err());
        fs::create_dir(&file).unwrap();
        assert!(read(&root).is_err());
        fs::remove_dir(&file).unwrap();
        for size in [LEN - 1, LEN] {
            fs::write(&file, vec![0; size]).unwrap();
            assert_eq!(
                read(&root).unwrap_err().to_string(),
                "wrong Taira genesis proof length or SHA-256"
            );
        }
        fs::write(&file, vec![0; LEN + 1]).unwrap();
        assert!(read(&root).unwrap_err().is::<std::io::Error>());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlink_in_place_of_genesis() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let target = root.join("other");
        fs::write(&target, vec![0; LEN]).unwrap();
        std::os::unix::fs::symlink(&target, root.join(NAME)).unwrap();
        assert!(read(&root).unwrap_err().is::<std::io::Error>());
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn refuses_corrupt_genesis_during_authentication() {
        let mut corrupted = iroha_fs::read_regular(archive().join(NAME), LEN).unwrap();
        assert_eq!(corrupted.len(), LEN);
        assert_eq!(hex::encode(Sha256::digest(corrupted.as_slice())), SHA256);
        assert!(authenticate(&corrupted).is_ok());
        corrupted[100] ^= 1;
        assert!(authenticate(&corrupted).is_err());
    }
}
