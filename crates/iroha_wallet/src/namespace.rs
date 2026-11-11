//! Exact paid namespace requests built from public native policy and authoritative names.

use eyre::{Result, WrapErr as _, eyre};
use iroha::{blocking, config::Config, sns::SnsNamespacePath};
use iroha_data_model::{
    account::{AccountId, address::ChainDiscriminantGuard},
    alias_setup::{
        AccountAliasName, AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1,
        AliasDataSpaceIntentV1, AliasDomainIntentV1, AliasIntentV1, AliasLeaseAcquisitionV1,
        AliasQuoteGuardV1, AliasSetupPlanRequestV1, ResolvedAccountAliasV1, ResolvedDataSpaceV1,
        ResolvedDomainV1,
    },
    asset::AssetDefinitionId,
    isi::alias_setup::EnsureAlias,
    sns::{
        ACCOUNT_ALIAS_SUFFIX_ID, DATASPACE_ALIAS_SUFFIX_ID, DOMAIN_NAME_SUFFIX_ID, NameRecordV1,
        NameSelectorV1, NameStatus, SuffixPolicyV1, pricing::quote_lease_price,
    },
};
use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
use iroha_primitives::numeric::Quantity;
use iroha_torii_shared::status::NexusDataspaceCatalogStatus;
use std::time::{Duration, Instant};

mod retirement;
pub use retirement::{
    CatalogAdmission, CatalogRetirementV1, DATASPACE_RETIREMENTS_PARAMETER,
    DATASPACE_RETIREMENTS_VERSION, admit_catalog_collision, catalog_collides, parent_retirements,
    parse_dataspace_retirements, read_parent_retirements,
};

const MAX_QUOTE_LIFETIME_MS: u64 = 300_000;

/// Minimum remaining term an existing owner's lease must keep before a private root reuses it.
///
/// Thirty days leaves time to renew on the parent before registration and anchoring depend on
/// the lease. A lease inside this window is reported as [`ExistingPrivateNamespace::RenewalDue`].
pub const EXISTING_LEASE_RENEWAL_WINDOW_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// One year of namespace rent, with the exact native request ready for fee quoting and planning.
#[derive(Debug, Clone)]
pub struct DomainNamespaceQuote {
    /// Exact owner-bound, one-year native namespace request.
    pub request: AliasSetupPlanRequestV1,
    /// Canonical fully qualified domain.
    pub domain: String,
    /// Exact advertised one-year rent, separate from transaction fees.
    pub rent: Quantity,
    /// Asset definition in which namespace rent is paid.
    pub payment_asset: AssetDefinitionId,
    /// Node-time deadline carried by the signed rent guard.
    pub valid_until_ms: u64,
}

/// One ordinary paid SNS request for a private dataspace and its exact owner alias.
#[derive(Debug, Clone)]
pub struct PrivateDataspaceNamespaceQuote {
    /// Ordered one-year dataspace and account-alias leases bound to the same wallet owner.
    pub request: AliasSetupPlanRequestV1,
    /// Canonical SNS name and its hash-derived dataspace id.
    pub dataspace: ResolvedDataSpaceV1,
    /// Exact owner alias resolved without a physical parent catalog.
    pub account_alias: ResolvedAccountAliasV1,
    /// Combined maximum quoted rent for both leases, separate from transaction fees.
    pub rent: Quantity,
    /// Exact rent currency selected by the native pricing policy.
    pub payment_asset: AssetDefinitionId,
    /// Node-time expiry of the signed acquisition guard.
    pub valid_until_ms: u64,
}

