//! Relay identities, issuer keys and the certificates of one publication.
use super::{
    BundleConfig, DirectoryBuildConfig, IssuerConfig, IssuerKeys,
    input::{PublishError, hex_array, invalid, read, read_json, read_secret},
};
use blake3::Hasher;
use ed25519_dalek::SigningKey;
use iroha_crypto::soranet::{
    certificate::{
        CapabilityToggle, PRIVATE_READ_ENDPOINT_TAG, RelayCapabilityFlagsV1, RelayCertificateV2,
        RelayEndpointV2, RelayRolesV2, leaf_certificate_spki_sha256,
    },
    directory::{GUARD_DIRECTORY_MAX_RELAYS_V1, compute_issuer_fingerprint},
    handshake::HandshakeSuite,
};
use norito::derive::{JsonDeserialize, JsonSerialize};
use rand::{CryptoRng, Rng};
use rustls::pki_types::{CertificateDer, pem::PemObject as _};
use soranet_pq::{MlDsaSuite, generate_mldsa_keypair_from_os};
use std::{
    collections::HashSet,
    fmt::Write as _,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const TLS_CHAIN_MAX_BYTES: usize = 1024 * 1024;
const ROLES: [&str; 3] = ["entry", "middle", "exit"];
const CAPABILITIES: [&str; 4] = ["blinded-cid", "pow-ticket", "norito-stream", "kaigi-bridge"];

/// Public half of a relay identity, which its operator sends to the issuer.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct RelayIdentityRecord {
    /// Ed25519 identity key. It is also the relay identifier.
    pub ed25519_hex: String,
    /// ML-DSA-65 identity key.
    pub mldsa65_hex: String,
    /// Commitment to both keys, for `handshake.descriptor_commit_hex`.
    pub descriptor_commit_hex: String,
}

/// A new relay identity.
pub struct RelayIdentity {
    /// Private `RelayDescriptorManifestV1` JSON.
    pub manifest: Zeroizing<String>,
    /// Public half.
    pub record: RelayIdentityRecord,
}
impl RelayIdentity {
    /// Generate both identity keys.
    ///
    /// # Errors
    /// Reports unavailable system randomness and refused key material.
    pub fn generate<R: Rng + CryptoRng>(rng: &mut R) -> Result<Self, PublishError> {
        let seed = random_seed(rng)?;
        let ed25519 = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
        let mldsa = generate_mldsa_keypair_from_os(MlDsaSuite::MlDsa65)?;
        let secrets = [&seed[..], mldsa.secret_key()].map(|key| Zeroizing::new(hex::encode(key)));
        // Reserved in full, so that growth leaves no copy of a secret behind.
        let mut manifest = Zeroizing::new(String::with_capacity(16 * 1024));
        write!(
            manifest,
            r#"{{"version":1,"identity":{{"ed25519_private_key_hex":"{}","mldsa65_private_key_hex":"{}"}}}}"#,
            *secrets[0], *secrets[1],
        )
        .map_err(|_| invalid("cannot format the descriptor manifest"))?;
        let mut commitment = Hasher::new();
        commitment.update(b"soranet.relay.descriptor.v1");
        commitment.update(&ed25519);
        commitment.update(mldsa.public_key());
        Ok(Self {
            manifest,
            record: RelayIdentityRecord {
                ed25519_hex: hex::encode(ed25519),
                mldsa65_hex: hex::encode(mldsa.public_key()),
                descriptor_commit_hex: commitment.finalize().to_hex().to_string(),
            },
        })
    }
}

fn random_seed<R: Rng + CryptoRng>(rng: &mut R) -> Result<Zeroizing<[u8; 32]>, PublishError> {
    let mut seed = Zeroizing::new([0; 32]);
    rng.fill_bytes(&mut *seed);
    if *seed == [0; 32] {
        return Err(invalid("the random source returned an all-zero seed"));
    }
    Ok(seed)
}

