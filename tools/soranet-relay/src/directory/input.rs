//! Bounded JSON inputs of the publication ceremonies.
use crate::config::{read_bounded_direct_regular_file, read_bounded_private_regular_file};
use iroha_crypto::soranet::certificate::CertificateError;
use norito::{DecodeLimits, json};
use sorafs_orchestrator::soranet::DirectoryError;
use soranet_pq::MlDsaError;
use std::{
    io,
    path::{Path, PathBuf},
};
use thiserror::Error;

/// A full 64-relay input with every endpoint stays well below this.
const MAX_BYTES: usize = 1024 * 1024;
const LIMITS: DecodeLimits = DecodeLimits::new(64, 4096, 16 * 1024, 4 * MAX_BYTES, 8);

/// Failure of an issuing or publication ceremony. No artifact was written.
#[derive(Debug, Error)]
pub enum PublishError {
    /// An input file is missing, unsafe or too large.
    #[error("cannot read `{path}`: {source}")]
    Read {
        /// File named by the operator.
        path: PathBuf,
        /// Failure of the bounded read.
        source: io::Error,
    },
    /// An input is not the documented JSON.
    #[error("cannot parse `{path}`: {reason}")]
    Parse {
        /// File named by the operator.
        path: PathBuf,
        /// First problem found.
        reason: String,
    },
    /// An input names an unusable value.
    #[error("{0}")]
    Input(String),
    /// Key generation or validation failed.
    #[error("ML-DSA-65 key material is unusable: {0}")]
    Key(#[from] MlDsaError),
    /// A certificate breaks an SRCv2 rule.
    #[error("certificate for relay `{name}`: {source}")]
    Certificate {
        /// Relay label from the ceremony input.
        name: String,
        /// Violated rule.
        source: CertificateError,
    },
    /// Clients would refuse this publication.
    #[error("clients would refuse this directory: {0}")]
    Directory(#[from] DirectoryError),
}

pub(super) fn invalid(reason: impl Into<String>) -> PublishError {
    PublishError::Input(reason.into())
}

pub(super) fn read(path: &Path, maximum: usize) -> Result<Vec<u8>, PublishError> {
    read_bounded_direct_regular_file(path, maximum, "directory ceremony input").map_err(|source| {
        PublishError::Read {
            path: path.to_path_buf(),
            source,
        }
    })
}

/// Read JSON that anyone may see.
pub(super) fn read_json<T: json::JsonDeserialize>(path: &Path) -> Result<T, PublishError> {
    let bytes = read(path, MAX_BYTES)?;
    let parse = |reason: String| PublishError::Parse {
        path: path.to_path_buf(),
        reason,
    };
    let limits = json::JsonPreflightLimits::from_decode_limits(MAX_BYTES, LIMITS);
    json::preflight_slice(&bytes, limits).map_err(|error| parse(error.to_string()))?;
    norito::with_decode_limits_scope(LIMITS, || json::from_slice(&bytes))
        .map_err(|error| parse(error.to_string()))
}

/// Read one lowercase hexadecimal secret from an owner-private file.
///
/// A relative path starts at the working directory, like every other path of the ceremony.
pub(super) fn read_secret(path: &Path) -> Result<zeroize::Zeroizing<Vec<u8>>, PublishError> {
    let bytes = std::path::absolute(path)
        .and_then(|path| read_bounded_private_regular_file(&path, 16 * 1024, "issuer key"))
        .map_err(|source| PublishError::Read {
            path: path.to_path_buf(),
            source,
        })?;
    let mut decoded = zeroize::Zeroizing::new(vec![0; bytes.trim_ascii().len() / 2]);
    hex::decode_to_slice(bytes.trim_ascii(), &mut decoded).map_err(|_| PublishError::Parse {
        path: path.to_path_buf(),
        reason: "expected one line of hexadecimal".to_owned(),
    })?;
    Ok(decoded)
}

/// Decode a fixed-size public value. The label never carries secret text.
pub(super) fn hex_array<const N: usize>(value: &str, label: &str) -> Result<[u8; N], PublishError> {
    let mut bytes = [0; N];
    hex::decode_to_slice(value, &mut bytes)
        .map_err(|_| invalid(format!("{label} must be {N} bytes of hexadecimal")))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_are_bounded_and_secrets_stay_out_of_errors() {
        let tmp = crate::tests::private_test_tempdir_in(std::env::temp_dir());
        let root = tmp.path().canonicalize().unwrap();
        let path = root.join("input.json");
        std::fs::write(&path, br#"{"a":[1,2]}"#).unwrap();
        assert!(read_json::<json::Value>(&path).is_ok());
        std::fs::write(&path, br#"{"a":[1,2]"#).unwrap();
        assert!(matches!(
            read_json::<json::Value>(&path),
            Err(PublishError::Parse { .. })
        ));
        std::fs::write(&path, vec![b' '; MAX_BYTES + 1]).unwrap();
        assert!(matches!(
            read_json::<json::Value>(&path),
            Err(PublishError::Read { .. })
        ));
        assert_eq!(hex_array::<2>("0aff", "x").unwrap(), [10, 255]);
        assert!(hex_array::<2>("0a", "x").is_err() && hex_array::<2>("0azz", "x").is_err());

        let secret = root.join("secret.hex");
        iroha_fs::PrivateDirectory::open(&root)
            .unwrap()
            .write_atomic("secret.hex", b"0102zz\n", iroha_fs::PublishMode::CreateNew)
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(read_secret(&secret).is_err(), "readable by others");
            std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let error = read_secret(&secret).unwrap_err();
        assert!(matches!(&error, PublishError::Parse { .. }));
        assert!(!error.to_string().contains("0102"));
        std::fs::write(&secret, "0102\n").unwrap();
        assert_eq!(read_secret(&secret).unwrap()[..], [1, 2]);
    }
}