/// Prepare canonical private dataspace and owner-alias leases without a physical parent lane/catalog.
/// The caller has already selected and authenticated the parent network. These read-only policy
/// observations prepare an ordinary paid request; the native planner and committed execution
/// recheck exact owner, namespace, price and generation. They do not establish parent finality.
/// All discovery, status, pricing and optional existing-name reads share one absolute deadline.
///
/// # Errors
/// Rejects a noncanonical or reserved alias, changed network/profile, physical parent collision,
/// another owner or inactive lease, malformed policy, exhausted deadline or invalid rent guard.
pub fn prepare_private_dataspace_request(
    config: &Config,
    alias: &str,
    account_alias: &str,
    deadline: Instant,
) -> Result<PrivateDataspaceNamespaceQuote> {
    let selector = private_dataspace_selector(alias)?;
    let owner_alias = resolve_private_owner_alias(alias, account_alias)?;
    let _profile = ChainDiscriminantGuard::enter(config.account_chain_discriminant);
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(eyre!("private dataspace namespace deadline expired"));
    }
    let discovery = blocking::account_bootstrap::Client::new(
        config.torii_api_url.clone(),
        remaining.min(config.torii_request_timeout),
    )?;
    let capabilities = discovery.capabilities()?;
    let matches_account_profile = capabilities.network_prefix == config.account_chain_discriminant;
    if capabilities.network_id != config.network_id || !matches_account_profile {
        return Err(eyre!(
            "private dataspace endpoint changed the selected network/profile"
        ));
    }
    let client = blocking::Client::from_client(
        iroha::client::Client::builder(config.clone())
            .build()?
            .with_request_deadline(deadline),
    )?;
    let status = client.status().get()?;
    let policy = client
        .client()
        .sns()
        .get_policy(DATASPACE_ALIAS_SUFFIX_ID)?;
    let record = client
        .client()
        .sns()
        .get_name_optional(SnsNamespacePath::Dataspace, alias)?;
    let account_policy = client.client().sns().get_policy(ACCOUNT_ALIAS_SUFFIX_ID)?;
    let account_record = client.client().sns().get_name_optional(
        SnsNamespacePath::AccountAlias,
        &owner_alias.canonical_text(),
    )?;
    // Retirement evidence is read only when the parent still lists this name physically.
    let retirements = if catalog_collides(
        &status.dataspace_catalog,
        alias,
        DataSpaceId::from_hash(&selector.name_hash()),
    ) {
        read_parent_retirements(client.client())?
    } else {
        Vec::new()
    };
    let quote = quote_private_dataspace(
        &policy,
        &selector,
        config.account.clone(),
        status.observed_at_ms,
        config.transaction_ttl,
        &status.dataspace_catalog,
        &retirements,
        status.blocks,
        record.as_ref(),
        &account_policy,
        owner_alias,
        account_record.as_ref(),
    )?;
    if Instant::now() >= deadline {
        return Err(eyre!("private dataspace namespace deadline expired"));
    }
    Ok(quote)
}

/// Resolve one canonical owner label against the private dataspace's exact SNS name hash.
///
/// This constructs an explicit text/id pair for the native planner, which authenticates the
/// preceding paid dataspace intent or active SNS lease. It never invents a physical catalog entry.
///
/// # Errors
/// Rejects reserved or noncanonical dataspaces and owner labels containing another scope.
pub fn resolve_private_owner_alias(dataspace: &str, label: &str) -> Result<ResolvedAccountAliasV1> {
    let selector = private_dataspace_selector(dataspace)?;
    let canonical_name = AccountAliasName::try_new(label, None::<&str>, dataspace)?;
    if canonical_name.label.as_ref() != label || canonical_name.dataspace.as_ref() != dataspace {
        return Err(eyre!(
            "private owner alias must use exact canonical spelling"
        ));
    }
    Ok(ResolvedAccountAliasV1::new(
        canonical_name,
        DataSpaceId::from_hash(&selector.name_hash()),
    ))
}

fn private_dataspace_selector(alias: &str) -> Result<NameSelectorV1> {
    let selector = NameSelectorV1::new(DATASPACE_ALIAS_SUFFIX_ID, alias)?;
    if alias == "universal" || selector.normalized_label() != alias {
        return Err(eyre!(
            "private dataspace requires a canonical non-reserved SNS alias"
        ));
    }
    // The model's alias segment grammar also rejects hierarchy and ambiguous spelling.
    DomainId::parse_fully_qualified(&format!("app.{alias}"))?;
    Ok(selector)
}

