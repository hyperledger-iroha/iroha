//! Shared client and metadata plumbing for the IVM contract helper binaries.

use std::{str::FromStr, time::Duration};

use eyre::{Result, WrapErr as _, eyre};
use iroha::{
    client::Client,
    config::{self, Config},
    data_model::{metadata::Metadata, name::Name, prelude::*},
};
use iroha_config::parameters::{
    actual::SorafsRolloutPhase,
    defaults::{
        sorafs::gateway::{DEFAULT_ANONYMITY_POLICY, DEFAULT_ROLLOUT_PHASE},
        torii,
    },
};
use iroha_crypto::KeyPair;
use iroha_primitives::json::Json;
use sorafs_manifest::alias_cache::AliasCachePolicy;
use sorafs_orchestrator::AnonymityPolicy;
use url::Url;

/// Default Taira chain discriminant used by both contract helper commands.
pub(super) const DEFAULT_CHAIN_DISCRIMINANT_TAIRA: u16 = 369;

fn default_alias_cache_policy() -> AliasCachePolicy {
    AliasCachePolicy::new(
        Duration::from_secs(torii::SORAFS_ALIAS_POSITIVE_TTL_SECS),
        Duration::from_secs(torii::SORAFS_ALIAS_REFRESH_WINDOW_SECS),
        Duration::from_secs(torii::SORAFS_ALIAS_HARD_EXPIRY_SECS),
        Duration::from_secs(torii::SORAFS_ALIAS_NEGATIVE_TTL_SECS),
        Duration::from_secs(torii::SORAFS_ALIAS_REVOCATION_TTL_SECS),
        Duration::from_secs(torii::SORAFS_ALIAS_ROTATION_MAX_AGE_SECS),
        Duration::from_secs(torii::SORAFS_ALIAS_SUCCESSOR_GRACE_SECS),
        Duration::from_secs(torii::SORAFS_ALIAS_GOVERNANCE_GRACE_SECS),
    )
}

fn default_anonymity_policy() -> AnonymityPolicy {
    AnonymityPolicy::parse(DEFAULT_ANONYMITY_POLICY).unwrap_or(AnonymityPolicy::GuardPq)
}

fn default_rollout_phase() -> SorafsRolloutPhase {
    SorafsRolloutPhase::parse(DEFAULT_ROLLOUT_PHASE).unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
/// Build a contract helper client from the shared command-line settings.
pub(super) fn make_client(
    torii_url: &str,
    chain_id: &str,
    authority: AccountId,
    chain_discriminant: u16,
    key_pair: KeyPair,
    status_timeout_ms: u64,
    transaction_ttl_ms: Option<u64>,
    torii_request_timeout_ms: u64,
) -> Result<Client> {
    let config = Config {
        chain: chain_id
            .parse::<ChainId>()
            .wrap_err("--chain-id must be canonical")?,
        account: authority,
        account_chain_discriminant: chain_discriminant,
        key_pair,
        basic_auth: None,
        torii_api_url: Url::parse(torii_url).wrap_err("invalid --torii-url")?,
        torii_request_timeout: Duration::from_millis(torii_request_timeout_ms),
        transaction_ttl: transaction_ttl_ms.map_or(
            config::DEFAULT_TRANSACTION_TIME_TO_LIVE,
            Duration::from_millis,
        ),
        transaction_status_timeout: Duration::from_millis(status_timeout_ms),
        transaction_add_nonce: false,
        connect_queue_root: config::default_connect_queue_root(),
        soracloud_http_witness_file: None,
        sorafs_alias_cache: default_alias_cache_policy(),
        sorafs_anonymity_policy: default_anonymity_policy(),
        sorafs_rollout_phase: default_rollout_phase(),
    };
    Ok(Client::new(config))
}

/// Insert a string value into transaction metadata under a canonical name.
pub(super) fn insert_string_metadata(
    metadata: &mut Metadata,
    key: &str,
    value: impl Into<String>,
) -> Result<()> {
    metadata.insert(Name::from_str(key)?, Json::new(value.into()));
    Ok(())
}

/// Validate and insert the ordered governance manifest approver list.
pub(super) fn insert_gov_manifest_approvers(
    metadata: &mut Metadata,
    approvers: &[String],
) -> Result<()> {
    let mut accounts = Vec::new();
    for (index, raw) in approvers.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(eyre!("--gov-manifest-approver[{index}] must not be blank"));
        }
        accounts.push(trimmed.to_owned());
    }
    if !accounts.is_empty() {
        metadata.insert(
            Name::from_str("gov_manifest_approvers")?,
            Json::new(accounts),
        );
    }
    Ok(())
}
