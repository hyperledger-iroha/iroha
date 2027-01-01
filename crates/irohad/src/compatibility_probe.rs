//! Read-only compatibility probes run with a new binary before it replaces an old one.
//!
//! - `iroha3d --check-config --json` prints [`ConfigCompatibilityV1`]: the values peers and the
//!   signed genesis bind, computed from the real rendered configuration.
//! - `iroha3d --check-storage` prints [`StorageCheckReportV1`]: the stopped node's durable Kura
//!   tip, after every retained block decoded with this build's decoder. Whether this build
//!   restores the node's snapshot and reproduces its blocks is `--check-replay`'s check
//!   ([`crate::replay_check`]).
//!
//! - `iroha3d --check-config --check-safety-record` checks the validator's stored records
//!   against its configured key and the root instance bound by signed genesis.
//!
//! None of the probes open runtime-only secrets (runtime signer and beacon
//! credential), bind a socket or mutate node storage. They parse the configuration, which reads
//! the key files it names after their custody checks (`node_secrets::verify_config_key_custody`).

use crate::authenticated_genesis::AuthenticatedGenesis;
use crate::{
    Config, GenesisBlock, MainError, build_local_handshake_inputs,
    build_signed_genesis_consensus_config_caps, consensus_caps_from_genesis,
    freeze_lane_compliance_for_startup_replay, freeze_lane_manifests_for_startup_replay,
};
use error_stack::{Report, ResultExt as _};
use iroha_config::kura::InitMode;
use iroha_core::kura::{BlockIndex, BlockStore, Kura};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::sumeragi::PROTOCOL_VERSION;
use iroha_data_model::{
    NetworkId,
    block::{BlockHeader, consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES, decode_framed_signed_block},
};
use norito::derive::{JsonDeserialize, JsonSerialize};
use std::{io::ErrorKind, num::NonZeroUsize, path::Path, sync::Arc};

type ReportResult<T, C> = core::result::Result<T, Report<C>>;

/// Native node and effective local configuration derived from an executed signed genesis.
///
/// This is an offline input projection, not evidence that a validator is running.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct NodeConfigIdentityV1 {
    /// Consensus peer identity selected by the actual daemon configuration.
    pub node_id: iroha_model_base::peer::PeerId,
    /// Native hash of the Norito-encoded peer identity.
    pub node_fingerprint: String,
    /// Native fingerprint of the effective local/driver settings and retired keys.
    pub node_config_fingerprint: String,
    /// First ready committee of the inspected startup schedule (genesis for
    /// a config check, or the authenticated restart window for a replay).
    pub initial_committee_size: u64,
    /// Network identity authenticated by original signed genesis execution.
    pub network_id: NetworkId,
    /// Hash of the original signed genesis block.
    pub genesis_hash: String,
}

/// Identity compiled into the executable performing this offline diagnostic.
///
/// A separately built diagnostic must not be presented as the running validator's build.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct DiagnosticBuildIdentityV1 {
    /// Diagnostic executable package version.
    pub version: String,
    /// Diagnostic executable source revision or explicit local development label.
    pub source_revision: String,
    /// Native fingerprint of the diagnostic executable's immutable build identity.
    pub build_fingerprint: String,
}

/// Compatibility values printed by `iroha3d --check-config --json`.
///
/// Hashes are lowercase hex. The genesis-bound values are `null` when the signed genesis is not
/// available locally (`status = "pending"`).
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct ConfigCompatibilityV1 {
    /// `ready` when the configuration and the signed genesis validated, `pending` without genesis.
    pub status: String,
    /// Offline native node/configuration projection; absent without executed signed genesis.
    pub node_identity: Option<NodeConfigIdentityV1>,
    /// Immutable identity of this diagnostic executable, separate from a running node.
    pub diagnostic_build: DiagnosticBuildIdentityV1,
    /// Sumeragi configuration fingerprint (`/status` `config_fingerprint`, handshake-bound).
    pub config_fingerprint: Option<String>,
    /// Consensus wire protocol version.
    pub protocol_version: u16,
    /// Hash of the compiled consensus and block wire schema plus the IVM ABI.
    pub wire_schema_hash: String,
    /// Digest of the configured Nexus consensus policy and loaded manifest/compliance identities.
    /// Ready reports bind authenticated signed-genesis fees as the handshake does;
    /// pending reports encode actual absence of a signed monetary authority.
    pub nexus_policy_digest: String,
    /// Host profiles this release implements, lowercase hex identities (handshake-bound).
    pub host_profiles: Vec<String>,
    /// Boot execution-policy identity the signed genesis commits to.
    pub execution_policy_hash: Option<String>,
    /// Nexus/AMX context commitment the signed genesis commits to.
    pub nexus_amx_context_hash: Option<String>,
}