#[allow(clippy::too_many_arguments)]
fn quote_private_dataspace(
    policy: &SuffixPolicyV1,
    selector: &NameSelectorV1,
    owner: AccountId,
    observed_at_ms: u64,
    ttl: Duration,
    catalog: &[NexusDataspaceCatalogStatus],
    retirements: &[CatalogRetirementV1],
    parent_height: u64,
    record: Option<&NameRecordV1>,
    account_policy: &SuffixPolicyV1,
    account_alias: ResolvedAccountAliasV1,
    account_record: Option<&NameRecordV1>,
) -> Result<PrivateDataspaceNamespaceQuote> {
    let alias = selector.normalized_label();
    let dataspace_id = DataSpaceId::from_hash(&selector.name_hash());
    if observed_at_ms == 0 || dataspace_id == DataSpaceId::UNIVERSAL {
        return Err(eyre!(
            "private dataspace requires fresh time and an independent namespace"
        ));
    }
    // A physical parent dataspace stays refused unless its current lease owner retired it.
    admit_catalog_collision(
        catalog,
        retirements,
        alias,
        dataspace_id,
        &owner,
        record,
        parent_height,
    )?;
    if let Some(record) = record
        && (active_dataspace(record, alias, observed_at_ms)? != dataspace_id
            || record.owner != owner)
    {
        return Err(eyre!(
            "existing dataspace lease differs from the selected owner or derived id"
        ));
    }
    let lifetime_ms = u64::try_from(ttl.as_millis())
        .unwrap_or(u64::MAX)
        .min(MAX_QUOTE_LIFETIME_MS);
    if lifetime_ms < 1_000 {
        return Err(eyre!(
            "namespace transaction lifetime must be at least one second"
        ));
    }
    let valid_until_ms = observed_at_ms
        .checked_add(lifetime_ms)
        .ok_or_else(|| eyre!("namespace quote deadline overflow"))?;
    let price = quote_lease_price(policy, selector, 1, None)?;
    if account_alias
        != resolve_private_owner_alias(alias, account_alias.canonical_name.label.as_ref())?
    {
        return Err(eyre!(
            "private owner alias differs from the exact dataspace scope"
        ));
    }
    let account_selector = NameSelectorV1 {
        version: NameSelectorV1::VERSION,
        suffix_id: ACCOUNT_ALIAS_SUFFIX_ID,
        label: account_alias.canonical_text(),
    };
    if let Some(record) = account_record
        && (record.selector != account_selector
            || record.name_hash != account_selector.name_hash()
            || record.owner != owner
            || !matches!(record.status, NameStatus::Active)
            || record.ownership_generation == 0
            || record.registered_at_ms > observed_at_ms
            || record.expires_at_ms <= observed_at_ms)
    {
        return Err(eyre!(
            "existing private owner alias is not the exact active owner lease"
        ));
    }
    let account_price = quote_lease_price(account_policy, &account_selector, 1, None)?;
    if account_price.payment_asset != price.payment_asset {
        return Err(eyre!(
            "private namespace leases must use one authorized rent currency"
        ));
    }
    let rent = price.amount.checked_add(&account_price.amount)?;
    let dataspace = ResolvedDataSpaceV1::new(alias.parse()?, dataspace_id);
    let request = AliasSetupPlanRequestV1::new(vec![
        EnsureAlias::new(
            AliasIntentV1::Dataspace(AliasDataSpaceIntentV1 {
                dataspace: dataspace.clone(),
                owner: owner.clone(),
            }),
            AliasLeaseAcquisitionV1::new(1, Some(price.pricing_class)),
            AliasQuoteGuardV1 {
                expected_policy_version: policy.policy_version,
                expected_payment_asset: price.payment_asset.clone(),
                max_amount: price.amount.clone(),
                valid_until_ms,
            },
        ),
        EnsureAlias::new(
            AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
                alias: account_alias.clone(),
                target_account: owner,
                provision: AccountProvisionV1::Existing,
                role: AccountAliasRoleV1::Additional,
            }),
            AliasLeaseAcquisitionV1::new(1, Some(account_price.pricing_class)),
            AliasQuoteGuardV1 {
                expected_policy_version: account_policy.policy_version,
                expected_payment_asset: account_price.payment_asset,
                max_amount: account_price.amount,
                valid_until_ms,
            },
        ),
    ]);
    Ok(PrivateDataspaceNamespaceQuote {
        request,
        dataspace,
        account_alias,
        rent,
        payment_asset: price.payment_asset,
        valid_until_ms,
    })
}

/// Why an existing owner's private namespace cannot be reused as it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExistingNamespaceConflict {
    /// Another account holds the dataspace or owner-alias lease.
    Owner,
    /// A lease exists but is not an exact active lease, or pins a different dataspace identifier.
    Inactive,
    /// The parent still executes this dataspace from its physical catalog for this owner.
    PhysicalCatalog,
}

/// Read-only classification of an existing owner's private namespace on the parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExistingPrivateNamespace {
    /// Both leases are active for the owner beyond the renewal window; no paid step is needed.
    Active {
        /// Expiry of the dataspace lease.
        dataspace_expires_at_ms: u64,
        /// Expiry of the owner-alias lease.
        account_alias_expires_at_ms: u64,
        /// Relationship of the name to the parent's physical dataspace catalog.
        catalog: CatalogAdmission,
    },
    /// At least one lease is absent; the ordinary paid request acquires only what is missing.
    Incomplete,
    /// A lease held by the owner ends within [`EXISTING_LEASE_RENEWAL_WINDOW_MS`].
    RenewalDue {
        /// `dataspace` or `account_alias`.
        resource: &'static str,
        /// Current lease expiry in parent milliseconds.
        expires_at_ms: u64,
    },
    /// The namespace cannot be reused by this owner.
    Conflict(ExistingNamespaceConflict),
}

