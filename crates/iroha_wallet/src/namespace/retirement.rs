//! Owner-bound retirement of a catalogued parent dataspace, read before its name is re-admitted
//! as an independently operated private root.
//!
//! A parent lists a dataspace alias in its physical catalog because it executed that dataspace on
//! its own lanes. Retirement never removes the catalog entry: the parent's `/status` keeps listing
//! it. The exact current SNS owner instead signs the reserved `nexus_dataspace_retirement_v1`
//! request, and the parent appends one entry to the protected custom parameter
//! `nexus_dataspace_retirements_v1` (a direct `SetParameter` of the record is always refused):
//!
//! ```json
//! {"retired":[{"alias":"cbsi","dataspace_id":6983892400042691068,"lanes":[6],"owner":"<I105>",
//!   "ownership_generation":1,"retirement_height":12700}],"version":1}
//! ```
//!
//! The parent then admits `RegisterPrivateDataspace` for the retired identity only for the
//! retiring owner at the recorded ownership generation, in a block after `retirement_height`
//! (`docs/source/dataspace_retirement.md` on the parent branch).
//!
//! [`read_parent_retirements`] reads that record from the same signed `FindParameters` result
//! the parent serves at `GET /v1/parameters`, and [`admit_catalog_collision`] is the single
//! preflight admission rule. These observations precede any paid operation and do not
//! authenticate parent finality; parent execution enforces the same conditions itself.

use eyre::{Result, WrapErr as _, eyre};
use iroha::client::Client;
use iroha_data_model::{
    account::AccountId,
    parameter::{CustomParameterId, Parameters},
    query::executor::FindParameters,
    sns::{NameRecordV1, NameStatus},
};
use iroha_model_base::topology::DataSpaceId;
use iroha_torii_shared::status::NexusDataspaceCatalogStatus;
use norito::json::Value;

/// Protected parent custom parameter holding every committed dataspace retirement.
pub const DATASPACE_RETIREMENTS_PARAMETER: &str = "nexus_dataspace_retirements_v1";
/// The only retirement record layout version this reader accepts.
pub const DATASPACE_RETIREMENTS_VERSION: u64 = 1;
/// Upper bound on retained retirement entries accepted from one parent observation.
const MAX_RETIREMENT_RECORDS: usize = 4096;
const RECORD_FIELDS: [&str; 2] = ["retired", "version"];
const ENTRY_FIELDS: [&str; 6] = [
    "alias",
    "dataspace_id",
    "lanes",
    "owner",
    "ownership_generation",
    "retirement_height",
];

/// One committed owner-bound retirement of a catalogued parent dataspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogRetirementV1 {
    /// Retired physical dataspace identity; its catalog descriptor stays in place.
    pub dataspace_id: DataSpaceId,
    /// Canonical alias at retirement.
    pub alias: String,
    /// SNS owner that signed the retirement.
    pub owner: AccountId,
    /// SNS ownership generation at retirement; re-admission must present the same one.
    pub ownership_generation: u64,
    /// Physical lanes whose parent execution authority was retired, strictly ascending.
    pub lanes: Vec<u32>,
    /// Height of the accepted retirement block; re-admission needs a later block.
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
/// A name absent from the catalog is independent. A catalogued name is admitted only when every
/// listed entry is this exact alias/identifier pair, the current SNS dataspace lease is active
/// and held by `owner` (the signer), exactly one retirement entry names this alias or
/// identifier, that entry is this exact pair retired by `owner` at the lease's current
/// ownership generation, and `parent_height` is above its `retirement_height`.
///
/// # Errors
/// Refuses another physical dataspace sharing the alias or identifier, a missing, inactive or
/// foreign lease, a missing or ambiguous retirement, another owner or generation, and a
/// retirement that is not yet below the parent's current height.
pub fn admit_catalog_collision(
    catalog: &[NexusDataspaceCatalogStatus],
    retirements: &[CatalogRetirementV1],
    alias: &str,
    dataspace_id: DataSpaceId,
    owner: &AccountId,
    record: Option<&NameRecordV1>,
    parent_height: u64,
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
    let Some(lease) = record.filter(|record| {
        record.owner == *owner
            && matches!(record.status, NameStatus::Active)
            && record.ownership_generation != 0
    }) else {
        return Err(eyre!(
            "dataspace `{alias}` is a physical parent dataspace; only its active lease owner can re-admit it after retirement"
        ));
    };
    let matching = retirements
        .iter()
        .filter(|retirement| retirement.alias == alias || retirement.dataspace_id == dataspace_id)
        .collect::<Vec<_>>();
    let retirement = match matching.as_slice() {
        [retirement] => *retirement,
        [] => {
            return Err(eyre!(
                "the parent still executes dataspace `{alias}` from its physical catalog; retire it for this owner first"
            ));
        }
        _ => {
            return Err(eyre!(
                "more than one parent retirement entry names dataspace `{alias}`"
            ));
        }
    };
    if retirement.alias != alias || retirement.dataspace_id != dataspace_id {
        return Err(eyre!(
            "the parent retirement entry for `{alias}` names another alias or identifier"
        ));
    }
    if retirement.owner != *owner || retirement.owner != lease.owner {
        return Err(eyre!(
            "dataspace `{alias}` was retired by another owner than the current lease owner and signer"
        ));
    }
    if retirement.ownership_generation != lease.ownership_generation {
        return Err(eyre!(
            "dataspace `{alias}` was retired at ownership generation {}, but the lease is at generation {}",
            retirement.ownership_generation,
            lease.ownership_generation
        ));
    }
    if parent_height <= retirement.retirement_height {
        return Err(eyre!(
            "dataspace `{alias}` retirement at height {} is not yet below the parent's current height {parent_height}",
            retirement.retirement_height
        ));
    }
    Ok(CatalogAdmission::Retired(retirement.clone()))
}