impl IssuerKeys {
    /// Generate a directory issuer.
    ///
    /// # Errors
    /// Reports unavailable system randomness and refused key material.
    pub fn generate<R: Rng + CryptoRng>(rng: &mut R) -> Result<Self, PublishError> {
        let seed = random_seed(rng)?;
        let mldsa = generate_mldsa_keypair_from_os(MlDsaSuite::MlDsa65)?;
        Self::from_secrets(&seed, mldsa.secret_key())
    }

    /// Load the keys that `issuer-keys` or `rotate` wrote to `directory`.
    ///
    /// # Errors
    /// Refuses files that others can read, and malformed keys.
    pub fn load(directory: &Path) -> Result<Self, PublishError> {
        let ed25519 = read_secret(&directory.join("issuer_ed25519_secret.hex"))?;
        let mldsa = read_secret(&directory.join("issuer_mldsa_secret.hex"))?;
        let seed = Zeroizing::new(
            <[u8; 32]>::try_from(&ed25519[..])
                .map_err(|_| invalid("the Ed25519 issuer key must be 32 bytes"))?,
        );
        Self::from_secrets(&seed, &mldsa)
    }

    fn from_secrets(seed: &[u8; 32], mldsa_secret: &[u8]) -> Result<Self, PublishError> {
        let mldsa_public = MlDsaSuite::MlDsa65.public_key_from_secret_key(mldsa_secret)?;
        let ed25519_public = SigningKey::from_bytes(seed).verifying_key().to_bytes();
        let fingerprint = compute_issuer_fingerprint(&ed25519_public, &mldsa_public)
            .map_err(|error| invalid(format!("unusable issuer key: {error}")))?;
        Ok(Self {
            ed25519_secret: *seed,
            ed25519_public,
            mldsa_public,
            mldsa_secret: mldsa_secret.to_vec(),
            fingerprint,
        })
    }
}

/// Input of `issue`. Paths are relative to this file.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct IssueConfig {
    /// Lifetime of every certificate and of the snapshot, in seconds.
    pub valid_for_secs: u32,
    /// Every relay of the publication.
    pub relays: Vec<RelayRequest>,
}

/// One relay to certify.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct RelayRequest {
    /// Local label and stem of the certificate file.
    pub name: String,
    /// [`RelayIdentityRecord`] from the relay operator.
    pub identity: PathBuf,
    /// Any of `entry`, `middle` and `exit`.
    pub roles: Vec<String>,
    /// Relative weight for guard selection.
    pub guard_weight: u32,
    /// Sustained bandwidth in bytes per second.
    pub bandwidth_bytes_per_sec: u64,
    /// Relative weight from the operator's record.
    pub reputation_weight: u32,
    /// Any of `blinded-cid`, `pow-ticket`, `norito-stream` and `kaigi-bridge`.
    #[norito(default)]
    pub capabilities: Vec<String>,
    /// Public QUIC endpoints.
    pub endpoints: Vec<EndpointRequest>,
}

/// One endpoint to certify.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct EndpointRequest {
    /// For example `/ip4/93.184.216.34/udp/443/quic`. Only an endpoint without the tag
    /// `private-read` may have a DNS name.
    pub quic_multiaddr: String,
    /// DNS name in the TLS certificate.
    pub tls_server_name: String,
    /// PEM chain, leaf first. The certificate pins the key of the leaf.
    pub tls_certificate: PathBuf,
    /// Lower numbers are preferred.
    #[norito(default)]
    pub priority: u8,
    /// Services of this endpoint, for example `private-read` or `vpn`.
    pub tags: Vec<String>,
}

/// Certificates of one ceremony with the matching `build` input.
#[derive(Debug)]
pub struct IssuedDirectory {
    /// File name and encoded SRCv2 bundle of each relay.
    pub certificates: Vec<(String, Vec<u8>)>,
    /// Input of `build`, relative to the directory that holds the certificates.
    pub build: DirectoryBuildConfig,
}

