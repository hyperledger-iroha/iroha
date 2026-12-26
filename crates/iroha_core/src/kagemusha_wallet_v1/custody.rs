//! Constant-time permanent reserve indexes used by the canonical asset movement owner.
//! These guards protect ordinary debits/retirement; they do not consult the offline blacklist.
use super::{storage, *};
use crate::state::WorldReadOnly;
use iroha_data_model::asset::{AssetDefinitionId, AssetId};
use mv::storage::StorageReadOnly as _;

/// An exact, unmetered key derivation. The surrounding row binds the
/// original inline Ed25519 account. No ownership or ledger facts are stored.
pub(crate) struct ReserveProjection {
    definition: AssetDefinitionId,
    scope: AssetBalanceScope,
    key: KagemushaWalletLedgerKeyV1,
}

fn projected_key(
    id: &AssetId,
    plan: Option<&crate::fastpq::PreparedTransferDigests>,
) -> Result<KagemushaWalletLedgerKeyV1> {
    let Some(slots) = plan
        .and_then(|plan| plan.reserve_projection(id.account()))
        .filter(|_| norito::core::effective_decode_flags().is_none())
    else {
        return storage::reserve_key(id);
    };
    for slot in slots {
        if let Some(row) = slot.get() {
            if &row.definition == id.definition() && &row.scope == id.scope() {
                return Ok(row.key);
            }
            continue;
        }
        let key = storage::reserve_key(id)?;
        // A concurrent fill can cost a later miss. Always use our own exact key.
        let _ = slot.set(ReserveProjection {
            definition: id.definition().clone(),
            scope: *id.scope(),
            key,
        });
        return Ok(key);
    }
    storage::reserve_key(id)
}

pub fn reserve_registration(
    world: &impl WorldReadOnly,
    id: &AssetId,
) -> Result<Option<Registration>> {
    reserve_registration_for_payment(world, id, None)
}

pub(crate) fn reserve_registration_for_payment(
    world: &impl WorldReadOnly,
    id: &AssetId,
    plan: Option<&crate::fastpq::PreparedTransferDigests>,
) -> Result<Option<Registration>> {
    let key = projected_key(id, plan)?;
    let Some(bytes) = world.kagemusha_wallet_ledger().get(&key) else {
        return Ok(None);
    };
    validate_row(&key, bytes)?;
    let owner: storage::ReserveOwner = storage::decode(bytes, 256)?;
    let key = storage::key(storage::REGISTRATION, owner.scheme, owner.asset);
    let bytes = world
        .kagemusha_wallet_ledger()
        .get(&key)
        .ok_or(Error::Unavailable)?;
    validate_row(&key, bytes)?;
    let registration: Registration = storage::decode(bytes, bytes.len())?;
    if *id != reserve_id(&registration) {
        return Err(Error::Binding);
    }
    Ok(Some(registration))
}
pub(super) fn reserve_id(registration: &Registration) -> AssetId {
    AssetId::with_scope(
        registration.asset.asset.clone(),
        registration.reserve.clone(),
        registration.balance_scope,
    )
}
pub fn is_reserve_account(world: &impl WorldReadOnly, account: &AccountId) -> Result<bool> {
    has_reference(world, &storage::reserve_account_key(account)?)
}
pub fn is_reserve_definition(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
) -> Result<bool> {
    has_reference(world, &storage::reserve_definition_key(definition)?)
}
fn has_reference(world: &impl WorldReadOnly, key: &KagemushaWalletLedgerKeyV1) -> Result<bool> {
    world
        .kagemusha_wallet_ledger()
        .get(key)
        .map(|bytes| validate_row(key, bytes))
        .transpose()
        .map(|value| value.is_some())
}

