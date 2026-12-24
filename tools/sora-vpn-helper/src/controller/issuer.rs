//! Public key of the authority that issues helper tickets.

use std::path::Path;

use iroha_crypto::{Algorithm, PublicKey};

use crate::controller::{
    error::{ControllerError, refused},
    files::{check_directory, read_private_file},
    hex_text::parse_hex,
};

/// The only trust anchor. Neither the caller nor the environment can select another one.
pub(crate) const ISSUER_KEY_PATH: &str =
    "/etc/sora-vpn-controller/helper-ticket-issuer-public-key.hex";
const LABEL: &str = "helper-ticket issuer public key";
const KEY_BYTES: usize = 32;

/// Ed25519 public key with its only text form, 64 lowercase hexadecimal characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IssuerKey {
    key: PublicKey,
    text: String,
}

impl IssuerKey {
    /// Load the key from a file that only the user of this process can change.
    pub(crate) fn load(path: &Path) -> Result<Self, ControllerError> {
        if let Some(directory) = path.parent() {
            check_directory(directory)?;
        }
        // The content may have no line end, and one more byte shows that it has one.
        let Some(text) = read_private_file(path, 2 * KEY_BYTES + 1, LABEL)? else {
            return refused(format!("the {LABEL} {} is missing", path.display()));
        };
        let parsed = std::str::from_utf8(&text).ok().and_then(Self::parse);
        match parsed {
            Some(key) => Ok(key),
            None => refused(format!(
                "the {LABEL} {} must be an Ed25519 key in {} lowercase hexadecimal characters \
                 without a line end",
                path.display(),
                2 * KEY_BYTES
            )),
        }
    }

    /// Parse the text form.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let bytes: [u8; KEY_BYTES] = parse_hex(text, LABEL).ok()?;
        Some(Self {
            key: PublicKey::from_bytes(Algorithm::Ed25519, &bytes).ok()?,
            text: text.to_owned(),
        })
    }

    pub(crate) const fn key(&self) -> &PublicKey {
        &self.key
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _};

    use super::*;
    use crate::controller::{files::write_private_file, test_dir::TestDir, test_policy};

    #[test]
    fn the_trust_anchor_must_be_private_and_canonical() {
        let dir = TestDir::new();
        let path = dir.path().join("issuer.hex");
        assert!(IssuerKey::load(&path).is_err(), "missing");

        let text = test_policy::issuer().text().to_owned();
        write_private_file(&path, text.as_bytes(), LABEL).expect("write");
        let key = IssuerKey::load(&path).expect("key");
        assert_eq!(key, test_policy::issuer());
        assert_eq!(IssuerKey::parse(key.text()).as_ref(), Some(&key));

        for wrong in [
            format!("{text}\n"),
            format!("0x{text}"),
            text.to_uppercase(),
            text[2..].to_owned(),
            // No point on the curve has this encoding.
            format!("02{}", "00".repeat(31)),
            String::new(),
        ] {
            write_private_file(&path, wrong.as_bytes(), LABEL).expect("write");
            assert!(IssuerKey::load(&path).is_err(), "{wrong:?}");
        }

        write_private_file(&path, text.as_bytes(), LABEL).expect("write");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("mode");
        assert!(IssuerKey::load(&path).is_err(), "readable by others");
    }
}
