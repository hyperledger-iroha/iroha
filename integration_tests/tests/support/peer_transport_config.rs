//! Effective run configuration and native release capabilities for test-network transport peers.
use std::path::Path;

use eyre::{Result, ensure, eyre};
use iroha::data_model::{
    block::consensus::ConsensusMode, parameter::system::SumeragiConsensusMode,
};
use iroha_config::{
    base::read::ConfigReader,
    parameters::{actual, user},
};
use iroha_core::{
    governance::manifest::LaneManifestRegistry,
    sumeragi::node::{PROTOCOL_VERSION, consensus_configuration_fingerprint, root_instance},
};
use iroha_p2p::network::HandshakeCapabilities;
use iroha_test_network::NetworkPeer;

/// Parse the effective configuration the stopped process itself booted from.
pub(super) fn stopped_process_config(peer: &NetworkPeer) -> Result<actual::Root> {
    let log = peer
        .latest_stdout_log_path()
        .ok_or_else(|| eyre!("stopped transport process retained no boot log"))?;
    let name = log
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_suffix("-stdout.log"))
        .ok_or_else(|| eyre!("transport process boot log has no run identity"))?;
    let path = log.with_file_name(format!("{name}-config.toml"));
    ensure!(
        path.is_file(),
        "transport process retained no effective configuration at {}",
        path.display()
    );
    let mut config = ConfigReader::new()
        .without_env()
        .read_toml_with_extends(&path)
        .map_err(|_| {
            eyre!(
                "could not read the transport process configuration at {}",
                path.display()
            )
        })?
        .read_and_complete::<user::Root>()
        .map_err(|_| {
            eyre!(
                "incomplete transport process configuration at {}",
                path.display()
            )
        })?
        .parse()
        .map_err(|_| {
            eyre!(
                "invalid transport process configuration at {}",
                path.display()
            )
        })?;
    let working_dir = log
        .parent()
        .ok_or_else(|| eyre!("missing peer directory"))?;
    resolve_replay_store(&mut config.network.soranet_handshake, working_dir)?;
    Ok(config)
}

// The daemon starts in its peer directory. Its replacement transport must open
// the same ticket ledger when the harness has a different working directory.
fn resolve_replay_store(
    handshake: &mut actual::SoranetHandshake,
    working_dir: &Path,
) -> Result<()> {
    let store = &mut handshake.pow.revocation_store_path;
    let configured = Path::new(store.as_ref());
    if configured.is_relative() {
        let resolved = std::path::absolute(working_dir.join(configured))?;
        *store = resolved
            .to_str()
            .ok_or_else(|| eyre!("peer replay ledger path is not UTF-8"))?
            .to_owned()
            .into();
    }
    Ok(())
}

#[test]
fn replacement_transport_keeps_the_stopped_peers_replay_ledger() -> Result<()> {
    let mut handshake = actual::SoranetHandshake::default();
    let configured = handshake.pow.revocation_store_path.clone();
    let root = std::env::temp_dir();
    let first = root.join("rs16-first-peer");
    let second = root.join("rs16-second-peer");
    resolve_replay_store(&mut handshake, &first)?;
    let ledger = Path::new(handshake.pow.revocation_store_path.as_ref()).to_owned();
    assert_eq!(ledger, first.join(configured.as_ref()));
    // An explicitly absolute ledger retains its identity.
    resolve_replay_store(&mut handshake, &second)?;
    assert_eq!(
        Path::new(handshake.pow.revocation_store_path.as_ref()),
        ledger
    );
    // The same relative spelling on the next peer belongs to that peer.
    handshake.pow.revocation_store_path = configured.clone();
    resolve_replay_store(&mut handshake, &second)?;
    assert_eq!(
        Path::new(handshake.pow.revocation_store_path.as_ref()),
        second.join(configured.as_ref())
    );
    Ok(())
}

#[test]
fn replacement_transport_advertises_the_signed_genesis_execution_policy() -> Result<()> {
    use iroha_core::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };

    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/iroha_config/tests/fixtures");
    let config = ConfigReader::new()
        .without_env()
        .read_toml_with_extends(fixtures.join("minimal_alone_with_genesis.toml"))
        .expect("read offline node fixture")
        .read_and_complete::<user::Root>()
        .expect("complete node fixture")
        .parse()
        .expect("validate node fixture");
    let mut author = TestChainConfig::new(World::new(), 10_000);
    author.chain_id = config.common.chain.clone();
    let chain = CertifiedTestChain::start(author).expect("execute the signed genesis");
    let caps = handshake_capabilities(&config, chain.genesis())?
        .consensus
        .expect("replacement transport must advertise consensus");
    let signed = iroha_genesis::signed_genesis_consensus_metadata(chain.genesis())?;
    assert_eq!(
        caps.config.execution_policy_hash, signed.sumeragi_context.execution_policy_hash,
        "replacement transport must present the original signed execution policy"
    );
    Ok(())
}

