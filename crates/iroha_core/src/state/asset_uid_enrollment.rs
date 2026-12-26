//! Explicit classification and reconciliation for mandatory asset UID enrollment.

use super::*;
use iroha_data_model::{
    asset::{
        AssetBalanceScope,
        uid_enrollment::{AssetUidEnrollmentV1, AssetUidSystemAccountV1},
    },
    isi::error::InstructionExecutionError,
};

pub const ENROLLMENT_ROOT: &str = "asset_uid_enrollment_v1/";
pub const SYSTEM_ROOT: &str = "asset_uid_system_v1/";
type Error = InstructionExecutionError;

fn reject(message: impl Into<String>) -> Error {
    Error::InvariantViolation(message.into().into())
}

fn definition_digest(definition: &AssetDefinitionId) -> String {
    hex::encode(super::canonical_text_digest::definition(definition).as_ref())
}

fn account_digest(account: &AccountId) -> String {
    hex::encode(super::canonical_text_digest::account(account).as_ref())
}

pub fn enrollment_key(definition: &AssetDefinitionId) -> StatePath {
    format!("{ENROLLMENT_ROOT}{}", definition_digest(definition))
        .parse()
        .expect("fixed native asset enrollment path")
}

#[cfg(test)]
#[test]
fn enrollment_keys_keep_the_original_identifier_text_digest_spelling() {
    use iroha_test_samples::ALICE_ID;
    let definition = AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::try_new("retail", "bank").expect("test domain"),
        "kina".parse().expect("asset name"),
    );
    let text_digest = |text: String| hex::encode(Hash::new(text.as_bytes()).as_ref());
    let d = text_digest(definition.to_string());
    let a = text_digest(ALICE_ID.to_string());
    let path = |text: String| text.parse::<StatePath>().expect("test path");
    for _repeat in 0..2 {
        assert_eq!(definition_digest(&definition), d);
        assert_eq!(account_digest(&ALICE_ID), a);
        assert_eq!(
            enrollment_key(&definition),
            path(format!("{ENROLLMENT_ROOT}{d}"))
        );
        assert_eq!(
            system_key(&definition, &ALICE_ID),
            path(format!("{SYSTEM_ROOT}{d}/{a}"))
        );
    }
}

pub fn system_key(definition: &AssetDefinitionId, account: &AccountId) -> StatePath {
    format!(
        "{SYSTEM_ROOT}{}/{}",
        definition_digest(definition),
        account_digest(account)
    )
    .parse()
    .expect("fixed native system enrollment path")
}

fn read<T>(world: &impl WorldReadOnly, key: &StatePath) -> Result<Option<T>, Error>
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    read_with_owner(world, key, None)
}

fn read_with_owner<T>(
    world: &impl WorldReadOnly,
    key: &impl AsRef<str>,
    owner: Option<&WorldTransaction<'_, '_>>,
) -> Result<Option<T>, Error>
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    world
        .smart_contract_state()
        .get(key.as_ref())
        .map(|bytes| {
            crate::execution_attempt::canonical_policy_decode(
                owner,
                bytes,
                norito::canonical_decode_limits(bytes.len()),
            )
            .map_err(|error| {
                let rejected = |error: norito::CanonicalDecodeControlError| {
                    reject(format!("invalid native enrollment state: {error}"))
                };
                match owner {
                    Some(owner) => owner.attempt_error_to_instruction_error(
                        crate::execution_attempt::canonical_decode_control_attempt_error(
                            error, rejected,
                        ),
                    ),
                    None => rejected(error),
                }
            })
        })
        .transpose()
}

pub fn enrollment(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
) -> Result<Option<AssetUidEnrollmentV1>, Error> {
    enrollment_with_owner(world, definition, None)
}

/// Read enrollment while retaining a transaction's original local decode refusal.
pub fn enrollment_with_owner(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    owner: Option<&WorldTransaction<'_, '_>>,
) -> Result<Option<AssetUidEnrollmentV1>, Error> {
    // No canonical enrollment can exist outside this prefix. Any candidate
    // still requires the exact key, original decode owner and field checks.
    if !super::canonical_text_digest::has_prefix(world.smart_contract_state(), ENROLLMENT_ROOT) {
        return Ok(None);
    }
    let value: Option<AssetUidEnrollmentV1> = read_with_owner(
        world,
        &super::asset_context_keys::uid_definition_text(ENROLLMENT_ROOT, definition),
        owner,
    )?;
    if value
        .as_ref()
        .is_some_and(|v| v.asset_definition_id != *definition || v.activated_at_height == 0)
    {
        return Err(reject(
            "native asset enrollment differs from its canonical key",
        ));
    }
    Ok(value)
}

