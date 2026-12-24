//! Successor-only delivery consent and the cut between the two settlement contracts.
use super::*;
use crate::runtime::{activate_additions_for_testing, catalog::additions::SORAFS_RELIABILITY};
use iroha_data_model::{
    isi::InstructionBox,
    transaction::{FeePaymentIntent, TransactionBuilder},
};

#[test]
fn settlement_requires_the_buyers_exact_single_use_delivery_acknowledgement() {
    let [settler, buyer, provider, treasury] = [41, 42, 43, 44].map(keypair);
    let mut state = state_with_settlement_accounts(
        &settler,
        &buyer,
        &provider,
        &treasury,
        TEST_TRADE_LOCK_MICRO + 1,
    );
    seed_component_crypto_policy(&state);
    activate_additions_for_testing(&state.world, SORAFS_RELIABILITY.module).unwrap();
    let genesis = crate::smartcontracts::isi::musubi::archive_replay_genesis_at(1);
    let parent = genesis.hash();
    state
        .kura()
        .store_block(
            iroha_data_model::block::SharedSignedBlock::try_new(
                genesis,
                &state.ivm_execution_budget(),
            )
            .expect("admit signed genesis"),
        )
        .expect("retain the genesis body before exposing its hash");
    state.push_block_hash_for_testing(parent);
    let buyer_id = account(&buyer);
    let provider_id = account(&provider);
    let settler_id = account(&settler);
    let network_id = state.network_id;
    let mut block = state.block(BlockHeader::new(
        2_u64.try_into().unwrap(),
        Some(parent),
        None,
        NOW * 1_000,
        0,
    ));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"buyer delivery fixture"));
    ensure_settlement_drained(tx.world()).unwrap();
    let policy = activate_policy(&mut tx, &settler_id);
    ensure_settlement_drained(tx.world()).unwrap();
    let mut delivery = receipt(&provider, 1, 9, 8, 0, 10);
    delivery.chunk_hash = *blake3::hash(b"0123456789").as_bytes();
    let delivery = sign_receipt(delivery, &provider);
    open_settlement_lock(&mut tx, &buyer_id, &provider_id, &settler_id, &delivery);
    // A transfer from outside into the channel's custody must not stop the payment below.
    super::reliability_tests::donate(
        &mut tx,
        &buyer_id,
        &orderbook_settlement_escrow_id(delivery.channel_id),
    )
    .unwrap();
    assert!(ensure_settlement_drained(tx.world()).is_err());
    let channel = read_channel(tx.world(), delivery.channel_id)
        .unwrap()
        .unwrap();
    let prepare = |bytes: &[u8], start, digest| {
        iroha_data_model::sorafs::orderbook_submission::prepare_sorafs_delivery_acknowledgement_v1(
            &channel,
            &buyer_id,
            policy,
            encode(&delivery),
            start,
            digest,
            bytes,
        )
    };
    assert!(prepare(b"012345678X", 0, delivery.chunk_hash).is_err());
    assert!(prepare(b"0123456789", 1, delivery.chunk_hash).is_err());
    assert!(prepare(b"0123456789", 0, [0xA5; 32]).is_err());
    let record = prepare(b"0123456789", 0, delivery.chunk_hash).unwrap();
    let instruction: InstructionBox = record.clone().into();
    let sign = |key: &KeyPair, items: Vec<InstructionBox>| {
        TransactionBuilder::new(
            network_id,
            account(key),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(items)
        .sign(key.private_key())
    };
    assert!(record.clone().execute(&buyer_id, &mut tx).is_err());
    tx.apply();
    for key in [&provider, &settler, &buyer] {
        let signed = sign(key, vec![instruction.clone()]);
        let mut tx = block.transaction_for_fastpq_testing(Hash::from(signed.hash_as_entrypoint()));
        tx.current_network_entrypoint_hash = Some(signed.hash_as_entrypoint());
        tx.current_tx_hash = Some(signed.hash());
        tx.current_entrypoint_index = Some(0);
        assert!(
            capture_delivery_ack(&mut tx, &signed, &instruction, 0, false)
                .unwrap()
                .is_none()
        );
        let batch = sign(key, vec![instruction.clone(), instruction.clone()]);
        assert!(
            capture_delivery_ack(&mut tx, &batch, &instruction, 0, true)
                .unwrap()
                .is_none()
        );
        tx.direct_orderbook_ack =
            capture_delivery_ack(&mut tx, &signed, &instruction, 0, true).unwrap();
        assert!(tx.direct_orderbook_ack.is_some());
        if account(key) != buyer_id {
            assert!(record.clone().execute(&account(key), &mut tx).is_err());
            assert!(tx.direct_orderbook_ack.is_none());
            continue;
        }
        let other = receipt(&provider, 2, 9, 8, 0, 10);
        assert!(
            RecordSorafsOrderbookSettlementReceipt::new(encode(&other), policy)
                .execute(&buyer_id, &mut tx)
                .is_err()
        );
        assert!(record.clone().execute(&buyer_id, &mut tx).is_err());
        assert_no_receipt_status_mutation(&tx);
        assert_eq!(asset_balance(&tx, &provider_id), Quantity::zero());
        tx.direct_orderbook_ack =
            capture_delivery_ack(&mut tx, &signed, &instruction, 0, true).unwrap();
        record
            .clone()
            .execute(&buyer_id, &mut tx)
            .expect("exact buyer consent");
        tx.direct_orderbook_ack =
            capture_delivery_ack(&mut tx, &signed, &instruction, 0, true).unwrap();
        assert!(record.clone().execute(&buyer_id, &mut tx).is_err());
        tx.apply();
    }
    let tx = block.transaction();
    assert_eq!(
        asset_balance(&tx, &provider_id),
        delivery.provider_credit.into_quantity()
    );
    assert_eq!(
        read_receipt(tx.world(), delivery.receipt_id)
            .unwrap()
            .unwrap()
            .recorded_by,
        buyer_id
    );
}

#[test]
fn settlement_change_refuses_live_orders_and_inconsistent_status() {
    let operator = keypair(47);
    let state = state_with_accounts(&[&operator]);
    seed_component_crypto_policy(&state);
    let mut block = state.block(block_header());
    let mut tx = block.transaction();
    activate_policy(&mut tx, &account(&operator));
    let mut status = read_status(tx.world()).unwrap().unwrap();
    status.partially_filled_orders = 1;
    tx.world
        .smart_contract_state
        .insert(status_key().clone(), encode(&status));
    assert!(ensure_settlement_drained(tx.world()).is_err());
    tx.world.smart_contract_state.remove(status_key().clone());
    assert!(ensure_settlement_drained(tx.world()).is_err());
}
