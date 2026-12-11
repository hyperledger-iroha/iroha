//! Offline observer trust configuration and first-release capability derivation.
use iroha_config::{
    node_config::{NodeConfigOptions, NodeFile, open_node_config},
    parameters::actual,
};
use iroha_core::{
    runtime,
    sumeragi::{node, schedule},
};
use iroha_crypto::{Algorithm, CryptoOperation, PublicKey};
use iroha_data_model::{
    block::decode_framed_signed_block, sumeragi_finality::MAX_SIGNED_GENESIS_BYTES_V1,
};
use iroha_genesis::GenesisBlock;
use iroha_p2p::{
    ConfidentialFeatureDigest, ConfidentialHandshakeCaps, ConsensusConfigCaps,
    ConsensusHandshakeCaps, CryptoHandshakeCaps, HostProfileSet, network::HandshakeCapabilities,
};
use std::{io::Read, path::Path};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn load(config_path: &Path) -> Result<actual::Root> {
    let reader = open_node_config(
        NodeFile::Path(config_path.to_owned()),
        NodeConfigOptions::default(),
    )
    .map_err(|report| report.current_context().to_string())?;
    let (config, _) = reader
        .read()
        .map_err(|report| report.current_context().to_string())?;
    // ParseError contexts identify invalid field groups. Attachments can contain key values.
    config.parse().map_err(|report| {
        report
            .frames()
            .filter_map(|frame| frame.downcast_ref::<iroha_config::parameters::user::ParseError>())
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
            .into()
    })
}

pub fn read_genesis(path: &Path, expected: &actual::Genesis) -> Result<GenesisBlock> {
    iroha_genesis::init_instruction_registry();
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_SIGNED_GENESIS_BYTES_V1 as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SIGNED_GENESIS_BYTES_V1 {
        return Err("genesis exceeds reader bound".into());
    }
    let block = decode_framed_signed_block(&bytes)?;
    if block.hash() != expected.expected_hash {
        return Err("genesis differs from independently pinned header".into());
    }
    let authority = iroha_data_model::account::AccountId::new(expected.public_key.clone());
    iroha_core::validate_genesis_block(&block, &authority)?;
    Ok(GenesisBlock(block))
}

// Match the ordinary validator's signed original fee policy and its frozen
// local compliance and lane-manifest baselines when joining at genesis.
fn policy_digest(nexus: &actual::Nexus, genesis: &GenesisBlock) -> Result<[u8; 32]> {
    use iroha_core::{
        compliance::LaneComplianceEngine, governance::manifest::LaneManifestRegistry,
    };
    let fees =
        iroha_genesis::signed_genesis_root_fee_policy(&genesis.0).map_err(|e| e.to_string())?;
    let manifests = LaneManifestRegistry::from_config(
        &nexus.configured_lane_catalog,
        &nexus.governance,
        &nexus.registry,
    );
    manifests.validate_active_coverage_for_catalog(&nexus.configured_lane_catalog)?;
    let compliance = if nexus.compliance.enabled {
        let dir = nexus
            .compliance
            .policy_dir
            .as_ref()
            .ok_or("missing configured lane compliance directory")?;
        let engine = LaneComplianceEngine::from_directory(dir, nexus.compliance.audit_only)?;
        engine.validate_active_catalog(&nexus.lane_catalog)?;
        Some(engine.consensus_policy_digest())
    } else {
        None
    };
    Ok(actual::nexus_consensus_policy_digest_with_runtime_policies(
        nexus,
        Some(&fees),
        compliance,
        Some(manifests.baseline_consensus_policy_digest()),
    )?)
}