/// Issue every certificate of a publication dated `at_unix`.
///
/// # Errors
/// Refuses unreadable input and values that break an SRCv2 rule.
pub fn issue(
    config: &Path,
    keys: &IssuerKeys,
    at_unix: i64,
) -> Result<IssuedDirectory, PublishError> {
    let base = config.parent().unwrap_or_else(|| Path::new("."));
    let config: IssueConfig = read_json(config)?;
    let valid_until = at_unix
        .checked_add(i64::from(config.valid_for_secs))
        .filter(|end| at_unix >= 0 && *end > at_unix)
        .ok_or_else(|| invalid("valid_for_secs must be positive"))?;
    if config.relays.is_empty() || config.relays.len() > GUARD_DIRECTORY_MAX_RELAYS_V1 {
        return Err(invalid(format!(
            "a directory holds 1 to {GUARD_DIRECTORY_MAX_RELAYS_V1} relays"
        )));
    }
    let mut names = HashSet::new();
    let mut certificates = Vec::with_capacity(config.relays.len());
    for relay in &config.relays {
        if !is_label(&relay.name) || !names.insert(relay.name.as_str()) {
            return Err(invalid(
                "relay names must be unique and use lowercase letters, digits and hyphens",
            ));
        }
        certificates.push(certificate(relay, base, at_unix, valid_until)?);
    }
    let directory_hash = directory_hash(at_unix, &certificates);
    let signer = SigningKey::from_bytes(&keys.ed25519_secret);
    let mut issued = Vec::with_capacity(certificates.len());
    for (relay, mut certificate) in config.relays.iter().zip(certificates) {
        certificate.directory_hash = directory_hash;
        certificate.issuer_fingerprint = keys.fingerprint;
        let bytes = certificate
            .issue(&signer, &keys.mldsa_secret)
            .and_then(|bundle| bundle.try_to_cbor())
            .map_err(|source| PublishError::Certificate {
                name: relay.name.clone(),
                source,
            })?;
        issued.push((format!("{}.src.cbor", relay.name), bytes));
    }
    Ok(IssuedDirectory {
        build: DirectoryBuildConfig {
            directory_hash_hex: Some(hex::encode(directory_hash)),
            published_at_unix: Some(at_unix),
            valid_after_unix: Some(at_unix),
            valid_until_unix: Some(valid_until),
            issuers: vec![IssuerConfig {
                label: None,
                ed25519_hex: hex::encode(keys.ed25519_public),
                mldsa_hex: hex::encode(&keys.mldsa_public),
            }],
            bundles: issued
                .iter()
                .map(|(name, _)| BundleConfig { path: name.into() })
                .collect(),
            guard_pinning_proofs_dir: None,
            guard_pinning_proofs: Vec::new(),
        },
        certificates: issued,
    })
}

/// Whether a value is safe as a file stem and has only one spelling.
pub(super) fn is_label(value: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    (1..=64).contains(&value.len()) && !value.starts_with('-') && value.bytes().all(allowed)
}

// Every certificate of a ceremony names the same publication, so that a
// certificate from another one cannot enter its snapshot.
fn directory_hash(at_unix: i64, certificates: &[RelayCertificateV2]) -> [u8; 32] {
    let mut relays: Vec<_> = certificates.iter().map(|cert| cert.relay_id).collect();
    relays.sort_unstable();
    let mut hash = Hasher::new();
    hash.update(b"soranet.directory.ceremony.v1");
    hash.update(&at_unix.to_be_bytes());
    for relay in relays {
        hash.update(&relay);
    }
    hash.finalize().into()
}

// Which of the known names a list contains. Any other name is an error.
fn select<const N: usize>(
    list: &[String],
    known: [&str; N],
    what: &str,
) -> Result<[bool; N], PublishError> {
    if let Some(name) = list.iter().find(|name| !known.contains(&name.as_str())) {
        return Err(invalid(format!("unknown {what} `{name}`")));
    }
    Ok(known.map(|name| list.iter().any(|entry| entry == name)))
}

