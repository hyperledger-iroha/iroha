//! Export the local observer's public bootstrap profile and its separately protected identity key.
#[path = "makoto_peer/bootstrap.rs"]
pub(crate) mod bootstrap;

use bootstrap::Result;
use iroha_config::parameters::actual::RelayMode;
use iroha_crypto::{Algorithm, soranet::handshake};
use iroha_data_model::NetworkId;
use iroha_p2p::{
    HostProfileSet, RelayRole, network::HandshakeCapabilities, peer::identity_profile_tail,
};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

fn field(out: &mut Vec<u8>, bytes: &[u8], max: usize) -> Result<()> {
    if bytes.is_empty() || bytes.len() > max {
        return Err("public profile field exceeds its wire bounds".into());
    }
    out.extend_from_slice(&u16::try_from(bytes.len())?.to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

// Resolve only the parent. An existing final component, including a symlink, is never followed.
fn destination(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let target = fs::canonicalize(dir)?.join(name);
    match target.symlink_metadata() {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target),
        Err(error) => Err(error),
    }
}

fn export_files(profile: &Path, key: &Path, public: &[u8], secret: &[u8]) -> io::Result<()> {
    let profile = destination(profile)?;
    let key = destination(key)?;
    if profile == key {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // NamedTempFile creates private files and removes unpublished staging files on error.
    let mut public_file =
        NamedTempFile::new_in(profile.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let mut key_file = NamedTempFile::new_in(key.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    public_file.write_all(public)?;
    key_file.write_all(secret)?;
    public_file.as_file().sync_all()?;
    key_file.as_file().sync_all()?;
    key_file.persist_noclobber(key)?;
    public_file.persist_noclobber(profile)?;
    Ok(())
}

// The reference profile keeps the source validator’s release capabilities in the
// expected response. Only the implementation serving the local identity can declare its features.
fn set_observer_features(caps: &mut HandshakeCapabilities) {
    if let Some(consensus) = &mut caps.consensus {
        consensus.config.host_profiles = HostProfileSet::default();
    }
    if let Some(confidential) = &mut caps.confidential {
        confidential.enabled = false;
        confidential.assume_valid = true;
    }
    if let Some(crypto) = &mut caps.crypto {
        crypto.sm_enabled = true;
        crypto.sm_openssl_preview = false;
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    const USAGE: &str = "usage: makoto_peer_profile OBSERVER.toml GENESIS.wire REMOTE_BLS_PUBLIC_KEY PUBLIC_PROFILE NEW_PRIVATE_KEY_FILE";
    let [config, genesis, source, profile, secret]: [String; 5] =
        args.try_into().map_err(|_| USAGE)?;
    let config = bootstrap::load(Path::new(&config))?;
    let genesis = bootstrap::read_genesis(Path::new(&genesis), &config.genesis)?;
    let (source, _, caps) = bootstrap::prepare(&config, &genesis, source.parse()?)?;
    export(
        &config,
        &source,
        caps,
        Path::new(&profile),
        Path::new(&secret),
    )
}

pub(crate) fn export(
    config: &iroha_config::parameters::actual::Root,
    source: &iroha_model_base::peer::Peer,
    caps: HandshakeCapabilities,
    profile: &Path,
    secret: &Path,
) -> Result<()> {
    let net = &config.network;
    let policy = &net.soranet_handshake;
    if policy.descriptor_commit.value() != &handshake::DEFAULT_DESCRIPTOR_COMMIT
        || policy.client_capabilities.value() != &handshake::DEFAULT_CLIENT_CAPABILITIES
        || policy.relay_capabilities.value() != &handshake::DEFAULT_RELAY_CAPABILITIES
        || policy.kem_id != 1
        || policy.sig_id != 1
        || policy.resume_hash.is_some()
        || net.quic_enabled
    {
        return Err("profile requires first-release NK2 ML-KEM-768 over TLS with the standard descriptor and capabilities".into());
    }
    let remote_relay = match net.relay_mode {
        RelayMode::Spoke => RelayRole::Spoke,
        RelayMode::Hub => RelayRole::Hub,
        RelayMode::Disabled | RelayMode::Assist => RelayRole::Disabled,
    };
    let remote_trust = net.trust_gossip && policy.trust_gossip;
    let tail = |c: &HandshakeCapabilities, a, relay, trust| {
        identity_profile_tail(
            a,
            relay,
            c.consensus.as_ref(),
            c.confidential.as_ref(),
            c.crypto.as_ref(),
            trust,
            false,
        )
    };
    let remote_tail = tail(&caps, source.address().clone(), remote_relay, remote_trust);
    let mut local_caps = caps;
    set_observer_features(&mut local_caps);
    let local_addr = net.public_address.value().clone();
    let network = NetworkId::from_genesis_hash(config.genesis.expected_hash);
    let mut out = b"MKP1".to_vec();
    out.extend_from_slice(network.as_bytes());
    for pk in [
        source.id().public_key(),
        config.common.peer.id().public_key(),
    ] {
        let (algorithm, raw) = pk.to_bytes();
        if algorithm != Algorithm::BlsNormal || raw.len() != 48 {
            return Err("BLS-normal node key required".into());
        }
        out.extend_from_slice(raw);
    }
    out.extend_from_slice(&source.address().port().to_be_bytes());
    field(&mut out, source.address().host_str().as_bytes(), 253)?;
    // The direct observer does not act as a relay or publish trust gossip.
    field(
        &mut out,
        &tail(&local_caps, local_addr, RelayRole::Disabled, false),
        2048,
    )?;
    field(&mut out, &remote_tail, 2048)?;
    let pow = &policy.pow;
    for v in [
        pow.puzzle.memory_kib,
        pow.puzzle.time_cost,
        pow.puzzle.lanes,
    ] {
        out.extend_from_slice(&v.get().to_be_bytes());
    }
    out.push(pow.difficulty);
    let ttl = pow.ticket_ttl.min(pow.max_future_skew);
    for seconds in [
        ttl.as_secs(),
        pow.min_ticket_ttl.as_secs(),
        net.idle_timeout.as_secs().max(1),
    ] {
        out.extend_from_slice(&u32::try_from(seconds)?.to_be_bytes());
    }
    let (algorithm, raw) = config.common.key_pair.private_key().to_bytes();
    let raw = Zeroizing::new(raw);
    if algorithm != Algorithm::BlsNormal || raw.len() != 32 {
        return Err("expected dedicated BLS-normal observer private key".into());
    }
    export_files(profile, secret, &out, &raw)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observer_advertises_only_implemented_features() {
        use iroha_p2p::{
            ConfidentialHandshakeCaps, ConsensusConfigCaps, ConsensusHandshakeCaps, ConsensusMode,
            CryptoHandshakeCaps,
        };
        let mut caps = HandshakeCapabilities {
            consensus: Some(ConsensusHandshakeCaps {
                mode: ConsensusMode::Permissioned,
                proto_version: 1,
                consensus_fingerprint: [2; 32],
                config: ConsensusConfigCaps {
                    host_profiles: HostProfileSet::new([[3; 32]]).unwrap(),
                    execution_policy_hash: [7; 32],
                    nexus_policy_digest: [4; 32],
                    native_config_fingerprint: [5; 32],
                },
                required_host_profiles: None,
            }),
            confidential: Some(ConfidentialHandshakeCaps {
                enabled: true,
                assume_valid: false,
                verifier_backend: "pipa-r/pasta".into(),
                features: None,
            }),
            crypto: Some(CryptoHandshakeCaps {
                sm_enabled: true,
                sm_openssl_preview: true,
                require_sm_handshake_match: true,
                require_sm_openssl_preview_match: true,
            }),
        };
        set_observer_features(&mut caps);
        let consensus = caps.consensus.unwrap();
        assert!(consensus.config.host_profiles.as_slice().is_empty());
        assert_eq!(consensus.consensus_fingerprint, [2; 32]);
        assert_eq!(consensus.config.execution_policy_hash, [7; 32]);
        let confidential = caps.confidential.unwrap();
        assert!(!confidential.enabled && confidential.assume_valid);
        let crypto = caps.crypto.unwrap();
        assert!(crypto.sm_enabled && !crypto.sm_openssl_preview);
        assert!(crypto.require_sm_handshake_match && crypto.require_sm_openssl_preview_match);
    }

    #[test]
    fn profile_fields_reject_empty_or_excess_input_before_writing() {
        let mut output = vec![0xff];
        assert!(field(&mut output, &[], 1).is_err());
        assert!(field(&mut output, &[1, 2], 1).is_err());
        assert_eq!(output, [0xff]);
        field(&mut output, &[1, 2], 2).unwrap();
        assert_eq!(output, [0xff, 0, 2, 1, 2]);
    }

    #[test]
    fn export_publishes_complete_new_files_and_preserves_existing_ones() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("profile");
        let key = temp.path().join("key");
        assert!(export_files(&profile, &profile, b"profile", b"secret").is_err());
        assert!(!profile.exists());
        fs::write(&key, b"existing").unwrap();
        assert!(export_files(&profile, &key, b"profile", b"secret").is_err());
        assert!(!profile.exists());
        assert_eq!(fs::read(&key).unwrap(), b"existing");
        let new_key = temp.path().join("observer");
        export_files(&profile, &new_key, b"profile", b"secret").unwrap();
        assert_eq!(fs::read(&profile).unwrap(), b"profile");
        assert_eq!(fs::read(&new_key).unwrap(), b"secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                new_key.metadata().unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
