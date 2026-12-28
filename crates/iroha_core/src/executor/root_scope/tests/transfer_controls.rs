//! Account transfer controls on a private root follow the immutable asset home.

use super::*;
use crate::smartcontracts::isi::asset::isi::{
    AssetTransferDirection, prepare_outbound_asset_transfer_control_update,
};
use iroha_data_model::{
    asset::{
        AssetBalancePolicy, AssetBalanceScope, AssetDefinition, AssetDefinitionId, AssetId,
        AssetTransferAvailability, AssetTransferControlWindow, AssetTransferLimit,
    },
    domain::Domain,
    isi::{
        SetAssetTransferAvailability, SetAssetTransferBlacklist, SetAssetTransferControl,
        error::{AssetTransferAdmissionError, InstructionExecutionError},
    },
};
use iroha_executor_data_model::isi::multisig::{MultisigProposalNonce, MultisigPropose};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::Quantity;
use iroha_test_samples::{BOB_ID, CARPENTER_ID};

fn asset_id(name: &str) -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("issuer", "private-scope-test").unwrap(),
        name.parse().unwrap(),
    )
}

fn control_state() -> (State, DataSpaceId) {
    let domain = DomainId::try_new("issuer", "private-scope-test").unwrap();
    let mut world = World::with(
        [Domain::new(domain.clone()).build(&ALICE_ID)],
        [
            Account::new(ALICE_ID.clone()).build(&ALICE_ID),
            Account::new(BOB_ID.clone()).build(&BOB_ID),
        ],
        [
            AssetDefinition::numeric(
                asset_id("cash"),
                "cash",
                AssetBalancePolicy::DataspaceRestricted,
                Some(domain.clone()),
            )
            .build(&ALICE_ID),
            AssetDefinition::numeric(
                asset_id("global"),
                "global",
                AssetBalancePolicy::Global,
                Some(domain),
            )
            .build(&ALICE_ID),
        ],
    );
    // A direct home, even for the same owner, must match the entire signed
    // data space id. Here only the lower 32 bits agree.
    world
        .insert_direct_asset_definition_with_assets_for_testing(
            AssetDefinition::numeric(
                asset_id("foreign"),
                "foreign",
                AssetBalancePolicy::DataspaceRestricted,
                None,
            )
            .build(&ALICE_ID),
            DataSpaceId::new(17),
            [],
        )
        .unwrap();
    private_state_with_world(world)
}

fn limit(account: &AccountId, id: AssetDefinitionId, cap: Option<u32>) -> InstructionBox {
    SetAssetTransferControl::new(
        account.clone(),
        id,
        vec![AssetTransferLimit {
            window: AssetTransferControlWindow::Day,
            cap_amount: cap.map(Quantity::from),
        }],
    )
    .into()
}

fn availability(
    id: AssetDefinitionId,
    revision: u64,
    outgoing: AssetTransferAvailability,
) -> InstructionBox {
    SetAssetTransferAvailability::new(
        BOB_ID.clone(),
        id,
        revision,
        AssetTransferAvailability::Enabled,
        outgoing,
        None,
    )
    .into()
}

fn proposal(instruction: InstructionBox) -> InstructionBox {
    MultisigInstructionBox::Propose(MultisigPropose {
        proposal_nonce: MultisigProposalNonce::new([12; 32]).unwrap(),
        account: ALICE_ID.clone(),
        instructions: vec![instruction],
        transaction_ttl_ms: None,
    })
    .into()
}

#[test]
fn private_transfer_controls_follow_confined_home_in_direct_and_proposed_instructions() {
    let (state, ds) = control_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    for (name, accepted) in [
        ("cash", true),
        ("foreign", false),
        ("global", false),
        ("absent", false),
    ] {
        for instruction in [
            limit(&BOB_ID, asset_id(name), Some(1)),
            availability(asset_id(name), 0, AssetTransferAvailability::Disabled),
        ] {
            assert_eq!(
                ensure_instruction_scope(&instruction, &ALICE_ID, &mut tx).is_ok(),
                accepted,
                "{name}"
            );
            assert_eq!(
                ensure_instruction_scope(&proposal(instruction), &BOB_ID, &mut tx).is_ok(),
                accepted,
                "{name}"
            );
        }
    }
    let missing_account = limit(&CARPENTER_ID, asset_id("cash"), Some(1));
    let unreviewed: InstructionBox =
        SetAssetTransferBlacklist::new(BOB_ID.clone(), asset_id("cash"), true).into();
    for instruction in [missing_account, unreviewed] {
        assert!(matches!(
            ensure_instruction_scope(&instruction, &ALICE_ID, &mut tx),
            Err(ValidationFail::NotPermitted(_))
        ));
    }
}

#[test]
fn private_owner_can_set_and_remove_daily_cap_for_an_unlabelled_wallet() {
    let (state, ds) = control_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    let id = asset_id("cash");
    let source = AssetId::with_scope(id.clone(), BOB_ID.clone(), AssetBalanceScope::Dataspace(ds));
    let cap = limit(&BOB_ID, id.clone(), Some(1));
    Executor::Initial
        .execute_instruction(&mut tx, &ALICE_ID, &cap)
        .unwrap();
    assert!(
        prepare_outbound_asset_transfer_control_update(&tx, &source, &Quantity::one())
            .unwrap()
            .is_some()
    );
    let over = Quantity::from(2_u32);
    assert!(matches!(
        prepare_outbound_asset_transfer_control_update(&tx, &source, &over),
        Err(InstructionExecutionError::AssetTransferAdmission(
            AssetTransferAdmissionError::PolicyRejected(_)
        ))
    ));
    let clear = limit(&BOB_ID, id, None);
    Executor::Initial
        .execute_borrowed_overlay_instruction(&mut tx, &ALICE_ID, &clear, None)
        .unwrap();
    assert!(
        prepare_outbound_asset_transfer_control_update(&tx, &source, &over)
            .unwrap()
            .is_none()
    );
}

#[test]
fn private_availability_keeps_authority_direction_and_revision_checks() {
    let (state, ds) = control_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    let id = asset_id("cash");
    let source = AssetId::with_scope(id.clone(), BOB_ID.clone(), AssetBalanceScope::Dataspace(ds));
    let stop = availability(id.clone(), 0, AssetTransferAvailability::Disabled);
    assert!(
        Executor::Initial
            .execute_instruction(&mut tx, &BOB_ID, &stop)
            .is_err()
    );
    Executor::Initial
        .execute_instruction(&mut tx, &ALICE_ID, &stop)
        .unwrap();
    let check = |tx: &StateTransaction<'_, '_>, direction| {
        tx.world
            .ensure_numeric_asset_transfer_availability(&source, &Quantity::one(), direction)
    };
    check(&tx, AssetTransferDirection::Incoming).unwrap();
    assert!(matches!(
        check(&tx, AssetTransferDirection::Outgoing),
        Err(InstructionExecutionError::AssetTransferAdmission(
            AssetTransferAdmissionError::OutgoingDisabled(_)
        ))
    ));
    let stale = availability(id.clone(), 0, AssetTransferAvailability::Enabled);
    assert!(
        Executor::Initial
            .execute_instruction(&mut tx, &ALICE_ID, &stale)
            .is_err()
    );
    assert!(check(&tx, AssetTransferDirection::Outgoing).is_err());
    let open = availability(id, 1, AssetTransferAvailability::Enabled);
    Executor::Initial
        .execute_instruction(&mut tx, &ALICE_ID, &open)
        .unwrap();
    check(&tx, AssetTransferDirection::Outgoing).unwrap();
}
