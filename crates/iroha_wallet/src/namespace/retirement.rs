//! Owner-bound retirement of a physical parent dataspace, read before its name is re-admitted
//! as an independently operated private root.
//!
//! A parent can list a dataspace alias in its physical catalog because it once executed that
//! dataspace on its own lanes. Re-admitting the same SNS name as a private root is allowed only
//! after the current lease owner has retired that physical execution for exactly this owner and
//! ownership generation. The parent-side representation is still being finalised, so every
//! assumption about it is confined to this module:
//!
//! - [`CatalogRetirementV1`] mirrors the owner-signed
//!   `RuntimeDataSpaceRetirementV1 { dataspace_id, alias, owner, expected_ownership_generation }`
//!   design (commit `94997abd8f`), together with the committed retirement height.
//! - [`read_parent_retirements`] provisionally reads the `retired_dataspaces` history of the
//!   committed `nexus_runtime_catalog_v1` custom parameter. A parent without that field reports
//!   no retirements.
//! - Callers consume only [`admit_catalog_collision`], which never weakens the ordinary refusal
//!   of a still-executing physical dataspace.
//!
//! These are read-only preflight observations made before any paid operation. They do not
//! authenticate parent finality; the parent's `RegisterPrivateDataspace` must independently
//! enforce retirement, ownership and generation in committed state.
//!
//! TODO(parent-catalog-retirement): replace [`read_parent_retirements`] and
//! [`parse_runtime_catalog_retirements`] with the final parent read (runtime catalog or lifecycle
//! state) and its typed record once the parent format is fixed. Keep [`admit_catalog_collision`]
//! as the single admission rule.

use eyre::{Result, WrapErr as _, eyre};
use iroha::client::Client;
use iroha_data_model::{
    account::AccountId,
    parameter::CustomParameterId,
    query::executor::FindParameters,
    sns::{NameRecordV1, NameStatus},
};
use iroha_model_base::topology::DataSpaceId;
use iroha_torii_shared::status::NexusDataspaceCatalogStatus;
use norito::json::Value;

/// Committed runtime-catalog custom parameter provisionally expected to carry retirements.
pub const RUNTIME_CATALOG_PARAMETER: &str = "nexus_runtime_catalog_v1";
/// Provisional field holding the retained retirement history inside that parameter.
pub const RETIRED_DATASPACES_FIELD: &str = "retired_dataspaces";
/// Upper bound on retained retirement records accepted from one parent observation.
const MAX_RETIREMENT_RECORDS: usize = 4096;

/// One owner-bound retirement of a physical parent dataspace from local execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogRetirementV1 {
    /// Physical dataspace identifier whose parent execution was retired.
    pub dataspace_id: DataSpaceId,
    /// Exact canonical SNS alias; the paid lease itself is retained by the owner.
    pub alias: String,
    /// Lease owner who signed the retirement.
    pub owner: AccountId,
    /// SNS ownership generation the owner held when retiring.
    pub expected_ownership_generation: u64,
    /// Committed parent height of the retirement; always post-genesis.
    pub retirement_height: u64,
}

/// How a private namespace relates to the parent's physical dataspace catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatalogAdmission {
    /// Neither the alias nor its derived identifier is listed by the parent catalog.
    Independent,
    /// The listed physical dataspace was retired for exactly this owner and lease generation.
    Retired(CatalogRetirementV1),
}

/// Whether the parent catalog lists the alias or its derived identifier.
#[must_use]
pub fn catalog_collides(
    catalog: &[NexusDataspaceCatalogStatus],
    alias: &str,
    dataspace_id: DataSpaceId,
) -> bool {
    catalog
        .iter()
        .any(|entry| entry.alias == alias || entry.dataspace_id == dataspace_id.as_u64())
}

