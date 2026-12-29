use super::*;
use iroha_crypto::{Hash, HashOf as GenericHashOf, KeyPair};
use iroha_data_model::isi::{
    RemoveAssetKeyValue, SetAssetKeyValue, staking::RecordPublicLaneRewards,
};
use iroha_data_model::prelude as dm;
use iroha_executor_data_model::isi::multisig::{MultisigCancel, MultisigPropose};
use iroha_primitives::{const_vec::ConstVec, json::Json};
use norito::json;
fn dummy_block_hash() -> GenericHashOf<dm::BlockHeader> {
    GenericHashOf::from_untyped_unchecked(Hash::prehashed([0xAA; Hash::LENGTH]))
}
#[track_caller]
fn account_with_key() -> (dm::AccountId, KeyPair) {
    let caller = std::panic::Location::caller();
    let mut seed = [0x98; 32];
    seed[0..8].copy_from_slice(&(caller.line() as u64).to_le_bytes());
    seed[8..16].copy_from_slice(&(caller.column() as u64).to_le_bytes());
    for (index, byte) in caller.file().bytes().enumerate() {
        let slot = 16 + (index % 16);
        seed[slot] ^= byte.rotate_left((index % 8) as u32);
    }
    let kp = KeyPair::try_from_seed(seed.to_vec(), iroha_crypto::Algorithm::Ed25519).unwrap();
    let account = dm::AccountId::new(kp.public_key().clone());
    (account, kp)
}
#[test]
fn account_with_key_uses_checked_callsite_seed_derivation() {
    let (first, first_keypair) = account_with_key();
    let (second, second_keypair) = account_with_key();
    assert_eq!(
        first,
        dm::AccountId::new(first_keypair.public_key().clone())
    );
    assert_eq!(
        second,
        dm::AccountId::new(second_keypair.public_key().clone())
    );
    assert_ne!(first, second);
}
fn test_asset_definition_id() -> dm::AssetDefinitionId {
    test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400aa")
}
fn dummy_proof<T>() -> iroha_crypto::MerkleProof<T> {
    iroha_crypto::MerkleProof::from_audit_path(0, Vec::new())
}
fn build_external_tx(
    authority: &dm::AccountId,
    keypair: &KeyPair,
    created_ms: u64,
    entry_hash_override: Option<GenericHashOf<dm::TransactionEntrypoint>>,
    result_ok: bool,
    metadata: dm::Metadata,
    fee_payment: dm::FeePaymentIntent,
) -> iroha_data_model::query::CommittedTransaction {
    let chain: dm::ChainId = "test-chain".parse().unwrap();
    let mut builder = dm::TransactionBuilder::new(chain, authority.clone(), fee_payment);
    builder.set_creation_time(core::time::Duration::from_millis(created_ms));
    builder = builder.with_metadata(metadata);
    builder = builder.with_executable(dm::Executable::Instructions(ConstVec::from(Vec::new())));
    let signed = builder.sign(keypair.private_key());
    let entry = dm::TransactionEntrypoint::External(signed);
    let entry_hash = entry_hash_override.unwrap_or_else(|| {
        GenericHashOf::from_untyped_unchecked(Hash::prehashed([0x11; Hash::LENGTH]))
    });
    let result = if result_ok {
        dm::TransactionResult::new(Ok(dm::DataTriggerSequence::default()))
    } else {
        dm::TransactionResult::new(Err(dm::TransactionRejectionReason::Validation(
            dm::ValidationFail::InternalError("x".into()),
        )))
    };
    iroha_data_model::query::CommittedTransaction {
        block_hash: dummy_block_hash(),
        entrypoint_hash: entry_hash,
        entrypoint_proof: dummy_proof(),
        entrypoint: entry,
        result_hash: GenericHashOf::from_untyped_unchecked(Hash::prehashed([0x22; Hash::LENGTH])),
        result_proof: dummy_proof(),
        result,
        merge_inclusion: None,
    }
}
fn make_external_tx(
    authority: &dm::AccountId,
    keypair: &KeyPair,
    created_ms: u64,
    entry_hash_override: Option<GenericHashOf<dm::TransactionEntrypoint>>,
    result_ok: bool,
) -> iroha_data_model::query::CommittedTransaction {
    build_external_tx(
        authority,
        keypair,
        created_ms,
        entry_hash_override,
        result_ok,
        dm::Metadata::default(),
        dm::FeePaymentIntent::authority(Vec::new(), None),
    )
}
fn make_external_tx_with_metadata(
    authority: &dm::AccountId,
    keypair: &KeyPair,
    created_ms: u64,
    entry_hash_override: Option<GenericHashOf<dm::TransactionEntrypoint>>,
    result_ok: bool,
    metadata: dm::Metadata,
) -> iroha_data_model::query::CommittedTransaction {
    build_external_tx(
        authority,
        keypair,
        created_ms,
        entry_hash_override,
        result_ok,
        metadata,
        dm::FeePaymentIntent::authority(Vec::new(), None),
    )
}
#[test]
fn tx_fee_projection_uses_typed_authority_and_sponsor_intents() {
    use std::num::NonZeroU64;
    let (authority, keypair) = account_with_key();
    let pipeline_asset = test_asset_definition_id();
    let pipeline_limit = dm::FeeChargeLimit::new(
        dm::FeeChargeKind::PipelineGas,
        pipeline_asset.clone(),
        dm::Quantity::from(100_u32),
    );
    let authority_intent =
        dm::FeePaymentIntent::authority(vec![pipeline_limit.clone()], NonZeroU64::new(42));
    let authority_tx = build_external_tx(
        &authority,
        &keypair,
        1,
        None,
        true,
        dm::Metadata::default(),
        authority_intent.clone(),
    );
    assert_eq!(tx_fee_projection(&authority_tx), Some(authority_intent));
    let program_id =
        dm::FeeSponsorProgramId::new(authority.clone(), "projection-program".parse().unwrap());
    let sponsor_intent =
        dm::FeePaymentIntent::sponsor(program_id, 7, vec![pipeline_limit], NonZeroU64::new(99));
    let sponsor_tx = build_external_tx(
        &authority,
        &keypair,
        2,
        None,
        true,
        dm::Metadata::default(),
        sponsor_intent.clone(),
    );
    assert_eq!(tx_fee_projection(&sponsor_tx), Some(sponsor_intent));
    let mut legacy_metadata = dm::Metadata::default();
    legacy_metadata.insert("gas_limit".parse().unwrap(), Json::new(1_u64));
    assert!(
        dm::TransactionBuilder::new(
            "test-chain".parse().unwrap(),
            authority,
            dm::FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(1)),
        )
        .with_metadata(legacy_metadata)
        .try_sign(keypair.private_key())
        .is_err()
    );
}
fn make_external_tx_with_instructions(
    authority: &dm::AccountId,
    keypair: &KeyPair,
    created_ms: u64,
    instructions: Vec<dm::InstructionBox>,
) -> iroha_data_model::query::CommittedTransaction {
    let chain: dm::ChainId = "test-chain".parse().unwrap();
    let mut builder = dm::TransactionBuilder::new(
        chain,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(core::time::Duration::from_millis(created_ms));
    builder = builder.with_instructions(instructions);
    let signed = builder.sign(keypair.private_key());
    let entry = dm::TransactionEntrypoint::External(signed);
    let entry_hash = GenericHashOf::from_untyped_unchecked(Hash::prehashed([0x11; Hash::LENGTH]));
    let result = dm::TransactionResult::new(Ok(dm::DataTriggerSequence::default()));
    iroha_data_model::query::CommittedTransaction {
        block_hash: dummy_block_hash(),
        entrypoint_hash: entry_hash,
        entrypoint_proof: dummy_proof(),
        entrypoint: entry,
        result_hash: GenericHashOf::from_untyped_unchecked(Hash::prehashed([0x22; Hash::LENGTH])),
        result_proof: dummy_proof(),
        result,
        merge_inclusion: None,
    }
}
#[test]
fn tx_history_visibility_dataspace_wide_matches_dataspace_alias() {
    let (authority, keypair): (dm::AccountId, KeyPair) = account_with_key();
    let banka_domain = DomainId::try_new("treasury", "banka").unwrap();
    let bankb_domain = DomainId::try_new("treasury", "bankb").unwrap();
    let scope = TxHistoryVisibilityScope {
        viewer_account_ids: Vec::new(),
        viewer_dataspace_id: "banka".to_owned(),
        allow_dataspace_wide: true,
    };
    let banka_tx = make_external_tx_with_instructions(
        &authority,
        &keypair,
        1_710_000_000_000,
        vec![dm::Transfer::domain(authority.clone(), banka_domain, authority.clone()).into()],
    );
    let bankb_tx = make_external_tx_with_instructions(
        &authority,
        &keypair,
        1_710_000_001_000,
        vec![dm::Transfer::domain(authority.clone(), bankb_domain, authority.clone()).into()],
    );
    assert!(tx_matches_history_visibility_scope(&banka_tx, &scope));
    assert!(!tx_matches_history_visibility_scope(&bankb_tx, &scope));
}
#[test]
fn explorer_transaction_filters_match_asset_id() {
    let (authority, keypair): (dm::AccountId, KeyPair) = account_with_key();
    let (other_account, _) = account_with_key();
    let def = test_asset_definition_id();
    let asset_id = dm::AssetId::new(def.clone(), authority.clone());
    let other_asset_id = dm::AssetId::new(def, other_account);
    let mint = dm::Mint::asset_quantity(1_u32, asset_id.clone());
    let tx = make_external_tx_with_instructions(
        &authority,
        &keypair,
        1_710_000_000_000,
        vec![mint.into()],
    );
    let dm::TransactionEntrypoint::External(signed) = &tx.entrypoint else {
        panic!("expected external transaction");
    };
    let filters = ExplorerTransactionFilters {
        authority: None,
        status: None,
        block: None,
        asset_id: Some(asset_id.clone()),
    };
    assert!(filters.matches(signed, 1, &tx.result));
    let filters = ExplorerTransactionFilters {
        authority: None,
        status: None,
        block: None,
        asset_id: Some(other_asset_id),
    };
    assert!(!filters.matches(signed, 1, &tx.result));
}
#[test]
fn instruction_matches_asset_id_handles_mint_assets() {
    let (authority, _) = account_with_key();
    let (other_account, _) = account_with_key();
    let def = test_asset_definition_id();
    let asset_id = dm::AssetId::new(def.clone(), authority.clone());
    let other_asset_id = dm::AssetId::new(def, other_account);
    let mint = dm::Mint::asset_quantity(1_u32, asset_id.clone());
    let instruction: dm::InstructionBox = mint.into();
    assert!(instruction_matches_asset_id(&instruction, &asset_id));
    assert!(!instruction_matches_asset_id(&instruction, &other_asset_id));
}
#[test]
fn instruction_matches_asset_id_matches_transfer_source_and_recipient_buckets() {
    let (sender, _) = account_with_key();
    let (recipient, _) = account_with_key();
    let (other, _) = account_with_key();
    let def = test_asset_definition_id();
    let source_asset_id = dm::AssetId::new(def.clone(), sender.clone());
    let recipient_asset_id = dm::AssetId::new(def.clone(), recipient.clone());
    let other_asset_id = dm::AssetId::new(def, other);
    let transfer = dm::Transfer::asset_quantity(source_asset_id.clone(), 1_u32, recipient);
    let instruction: dm::InstructionBox = transfer.into();
    assert!(instruction_matches_asset_id(&instruction, &source_asset_id));
    assert!(instruction_matches_asset_id(
        &instruction,
        &recipient_asset_id
    ));
    assert!(!instruction_matches_asset_id(&instruction, &other_asset_id));
}
#[test]
fn tx_asset_selector_matches_transfer_source_and_recipient_buckets() {
    let (authority, keypair): (dm::AccountId, KeyPair) = account_with_key();
    let (sender, _) = account_with_key();
    let (recipient, _) = account_with_key();
    let (other, _) = account_with_key();
    let def = test_asset_definition_id();
    let source_asset_id = dm::AssetId::new(def.clone(), sender.clone());
    let recipient_asset_id = dm::AssetId::new(def.clone(), recipient.clone());
    let other_asset_id = dm::AssetId::new(def, other);
    let tx = make_external_tx_with_instructions(
        &authority,
        &keypair,
        1_710_000_000_000,
        vec![
            dm::Transfer::asset_quantity(source_asset_id.clone(), 1_u32, recipient.clone()).into(),
        ],
    );
    let collected = tx_collect_asset_ids(&tx);
    assert!(collected.contains(&source_asset_id));
    assert!(collected.contains(&recipient_asset_id));
    assert!(!collected.contains(&other_asset_id));
    assert!(tx_matches_asset_selector(
        &tx,
        &TxHistoryAssetSelector::AssetId(source_asset_id)
    ));
    assert!(tx_matches_asset_selector(
        &tx,
        &TxHistoryAssetSelector::AssetId(recipient_asset_id)
    ));
    assert!(!tx_matches_asset_selector(
        &tx,
        &TxHistoryAssetSelector::AssetId(other_asset_id)
    ));
}
#[test]
fn instruction_matches_asset_id_matches_transfer_batch_recipients() {
    let (alice, _) = account_with_key();
    let (bob, _) = account_with_key();
    let (carol, _) = account_with_key();
    let (dave, _) = account_with_key();
    let (eve, _) = account_with_key();
    let def = test_asset_definition_id();
    let entry_a = dm::TransferAssetBatchEntry::new(alice.clone(), bob.clone(), def.clone(), 1_u32);
    let entry_b = dm::TransferAssetBatchEntry::new(carol.clone(), dave.clone(), def.clone(), 2_u32);
    let instruction: dm::InstructionBox =
        dm::TransferAssetBatch::new(vec![entry_a, entry_b]).into();
    assert!(instruction_matches_asset_id(
        &instruction,
        &dm::AssetId::new(def.clone(), alice)
    ));
    assert!(instruction_matches_asset_id(
        &instruction,
        &dm::AssetId::new(def.clone(), bob)
    ));
    assert!(instruction_matches_asset_id(
        &instruction,
        &dm::AssetId::new(def.clone(), carol)
    ));
    assert!(instruction_matches_asset_id(
        &instruction,
        &dm::AssetId::new(def.clone(), dave)
    ));
    assert!(!instruction_matches_asset_id(
        &instruction,
        &dm::AssetId::new(def, eve)
    ));
}
#[test]
fn instruction_matches_asset_id_matches_multisig_custom_propose_nested_asset() {
    let (controller, _) = account_with_key();
    let (holder, _) = account_with_key();
    let (other_holder, _) = account_with_key();
    let def = test_asset_definition_id();
    let asset_id = dm::AssetId::new(def.clone(), holder.clone());
    let other_asset_id = dm::AssetId::new(def, other_holder);
    let nested: dm::InstructionBox = dm::Mint::asset_quantity(1_u32, asset_id.clone()).into();
    let propose = MultisigPropose::new(controller, vec![nested], None);
    let instruction: dm::InstructionBox = propose.into();
    assert!(instruction_matches_asset_id(&instruction, &asset_id));
    assert!(!instruction_matches_asset_id(&instruction, &other_asset_id));
}
#[test]
fn instruction_matches_account_id_matches_transfer_asset_accounts() {
    let (alice, _) = account_with_key();
    let (bob, _) = account_with_key();
    let (carol, _) = account_with_key();
    let def = test_asset_definition_id();
    let asset_id = dm::AssetId::new(def, alice.clone());
    let transfer = dm::Transfer::asset_quantity(asset_id, 10_u32, bob.clone());
    let instruction: dm::InstructionBox = transfer.into();
    assert!(instruction_matches_account_id(&instruction, &alice));
    assert!(instruction_matches_account_id(&instruction, &bob));
    assert!(!instruction_matches_account_id(&instruction, &carol));
}
#[test]
fn instruction_matches_account_id_matches_transfer_batch_accounts() {
    let (alice, _) = account_with_key();
    let (bob, _) = account_with_key();
    let (carol, _) = account_with_key();
    let (dave, _) = account_with_key();
    let (eve, _) = account_with_key();
    let def = test_asset_definition_id();
    let entry_a = dm::TransferAssetBatchEntry::new(alice.clone(), bob.clone(), def.clone(), 1_u32);
    let entry_b = dm::TransferAssetBatchEntry::new(carol.clone(), dave.clone(), def, 2_u32);
    let batch = dm::TransferAssetBatch::new(vec![entry_a, entry_b]);
    let instruction: dm::InstructionBox = batch.into();
    assert!(instruction_matches_account_id(&instruction, &alice));
    assert!(instruction_matches_account_id(&instruction, &bob));
    assert!(instruction_matches_account_id(&instruction, &carol));
    assert!(instruction_matches_account_id(&instruction, &dave));
    assert!(!instruction_matches_account_id(&instruction, &eve));
}
#[derive(Clone, Copy)]
enum AccountInstructionCase {
    Mint,
    Burn,
    SetAssetKeyValue,
    SetAccountKeyValue,
    RemoveAssetKeyValue,
    RemoveAccountKeyValue,
    PublicLaneRewards,
    MultisigPropose,
    MultisigNested,
}
fn assert_instruction_account_matches(case: AccountInstructionCase) {
    let (target, _) = account_with_key();
    let (nested, _) = account_with_key();
    let (other, _) = account_with_key();
    let asset = dm::AssetId::new(test_asset_definition_id(), target.clone());
    let instruction: dm::InstructionBox = match case {
        AccountInstructionCase::Mint => dm::Mint::asset_quantity(1_u32, asset.clone()).into(),
        AccountInstructionCase::Burn => dm::Burn::asset_quantity(1_u32, asset.clone()).into(),
        AccountInstructionCase::SetAssetKeyValue => {
            SetAssetKeyValue::new(asset.clone(), "key".parse().unwrap(), Json::new("value")).into()
        }
        AccountInstructionCase::SetAccountKeyValue => {
            dm::SetKeyValue::account(target.clone(), "key".parse().unwrap(), "value").into()
        }
        AccountInstructionCase::RemoveAssetKeyValue => {
            RemoveAssetKeyValue::new(asset.clone(), "key".parse().unwrap()).into()
        }
        AccountInstructionCase::RemoveAccountKeyValue => {
            dm::RemoveKeyValue::account(target.clone(), "key".parse().unwrap()).into()
        }
        AccountInstructionCase::PublicLaneRewards => RecordPublicLaneRewards {
            lane_id: dm::LaneId::SINGLE,
            epoch: 1,
            reward_asset: asset,
            total_reward: 1_u32.into(),
            shares: Vec::new(),
            metadata: dm::Metadata::default(),
        }
        .into(),
        AccountInstructionCase::MultisigPropose => {
            MultisigPropose::new(target.clone(), Vec::new(), None).into()
        }
        AccountInstructionCase::MultisigNested => {
            let nested_asset = dm::AssetId::new(test_asset_definition_id(), nested.clone());
            let nested_instruction = dm::Mint::asset_quantity(1_u32, nested_asset).into();
            MultisigPropose::new(target.clone(), vec![nested_instruction], None).into()
        }
    };
    assert!(instruction_matches_account_id(&instruction, &target));
    if matches!(case, AccountInstructionCase::MultisigNested) {
        assert!(instruction_matches_account_id(&instruction, &nested));
    }
    assert!(!instruction_matches_account_id(&instruction, &other));
}
#[test]
fn instruction_matches_account_id_covers_account_bearing_instruction_families() {
    for case in [
        AccountInstructionCase::Mint,
        AccountInstructionCase::Burn,
        AccountInstructionCase::SetAssetKeyValue,
        AccountInstructionCase::SetAccountKeyValue,
        AccountInstructionCase::RemoveAssetKeyValue,
        AccountInstructionCase::RemoveAccountKeyValue,
        AccountInstructionCase::PublicLaneRewards,
        AccountInstructionCase::MultisigPropose,
        AccountInstructionCase::MultisigNested,
    ] {
        assert_instruction_account_matches(case);
    }
}
#[test]
fn account_history_movements_project_transfer_direction_and_counterparty() {
    let (alice, _) = account_with_key();
    let (bob, _) = account_with_key();
    let def = test_asset_definition_id();
    let asset_id = dm::AssetId::new(def.clone(), alice.clone());
    let asset_literal = asset_id.to_string();
    let recipient_asset_id = dm::AssetId::new(def.clone(), bob.clone());
    let recipient_asset_literal = recipient_asset_id.to_string();
    let def_literal = def.to_string();
    let instruction: dm::InstructionBox =
        dm::Transfer::asset_quantity(asset_id, 10_u32, bob.clone()).into();
    let movements = account_history_movements_from_instruction(&instruction);
    assert_eq!(movements.len(), 2);
    let outgoing = movements
        .iter()
        .find(|movement| movement.account == alice)
        .unwrap();
    assert_eq!(outgoing.direction, "outgoing");
    assert_eq!(outgoing.counterparty.as_ref(), Some(&bob));
    assert_eq!(outgoing.asset_id.as_deref(), Some(asset_literal.as_str()));
    assert_eq!(
        outgoing.asset_definition_id.as_deref(),
        Some(def_literal.as_str())
    );
    assert_eq!(outgoing.amount.as_deref(), Some("10"));
    assert_eq!(outgoing.history_type, "TRANSFER");
    let incoming = movements
        .iter()
        .find(|movement| movement.account == bob)
        .unwrap();
    assert_eq!(incoming.direction, "incoming");
    assert_eq!(incoming.counterparty.as_ref(), Some(&alice));
    assert_eq!(
        incoming.asset_id.as_deref(),
        Some(recipient_asset_literal.as_str())
    );
    assert_eq!(
        incoming.asset_definition_id.as_deref(),
        Some(def_literal.as_str())
    );
    assert_eq!(incoming.amount.as_deref(), Some("10"));
    assert_eq!(incoming.history_type, "TRANSFER");
}
#[test]
fn account_history_index_filters_incoming_transfer_by_recipient_asset_id() {
    let (authority, keypair): (dm::AccountId, KeyPair) = account_with_key();
    let (sender, _) = account_with_key();
    let (recipient, _) = account_with_key();
    let def = test_asset_definition_id();
    let source_asset_id = dm::AssetId::new(def.clone(), sender.clone());
    let recipient_asset_id = dm::AssetId::new(def.clone(), recipient.clone());
    let source_asset_literal = source_asset_id.to_string();
    let recipient_asset_literal = recipient_asset_id.to_string();
    let tx = make_external_tx_with_instructions(
        &authority,
        &keypair,
        1_710_000_000_000,
        vec![
            dm::Transfer::asset_quantity(source_asset_id.clone(), 10_u32, recipient.clone()).into(),
        ],
    );
    let mut index = AccountHistoryIndex::default();
    append_account_history_projections_for_tx(&mut index, &tx);
    let recipient_rows = index.by_account.get(&recipient.to_string()).unwrap();
    assert_eq!(recipient_rows.len(), 1);
    let projection = &index.items[recipient_rows[0]];
    assert_eq!(projection.direction, "incoming");
    assert_eq!(
        projection.asset_id.as_deref(),
        Some(recipient_asset_literal.as_str())
    );
    assert!(account_history_projection_matches_asset_selector(
        projection,
        &TxHistoryAssetSelector::AssetId(recipient_asset_id)
    ));
    assert!(!account_history_projection_matches_asset_selector(
        projection,
        &TxHistoryAssetSelector::AssetId(source_asset_id)
    ));
    assert_ne!(
        projection.asset_id.as_deref(),
        Some(source_asset_literal.as_str())
    );
}
#[test]
fn account_history_movements_project_transfer_batch_recipient_asset_ids() {
    let (alice, _) = account_with_key();
    let (bob, _) = account_with_key();
    let (carol, _) = account_with_key();
    let (dave, _) = account_with_key();
    let def = test_asset_definition_id();
    let entry_a = dm::TransferAssetBatchEntry::new(alice, bob.clone(), def.clone(), 1_u32);
    let entry_b = dm::TransferAssetBatchEntry::new(carol, dave.clone(), def.clone(), 2_u32);
    let instruction: dm::InstructionBox =
        dm::TransferAssetBatch::new(vec![entry_a, entry_b]).into();
    let bob_asset_id = dm::AssetId::new(def.clone(), bob.clone()).to_string();
    let dave_asset_id = dm::AssetId::new(def, dave.clone()).to_string();
    let movements = account_history_movements_from_instruction(&instruction);
    let bob_incoming = movements
        .iter()
        .find(|movement| movement.account == bob)
        .unwrap();
    assert_eq!(bob_incoming.direction, "incoming");
    assert_eq!(
        bob_incoming.asset_id.as_deref(),
        Some(bob_asset_id.as_str())
    );
    assert_eq!(bob_incoming.amount.as_deref(), Some("1"));
    let dave_incoming = movements
        .iter()
        .find(|movement| movement.account == dave)
        .unwrap();
    assert_eq!(dave_incoming.direction, "incoming");
    assert_eq!(
        dave_incoming.asset_id.as_deref(),
        Some(dave_asset_id.as_str())
    );
    assert_eq!(dave_incoming.amount.as_deref(), Some("2"));
}
#[test]
fn account_transaction_subject_matches_authority_and_transfer_participants() {
    let (authority, keypair): (dm::AccountId, KeyPair) = account_with_key();
    let (sender, _) = account_with_key();
    let (recipient, _) = account_with_key();
    let (unrelated, _) = account_with_key();
    let asset_id = dm::AssetId::new(test_asset_definition_id(), sender.clone());
    let instruction: dm::InstructionBox =
        dm::Transfer::asset_quantity(asset_id, 10_u32, recipient.clone()).into();
    let tx = make_external_tx_with_instructions(
        &authority,
        &keypair,
        1_710_000_000_000,
        vec![instruction],
    );
    assert!(tx_matches_account_history_subject(&tx, &authority));
    assert!(tx_matches_account_history_subject(&tx, &sender));
    assert!(tx_matches_account_history_subject(&tx, &recipient));
    assert!(!tx_matches_account_history_subject(&tx, &unrelated));
}
#[test]
fn account_history_index_records_mint_asset_for_holder_filters() {
    let (authority, keypair): (dm::AccountId, KeyPair) = account_with_key();
    let (holder, _) = account_with_key();
    let def = test_asset_definition_id();
    let asset_id = dm::AssetId::new(def.clone(), holder.clone());
    let asset_literal = asset_id.to_string();
    let def_literal = def.to_string();
    let other_def = test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400ab");
    let tx = make_external_tx_with_instructions(
        &authority,
        &keypair,
        1_710_000_000_000,
        vec![dm::Mint::asset_quantity(12_u32, asset_id.clone()).into()],
    );
    let mut index = AccountHistoryIndex::default();
    append_account_history_projections_for_tx(&mut index, &tx);
    let account_rows = index.by_account.get(&holder.to_string()).unwrap();
    assert_eq!(account_rows.len(), 1);
    let projection = &index.items[account_rows[0]];
    assert_eq!(projection.account_id, holder.to_string());
    assert_eq!(projection.direction, "incoming");
    assert_eq!(projection.history_type, "RAW_ON_CHAIN");
    assert_eq!(projection.amount.as_deref(), Some("12"));
    assert_eq!(projection.asset_id.as_deref(), Some(asset_literal.as_str()));
    assert_eq!(
        projection.asset_definition_id.as_deref(),
        Some(def_literal.as_str())
    );
    assert!(account_history_projection_matches_asset_selector(
        projection,
        &TxHistoryAssetSelector::AssetId(asset_id)
    ));
    assert!(account_history_projection_matches_asset_selector(
        projection,
        &TxHistoryAssetSelector::DefinitionId(def)
    ));
    assert!(!account_history_projection_matches_asset_selector(
        projection,
        &TxHistoryAssetSelector::DefinitionId(other_def)
    ));
}
#[test]
fn account_history_cache_extension_rejects_missing_previous_tip() {
    let state = iroha_core::state::State::new_for_testing(
        iroha_core::state::World::default(),
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    );
    let existing = AccountHistoryIndex {
        cache_key: AppIndexCacheKey {
            committed_height: 1,
            tip_block_hash: Some("unrelated-tip".to_owned()),
        },
        ..Default::default()
    };
    let next_key = AppIndexCacheKey {
        committed_height: 2,
        tip_block_hash: None,
    };
    assert!(!app_index_cache_extends_append_only(
        &existing.cache_key,
        &state,
        &next_key,
        true,
    ));
}
#[test]
fn account_history_cache_key_uses_committed_hash_journal_without_block_body() {
    let state = iroha_core::state::State::new_for_testing(
        iroha_core::state::World::default(),
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    );
    let first = GenericHashOf::<dm::BlockHeader>::from_untyped_unchecked(Hash::prehashed(
        [0x11; Hash::LENGTH],
    ));
    let second = GenericHashOf::<dm::BlockHeader>::from_untyped_unchecked(Hash::prehashed(
        [0x22; Hash::LENGTH],
    ));
    let second_hash = second.to_string();
    {
        let mut block_hashes = state.block_hashes.block();
        block_hashes.push_for_tests(first);
        block_hashes.push_for_tests(second);
        block_hashes.commit_for_tests();
    }
    let cache_key = account_history_index_cache_key(&state);
    assert_eq!(cache_key.committed_height, 2);
    assert_eq!(
        cache_key.tip_block_hash.as_deref(),
        Some(second_hash.as_str())
    );
}
#[test]
fn account_history_cache_extension_accepts_journal_previous_tip_without_block_body() {
    let state = iroha_core::state::State::new_for_testing(
        iroha_core::state::World::default(),
        iroha_core::kura::Kura::blank_kura_for_testing(),
        iroha_core::query::store::LiveQueryStore::start_test(),
    );
    let first = GenericHashOf::<dm::BlockHeader>::from_untyped_unchecked(Hash::prehashed(
        [0x31; Hash::LENGTH],
    ));
    let second = GenericHashOf::<dm::BlockHeader>::from_untyped_unchecked(Hash::prehashed(
        [0x32; Hash::LENGTH],
    ));
    let first_hash = first.to_string();
    let second_hash = second.to_string();
    {
        let mut block_hashes = state.block_hashes.block();
        block_hashes.push_for_tests(first);
        block_hashes.push_for_tests(second);
        block_hashes.commit_for_tests();
    }
    let existing = AccountHistoryIndex {
        cache_key: AppIndexCacheKey {
            committed_height: 1,
            tip_block_hash: Some(first_hash),
        },
        ..Default::default()
    };
    let next_key = AppIndexCacheKey {
        committed_height: 2,
        tip_block_hash: Some(second_hash),
    };
    assert!(app_index_cache_extends_append_only(
        &existing.cache_key,
        &state,
        &next_key,
        true,
    ));
}
#[test]
fn instruction_matches_account_id_matches_multisig_custom_cancel_account() {
    let (multisig, _) = account_with_key();
    let (other, _) = account_with_key();
    let cancel = MultisigCancel::new(
        multisig.clone(),
        GenericHashOf::new(&Vec::<dm::InstructionBox>::new()),
    );
    let instruction: dm::InstructionBox = cancel.into();
    assert!(instruction_matches_account_id(&instruction, &multisig));
    assert!(!instruction_matches_account_id(&instruction, &other));
}
#[test]
fn filter_authority_eq_matches() {
    let (a, kp_a) = account_with_key();
    let (b, kp_b) = account_with_key();
    let tx_a = make_external_tx(&a, &kp_a, 1_710_000_000_000, None, true);
    let tx_b = make_external_tx(&b, &kp_b, 1_710_000_000_000, None, false);
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("authority".into()),
        norito::json::Value::String(a.to_string()),
    );
    assert!(filter_tx(&expr, &tx_a));
    assert!(!filter_tx(&expr, &tx_b));
}
#[test]
fn tx_predicate_from_filter_applies_without_feature() {
    use iroha_data_model::query::dsl_fast::EvaluatePredicate;
    let (a, kp_a) = account_with_key();
    let (b, kp_b) = account_with_key();
    let tx_a = make_external_tx(&a, &kp_a, 1_710_000_000_000, None, true);
    let tx_b = make_external_tx(&b, &kp_b, 1_710_000_000_000, None, false);
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("authority".into()),
        norito::json::Value::String(a.to_string()),
    );
    let predicate = super::tx_predicate_from_filter(&expr);
    assert!(predicate.applies(&tx_a));
    assert!(!predicate.applies(&tx_b));
}
#[test]
fn metadata_filters_apply_locally() {
    let (account, kp) = account_with_key();
    let mut meta = dm::Metadata::default();
    meta.insert("display_name".parse().unwrap(), Json::new("Alice"));
    let tx = make_external_tx_with_metadata(&account, &kp, 1_710_000_000_000, None, true, meta);
    let expr_eq = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("metadata.display_name".into()),
        json_value(&"Alice"),
    );
    assert!(filter_tx(&expr_eq, &tx));
    let expr_in = crate::filter::FilterExpr::In(
        crate::filter::FieldPath("metadata.display_name".into()),
        vec![json_value(&"Bob"), json_value(&"Alice")],
    );
    assert!(filter_tx(&expr_in, &tx));
    let expr_exists =
        crate::filter::FilterExpr::Exists(crate::filter::FieldPath("metadata.display_name".into()));
    assert!(filter_tx(&expr_exists, &tx));
    let expr_missing =
        crate::filter::FilterExpr::Exists(crate::filter::FieldPath("metadata.unknown".into()));
    assert!(!filter_tx(&expr_missing, &tx));
    let mut meta_null = dm::Metadata::default();
    meta_null.insert("note".parse().unwrap(), Json::new(json::Value::Null));
    let tx_null =
        make_external_tx_with_metadata(&account, &kp, 1_710_000_000_500, None, true, meta_null);
    let expr_is_null =
        crate::filter::FilterExpr::IsNull(crate::filter::FieldPath("metadata.note".into()));
    assert!(filter_tx(&expr_is_null, &tx_null));
}
#[test]
fn filter_asset_id_eq_matches_instruction_asset() {
    let (account, kp) = account_with_key();
    let asset_def: dm::AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    let asset_id = dm::AssetId::new(asset_def.clone(), account.clone());
    let mint = dm::Mint::asset_quantity(1_u32, asset_id.clone());
    let tx =
        make_external_tx_with_instructions(&account, &kp, 1_710_000_000_000, vec![mint.into()]);
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("asset_id".into()),
        norito::json::Value::from(asset_id.to_string()),
    );
    assert!(filter_tx(&expr, &tx));
    let (other_account, _) = account_with_key();
    let other_id = dm::AssetId::new(asset_def, other_account);
    let expr_miss = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("asset_id".into()),
        norito::json::Value::from(other_id.to_string()),
    );
    assert!(!filter_tx(&expr_miss, &tx));
}
#[test]
fn filter_asset_id_eq_matches_transfer_recipient_bucket() {
    let (authority, keypair): (dm::AccountId, KeyPair) = account_with_key();
    let (sender, _) = account_with_key();
    let (recipient, _) = account_with_key();
    let (other, _) = account_with_key();
    let asset_def: dm::AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    let source_asset_id = dm::AssetId::new(asset_def.clone(), sender.clone());
    let recipient_asset_id = dm::AssetId::new(asset_def.clone(), recipient.clone());
    let other_asset_id = dm::AssetId::new(asset_def, other);
    let tx = make_external_tx_with_instructions(
        &authority,
        &keypair,
        1_710_000_000_000,
        vec![
            dm::Transfer::asset_quantity(source_asset_id.clone(), 1_u32, recipient.clone()).into(),
        ],
    );
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("asset_id".into()),
        norito::json::Value::from(recipient_asset_id.to_string()),
    );
    let miss = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("asset_id".into()),
        norito::json::Value::from(other_asset_id.to_string()),
    );
    assert!(filter_tx(&expr, &tx));
    assert!(!filter_tx(&miss, &tx));
}
#[test]
fn tx_filter_adapter_accepts_asset_id_eq() {
    let telemetry = MaybeTelemetry::disabled();
    let (account, _kp) = account_with_key();
    let asset_def: dm::AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    let asset_id = dm::AssetId::new(asset_def, account);
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("asset_id".into()),
        norito::json::Value::from(asset_id.to_string()),
    );
    assert!(validate_tx_filter_adapter(&expr, &telemetry).is_ok());
}
#[test]
fn tx_filter_adapter_accepts_asset_definition_id_eq() {
    let telemetry = MaybeTelemetry::disabled();
    let asset_def: dm::AssetDefinitionId =
        test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400dd");
    let expr = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("asset_id".into()),
        norito::json::Value::from(asset_def.to_string()),
    );
    assert!(validate_tx_filter_adapter(&expr, &telemetry).is_ok());
}
#[test]
fn filter_timestamp_range_matches() {
    let (a, kp) = account_with_key();
    let tx = make_external_tx(&a, &kp, 1_710_000_000_000, None, true);
    let gte = crate::filter::FilterExpr::Gte(
        crate::filter::FieldPath("timestamp_ms".into()),
        norito::json::Value::from(1_700_000_000_000u64),
    );
    let lte = crate::filter::FilterExpr::Lte(
        crate::filter::FieldPath("timestamp_ms".into()),
        norito::json::Value::from(1_720_000_000_000u64),
    );
    let expr = crate::filter::FilterExpr::And(vec![gte, lte]);
    assert!(filter_tx(&expr, &tx));
}
#[test]
fn filter_entrypoint_hash_in_matches_only_target() {
    let (a, kp) = account_with_key();
    let h_match: GenericHashOf<dm::TransactionEntrypoint> =
        GenericHashOf::from_untyped_unchecked(Hash::prehashed([0x55; Hash::LENGTH]));
    let h_other: GenericHashOf<dm::TransactionEntrypoint> =
        GenericHashOf::from_untyped_unchecked(Hash::prehashed([0x66; Hash::LENGTH]));
    let tx_ok = make_external_tx(&a, &kp, 1710, Some(h_match), true);
    let tx_no = make_external_tx(&a, &kp, 1710, Some(h_other), true);
    let h_match_str = format!("{}", h_match);
    let expr = crate::filter::FilterExpr::In(
        crate::filter::FieldPath("entrypoint_hash".into()),
        vec![norito::json::Value::String(h_match_str)],
    );
    assert!(filter_tx(&expr, &tx_ok));
    assert!(!filter_tx(&expr, &tx_no));
}
#[test]
fn filter_result_ok_eq_matches() {
    let (a, kp) = account_with_key();
    let tx_true = make_external_tx(&a, &kp, 100, None, true);
    let tx_false = make_external_tx(&a, &kp, 100, None, false);
    let expr_true = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("result_ok".into()),
        norito::json::Value::Bool(true),
    );
    assert!(filter_tx(&expr_true, &tx_true));
    assert!(filter_tx(&expr_true, &tx_false));
    let expr_false = crate::filter::FilterExpr::Eq(
        crate::filter::FieldPath("result_ok".into()),
        norito::json::Value::Bool(false),
    );
    assert!(!filter_tx(&expr_false, &tx_false));
    assert!(!filter_tx(&expr_false, &tx_true));
}
#[test]
fn filter_not_and_or_across_fields() {
    let (a, kp_a) = account_with_key();
    let (b, kp_b) = account_with_key();
    let tx_a = make_external_tx(&a, &kp_a, 1500, None, true);
    let tx_b = make_external_tx(&b, &kp_b, 900, None, true);
    let tx_c = make_external_tx(&b, &kp_b, 2500, None, false);
    let expr = crate::filter::FilterExpr::Or(vec![
        crate::filter::FilterExpr::Not(Box::new(crate::filter::FilterExpr::Eq(
            crate::filter::FieldPath("authority".into()),
            norito::json::Value::String(a.to_string()),
        ))),
        crate::filter::FilterExpr::Gt(
            crate::filter::FieldPath("timestamp_ms".into()),
            norito::json::Value::from(2000u64),
        ),
    ]);
    assert!(!filter_tx(&expr, &tx_a));
    assert!(filter_tx(&expr, &tx_b));
    assert!(filter_tx(&expr, &tx_c));
}
#[test]
fn kaigi_signal_from_transaction_extracts_metadata() {
    let (authority, keypair) = account_with_key();
    let mut metadata = dm::Metadata::default();
    metadata.insert(
        "kaigi_signal".parse().unwrap(),
        Json::new(crate::json_object(vec![
            crate::json_entry("schema", "iroha-demo-kaigi-chain-signal/v1"),
            crate::json_entry("callId", "kaigi:weekly-sync"),
            crate::json_entry("signalKind", "answer"),
            crate::json_entry("hostAccountId", authority.to_string()),
            crate::json_entry("participantAccountId", authority.to_string()),
            crate::json_entry("createdAtMs", 1_700_000_000_000_u64),
            crate::json_entry(
                "encryptedSignal",
                crate::json_object(vec![crate::json_entry(
                    "schema",
                    "iroha-demo-kaigi-sealed-box/v1",
                )]),
            ),
        ])),
    );
    let tx = make_external_tx_with_metadata(
        &authority,
        &keypair,
        1_700_000_000_100,
        None,
        true,
        metadata,
    );
    let signal = kaigi_signal_from_transaction(&tx, true).unwrap();
    let authority_literal = authority.to_string();
    assert_eq!(signal.call_id, "kaigi:weekly-sync");
    assert_eq!(signal.signal_kind, "answer");
    assert_eq!(signal.created_at_ms, 1_700_000_000_000);
    assert_eq!(signal.timestamp_ms, Some(1_700_000_000_100));
    assert_eq!(
        signal.authority.as_deref(),
        Some(authority_literal.as_str())
    );
    assert_eq!(
        signal.participant_account_id.as_deref(),
        Some(authority_literal.as_str())
    );
}
#[test]
fn kaigi_signal_from_transaction_hides_identities_for_private_calls() {
    let (authority, keypair) = account_with_key();
    let mut metadata = dm::Metadata::default();
    metadata.insert(
        "kaigi_signal".parse().unwrap(),
        Json::new(crate::json_object(vec![
            crate::json_entry("schema", "iroha-demo-kaigi-chain-signal/v1"),
            crate::json_entry("callId", "kaigi:weekly-sync"),
            crate::json_entry("signalKind", "answer"),
            crate::json_entry("hostAccountId", authority.to_string()),
            crate::json_entry("participantAccountId", authority.to_string()),
            crate::json_entry("createdAtMs", 1_700_000_000_000_u64),
        ])),
    );
    let tx = make_external_tx_with_metadata(
        &authority,
        &keypair,
        1_700_000_000_100,
        None,
        true,
        metadata,
    );
    let signal = kaigi_signal_from_transaction(&tx, false).unwrap();
    assert_eq!(signal.call_id, "kaigi:weekly-sync");
    assert!(signal.authority.is_none());
    assert!(signal.host_account_id.is_none());
    assert!(signal.participant_account_id.is_none());
}
#[test]
fn kaigi_call_view_hides_host_identity_for_private_calls() {
    let (host, _) = account_with_key();
    let call_id = iroha_data_model::kaigi::KaigiId::new(
        DomainId::try_new("kaigi", "universal").unwrap(),
        "weekly-sync".parse().unwrap(),
    );
    let record = iroha_data_model::kaigi::KaigiRecord {
        id: call_id,
        host,
        billing_account: None,
        title: Some("Weekly Sync".to_owned()),
        description: None,
        max_participants: Some(1),
        gas_rate_per_minute: 0,
        metadata: Metadata::default(),
        scheduled_start_ms: Some(1_700_000_000_000),
        privacy_mode: iroha_data_model::kaigi::KaigiPrivacyMode::ZkRosterV1,
        room_policy: iroha_data_model::kaigi::KaigiRoomPolicy::Authenticated,
        relay_manifest: None,
        host_commitment: None,
        participants: Vec::new(),
        participant_metadata: std::collections::BTreeMap::new(),
        roster_root: Hash::prehashed([0x44; Hash::LENGTH]).into(),
        roster_commitments: Vec::new(),
        nullifier_log: Vec::new(),
        usage_commitments: Vec::new(),
        status: iroha_data_model::kaigi::KaigiStatus::Active,
        created_at_ms: 1_700_000_000_000,
        ended_at_ms: None,
        total_duration_ms: 0,
        total_billed_gas: 0,
        segments_recorded: 0,
    };
    let view = kaigi_call_view_from_record(&record);
    assert!(view.host_account_id.is_none());
    assert!(view.billing_account_id.is_none());
}
#[test]
fn convert_kaigi_call_event_maps_roster_and_end_updates() {
    use iroha_data_model::events::data::prelude::{DomainEvent, KaigiRosterSummary};
    let call_id = iroha_data_model::kaigi::KaigiId::new(
        DomainId::try_new("kaigi", "universal").unwrap(),
        "weekly-sync".parse().unwrap(),
    );
    let roster_event = EventBox::Data(SharedDataEvent::from(
        iroha_data_model::events::data::DataEvent::Domain(DomainEvent::KaigiRosterSummary(
            KaigiRosterSummary::new(
                call_id.clone(),
                iroha_data_model::kaigi::KaigiPrivacyMode::ZkRosterV1,
                1,
                1,
                0,
                Some(Hash::prehashed([0x44; Hash::LENGTH]).into()),
            ),
        )),
    ));
    let (kind, payload) = convert_kaigi_call_event(&roster_event, &call_id).unwrap();
    assert_eq!(kind, "roster_updated");
    assert_eq!(
        payload.get("kind").and_then(Value::as_str),
        Some("roster_updated"),
    );
    assert_eq!(
        payload.get("privacy_mode").and_then(Value::as_str),
        Some("private"),
    );
    let (host, _) = account_with_key();
    let record = iroha_data_model::kaigi::KaigiRecord {
        id: call_id.clone(),
        host,
        billing_account: None,
        title: None,
        description: None,
        max_participants: None,
        gas_rate_per_minute: 0,
        metadata: dm::Metadata::default(),
        scheduled_start_ms: None,
        privacy_mode: iroha_data_model::kaigi::KaigiPrivacyMode::Transparent,
        room_policy: iroha_data_model::kaigi::KaigiRoomPolicy::Authenticated,
        relay_manifest: None,
        host_commitment: None,
        roster_root: Hash::prehashed([0x55; Hash::LENGTH]).into(),
        roster_commitments: Vec::new(),
        nullifier_log: Vec::new(),
        usage_commitments: Vec::new(),
        status: iroha_data_model::kaigi::KaigiStatus::Ended,
        created_at_ms: 1,
        ended_at_ms: Some(2),
        total_duration_ms: 0,
        total_billed_gas: 0,
        segments_recorded: 0,
        participants: Vec::new(),
        participant_metadata: std::collections::BTreeMap::new(),
    };
    let ended_event = EventBox::Data(SharedDataEvent::from(
        iroha_data_model::events::data::DataEvent::Domain(DomainEvent::MetadataInserted(
            iroha_data_model::events::data::prelude::MetadataChanged {
                target: call_id.domain_id.clone(),
                key: iroha_data_model::kaigi::kaigi_metadata_key(&call_id.call_name).unwrap(),
                value: Json::new(record),
            },
        )),
    ));
    let (kind, payload) = convert_kaigi_call_event(&ended_event, &call_id).unwrap();
    assert_eq!(kind, "ended");
    assert_eq!(payload.get("ended_at_ms").and_then(Value::as_u64), Some(2));
}
#[test]
fn explorer_pagination_window_matches_paginate_semantics() {
    assert_eq!(explorer_pagination_window(0, 0), (1, 0, 1));
    assert_eq!(explorer_pagination_window(1, 5), (5, 0, 5));
    assert_eq!(explorer_pagination_window(3, 2), (2, 4, 6));
    let (_, start_index, end_index) = explorer_pagination_window(3, 2);
    let kept: Vec<u64> = (0..8)
        .filter(|index| *index >= start_index && *index < end_index)
        .collect();
    assert_eq!(kept, vec![4, 5]);
}
#[test]
fn explorer_pagination_meta_keeps_page_and_counts() {
    let meta = explorer_pagination_meta(0, 1, 3);
    assert_eq!(meta.page, 0);
    assert_eq!(meta.per_page, 1);
    assert_eq!(meta.total_items, 3);
    assert_eq!(meta.total_pages, 3);
    let meta = explorer_pagination_meta(2, 5, 12);
    assert_eq!(meta.page, 2);
    assert_eq!(meta.per_page, 5);
    assert_eq!(meta.total_items, 12);
    assert_eq!(meta.total_pages, 3);
}