#[cfg(test)]
fn payment_plan() -> (crate::fastpq::PreparedTransferDigests, AssetId, AssetId) {
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        NetworkId,
        asset::instructions::TransferAsset,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
    let principal = AssetId::new(
        AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("nativepayment", "universal").unwrap(),
            "principal".parse().unwrap(),
        ),
        ALICE_ID.clone(),
    );
    let fee = AssetId::new(
        iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id(),
        ALICE_ID.clone(),
    );
    let signed = TransactionBuilder::new(
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"test genesis"))),
        ALICE_ID.clone(),
        FeePaymentIntent::authority(vec![], None),
    )
    .with_instructions([TransferAsset::asset_quantity(
        principal.clone(),
        iroha_primitives::numeric::Quantity::from(1_u32),
        BOB_ID.clone(),
    )])
    .sign(ALICE_KEYPAIR.private_key());
    let plan = crate::fastpq::PreparedTransferDigests::from_signed(
        (0_u8..12).map(|i| (Hash::new([i]), &signed)),
        None,
    );
    (plan, principal, fee)
}

#[test]
fn payment_projection_requires_the_exact_key_and_ambient_encoding() {
    use iroha_test_samples::{ALICE_ID, BOB_ID};
    let (plan, principal, fee) = payment_plan();
    let scoped = AssetId::with_scope(
        fee.definition().clone(),
        ALICE_ID.clone(),
        AssetBalanceScope::Dataspace(iroha_model_base::topology::DataSpaceId::new(3)),
    );
    let foreign = AssetId::new(fee.definition().clone(), BOB_ID.clone());
    let slots = plan.reserve_projection(&ALICE_ID).unwrap();
    let flags = norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    {
        let _guard = norito::core::DecodeFlagsGuard::enter(flags);
        assert_eq!(
            projected_key(&fee, Some(&plan)).unwrap(),
            storage::reserve_key(&fee).unwrap()
        );
    }
    assert!(slots.iter().all(|slot| slot.get().is_none()));
    for asset in [
        &principal, &principal, &fee, &scoped, &foreign, &fee, &principal,
    ] {
        assert_eq!(
            projected_key(asset, Some(&plan)).unwrap(),
            storage::reserve_key(asset).unwrap()
        );
    }
    assert!(plan.reserve_projection(&BOB_ID).is_none());
    for (slot, asset) in slots.iter().zip([&principal, &fee]) {
        assert_eq!(
            slot.get().unwrap().key,
            storage::reserve_key(asset).unwrap()
        );
    }
    let _guard = norito::core::DecodeFlagsGuard::enter(flags);
    for asset in [&principal, &fee] {
        assert_eq!(
            projected_key(asset, Some(&plan)).unwrap(),
            storage::reserve_key(asset).unwrap()
        );
    }
}

#[test]
fn payment_projection_rechecks_custody_and_preserves_work_refusal() {
    use norito::core::{BoundedEncodeWorkError, EncodeWorkLimits, with_bounded_encode_work};
    let (plan, principal, fee) = payment_plan();
    let world = crate::state::World::default();
    let mut block = world.block();
    let lookup = |world: &crate::state::WorldBlock<'_>, asset| {
        reserve_registration_for_payment(world, asset, Some(&plan))
    };
    for asset in [&principal, &fee] {
        assert!(lookup(&block, asset).unwrap().is_none());
        let refused = with_bounded_encode_work(
            EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: 0,
                max_operations: usize::MAX,
                max_depth: 64,
            },
            || Ok(projected_key(asset, Some(&plan))),
        );
        assert!(matches!(refused, Err(BoundedEncodeWorkError::Refused(_))));
    }
    // A cached key must still observe a newly inserted malformed owner row.
    let key = storage::reserve_key(&fee).unwrap();
    block.kagemusha_wallet_ledger.insert(key, vec![0; 32]);
    assert!(lookup(&block, &fee).is_err());
    assert!(lookup(&block, &principal).unwrap().is_none());
    drop(block);
    assert!(lookup(&world.block(), &fee).unwrap().is_none());
}
