//! A funded native lock survives the opening until its designated authority draws it down.

use super::{
    ALICE_ID, ALICE_KEYPAIR, AssetId, CertifiedChain, Duration, GenesisBuilder, Mint, NetworkId,
    NodeTestChain, Quantity, SAMPLE_GENESIS_ACCOUNT_ID, State, StateReadOnly, Validator, balance,
    committed_everywhere, defaults, payment_fee, second_shard_account, submit_instruction,
    wait_until,
};
use crate::{
    runtime::obligations, smartcontracts::isi::escrow::escrow_custody_account_id,
    state::WorldReadOnly as _,
};
use iroha_data_model::{
    escrow::{AssetEscrowKind, AssetEscrowRecord, AssetEscrowStatus, EscrowId},
    isi::escrow::{DrawdownAssetLock, OpenAssetLock},
};
use mv::storage::StorageReadOnly as _;

const PRINCIPAL: u32 = 41;

fn lock_id() -> EscrowId {
    EscrowId::new(iroha_crypto::Hash::new(b"taira-opening-funded-lock"))
}

/// Fund only the donor. The replacement must derive its instructions from the stopped cut.
pub(super) fn fund(builder: GenesisBuilder) -> GenesisBuilder {
    let asset = defaults::nexus::fees::genesis_policy().fee_asset_id;
    builder
        .append_instruction(Mint::asset_quantity(
            PRINCIPAL,
            AssetId::new(asset.clone(), SAMPLE_GENESIS_ACCOUNT_ID.clone()),
        ))
        .append_instruction(OpenAssetLock::with_options(
            lock_id(),
            asset,
            second_shard_account(),
            PRINCIPAL,
            Some(ALICE_ID.clone()),
            None,
            Vec::new(),
        ))
}

/// Independently derive the exact custody coordinates from this seat's signed genesis.
pub(super) fn check(state: &State, settled: bool) {
    let view = state.view();
    let chain = CertifiedChain::new(&view).unwrap();
    let genesis = chain.genesis();
    let network = NetworkId::from_genesis_hash(genesis.hash());
    let world = view.world();
    let asset = defaults::nexus::fees::genesis_policy().fee_asset_id;
    let custody = escrow_custody_account_id(&network, &lock_id(), &asset);
    assert!(world.accounts().get(&custody).is_some());
    assert!(world.account_controller(&custody).is_none());
    assert!(world.account_roles_iter(&custody).next().is_none());
    assert!(
        world
            .account_inherent_permissions(&custody)
            .next()
            .is_none()
    );
    assert_eq!(world.asset_escrows().len(), 1);
    let record = world.asset_escrows().get(&lock_id()).expect("funded lock");
    assert_eq!(obligations::is_live(record.status), !settled);
    let amount = Quantity::from(PRINCIPAL);
    let remaining = if settled {
        Quantity::zero()
    } else {
        amount.clone()
    };
    let balance = world
        .assets()
        .get(&AssetId::new(asset.clone(), custody.clone()))
        .map_or_else(Quantity::zero, |entry| entry.as_ref().clone());
    assert_eq!(balance, remaining);
    let created = u64::try_from(genesis.header().creation_time().as_millis()).unwrap();
    let closed = settled.then(|| {
        let time = record.closed_at_ms.expect("terminal drawdown time");
        assert!(time > created && time <= view.native_execution_tip().unwrap().creation_time_ms());
        time
    });
    assert_eq!(
        record,
        &AssetEscrowRecord {
            id: lock_id(),
            seller: SAMPLE_GENESIS_ACCOUNT_ID.clone(),
            buyer: Some(second_shard_account()),
            asset_definition: asset,
            amount,
            custody,
            status: if settled {
                AssetEscrowStatus::DrawnDown
            } else {
                AssetEscrowStatus::Locked
            },
            kind: AssetEscrowKind::Lock,
            remaining_amount: remaining,
            release_authority: Some(ALICE_ID.clone()),
            expires_at_ms: None,
            evidence_hashes: Vec::new(),
            conditions: Vec::new(),
            created_at_ms: created,
            accepted_at_ms: None,
            payment_sent_at_ms: None,
            disputed_at_ms: None,
            closed_at_ms: closed,
            resolution: None,
        }
    );
}

/// Use an ordinary signed transaction and verify the certified receipt and recipient delta.
pub(super) fn settle(chain: &NodeTestChain, validators: &[Validator]) {
    let expected = balance(&validators[0].state)
        .checked_add(&Quantity::from(PRINCIPAL))
        .unwrap();
    let instruction = DrawdownAssetLock::new(lock_id(), PRINCIPAL, PRINCIPAL).into();
    assert_eq!(
        obligations::escrow_step(&instruction),
        Some((lock_id(), obligations::Step::Complete))
    );
    let hash = submit_instruction(chain, validators, &ALICE_KEYPAIR, instruction);
    wait_until(
        validators,
        Duration::from_secs(300),
        "certified drawdown",
        || committed_everywhere(validators, hash),
    );
    for validator in validators {
        let state = &validator.state;
        check(state, true);
        assert_eq!(balance(state), expected);
        let view = state.view();
        let tip = view.native_execution_tip().unwrap();
        let signed = CertifiedChain::new(&view)
            .unwrap()
            .certified(tip.height())
            .unwrap();
        assert!(!payment_fee(signed.committed(), &hash).is_zero());
        assert_eq!(
            view.world()
                .asset_escrows()
                .get(&lock_id())
                .unwrap()
                .closed_at_ms,
            Some(tip.creation_time_ms())
        );
    }
}