/// The handshake capabilities an honest daemon of this network advertises and requires.
///
/// Every value is derived from the signed genesis and the stopped process's own parsed
/// configuration with the daemon's public primitives. A wrong value is refused by every
/// honest peer's handshake, so drift fails this fixture instead of weakening a node.
pub(super) fn handshake_capabilities(
    config: &actual::Root,
    genesis: &iroha::data_model::block::SignedBlock,
) -> Result<HandshakeCapabilities> {
    let metadata = iroha_genesis::signed_genesis_consensus_metadata(genesis)?;
    let mode = match metadata.mode {
        SumeragiConsensusMode::Permissioned => ConsensusMode::Permissioned,
        SumeragiConsensusMode::Npos => ConsensusMode::Npos,
    };
    let instance = root_instance(genesis, config.common.chain.as_ref())
        .map_err(|error| eyre!("derive the signed root instance: {error:?}"))?;
    let original_fees = iroha_genesis::signed_genesis_root_fee_policy(genesis)?;
    let manifests = LaneManifestRegistry::from_config(
        &config.nexus.lane_catalog,
        &config.nexus.governance,
        &config.nexus.registry,
    );
    ensure!(
        !config.nexus.compliance.enabled,
        "this fixture reproduces the handshake of a network without a lane compliance engine"
    );
    let nexus_policy_digest = actual::nexus_consensus_policy_digest_with_runtime_policies(
        &config.nexus,
        Some(&original_fees),
        None,
        Some(manifests.baseline_consensus_policy_digest()),
    )
    .map_err(|error| eyre!("derive the SORA Nexus consensus-policy digest: {error}"))?;
    let host_profiles = iroha_p2p::HostProfileSet::new(
        iroha_core::runtime::attestation::release_host_profiles(
            iroha_core::runtime::release_catalog()
                .map_err(|error| eyre!("release catalog: {error}"))?,
        )
        .into_iter()
        .map(|id| id.0),
    )
    .map_err(|error| eyre!("{error}"))?;
    let consensus = iroha_p2p::ConsensusHandshakeCaps {
        mode,
        proto_version: u32::from(PROTOCOL_VERSION),
        consensus_fingerprint: instance.0,
        config: iroha_p2p::ConsensusConfigCaps {
            execution_policy_hash: metadata.sumeragi_context.execution_policy_hash,
            nexus_policy_digest,
            native_config_fingerprint: consensus_configuration_fingerprint(genesis)
                .map_err(|error| eyre!("derive the native configuration fingerprint: {error:?}"))?
                .into(),
            host_profiles,
        },
        // This endpoint reads no committed State and gates no peer on host profiles; every
        // honest peer still checks the advertised release set against its own selection.
        required_host_profiles: None,
    };
    let confidential = iroha_p2p::ConfidentialHandshakeCaps {
        enabled: config.confidential.enabled,
        assume_valid: config.confidential.assume_valid,
        verifier_backend: config.confidential.verifier_backend.clone(),
        features: Some(
            iroha::data_model::confidential::ConfidentialFeatureDigest::new(
                None,
                None,
                None,
                Some(iroha_config::parameters::defaults::confidential::RULES_VERSION),
                Some(iroha_core::state::default_genesis_confidential_policy_hash()),
            ),
        ),
    };
    let crypto = iroha_p2p::CryptoHandshakeCaps {
        sm_enabled: iroha::crypto::Algorithm::Sm2
            .require_implementation(iroha::crypto::CryptoOperation::VerifySignature)
            .is_ok(),
        sm_openssl_preview: config.crypto.enable_sm_openssl_preview,
        require_sm_handshake_match: config.network.require_sm_handshake_match,
        require_sm_openssl_preview_match: config.network.require_sm_openssl_preview_match,
    };
    Ok(HandshakeCapabilities {
        consensus: Some(consensus),
        confidential: Some(confidential),
        crypto: Some(crypto),
    })
}