/// Inspect whether an existing parent owner already holds the private dataspace lease and its
/// `LABEL@ALIAS` owner alias, without quoting, signing or writing anything.
///
/// The parent status, SNS records and (only for a physical-catalog collision) retirement
/// history share one absolute deadline. These are preflight observations: a reused lease is
/// later authenticated against independently verified parent finality, and parent execution
/// rechecks ownership and generation.
///
/// # Errors
/// Noncanonical names, a changed network/profile, transport failure or an exhausted deadline.
pub fn inspect_existing_private_namespace(
    config: &Config,
    alias: &str,
    account_alias: &str,
    deadline: Instant,
) -> Result<ExistingPrivateNamespace> {
    let selector = private_dataspace_selector(alias)?;
    let owner_alias = resolve_private_owner_alias(alias, account_alias)?;
    let _profile = ChainDiscriminantGuard::enter(config.account_chain_discriminant);
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(eyre!("existing namespace inspection deadline expired"));
    }
    let discovery = blocking::account_bootstrap::Client::new(
        config.torii_api_url.clone(),
        remaining.min(config.torii_request_timeout),
    )?;
    let capabilities = discovery.capabilities()?;
    if capabilities.network_id != config.network_id
        || capabilities.network_prefix != config.account_chain_discriminant
    {
        return Err(eyre!(
            "existing namespace endpoint changed the selected network/profile"
        ));
    }
    let client = blocking::Client::from_client(
        iroha::client::Client::builder(config.clone())
            .build()?
            .with_request_deadline(deadline),
    )?;
    let status = client.status().get()?;
    let record = client
        .client()
        .sns()
        .get_name_optional(SnsNamespacePath::Dataspace, alias)?;
    let account_record = client.client().sns().get_name_optional(
        SnsNamespacePath::AccountAlias,
        &owner_alias.canonical_text(),
    )?;
    let retirements = if catalog_collides(
        &status.dataspace_catalog,
        alias,
        DataSpaceId::from_hash(&selector.name_hash()),
    ) {
        read_parent_retirements(client.client())?
    } else {
        Vec::new()
    };
    if Instant::now() >= deadline {
        return Err(eyre!("existing namespace inspection deadline expired"));
    }
    classify_existing_private_namespace(
        &selector,
        &config.account,
        status.observed_at_ms,
        &status.dataspace_catalog,
        &retirements,
        status.blocks,
        record.as_ref(),
        &owner_alias,
        account_record.as_ref(),
    )
}