pub fn prepare(
    config: &actual::Root,
    genesis: &GenesisBlock,
    remote: PublicKey,
) -> Result<(
    iroha_model_base::peer::Peer,
    iroha_sumeragi::types::Hash32,
    HandshakeCapabilities,
)> {
    if config.sumeragi.role != actual::NodeRole::Observer {
        return Err("a dedicated observer-role configuration is required".into());
    }
    let roster = schedule::genesis_validators(genesis)?;
    if roster.contains_key(config.common.peer.id()) {
        return Err("observer identity is a genesis validator".into());
    }
    let source = config
        .common
        .trusted_peers
        .value()
        .others
        .iter()
        .find(|peer| peer.id().public_key() == &remote)
        .ok_or("source is absent from trusted_peers")?
        .clone();
    let instance = node::root_instance(&genesis.0, config.common.chain.as_ref())?;
    let metadata =
        iroha_genesis::signed_genesis_consensus_metadata(&genesis.0).map_err(|e| e.to_string())?;
    let release_policy = iroha_core::state::default_genesis_confidential_policy_hash();
    if let Some(signed) = genesis
        .0
        .header()
        .confidential_features()
        .and_then(|digest| digest.zk_policy_hash)
    {
        if signed != release_policy {
            eprintln!(
                "signed genesis confidential policy {} differs from this transport release's handshake policy {}",
                hex::encode(signed),
                hex::encode(release_policy),
            );
        }
    }
    let catalog = runtime::release_catalog()?;
    let profiles = HostProfileSet::new(
        runtime::attestation::release_host_profiles(catalog)
            .into_iter()
            .map(|id| id.0),
    )?;
    let caps = HandshakeCapabilities {
        consensus: Some(ConsensusHandshakeCaps {
            mode: metadata.mode.into(),
            proto_version: u32::from(node::PROTOCOL_VERSION),
            consensus_fingerprint: instance.0,
            config: ConsensusConfigCaps {
                // Irohad's final listener advertises the global boot policy hash at this layer.
                execution_policy_hash: [0; 32],
                nexus_policy_digest: policy_digest(&config.nexus, genesis)?,
                native_config_fingerprint: node::consensus_configuration_fingerprint(&genesis.0)?
                    .into(),
                host_profiles: profiles,
            },
            required_host_profiles: None,
        }),
        confidential: Some(ConfidentialHandshakeCaps {
            enabled: config.confidential.enabled,
            assume_valid: config.confidential.assume_valid,
            verifier_backend: config.confidential.verifier_backend.clone(),
            features: Some(ConfidentialFeatureDigest::new(
                None,
                None,
                None,
                Some(iroha_config::parameters::defaults::confidential::RULES_VERSION),
                Some(release_policy),
            )),
        }),
        crypto: Some(CryptoHandshakeCaps {
            sm_enabled: Algorithm::Sm2
                .require_implementation(CryptoOperation::VerifySignature)
                .is_ok(),
            sm_openssl_preview: config.crypto.enable_sm_openssl_preview,
            require_sm_handshake_match: config.network.require_sm_handshake_match,
            require_sm_openssl_preview_match: config.network.require_sm_openssl_preview_match,
        }),
    };
    Ok((source, instance, caps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_source_requires_the_same_header_and_genesis_signer() -> Result<()> {
        iroha_genesis::init_instruction_registry();
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/core/first_release_history/block-1.wire");
        let block = decode_framed_signed_block(&std::fs::read(&source)?)?;
        let authority = block
            .external_transactions()
            .next()
            .ok_or("empty test genesis")?
            .bound_authority_witness()
            .map_err(|_| "test genesis witness does not bind its authority")?
            .view()
            .single_public_key()
            .map_err(|_| "missing test genesis key")?;
        let mut config = actual::Genesis {
            public_key: authority,
            expected_hash: block.hash(),
            file: None,
            manifest_json: None,
        };
        let genesis = read_genesis(&source, &config)?;
        let digest = policy_digest(&actual::Nexus::default(), &genesis)?;
        assert_ne!(digest, [0; 32]);
        config.public_key = iroha_crypto::KeyPair::random().public_key().clone();
        assert!(read_genesis(&source, &config).is_err());
        config.expected_hash =
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"other genesis"));
        assert!(read_genesis(&source, &config).is_err());
        Ok(())
    }
}