/// Read the parent's committed retirement record through one signed parameters query.
///
/// The caller bounds `client` with its absolute request deadline and enters its account
/// profile. A parent without any retirement has no record and reports none.
///
/// # Errors
/// Query failure, or a record with another version or a malformed entry.
pub fn read_parent_retirements(client: &Client) -> Result<Vec<CatalogRetirementV1>> {
    let parameters = client
        .query_single(FindParameters)
        .wrap_err("read parent parameters")?;
    parent_retirements(&parameters)
}

/// Extract the retirement record from already-read parent parameters.
///
/// # Errors
/// A record with another version or a malformed entry. An absent record is not an error.
pub fn parent_retirements(parameters: &Parameters) -> Result<Vec<CatalogRetirementV1>> {
    let id: CustomParameterId = DATASPACE_RETIREMENTS_PARAMETER
        .parse()
        .map_err(|_| eyre!("dataspace retirement parameter identifier is invalid"))?;
    let Some(custom) = parameters.custom().get(&id) else {
        return Ok(Vec::new());
    };
    parse_dataspace_retirements(custom.payload().get())
}

/// Decode a `nexus_dataspace_retirements_v1` payload exactly.
///
/// Only version 1 is accepted, and neither the record nor an entry may carry fields beyond the
/// parent's layout. Integers are exact JSON numbers; `owner` is an I105 literal decoded under
/// the caller's account profile.
///
/// # Errors
/// Non-JSON, another or missing version, unknown or missing fields, or an invalid entry.
pub fn parse_dataspace_retirements(payload: &str) -> Result<Vec<CatalogRetirementV1>> {
    let malformed = || eyre!("dataspace retirement record is malformed");
    let value: Value =
        norito::json::from_str(payload).wrap_err("dataspace retirement record is not JSON")?;
    let record = value.as_object().ok_or_else(malformed)?;
    let version = record
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(malformed)?;
    if version != DATASPACE_RETIREMENTS_VERSION {
        return Err(eyre!(
            "unsupported dataspace retirement record version {version}"
        ));
    }
    exact_fields(&value, &RECORD_FIELDS)?;
    let retired = record
        .get("retired")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?;
    if retired.len() > MAX_RETIREMENT_RECORDS {
        return Err(eyre!("dataspace retirement record exceeds its bound"));
    }
    retired.iter().map(parse_retirement_entry).collect()
}

fn exact_fields(value: &Value, fields: &[&str]) -> Result<()> {
    let object = value
        .as_object()
        .ok_or_else(|| eyre!("dataspace retirement record is malformed"))?;
    if object.len() != fields.len() || fields.iter().any(|field| !object.contains_key(*field)) {
        return Err(eyre!(
            "dataspace retirement record has unknown or missing fields"
        ));
    }
    Ok(())
}

fn parse_retirement_entry(value: &Value) -> Result<CatalogRetirementV1> {
    let malformed = || eyre!("dataspace retirement entry is malformed");
    exact_fields(value, &ENTRY_FIELDS)?;
    let entry = value.as_object().ok_or_else(malformed)?;
    let number = |field: &str| {
        entry
            .get(field)
            .and_then(Value::as_u64)
            .ok_or_else(malformed)
    };
    let dataspace_id = number("dataspace_id")?;
    let ownership_generation = number("ownership_generation")?;
    let retirement_height = number("retirement_height")?;
    let alias = entry
        .get("alias")
        .and_then(Value::as_str)
        .ok_or_else(malformed)?;
    let owner: AccountId =
        norito::json::from_value(entry.get("owner").cloned().ok_or_else(malformed)?)
            .map_err(|_| malformed())?;
    let lanes = entry
        .get("lanes")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?
        .iter()
        .map(|lane| {
            lane.as_u64()
                .and_then(|lane| u32::try_from(lane).ok())
                .ok_or_else(malformed)
        })
        .collect::<Result<Vec<_>>>()?;
    if dataspace_id == DataSpaceId::UNIVERSAL.as_u64()
        || alias.is_empty()
        || alias == "universal"
        || ownership_generation == 0
        || retirement_height <= 1
        || lanes.contains(&0)
        || lanes.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(malformed());
    }
    Ok(CatalogRetirementV1 {
        dataspace_id: DataSpaceId::new(dataspace_id),
        alias: alias.to_owned(),
        owner,
        ownership_generation,
        lanes,
        retirement_height,
    })
}