/// Admit a private namespace against the parent's physical catalog.
///
/// A name absent from the catalog is independent. A listed name is admitted only when every
/// listed entry is this exact alias/identifier pair, the current SNS dataspace lease is active
/// for `owner`, and a retirement signed by `owner` for that lease generation is recorded.
///
/// # Errors
/// Refuses another physical dataspace sharing the alias or identifier, a missing, inactive or
/// foreign lease, and a missing, foreign or stale-generation retirement.
pub fn admit_catalog_collision(
    catalog: &[NexusDataspaceCatalogStatus],
    retirements: &[CatalogRetirementV1],
    alias: &str,
    dataspace_id: DataSpaceId,
    owner: &AccountId,
    record: Option<&NameRecordV1>,
) -> Result<CatalogAdmission> {
    if !catalog_collides(catalog, alias, dataspace_id) {
        return Ok(CatalogAdmission::Independent);
    }
    if catalog
        .iter()
        .filter(|entry| entry.alias == alias || entry.dataspace_id == dataspace_id.as_u64())
        .any(|entry| entry.alias != alias || entry.dataspace_id != dataspace_id.as_u64())
    {
        return Err(eyre!(
            "another physical parent dataspace uses alias `{alias}` or its derived identifier"
        ));
    }
    let Some(record) = record.filter(|record| {
        record.owner == *owner
            && matches!(record.status, NameStatus::Active)
            && record.ownership_generation != 0
    }) else {
        return Err(eyre!(
            "dataspace `{alias}` is still a physical parent dataspace; only its active lease owner can re-admit it after retirement"
        ));
    };
    let mut matching = retirements
        .iter()
        .filter(|retirement| retirement.dataspace_id == dataspace_id);
    let (Some(retirement), None) = (matching.next(), matching.next()) else {
        return Err(eyre!(
            "the parent still executes dataspace `{alias}` from its physical catalog; retire it for this owner first"
        ));
    };
    if retirement.alias != alias
        || retirement.owner != *owner
        || retirement.expected_ownership_generation != record.ownership_generation
        || retirement.retirement_height <= 1
    {
        return Err(eyre!(
            "the recorded retirement of dataspace `{alias}` belongs to another owner or lease generation"
        ));
    }
    Ok(CatalogAdmission::Retired(retirement.clone()))
}

/// Read the parent's retained retirement history through one signed parameters query.
///
/// The caller bounds `client` with its absolute request deadline and enters its account
/// profile. A parent whose runtime catalog has no retirement field reports none.
///
/// # Errors
/// Query failure or a malformed retirement record. An absent catalog parameter is not an error.
pub fn read_parent_retirements(client: &Client) -> Result<Vec<CatalogRetirementV1>> {
    let parameters = client
        .query_single(FindParameters)
        .wrap_err("read parent runtime catalog parameters")?;
    let id: CustomParameterId = RUNTIME_CATALOG_PARAMETER
        .parse()
        .map_err(|_| eyre!("runtime catalog parameter identifier is invalid"))?;
    let Some(custom) = parameters.custom().get(&id) else {
        return Ok(Vec::new());
    };
    parse_runtime_catalog_retirements(custom.payload().get())
}

/// Extract retirement records from a runtime-catalog JSON payload.
///
/// Unknown sibling fields are ignored deliberately: this provisional reader must tolerate the
/// parent's final layout while still refusing malformed retirement records.
///
/// # Errors
/// Non-object payloads, a non-array or oversized history, or a malformed record.
pub fn parse_runtime_catalog_retirements(payload: &str) -> Result<Vec<CatalogRetirementV1>> {
    let value: Value =
        norito::json::from_str(payload).wrap_err("runtime catalog parameter is not JSON")?;
    let object = value
        .as_object()
        .ok_or_else(|| eyre!("runtime catalog parameter must be a JSON object"))?;
    let Some(history) = object.get(RETIRED_DATASPACES_FIELD) else {
        return Ok(Vec::new());
    };
    let history = history
        .as_array()
        .ok_or_else(|| eyre!("runtime catalog retirement history must be an array"))?;
    if history.len() > MAX_RETIREMENT_RECORDS {
        return Err(eyre!("runtime catalog retirement history exceeds its bound"));
    }
    history.iter().map(parse_retirement_record).collect()
}

fn parse_retirement_record(value: &Value) -> Result<CatalogRetirementV1> {
    let malformed = || eyre!("runtime catalog retirement record is malformed");
    let record = value.as_object().ok_or_else(malformed)?;
    let retirement = record
        .get("retirement")
        .and_then(Value::as_object)
        .ok_or_else(malformed)?;
    let dataspace_id = retirement
        .get("dataspace_id")
        .and_then(Value::as_u64)
        .ok_or_else(malformed)?;
    let alias = retirement
        .get("alias")
        .and_then(Value::as_str)
        .ok_or_else(malformed)?;
    let owner: AccountId = norito::json::from_value(
        retirement
            .get("owner")
            .cloned()
            .ok_or_else(malformed)?,
    )
    .map_err(|_| malformed())?;
    let expected_ownership_generation = retirement
        .get("expected_ownership_generation")
        .and_then(Value::as_u64)
        .ok_or_else(malformed)?;
    let retirement_height = record
        .get("retirement_height")
        .and_then(Value::as_u64)
        .ok_or_else(malformed)?;
    if dataspace_id == DataSpaceId::UNIVERSAL.as_u64()
        || alias.is_empty()
        || expected_ownership_generation == 0
        || retirement_height <= 1
    {
        return Err(malformed());
    }
    Ok(CatalogRetirementV1 {
        dataspace_id: DataSpaceId::new(dataspace_id),
        alias: alias.to_owned(),
        owner,
        expected_ownership_generation,
        retirement_height,
    })
}
