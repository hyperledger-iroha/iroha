use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use iroha_crypto::Hash;
use iroha_data_model::{
    ChainId,
    account::Account,
    block::BlockHeader,
    domain::Domain,
    fastpq::{TransferDeltaTranscript, TransferTranscript},
    isi::Log,
    nexus::DataSpaceId,
    permission::Permission,
    role::{Role, RoleId},
    transaction::TransactionBuilder,
};
use iroha_logger::Level;
use iroha_primitives::json::Json;
use iroha_test_samples::{ALICE_ID, BOB_ID, gen_account_in};
use nonzero_ext::nonzero;

use super::*;
use crate::{
    block::BlockBuilder, kura::Kura, query::store::LiveQueryStore, tx::AcceptedTransaction,
};

#[test]
fn validate_and_record_transactions_sets_tx_set_hash() {
    let (authority, keypair) = gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("valid domain");
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let world = World::with([domain], [account], []);
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(world, kura, query);

    let chain_id: ChainId = "00000000-0000-0000-0000-000000000000"
        .parse()
        .expect("valid chain id");
    let mut builder = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(0));
    let tx1 = builder
        .with_instructions([Log::new(Level::INFO, "alpha".to_owned())])
        .sign(keypair.private_key());
    let mut builder = TransactionBuilder::new(
        chain_id,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(0));
    let tx2 = builder
        .with_instructions([Log::new(Level::INFO, "beta".to_owned())])
        .sign(keypair.private_key());

    let accepted = vec![
        AcceptedTransaction::new_unchecked(Cow::Owned(tx1.clone())),
        AcceptedTransaction::new_unchecked(Cow::Owned(tx2.clone())),
    ];
    let new_block = BlockBuilder::new(accepted)
        .chain(0, state.view().latest_block().as_deref())
        .sign(keypair.private_key())
        .unpack(|_| {});
    let header = new_block.header();
    let mut state_block = state.block(header);
    let _ = new_block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});

    let mut entry_hashes = [tx1.hash_as_entrypoint(), tx2.hash_as_entrypoint()];
    entry_hashes.sort_unstable();
    let expected = crate::fastpq::tx_set_hash_from_ordered_hashes(entry_hashes.iter().copied());
    assert_eq!(state_block.fastpq_tx_set_hash, Some(expected));
}

#[test]
fn capture_exec_witness_uses_cached_tx_set_hash() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(World::default(), kura, query);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut state_block = state.block(header);
    let _guard = crate::sumeragi::witness::exec_witness_guard();
    crate::sumeragi::witness::start_block();

    let tx_set_hash = [0xEE; 32];
    state_block.set_fastpq_tx_set_hash(tx_set_hash);

    let delta = TransferDeltaTranscript {
        from_account: (*ALICE_ID).clone(),
        to_account: (*BOB_ID).clone(),
        asset_definition: iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        ),
        amount: Quantity::from(10u32),
        from_balance_before: Quantity::from(100u32),
        from_balance_after: Quantity::from(90u32),
        to_balance_before: Quantity::from(0u32),
        to_balance_after: Quantity::from(10u32),
        from_smt_witness: iroha_data_model::fastpq::TransferSmtWitness::default(),
        to_smt_witness: iroha_data_model::fastpq::TransferSmtWitness::default(),
    };
    let batch_hash = Hash::prehashed([0x11; 32]);
    let transcript = TransferTranscript {
        batch_hash,
        deltas: vec![delta.clone()],
        authority_digest: crate::fastpq::authority_digest(&ALICE_ID),
        poseidon_preimage_digest: Some(crate::fastpq::poseidon_preimage_digest(
            &delta,
            &batch_hash,
        )),
    };
    crate::sumeragi::witness::record_fastpq_transcript(&transcript);

    state_block.capture_exec_witness();
    let witness = state_block.take_exec_witness().expect("exec witness");
    let context = state_block
        .take_fastpq_witness_context()
        .expect("FASTPQ context");
    assert!(witness.fastpq_batches.is_empty());
    assert_eq!(context.tx_set_hash, Some(tx_set_hash));
}

#[test]
fn capture_exec_witness_skips_replay_blocks_and_clears_active_capture() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(World::default(), kura, query);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut state_block = state.block(header);
    state_block.replay_compatibility = true;
    let _guard = crate::sumeragi::witness::exec_witness_guard();
    crate::sumeragi::witness::start_block();

    let delta = TransferDeltaTranscript {
        from_account: (*ALICE_ID).clone(),
        to_account: (*BOB_ID).clone(),
        asset_definition: iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        ),
        amount: Quantity::from(10u32),
        from_balance_before: Quantity::from(100u32),
        from_balance_after: Quantity::from(90u32),
        to_balance_before: Quantity::from(0u32),
        to_balance_after: Quantity::from(10u32),
        from_smt_witness: iroha_data_model::fastpq::TransferSmtWitness::default(),
        to_smt_witness: iroha_data_model::fastpq::TransferSmtWitness::default(),
    };
    let batch_hash = Hash::prehashed([0x44; 32]);
    let transcript = TransferTranscript {
        batch_hash,
        deltas: vec![delta.clone()],
        authority_digest: crate::fastpq::authority_digest(&ALICE_ID),
        poseidon_preimage_digest: Some(crate::fastpq::poseidon_preimage_digest(
            &delta,
            &batch_hash,
        )),
    };
    crate::sumeragi::witness::record_fastpq_transcript(&transcript);

    state_block.capture_exec_witness();
    assert!(state_block.take_exec_witness().is_none());
    assert!(state_block.take_fastpq_witness_context().is_none());
    let witness = crate::sumeragi::witness::drain_exec_witness();
    assert!(witness.reads.is_empty());
    assert!(witness.writes.is_empty());
    assert!(witness.fastpq_transcripts.is_empty());
}

