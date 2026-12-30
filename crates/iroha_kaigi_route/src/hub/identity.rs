//! The hub's signing identity and the grants it issues.
use iroha_crypto::{Algorithm, KeyPair, PrivateKey};
use iroha_data_model::soranet::kaigi_route::{
    KAIGI_ROUTE_GRANT_MAX_MS_V1, KaigiRouteError, KaigiRouteGrantBodyV1, KaigiRouteGrantV1,
    route_public_key,
};
use iroha_fs::{OwnerDirectory, PublishMode};
use std::{fmt, io, path::Path, time::Duration};
use zeroize::Zeroizing;

use super::HubError;
use crate::random;

const KEY_BYTES: usize = 32;
// Hexadecimal digits and one line feed.
const FILE_BYTES: usize = 2 * KEY_BYTES + 1;

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// A hub's Ed25519 identity. It signs grants, and proves the hub to relays' members.
#[derive(Clone)]
pub struct HubIdentity {
    key: PrivateKey,
    public_key: [u8; 32],
}

impl fmt::Debug for HubIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HubIdentity")
            .field("public_key", &hex::encode(self.public_key))
            .finish_non_exhaustive()
    }
}

impl HubIdentity {
    /// Use an existing key.
    ///
    /// # Errors
    /// Rejects any algorithm other than Ed25519.
    pub fn new(key: PrivateKey) -> Result<Self, KaigiRouteError> {
        let public_key = route_public_key(&key)?;
        Ok(Self { key, public_key })
    }

    /// Generate an identity and store it in a new owner-private file.
    ///
    /// The file holds the key as one line of lowercase hexadecimal digits.
    ///
    /// # Errors
    /// Refuses an existing file, an unsafe directory and native I/O errors.
    pub fn create(path: &Path) -> io::Result<Self> {
        let (_, key) = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .map_err(io::Error::other)?
            .into_parts();
        let secret = Zeroizing::new(key.to_bytes().1);
        let mut line = Zeroizing::new(vec![b'\n'; FILE_BYTES]);
        hex::encode_to_slice(secret.as_slice(), &mut line[..2 * KEY_BYTES])
            .map_err(|_| invalid("a hub identity key must have 32 bytes"))?;
        let path = std::path::absolute(path)?;
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        OwnerDirectory::open(parent)?.write_private_atomic(name, &line, PublishMode::CreateNew)?;
        Self::new(key).map_err(io::Error::other)
    }

    /// Load the identity that [`Self::create`] stored.
    ///
    /// # Errors
    /// Refuses a file others can read, any other content and native I/O errors.
    pub fn load(path: &Path) -> io::Result<Self> {
        let line = iroha_fs::read_private(path, FILE_BYTES)?;
        let mut secret = Zeroizing::new([0; KEY_BYTES]);
        let digits = line
            .strip_suffix(b"\n")
            .filter(|digits| !digits.iter().any(u8::is_ascii_uppercase))
            .ok_or_else(|| invalid("a hub identity file holds one line of lowercase digits"))?;
        hex::decode_to_slice(digits, secret.as_mut_slice())
            .map_err(|_| invalid("a hub identity file holds 64 hexadecimal digits"))?;
        let key = PrivateKey::from_bytes(Algorithm::Ed25519, secret.as_slice())
            .map_err(|_| invalid("a hub identity file holds an unusable key"))?;
        Self::new(key).map_err(io::Error::other)
    }

    /// The identity that relays configure and members verify.
    #[must_use]
    pub const fn public_key(&self) -> &[u8; 32] {
        &self.public_key
    }

    pub(crate) const fn key(&self) -> &PrivateKey {
        &self.key
    }