#[cfg(test)]
#[test]
fn enrollment_observes_live_rows_and_retains_the_decode_owner() {
    use crate::smartcontracts::isi::sccp::test_support::{blank_state, header};

    let definition = iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
    let state = blank_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let path = enrollment_key(&definition);
    let read =
        |world: &WorldTransaction<'_, '_>| enrollment_with_owner(world, &definition, Some(world));
    assert_eq!(read(&tx.world).unwrap(), None);
    tx.world.smart_contract_state.insert(
        format!("{ENROLLMENT_ROOT}neighbour").parse().unwrap(),
        vec![1],
    );
    assert_eq!(read(&tx.world).unwrap(), None);
    tx.world.smart_contract_state.insert(path.clone(), vec![1]);
    assert!(read(&tx.world).is_err());
    assert!(!tx.is_execution_deferred());

    let row = AssetUidEnrollmentV1 {
        asset_definition_id: definition.clone(),
        activated_at_height: 2,
    };
    tx.world
        .smart_contract_state
        .insert(path.clone(), norito::to_bytes(&row).unwrap());
    assert_eq!(read(&tx.world).unwrap(), Some(row));
    let limits = norito::DecodeLimits::new(0, 0, 0, 0, 0);
    assert!(norito::with_decode_limits_scope(limits, || read(&tx.world)).is_err());
    assert!(tx.is_execution_deferred());
    assert!(
        tx.borrow_execution_deferral()
            .unwrap()
            .decode_refusal()
            .is_some()
    );
}