#[test]
fn capture_exec_witness_threads_entry_dataspace_dsid() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(World::default(), kura, query);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut state_block = state.block(header);
    let _guard = crate::sumeragi::witness::exec_witness_guard();
    crate::sumeragi::witness::start_block();

    let delta = TransferDeltaTranscript {
        from_account: (*ALICE_ID).clone(),
        to_account: (*BOB_ID).clone(),
        asset_definition: iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        ),
        amount: Quantity::from(10u32),
        from_balance_before: Quantity::from(100u32),
        from_balance_after: Quantity::from(90u32),
        to_balance_before: Quantity::from(0u32),
        to_balance_after: Quantity::from(10u32),
        from_smt_witness: iroha_data_model::fastpq::TransferSmtWitness::default(),
        to_smt_witness: iroha_data_model::fastpq::TransferSmtWitness::default(),
    };
    let batch_hash = Hash::prehashed([0x22; 32]);
    let transcript = TransferTranscript {
        batch_hash,
        deltas: vec![delta.clone()],
        authority_digest: crate::fastpq::authority_digest(&ALICE_ID),
        poseidon_preimage_digest: Some(crate::fastpq::poseidon_preimage_digest(
            &delta,
            &batch_hash,
        )),
    };
    crate::sumeragi::witness::record_fastpq_transcript(&transcript);

    let dsid = DataSpaceId::new(7);
    let mut entries = BTreeMap::new();
    entries.insert(batch_hash, dsid);
    state_block.set_fastpq_entry_dataspaces(entries);

    state_block.capture_exec_witness();
    let witness = state_block.take_exec_witness().expect("exec witness");
    let context = state_block
        .take_fastpq_witness_context()
        .expect("FASTPQ context");
    assert!(witness.fastpq_batches.is_empty());
    assert_eq!(
        context.entry_dataspaces.get(&batch_hash),
        Some(&crate::fastpq::dataspace_id_bytes(dsid))
    );
}

#[test]
fn capture_exec_witness_sets_perm_root() {
    let perm = Permission::new("perm_a".to_string(), Json::new(()));
    let role_id: RoleId = "role_a".parse().expect("role id");
    let permissions = BTreeSet::from([perm.clone()]);
    let permission_epochs = BTreeMap::from([(perm.clone(), 0)]);
    let role = Role {
        id: role_id.clone(),
        permissions,
        permission_epochs,
    };
    let entries = [(role_id.clone(), role.clone())];
    let expected =
        crate::fastpq::permission_table_root(entries.iter().map(|(id, role)| (id, role)));

    let mut world = World::with([], [], []);
    world.roles.insert(role.id.clone(), role);
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(world, kura, query);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut state_block = state.block(header);
    let _guard = crate::sumeragi::witness::exec_witness_guard();
    crate::sumeragi::witness::start_block();

    let delta = TransferDeltaTranscript {
        from_account: (*ALICE_ID).clone(),
        to_account: (*BOB_ID).clone(),
        asset_definition: iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        ),
        amount: Quantity::from(10u32),
        from_balance_before: Quantity::from(100u32),
        from_balance_after: Quantity::from(90u32),
        to_balance_before: Quantity::from(0u32),
        to_balance_after: Quantity::from(10u32),
        from_smt_witness: iroha_data_model::fastpq::TransferSmtWitness::default(),
        to_smt_witness: iroha_data_model::fastpq::TransferSmtWitness::default(),
    };
    let batch_hash = Hash::prehashed([0x33; 32]);
    let transcript = TransferTranscript {
        batch_hash,
        deltas: vec![delta.clone()],
        authority_digest: crate::fastpq::authority_digest(&ALICE_ID),
        poseidon_preimage_digest: Some(crate::fastpq::poseidon_preimage_digest(
            &delta,
            &batch_hash,
        )),
    };
    crate::sumeragi::witness::record_fastpq_transcript(&transcript);

    state_block.capture_exec_witness();
    let witness = state_block.take_exec_witness().expect("exec witness");
    let context = state_block
        .take_fastpq_witness_context()
        .expect("FASTPQ context");
    assert!(witness.fastpq_batches.is_empty());
    assert_eq!(
        context.public_inputs.expect("public inputs").perm_root,
        expected
    );
}