/// Result printed by `iroha3d --check-storage`.
///
/// Hashes are lowercase hex. An empty store reports height 0 and no hashes.
#[derive(Debug, Clone, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct StorageCheckReportV1 {
    /// Durable committed Kura height.
    pub tip_height: u64,
    /// Hash of the durable tip block.
    pub tip_hash: Option<String>,
}

pub(super) fn hex_hash(hash: impl Into<Hash>) -> String {
    let hash: Hash = hash.into();
    let bytes: &[u8; Hash::LENGTH] = hash.as_ref();
    hex::encode(bytes)
}

/// Compute the compatibility values of this build and configuration.
///
/// `genesis` is the local signed genesis with its authenticated bootstrap when available.
///
/// # Errors
///
/// [`MainError::Config`] when the lane manifest or compliance policy cannot be frozen or the
/// signed genesis carries no valid handshake context, or compiled diagnostic identity is invalid.
pub fn config_compatibility_v1(
    config: &Config,
    genesis: Option<(&GenesisBlock, &AuthenticatedGenesis)>,
    build: iroha_core::release_identity::CompiledBuildMetadata,
) -> ReportResult<ConfigCompatibilityV1, MainError> {
    use norito::codec::Encode as _;
    let diagnostic = build
        .identity()
        .map_err(|error| Report::new(MainError::Config).attach(error.to_string()))?;
    let diagnostic_build = DiagnosticBuildIdentityV1 {
        version: diagnostic.version().to_owned(),
        source_revision: diagnostic.source_commit().to_owned(),
        build_fingerprint: hex_hash(diagnostic.build_fingerprint()),
    };
    let lane_manifests = freeze_lane_manifests_for_startup_replay(&config.nexus)
        .map_err(|error| Report::new(error).change_context(MainError::Config))
        .attach("lane manifest registry is not ready")?;
    let compliance = freeze_lane_compliance_for_startup_replay(&config.nexus)
        .change_context(MainError::Config)?;
    let compliance_digest = compliance
        .as_ref()
        .map(|engine| engine.consensus_policy_digest());
    let manifest_digest = Some(lane_manifests.baseline_consensus_policy_digest());
    let (nexus_policy_digest, host_profiles);
    let (status, config_fingerprint, execution_policy_hash, nexus_amx_context_hash, node_identity) =
        match genesis {
            Some((block, bootstrap)) => {
                let caps = build_signed_genesis_consensus_config_caps(
                    &config.nexus,
                    &block.0,
                    compliance_digest,
                    manifest_digest,
                )
                .change_context(MainError::Config)?;
                if caps.execution_policy_hash != <[u8; 32]>::from(bootstrap.execution_policy_hash) {
                    return Err(Report::new(MainError::Config)
                        .attach("executed genesis policy differs from the signed handshake"));
                }
                (nexus_policy_digest, host_profiles) =
                    (caps.nexus_policy_digest, caps.host_profiles);
                let (_, _, handshake, _, _) = consensus_caps_from_genesis(block, &caps)?;
                let context = bootstrap;
                let node_id = iroha_model_base::peer::PeerId::new(
                    config.common.key_pair.public_key().clone(),
                );
                let node_identity = NodeConfigIdentityV1 {
                    node_fingerprint: hex_hash(Hash::new(node_id.encode())),
                    node_id,
                    node_config_fingerprint: hex_hash(
                        iroha_core::sumeragi::node::configuration_fingerprint(
                            context.initial_committee_size,
                            &config.sumeragi.local,
                            &iroha_core::sumeragi::driver::DriverConfig::default(),
                            &config.sumeragi.retired_keys,
                        ),
                    ),
                    initial_committee_size: u64::try_from(context.initial_committee_size).map_err(
                        |error| Report::new(MainError::Config).attach(error.to_string()),
                    )?,
                    network_id: context.network_id,
                    genesis_hash: hex_hash(block.0.hash()),
                };
                (
                    "ready",
                    Some(hex::encode(handshake.config.native_config_fingerprint)),
                    Some(hex_hash(context.execution_policy_hash)),
                    Some(hex_hash(context.nexus_amx_context_hash)),
                    Some(node_identity),
                )
            }
            None => {
                let local = build_local_handshake_inputs(
                    &config.nexus,
                    None,
                    compliance_digest,
                    manifest_digest,
                )
                .change_context(MainError::Config)?;
                (nexus_policy_digest, host_profiles) =
                    (local.nexus_policy_digest, local.host_profiles);
                ("pending", None, None, None, None)
            }
        };
    Ok(ConfigCompatibilityV1 {
        status: status.to_owned(),
        node_identity,
        diagnostic_build,
        config_fingerprint,
        protocol_version: PROTOCOL_VERSION,
        wire_schema_hash: hex::encode(iroha_core::release_identity::wire_schema_hash()),
        nexus_policy_digest: hex::encode(nexus_policy_digest),
        host_profiles: host_profiles.as_slice().iter().map(hex::encode).collect(),
        execution_policy_hash,
        nexus_amx_context_hash,
    })
}