fn certificate(
    relay: &RelayRequest,
    base: &Path,
    at_unix: i64,
    valid_until: i64,
) -> Result<RelayCertificateV2, PublishError> {
    let identity: RelayIdentityRecord = read_json(&base.join(&relay.identity))?;
    let relay_id = hex_array(&identity.ed25519_hex, "relay Ed25519 key")?;
    let [entry, middle, exit] = select(&relay.roles, ROLES, "role")?;
    let [blinded_cid, pow_ticket, norito_stream, kaigi_bridge] =
        select(&relay.capabilities, CAPABILITIES, "capability")?.map(|enabled| {
            if enabled {
                CapabilityToggle::Enabled
            } else {
                CapabilityToggle::Disabled
            }
        });
    let endpoints = relay
        .endpoints
        .iter()
        .map(|endpoint| {
            let mut tags = endpoint.tags.clone();
            tags.sort_unstable();
            if tags.iter().any(|tag| tag == PRIVATE_READ_ENDPOINT_TAG)
                && endpoint.quic_multiaddr.starts_with("/dns")
            {
                return Err(invalid(format!(
                    "the private-read endpoint of `{}` needs an IP address: with a name, resolvers see each circuit",
                    relay.name
                )));
            }
            Ok(RelayEndpointV2 {
                quic_multiaddr: endpoint.quic_multiaddr.clone(),
                tls_server_name: endpoint.tls_server_name.clone(),
                tls_spki_sha256: leaf_pin(&base.join(&endpoint.tls_certificate))?,
                priority: endpoint.priority,
                tags,
            })
        })
        .collect::<Result<_, PublishError>>()?;
    Ok(RelayCertificateV2 {
        relay_id,
        identity_ed25519: relay_id,
        identity_mldsa65: hex::decode(&identity.mldsa65_hex)
            .map_err(|_| invalid("relay ML-DSA-65 key must be hexadecimal"))?,
        descriptor_commit: hex_array(&identity.descriptor_commit_hex, "descriptor commitment")?,
        roles: RelayRolesV2 {
            entry,
            middle,
            exit,
        },
        guard_weight: relay.guard_weight,
        bandwidth_bytes_per_sec: relay.bandwidth_bytes_per_sec,
        reputation_weight: relay.reputation_weight,
        endpoints,
        capability_flags: RelayCapabilityFlagsV1::new(
            blinded_cid,
            pow_ticket,
            norito_stream,
            kaigi_bridge,
        ),
        handshake_suites: vec![
            HandshakeSuite::Nk3PqForwardSecure,
            HandshakeSuite::Nk2Hybrid,
        ],
        published_at: at_unix,
        valid_after: at_unix,
        valid_until,
        directory_hash: [0; 32],
        issuer_fingerprint: [0; 32],
    })
}