#[allow(clippy::too_many_arguments)]
fn classify_existing_private_namespace(
    selector: &NameSelectorV1,
    owner: &AccountId,
    now_ms: u64,
    catalog: &[NexusDataspaceCatalogStatus],
    retirements: &[CatalogRetirementV1],
    parent_height: u64,
    record: Option<&NameRecordV1>,
    account_alias: &ResolvedAccountAliasV1,
    account_record: Option<&NameRecordV1>,
) -> Result<ExistingPrivateNamespace> {
    if now_ms == 0 {
        return Err(eyre!(
            "existing namespace inspection requires current parent time"
        ));
    }
    let alias = selector.normalized_label();
    let dataspace_id = DataSpaceId::from_hash(&selector.name_hash());
    // Without a dataspace lease the ordinary paid request applies; its quote performs the
    // same physical-catalog admission before any payment can be prepared.
    let Some(record) = record else {
        return Ok(ExistingPrivateNamespace::Incomplete);
    };
    if record.owner != *owner {
        return Ok(ExistingPrivateNamespace::Conflict(
            ExistingNamespaceConflict::Owner,
        ));
    }
    if !active_dataspace(record, alias, now_ms).is_ok_and(|id| id == dataspace_id) {
        return Ok(ExistingPrivateNamespace::Conflict(
            ExistingNamespaceConflict::Inactive,
        ));
    }
    let Ok(admission) = admit_catalog_collision(
        catalog,
        retirements,
        alias,
        dataspace_id,
        owner,
        Some(record),
        parent_height,
    ) else {
        return Ok(ExistingPrivateNamespace::Conflict(
            ExistingNamespaceConflict::PhysicalCatalog,
        ));
    };
    if within_renewal_window(record.expires_at_ms, now_ms) {
        return Ok(ExistingPrivateNamespace::RenewalDue {
            resource: "dataspace",
            expires_at_ms: record.expires_at_ms,
        });
    }
    if *account_alias
        != resolve_private_owner_alias(alias, account_alias.canonical_name.label.as_ref())?
    {
        return Err(eyre!(
            "private owner alias differs from the exact dataspace scope"
        ));
    }
    let Some(account_record) = account_record else {
        return Ok(ExistingPrivateNamespace::Incomplete);
    };
    if account_record.owner != *owner {
        return Ok(ExistingPrivateNamespace::Conflict(
            ExistingNamespaceConflict::Owner,
        ));
    }
    let account_selector = NameSelectorV1 {
        version: NameSelectorV1::VERSION,
        suffix_id: ACCOUNT_ALIAS_SUFFIX_ID,
        label: account_alias.canonical_text(),
    };
    if account_record.selector != account_selector
        || account_record.name_hash != account_selector.name_hash()
        || !matches!(account_record.status, NameStatus::Active)
        || account_record.ownership_generation == 0
        || account_record.registered_at_ms > now_ms
        || account_record.expires_at_ms <= now_ms
    {
        return Ok(ExistingPrivateNamespace::Conflict(
            ExistingNamespaceConflict::Inactive,
        ));
    }
    if within_renewal_window(account_record.expires_at_ms, now_ms) {
        return Ok(ExistingPrivateNamespace::RenewalDue {
            resource: "account_alias",
            expires_at_ms: account_record.expires_at_ms,
        });
    }
    Ok(ExistingPrivateNamespace::Active {
        dataspace_expires_at_ms: record.expires_at_ms,
        account_alias_expires_at_ms: account_record.expires_at_ms,
        catalog: admission,
    })
}

/// Whether a lease ends within [`EXISTING_LEASE_RENEWAL_WINDOW_MS`] of `now_ms`.
#[must_use]
pub fn within_renewal_window(expires_at_ms: u64, now_ms: u64) -> bool {
    expires_at_ms.saturating_sub(now_ms) < EXISTING_LEASE_RENEWAL_WINDOW_MS
}

/// Read current policy and resolve a full domain into one bounded, owner-bound native request.
///
/// The exact network/profile is checked at the configured HTTPS origin (or explicit loopback).
/// Quote time comes from a fresh native status snapshot. The native setup planner independently
/// revalidates the retained name/id pair, ownership, active policy and exact rent before signing.
/// This function never creates a transaction, submits, or writes a journal.
///
/// # Errors
/// Rejects malformed domains, changed network/profile, inactive or inconsistent names/policy,
/// unavailable one-year terms, stale reads, invalid payment currency and unrepresentable deadlines.
pub fn prepare_domain_request(config: &Config, domain: &str) -> Result<DomainNamespaceQuote> {
    let domain =
        DomainId::parse_fully_qualified(domain).wrap_err("namespace must be domain.dataspace")?;
    let account_profile = config.account_chain_discriminant;
    let _profile = ChainDiscriminantGuard::enter(account_profile);
    let bootstrap = blocking::account_bootstrap::Client::new(
        config.torii_api_url.clone(),
        config.torii_request_timeout,
    )?;
    let capabilities = bootstrap.capabilities()?;
    if capabilities.network_id != config.network_id
        || capabilities.network_prefix != account_profile
    {
        return Err(eyre!(
            "namespace endpoint changed the wallet's exact network or account profile"
        ));
    }
    let client = blocking::Client::new(config.clone())?;
    let status = client
        .status()
        .get()
        .wrap_err("read current namespace network time and catalog")?;
    let started = Instant::now();
    let name = domain.dataspace().as_ref();
    let catalog_id = catalog_dataspace(&status.dataspace_catalog, name)?;
    let dataspace_id = if let Some(id) = catalog_id {
        id
    } else if name == "universal" {
        DataSpaceId::UNIVERSAL
    } else {
        let record = client
            .client()
            .sns()
            .get_name(SnsNamespacePath::Dataspace, name)
            .wrap_err("resolve active namespace dataspace")?;
        active_dataspace(&record, name, status.observed_at_ms)?
    };
    if name == "universal" && dataspace_id != DataSpaceId::UNIVERSAL {
        return Err(eyre!(
            "public catalog remapped the reserved universal dataspace"
        ));
    }
    let policy = client
        .client()
        .sns()
        .get_policy(DOMAIN_NAME_SUFFIX_ID)
        .wrap_err("read current domain namespace pricing policy")?;
    let quote = quote_domain(
        &policy,
        domain,
        dataspace_id,
        config.account.clone(),
        status.observed_at_ms,
        config.transaction_ttl,
    )?;
    let lifetime = quote.valid_until_ms - status.observed_at_ms;
    if started.elapsed().as_millis() >= u128::from(lifetime / 2) {
        return Err(eyre!(
            "namespace reads consumed the rent quote lifetime; retry with a fresh policy"
        ));
    }
    Ok(quote)
}