/// Durable Kura boundary read by [`check_storage`].
struct KuraTipV1 {
    height: u64,
    hash: Option<HashOf<BlockHeader>>,
}

/// Inspect the stopped node's store read-only.
///
/// Kura is opened in emergency-Fast mode, which takes the exclusive store-root lock (refusing a
/// store a running node owns), validates the durable commit marker and maps the hash journal
/// read-only without repairing, creating or publishing anything. Every retained block body up to
/// the tip is then decoded with this build's decoder and checked against the hash journal and its
/// parent. For an adopted Taira store the strict audit runs on a temporary
/// copy, authenticating the staged predecessor chain and its encoding boundary
/// before decoding the current suffix. It never executes the predecessor.
///
/// A snapshot is authenticated only by its certified successor and the certified chain below it,
/// which a read-only store cannot be restored against, so `--check-replay` checks snapshot
/// restore on a copy of the store.
///
/// # Errors
///
/// A description when the Kura store cannot be opened or a stored block cannot be decoded.
pub fn check_storage(config: &Config) -> Result<StorageCheckReportV1, String> {
    let store_root = config.kura.store_dir.resolve_relative_path();
    let tip = match std::fs::symlink_metadata(&store_root) {
        Err(error) if error.kind() == ErrorKind::NotFound => KuraTipV1 {
            height: 0,
            hash: None,
        },
        Err(error) => {
            return Err(format!(
                "cannot inspect Kura store {}: {error}",
                store_root.display()
            ));
        }
        Ok(_) => {
            let kura = open_kura_read_only(config)?;
            let tip = durable_tip(&kura)?;
            if let Some(history) = crate::replay_check::commissioned_history(config)
                .map_err(|error| format!("cannot authenticate predecessor archive: {error:?}"))?
            {
                let copy = iroha_core::sumeragi::node::replay_check::copy_store_with_history(
                    &kura,
                    &config.kura,
                    &config.nexus.lane_config,
                    &config.nexus.configured_lane_catalog,
                    Some(history),
                    &mut |_| {},
                )
                .map_err(|error| format!("cannot audit copied predecessor store: {error}"))?;
                let copied = durable_tip(&copy)?;
                if copy.taira_origin().is_none()
                    || copied.height != tip.height
                    || copied.hash != tip.hash
                {
                    return Err(
                        "audited predecessor copy differs from the original durable tip".into(),
                    );
                }
            } else {
                verify_retained_bodies(&store_root, &kura, tip.height)?;
            }
            tip
        }
    };
    Ok(StorageCheckReportV1 {
        tip_height: tip.height,
        tip_hash: tip.hash.map(hex_hash),
    })
}

/// Open the existing store in emergency-Fast mode: lock, marker check, read-only journals.
fn open_kura_read_only(config: &Config) -> Result<Arc<Kura>, String> {
    let mut kura_config = config.kura.clone();
    kura_config.init_mode = InitMode::Fast;
    // Native startup requires the original signed genesis and certified block history.
    Kura::new_with_configured_lane_catalog(
        &kura_config,
        &config.nexus.lane_config,
        &config.nexus.configured_lane_catalog,
    )
    .map(|(kura, _)| kura)
    .map_err(|error| {
        format!(
            "cannot open Kura store {} read-only: {error}",
            config.kura.store_dir.resolve_relative_path().display()
        )
    })
}

fn durable_tip(kura: &Kura) -> Result<KuraTipV1, String> {
    let count = kura
        .exact_durable_blocks_count()
        .map_err(|error| format!("cannot read the durable Kura height: {error}"))?;
    let height = u64::try_from(count).map_err(|error| error.to_string())?;
    let hash = match NonZeroUsize::new(count) {
        None => None,
        Some(tip) => Some(
            kura.get_durable_block_hash(tip)
                .ok_or_else(|| format!("Kura has no durable hash at its tip {count}"))?,
        ),
    };
    Ok(KuraTipV1 { height, hash })
}