fn leaf_pin(path: &Path) -> Result<[u8; 32], PublishError> {
    let parse = |reason: String| PublishError::Parse {
        path: path.to_path_buf(),
        reason,
    };
    let bytes = read(path, TLS_CHAIN_MAX_BYTES)?;
    let leaf = CertificateDer::pem_slice_iter(&bytes)
        .next()
        .ok_or_else(|| parse("no PEM certificate".to_owned()))?
        .map_err(|error| parse(error.to_string()))?;
    leaf_certificate_spki_sha256(&leaf).map_err(|error| parse(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directory::{
        build_snapshot_from_config,
        fixtures::{Ceremony, write_json},
    };
    use iroha_crypto::soranet::certificate::RelayCertificateBundleV2;
    use rand::{SeedableRng as _, rngs::StdRng};

    #[test]
    fn issued_certificates_build_into_one_snapshot() {
        let ceremony = Ceremony::new();
        let path = ceremony.root.join("relays.json");
        write_json(&path, &ceremony.issue);
        let issued = issue(&path, &ceremony.keys, 1_000).unwrap();
        let first = RelayCertificateBundleV2::from_cbor(&issued.certificates[0].1).unwrap();
        let first = first.certificate;
        assert!(first.roles.entry && first.roles.middle && !first.roles.exit);
        assert!(first.capability_flags.supports_kaigi_bridge());
        assert!(!first.capability_flags.supports_norito_stream());
        assert_eq!(first.endpoints[0].tags, ["private-read", "vpn"]);
        assert_eq!((first.valid_after, first.valid_until), (1_000, 4_600));

        ceremony.build(1_000);
        let build = ceremony.root.join("build.json");
        let bundle = build_snapshot_from_config(&build).unwrap();
        assert_eq!(bundle.snapshot.published_at_unix, 1_000);
        assert_eq!(bundle.snapshot.relays.len(), 3);

        // A certificate from another ceremony names another publication.
        let (name, bytes) = &issue(&path, &ceremony.keys, 1_001).unwrap().certificates[0];
        std::fs::write(ceremony.root.join(name), bytes).unwrap();
        assert!(build_snapshot_from_config(&build).is_err());
    }

    #[test]
    fn unusable_requests_are_refused() {
        let ceremony = Ceremony::new();
        let path = ceremony.root.join("relays.json");
        write_json(&path, &ceremony.issue);
        assert!(issue(&path, &ceremony.keys, 0).is_ok());
        assert!(issue(&path, &ceremony.keys, -1).is_err());
        let refuse = |change: fn(&mut IssueConfig)| {
            let mut config = ceremony.issue.clone();
            change(&mut config);
            write_json(&path, &config);
            assert!(issue(&path, &ceremony.keys, 0).is_err());
        };
        refuse(|config| config.valid_for_secs = 0);
        refuse(|config| config.relays.clear());
        refuse(|config| config.relays[1].name = config.relays[0].name.clone());
        refuse(|config| config.relays[0].name = "../alpha".to_owned());
        refuse(|config| config.relays[0].roles[0] = "guard".to_owned());
        refuse(|config| config.relays[0].capabilities[0] = "kaigi".to_owned());
        refuse(|config| config.relays[0].endpoints[0].quic_multiaddr = "alpha:443".to_owned());
        for family in ["dns", "dns4", "dns6"] {
            let mut config = ceremony.issue.clone();
            let endpoint = &mut config.relays[0].endpoints[0];
            endpoint.quic_multiaddr = format!("/{family}/alpha.example/udp/443/quic");
            write_json(&path, &config);
            let error = issue(&path, &ceremony.keys, 0).unwrap_err().to_string();
            assert!(error.contains("needs an IP address"), "{error}");
            // Other services may use a name.
            config.relays[0].endpoints[0].tags = vec!["vpn".to_owned()];
            write_json(&path, &config);
            issue(&path, &ceremony.keys, 0).unwrap();
        }
        refuse(|config| config.relays[0].endpoints[0].tls_certificate = "relays.json".into());
        refuse(|config| config.relays[0].identity = "missing.json".into());
    }

    #[test]
    fn a_relay_identity_opens_as_its_own_manifest() {
        let identity = RelayIdentity::generate(&mut StdRng::seed_from_u64(9)).unwrap();
        let value: norito::json::Value = norito::json::from_str(&identity.manifest).unwrap();
        let keys = value.as_object().unwrap()["identity"].as_object().unwrap();
        let secret = |name: &str| hex::decode(keys[name].as_str().unwrap()).unwrap();
        let seed = secret("ed25519_private_key_hex").try_into().unwrap();
        let mldsa = MlDsaSuite::MlDsa65
            .public_key_from_secret_key(&secret("mldsa65_private_key_hex"))
            .unwrap();
        let record = &identity.record;
        assert_eq!(
            record.ed25519_hex,
            hex::encode(SigningKey::from_bytes(&seed).verifying_key())
        );
        assert_eq!(record.mldsa65_hex, hex::encode(mldsa));
        assert_eq!(record.descriptor_commit_hex.len(), 64);
        assert!(identity.manifest.len() < 16 * 1024, "the buffer grew");
    }
}