pub fn system(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> Result<Option<AssetUidSystemAccountV1>, Error> {
    system_with_owner(world, definition, account, None)
}

pub(crate) fn system_with_owner(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
    owner: Option<&WorldTransaction<'_, '_>>,
) -> Result<Option<AssetUidSystemAccountV1>, Error> {
    let value: Option<AssetUidSystemAccountV1> =
        read_with_owner(world, &system_key(definition, account), owner)?;
    if value.as_ref().is_some_and(|v| {
        v.asset_definition_id != *definition || v.account_id != *account || v.revision == 0
    }) {
        return Err(reject(
            "native system enrollment differs from its canonical key",
        ));
    }
    Ok(value)
}

/// Beneficial categories never overlap, including revoked institutional records.
pub enum BeneficialEnrollment {
    Retail,
    Fi { enabled: bool },
    System { enabled: bool },
}

pub fn beneficial(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> Result<Option<BeneficialEnrollment>, Error> {
    beneficial_with_owner(world, definition, account, None)
}

/// Resolve categories in their existing order without losing transaction-local refusals.
pub fn beneficial_with_owner(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
    owner: Option<&WorldTransaction<'_, '_>>,
) -> Result<Option<BeneficialEnrollment>, Error> {
    let retail = match owner {
        Some(owner) => {
            super::asset_uid::member_policy_with_owner(world, definition, account, owner)?.is_some()
        }
        None => super::asset_uid::member_policy(world, definition, account)?.is_some(),
    };
    let (fi, system) = if let Some(owner) = owner {
        use iroha_data_model::asset::uid::AllocatedAssetEnrollmentV1;
        let key = super::asset_context_keys::uid_account_text(
            super::asset_fi::FI_ROOT,
            definition,
            account,
        );
        let fi = world
            .smart_contract_state()
            .get(key.as_ref())
            .map(|bytes| {
                super::asset_uid::decode_admitted(
                    owner,
                    bytes,
                    AllocatedAssetEnrollmentV1::decode_fi,
                )
            })
            .transpose()?;
        if fi.as_ref().is_some_and(|v| {
            v.asset_definition_id != *definition || &v.account != account || v.revision == 0
        }) {
            return Err(reject("native FI record differs from its canonical key"));
        }
        let key = super::asset_context_keys::uid_account_text(SYSTEM_ROOT, definition, account);
        let system = world
            .smart_contract_state()
            .get(key.as_ref())
            .map(|bytes| {
                super::asset_uid::decode_admitted(
                    owner,
                    bytes,
                    AllocatedAssetEnrollmentV1::decode_system,
                )
            })
            .transpose()?;
        if system.as_ref().is_some_and(|v| {
            v.asset_definition_id != *definition || &v.account != account || v.revision == 0
        }) {
            return Err(reject(
                "native system enrollment differs from its canonical key",
            ));
        }
        (fi.map(|v| v.enabled), system.map(|v| v.enabled))
    } else {
        (
            super::asset_fi::fi(world, definition, account)?.map(|v| v.enabled),
            system(world, definition, account)?.map(|v| v.enabled),
        )
    };
    if usize::from(retail) + usize::from(fi.is_some()) + usize::from(system.is_some()) > 1 {
        return Err(reject("asset enrollment categories overlap"));
    }
    Ok(if retail {
        Some(BeneficialEnrollment::Retail)
    } else if let Some(enabled) = fi {
        Some(BeneficialEnrollment::Fi { enabled })
    } else {
        system.map(|enabled| BeneficialEnrollment::System { enabled })
    })
}

/// New ordinary monetary use requires current eligibility at both boundaries.
/// Native retained-payer returns use their separate sealed custody path.
pub fn require_active_beneficial(world: &impl WorldReadOnly, id: &AssetId) -> Result<(), Error> {
    require_active_beneficial_with_owner(world, id, None)
}

/// Apply ordinary monetary enrollment checks with the transaction's decode owner.
pub fn require_active_beneficial_with_owner(
    world: &impl WorldReadOnly,
    id: &AssetId,
    owner: Option<&WorldTransaction<'_, '_>>,
) -> Result<(), Error> {
    if enrollment_with_owner(world, id.definition(), owner)?.is_none() {
        return Ok(());
    }
    if id.scope() != &AssetBalanceScope::Global {
        return Err(reject("enrolled asset requires exact Global balances"));
    }
    match beneficial_with_owner(world, id.definition(), id.account(), owner)? {
        Some(
            BeneficialEnrollment::Retail
            | BeneficialEnrollment::Fi { enabled: true }
            | BeneficialEnrollment::System { enabled: true },
        ) => Ok(()),
        Some(_) => Err(reject("institutional asset enrollment is disabled")),
        None => Err(reject(
            "asset account requires explicit UID or institutional enrollment",
        )),
    }
}

/// Activation examines every existing positive balance, never only the UID roster.
/// Native custody is recognized from its retained record and exact original payer.
///
/// This is also the snapshot invariant: revocation does not make existing funds
/// disappear or reclassify them as retail. A stale institutional approval stops
/// new movements while preserving the retained institutional ownership category.
/// A transaction passes itself as `owner`, so a refused local read defers it.
pub fn validate_reconciliation(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    owner: Option<&WorldTransaction<'_, '_>>,
) -> Result<(), Error> {
    let beneficial = |account: &AccountId| beneficial_with_owner(world, definition, account, owner);
    // Build one borrowed index for the exact asset. Each retained row is visited
    // once; activation must not rescan all escrows for every positive holder.
    let mut custody = BTreeMap::new();
    for (_, record) in world.asset_escrows().iter() {
        if record.asset_definition != *definition {
            continue;
        }
        if custody.insert(&record.custody, record).is_some()
            || beneficial(&record.custody)?.is_some()
        {
            return Err(reject("asset custody classification is ambiguous"));
        }
        if !record.remaining_amount.is_zero() {
            let id = AssetId::new(definition.clone(), record.custody.clone());
            if world
                .assets()
                .get(&id)
                .is_none_or(|value| value.as_ref() != &record.remaining_amount)
                || beneficial(&record.seller)?.is_none()
            {
                return Err(reject("unresolved native custody is not fully reconciled"));
            }
        }
    }
    for asset in world.asset_entries_by_definition_iter(definition) {
        let id = asset.id();
        if asset.value().as_ref().is_zero() {
            continue;
        }
        if id.scope() != &AssetBalanceScope::Global {
            return Err(reject(
                "positive non-Global balance blocks UID enrollment activation",
            ));
        }
        if beneficial(id.account())?.is_some() {
            continue;
        }
        let record = custody.get(id.account()).ok_or_else(|| {
            reject("unclassified positive balance blocks UID enrollment activation")
        })?;
        if record.remaining_amount.is_zero()
            || asset.value().as_ref() != &record.remaining_amount
            || beneficial(&record.seller)?.is_none()
        {
            return Err(reject(
                "unreconciled native custody blocks UID enrollment activation",
            ));
        }
    }
    Ok(())
}

pub fn validate_persistence(world: &impl WorldReadOnly) -> Result<(), Error> {
    for (key, _) in world.smart_contract_state().iter() {
        if key.as_ref().starts_with(ENROLLMENT_ROOT) {
            let value: AssetUidEnrollmentV1 =
                read(world, key)?.ok_or_else(|| reject("missing enrollment state"))?;
            if *key != enrollment_key(&value.asset_definition_id)
                || enrollment(world, &value.asset_definition_id)?.as_ref() != Some(&value)
            {
                return Err(reject("invalid retained asset enrollment"));
            }
            world.asset_definition(&value.asset_definition_id)?;
            validate_reconciliation(world, &value.asset_definition_id, None)?;
        } else if key.as_ref().starts_with(SYSTEM_ROOT) {
            let value: AssetUidSystemAccountV1 =
                read(world, key)?.ok_or_else(|| reject("missing system enrollment"))?;
            if *key != system_key(&value.asset_definition_id, &value.account_id)
                || system(world, &value.asset_definition_id, &value.account_id)?.as_ref()
                    != Some(&value)
            {
                return Err(reject("invalid retained system enrollment"));
            }
            world.asset_definition(&value.asset_definition_id)?;
            world.account(&value.account_id)?;
            beneficial(world, &value.asset_definition_id, &value.account_id)?;
            if world
                .asset_escrows()
                .iter()
                .any(|(_, record)| record.custody == value.account_id)
            {
                return Err(reject(
                    "native custody cannot be an institutional system account",
                ));
            }
        }
    }
    Ok(())
}

/// Retained enrollment cannot be discarded by deleting its definition or account.
pub fn retained(
    world: &impl WorldReadOnly,
    definition: Option<&AssetDefinitionId>,
    account: Option<&AccountId>,
) -> Result<bool, Error> {
    for (key, _) in world.smart_contract_state().iter() {
        if key.as_ref() == ENROLLMENT_ROOT.trim_end_matches('/')
            || key.as_ref().starts_with(ENROLLMENT_ROOT)
        {
            let value: AssetUidEnrollmentV1 =
                read(world, key)?.ok_or_else(|| reject("missing retained asset enrollment"))?;
            if definition == Some(&value.asset_definition_id) {
                return Ok(true);
            }
        } else if key.as_ref() == SYSTEM_ROOT.trim_end_matches('/')
            || key.as_ref().starts_with(SYSTEM_ROOT)
        {
            let value: AssetUidSystemAccountV1 =
                read(world, key)?.ok_or_else(|| reject("missing retained system enrollment"))?;
            if definition == Some(&value.asset_definition_id) || account == Some(&value.account_id)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
#[test]
fn sccp_uid_institutional_eligibility_matches_current_rows_and_refuses_overlap() {
    use crate::smartcontracts::isi::sccp::test_support::{authority, blank_state, header};
    use iroha_data_model::asset::fi_link::AssetFiV1;
    let definition = iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
    let account = authority(13);
    let state = blank_state();
    let mut block = state.block(header(2));
    let fi = AssetFiV1 {
        asset_definition_id: definition.clone(),
        fi_account_id: account.clone(),
        revision: 3,
        enabled: false,
    };
    let system = AssetUidSystemAccountV1 {
        asset_definition_id: definition.clone(),
        account_id: account.clone(),
        revision: 7,
        enabled: true,
    };
    let fi_path = super::asset_fi::fi_key(&definition, &account);
    let system_path = system_key(&definition, &account);
    assert_eq!(
        super::asset_context_keys::uid_definition_text(ENROLLMENT_ROOT, &definition).as_ref(),
        enrollment_key(&definition).as_ref()
    );
    block
        .world
        .smart_contract_state
        .insert(fi_path, norito::encode_canonical(&fi).unwrap());
    {
        let tx = block.transaction();
        assert!(matches!(
            beneficial_with_owner(tx.world(), &definition, &account, Some(tx.world())).unwrap(),
            Some(BeneficialEnrollment::Fi { enabled: false })
        ));
        assert!(!tx.is_execution_deferred());
    }
    block
        .world
        .smart_contract_state
        .insert(system_path, norito::encode_canonical(&system).unwrap());
    let tx = block.transaction();
    let rejected = beneficial_with_owner(tx.world(), &definition, &account, Some(tx.world()))
        .err()
        .unwrap();
    assert_eq!(
        rejected.to_string(),
        beneficial(tx.world(), &definition, &account)
            .err()
            .unwrap()
            .to_string()
    );
    assert!(!tx.is_execution_deferred());
}