    /// Admit one new channel for `issuer`, with a random channel ID.
    ///
    /// # Errors
    /// Rejects an unusable issuer key, and terms outside the protocol's bounds.
    pub fn grant(
        &self,
        issuer: &[u8; 32],
        terms: GrantTerms,
        now_ms: u64,
    ) -> Result<KaigiRouteGrantV1, HubError> {
        let lifetime = u64::try_from(terms.lifetime.as_millis())
            .ok()
            .filter(|lifetime| (1..=KAIGI_ROUTE_GRANT_MAX_MS_V1).contains(lifetime))
            .ok_or(KaigiRouteError::Window)?;
        let grant = KaigiRouteGrantV1::sign(
            KaigiRouteGrantBodyV1 {
                hub_public_key: self.public_key,
                channel_id: random::digest()?,
                issuer_public_key: *issuer,
                max_sessions: terms.max_sessions,
                max_session_bytes: terms.max_session_bytes,
                valid_after_ms: now_ms,
                expires_at_ms: now_ms
                    .checked_add(lifetime)
                    .ok_or(KaigiRouteError::Window)?,
            },
            &self.key,
        )?;
        Ok(grant)
    }
}

/// What a hub operator admits on one channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrantTerms {
    /// Sessions at one time.
    pub max_sessions: u32,
    /// Largest byte budget of one ticket, both directions together.
    pub max_session_bytes: u64,
    /// Lifetime, from now.
    pub lifetime: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::private_directory;

    const NOW: u64 = 1_800_000_000_000;

    #[test]
    fn an_identity_file_round_trips_and_is_never_replaced() {
        let directory = private_directory();
        let path = directory.path().join("hub.key");
        let created = HubIdentity::create(&path).expect("create");
        let loaded = HubIdentity::load(&path).expect("load");
        assert_eq!(created.public_key(), loaded.public_key());
        assert_eq!(
            HubIdentity::create(&path).expect_err("occupied").kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            HubIdentity::load(&path).expect("unchanged").public_key(),
            created.public_key()
        );
        let secret = hex::encode(created.key().to_bytes().1);
        assert!(!format!("{created:?}").contains(&secret));
    }

    #[cfg(unix)]
    #[test]
    fn an_identity_file_must_be_private_and_canonical() {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = private_directory();
        let path = directory.path().join("hub.key");
        HubIdentity::create(&path).expect("create");
        let mode = std::fs::metadata(&path).expect("metadata").permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);

        let line = std::fs::read_to_string(&path).expect("line");
        for refused in [
            line.trim_end().to_owned(),
            format!("{}\n", "0".repeat(62)),
            format!("{}\n", "A".repeat(64)),
            format!("{}\n", "g".repeat(64)),
        ] {
            std::fs::write(&path, &refused).expect("write");
            HubIdentity::load(&path).expect_err("not one canonical key line");
        }
        std::fs::write(&path, &line).expect("restore");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("mode");
        HubIdentity::load(&path).expect_err("readable by others");
    }

    #[test]
    fn a_grant_admits_one_fresh_channel_within_its_terms() {
        let (_, key) = KeyPair::random_with_algorithm(Algorithm::Ed25519).into_parts();
        let issuer = route_public_key(&key).expect("issuer");
        let hub = HubIdentity::new(key).expect("identity");
        let terms = GrantTerms {
            max_sessions: 3,
            max_session_bytes: 1_000,
            lifetime: Duration::from_secs(60),
        };
        let grant = hub.grant(&issuer, terms, NOW).expect("grant");
        grant.verify(hub.public_key(), NOW).expect("live");
        assert_eq!(grant.body.issuer_public_key, issuer);
        assert_eq!(grant.body.max_sessions, 3);
        assert_eq!(grant.body.expires_at_ms, NOW + 60_000);
        let other = hub.grant(&issuer, terms, NOW).expect("second grant");
        assert_ne!(other.body.channel_id, grant.body.channel_id);

        for (issuer, terms, expected) in [
            (
                issuer,
                GrantTerms {
                    lifetime: Duration::from_micros(10),
                    ..terms
                },
                KaigiRouteError::Window,
            ),
            (
                issuer,
                GrantTerms {
                    lifetime: Duration::from_millis(KAIGI_ROUTE_GRANT_MAX_MS_V1 + 1),
                    ..terms
                },
                KaigiRouteError::Window,
            ),
            (
                issuer,
                GrantTerms {
                    max_sessions: 0,
                    ..terms
                },
                KaigiRouteError::Field("max_sessions"),
            ),
            ([0; 32], terms, KaigiRouteError::Key),
        ] {
            let error = hub.grant(&issuer, terms, NOW).expect_err("refused");
            assert!(
                matches!(&error, HubError::Credential(error) if *error == expected),
                "{error}"
            );
        }
    }
}