/// Decode every retained block body with this build and check its hash and parent link.
fn verify_retained_bodies(store_root: &Path, kura: &Kura, tip_height: u64) -> Result<(), String> {
    const BATCH: usize = 256;
    if tip_height == 0 {
        return Ok(());
    }
    let canonical = std::fs::canonicalize(store_root)
        .map_err(|error| format!("cannot resolve {}: {error}", store_root.display()))?;
    let mut store = BlockStore::open_read_only(Kura::canonical_storage_path(&canonical))
        .map_err(|error| format!("cannot open the Kura block journals read-only: {error}"))?;
    let mut indices = vec![
        BlockIndex {
            start: 0,
            length: 0
        };
        BATCH
    ];
    let mut body = Vec::new();
    let mut previous: Option<HashOf<BlockHeader>> = None;
    let mut next = 0_u64;
    while next < tip_height {
        let batch_len = usize::try_from((tip_height - next).min(BATCH as u64))
            .map_err(|error| error.to_string())?;
        store
            .read_block_indices(next, &mut indices[..batch_len])
            .map_err(|error| format!("cannot read Kura block indices at {}: {error}", next + 1))?;
        for (offset, index) in indices[..batch_len].iter().enumerate() {
            let height = next + offset as u64 + 1;
            let journal_hash =
                NonZeroUsize::new(usize::try_from(height).map_err(|e| e.to_string())?)
                    .and_then(|height| kura.get_durable_block_hash(height))
                    .ok_or_else(|| format!("Kura has no durable hash at height {height}"))?;
            // Evicted and hash-only heights keep no body; the next body starts a new link.
            if index.start == u64::MAX {
                previous = Some(journal_hash);
                continue;
            }
            if index.length == 0 || index.length > MAX_EXECUTED_BLOCK_WIRE_BYTES {
                return Err(format!(
                    "block {height} has invalid wire length {}",
                    index.length
                ));
            }
            body.resize(
                usize::try_from(index.length).map_err(|error| error.to_string())?,
                0,
            );
            store
                .read_block_data(index.start, &mut body)
                .map_err(|error| format!("cannot read block {height}: {error}"))?;
            let block = decode_framed_signed_block(&body)
                .map_err(|error| format!("this build cannot decode block {height}: {error}"))?;
            let header = block.header();
            if header.height().get() != height || block.hash() != journal_hash {
                return Err(format!("block {height} does not match Kura's hash journal"));
            }
            if header.prev_block_hash() != previous {
                return Err(format!("block {height} does not link to its parent"));
            }
            previous = Some(journal_hash);
        }
        next += batch_len as u64;
    }
    Ok(())
}

/// Run `--check-storage`: print the report as Norito JSON.
///
/// # Errors
///
/// [`MainError::CheckStorage`] when the store cannot be read.
pub fn run_check_storage(config: &Config) -> ReportResult<(), MainError> {
    let report = check_storage(config)
        .map_err(|error| Report::new(MainError::CheckStorage).attach(error))?;
    let json = norito::json::to_json(&report)
        .map_err(|error| Report::new(MainError::CheckStorage).attach(error.to_string()))?;
    println!("{json}");
    Ok(())
}

/// Inspect an existing validator's safety records while holding the stopped store lock.
/// The caller authenticates the local genesis before passing it here.
pub(super) fn run_check_safety_record(
    config: &Config,
    genesis: &iroha_data_model::block::SignedBlock,
) -> ReportResult<(), MainError> {
    use iroha_core::sumeragi::{
        crypto::core_key, node::root_instance, records::inspect_safety_records,
    };

    let failure = |reason: String| Report::new(MainError::CheckStorage).attach(reason);
    if !config.kura.store_dir.resolve_relative_path().is_dir() {
        return Err(failure("missing Kura store for safety record check".into()));
    }
    let kura = open_kura_read_only(config).map_err(failure)?;
    if kura.get_durable_block_hash(NonZeroUsize::MIN) != Some(genesis.hash()) {
        return Err(failure(
            "safety record check requires the original signed genesis in Kura".into(),
        ));
    }
    let instance = root_instance(genesis, config.common.chain.as_ref())
        .map_err(|error| Report::new(MainError::CheckStorage).attach(error))?;
    let key = core_key(config.common.key_pair.public_key())
        .map_err(|error| failure(error.to_string()))?;
    let (root_height, records) =
        inspect_safety_records(&config.sumeragi.records_dir, &instance, &key)
            .map_err(|error| failure(error.to_string()))?;
    #[derive(JsonSerialize)]
    struct SafetyRecordReport {
        root_height: u64,
        records: usize,
    }
    let report = SafetyRecordReport {
        root_height,
        records,
    };
    let json = norito::json::to_json(&report).map_err(|error| failure(error.to_string()))?;
    println!("{json}");
    Ok(())
}

#[cfg(test)]
mod tests;