fn catalog_dataspace(
    catalog: &[NexusDataspaceCatalogStatus],
    name: &str,
) -> Result<Option<DataSpaceId>> {
    let mut found = None;
    for entry in catalog.iter().filter(|entry| entry.alias == name) {
        let id = DataSpaceId::new(entry.dataspace_id);
        if found.is_some_and(|previous| previous != id) {
            return Err(eyre!(
                "public catalog contains conflicting ids for dataspace `{name}`"
            ));
        }
        found = Some(id);
    }
    if let Some(id) = found
        && catalog
            .iter()
            .any(|entry| entry.dataspace_id == id.as_u64() && entry.alias != name)
    {
        return Err(eyre!(
            "public catalog maps dataspace id {id} to more than one name"
        ));
    }
    Ok(found)
}

fn active_dataspace(record: &NameRecordV1, name: &str, now_ms: u64) -> Result<DataSpaceId> {
    let expected = NameSelectorV1::new(DATASPACE_ALIAS_SUFFIX_ID, name)?;
    if record.selector != expected
        || record.name_hash != expected.name_hash()
        || !matches!(record.status, NameStatus::Active)
        || record.ownership_generation == 0
        || record.registered_at_ms > now_ms
        || record.expires_at_ms <= now_ms
    {
        return Err(eyre!(
            "dataspace lookup is not the exact active SNS name `{name}`"
        ));
    }
    // This canonical SNS metadata field pins preconfigured numeric mappings. Names without it
    // use the protocol selector-derived id; the planner checks both live catalog directions.
    if let Some(value) = record.metadata.get("sns.dataspace_id") {
        return Ok(DataSpaceId::new(
            norito::json::from_str::<u64>(value.get())
                .wrap_err("dataspace record has invalid numeric mapping")?,
        ));
    }
    Ok(DataSpaceId::from_hash(&expected.name_hash()))
}

fn quote_domain(
    policy: &SuffixPolicyV1,
    domain: DomainId,
    dataspace_id: DataSpaceId,
    owner: AccountId,
    observed_at_ms: u64,
    ttl: Duration,
) -> Result<DomainNamespaceQuote> {
    if observed_at_ms == 0 {
        return Err(eyre!(
            "namespace status did not provide a current network timestamp"
        ));
    }
    let lifetime_ms = u64::try_from(ttl.as_millis())
        .unwrap_or(u64::MAX)
        .min(MAX_QUOTE_LIFETIME_MS);
    if lifetime_ms < 1_000 {
        return Err(eyre!(
            "namespace transaction lifetime must be at least one second"
        ));
    }
    let valid_until_ms = observed_at_ms
        .checked_add(lifetime_ms)
        .ok_or_else(|| eyre!("namespace quote deadline overflow"))?;
    let selector = NameSelectorV1::new(DOMAIN_NAME_SUFFIX_ID, domain.to_string())?;
    let price = quote_lease_price(policy, &selector, 1, None)?;
    let guard = AliasQuoteGuardV1 {
        expected_policy_version: policy.policy_version,
        expected_payment_asset: price.payment_asset.clone(),
        max_amount: price.amount.clone(),
        valid_until_ms,
    };
    Ok(DomainNamespaceQuote {
        domain: domain.to_string(),
        rent: price.amount,
        payment_asset: price.payment_asset,
        valid_until_ms,
        request: AliasSetupPlanRequestV1::new(vec![EnsureAlias::new(
            AliasIntentV1::Domain(AliasDomainIntentV1 {
                domain: ResolvedDomainV1::new(domain, dataspace_id),
                owner,
            }),
            AliasLeaseAcquisitionV1::new(1, Some(price.pricing_class)),
            guard,
        )]),
    })
}

#[cfg(test)]
mod tests;
