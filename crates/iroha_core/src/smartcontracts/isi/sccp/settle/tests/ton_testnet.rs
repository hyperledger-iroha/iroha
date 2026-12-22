//! TON testnet burn proof, release and readback through the SCCP instruction and receipt paths.

use super::*;
use crate::smartcontracts::isi::sccp::{
    commitment, inbound, light_clients,
    read::native::{SccpNativeReadControl, message_metadata},
    reference_fixture_support,
    test_support::funded_xor_state_with_network,
};
use iroha_data_model::{
    block::BlockHeader,
    isi::sccp::SubmitSccpInboundMessageV1,
    sccp::{
        deployment::{SccpDeploymentV1, SccpTonDeploymentV1},
        governance::SccpInitializeLightClientActionV1,
        light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
    },
};
use iroha_sccp::{
    api::{SccpMessageStatusV1, SccpOutboundStateV1, SccpRecordedStateV1},
    test_support::ton::{SyntheticTonChainV1, SyntheticTonEventV1},
    v1::{hashes::transfer_leaf, ton_cell::locked_code_refs},
};

/// Bind revision `revision` of `network` to a TON minter at `master_account` with the locked
/// first-release code, as `RegisterRoute` of a TON deployment does.
fn bind_ton_minter(
    stx: &mut StateTransaction<'_, '_>,
    network: SccpNetworkV1,
    revision: u32,
    master_account: [u8; 32],
    next_outbound_nonce: u64,
) {
    let mut route = store::routes::get(&*stx.world, &network).unwrap().clone();
    let binding = route.revisions.get_mut(&revision).unwrap();
    let [minter_code, wallet_code, bucket_code] = locked_code_refs();
    binding.deployment = SccpDeploymentV1::Ton(SccpTonDeploymentV1 {
        master_account,
        minter_code,
        wallet_code,
        bucket_code,
    });
    binding.next_outbound_nonce = next_outbound_nonce;
    binding.destination_word = binding.deployment.destination_word();
    store::routes::insert(stx, network, route).unwrap();
}

/// A TON payload account: four zero workchain bytes and the 32-byte account id.
fn ton_account(account_id: [u8; 32]) -> Vec<u8> {
    let mut bytes = vec![0; 4];
    bytes.extend_from_slice(&account_id);
    bytes
}

fn fixture(file: &str) -> norito::json::Value {
    norito::json::from_slice(&std::fs::read(reference_fixture_support::path(file)).unwrap())
        .unwrap()
}

fn field_bytes(row: &norito::json::Value, name: &str) -> Vec<u8> {
    hex::decode(row[name].as_str().unwrap().strip_prefix("0x").unwrap()).unwrap()
}

fn fixture_state(fixture: &norito::json::Value, units: u128) -> State {
    let genesis_hash = field_bytes(fixture, "taira_network_id").try_into().unwrap();
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed(genesis_hash)),
    );
    let state = funded_xor_state_with_network(&holder(), units, Some(network));
    // The funded World contains XOR from genesis. Its first block creates the AXT
    // incarnation that every subsequent block checks before it can retain World.
    state
        .block(crate::smartcontracts::isi::sccp::test_support::header(1))
        .commit_world_overlay_for_testing()
        .expect("initialize the fixture's genesis asset incarnations");
    let mut block = state.block(crate::smartcontracts::isi::sccp::test_support::header(3));
    let mut setup = block.transaction_for_fastpq_testing(Hash::new(b"ton-testnet-profile"));
    store::parameters::set(
        &mut setup,
        Some(iroha_data_model::sccp::params::SccpParametersV1::taira_default()),
    );
    crate::smartcontracts::isi::sccp::escrow::create_route_escrows(&mut setup).unwrap();
    let network = SccpNetworkV1::TonTestnet;
    assert!(!store::routes::contains(&*setup.world, &network));
    light_clients::activate_profile(
        &mut setup,
        &iroha_data_model::sccp::governance::SccpActivateLightClientProfileActionV1 {
            network,
            version: 1,
            profile_hash: iroha_sccp::light_client::profile::TON_TESTNET.profile_hash(),
        },
        [4; 32],
    )
    .unwrap();
    let activation = store::light_client_profiles::get(&*setup.world, &(network, 1)).unwrap();
    assert_eq!(activation.activation_height, 4);
    assert!(
        store::routes::get(&*setup.world, &network)
            .unwrap()
            .revisions
            .is_empty()
    );
    setup.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("retain the activated testnet profile for the settlement block");
    state
}

#[test]
fn ton_testnet_burn_proof_releases_the_fixture_payload_exactly_once() {
    let network = SccpNetworkV1::TonTestnet;
    let fixture = fixture("native_transfer_event_v1.json");
    let row = fixture["transfers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["source_profile"].as_str() == Some(network.profile_key()))
        .expect("TON testnet burn fixture");
    let payload_bytes = field_bytes(row, "payload");
    let payload = SccpTransferPayloadV1::decode(&payload_bytes).unwrap();
    let recipient = inbound::recipient_account(&payload).expect("creditable Taira account");
    assert_eq!(recipient, authority(20));
    let minter: [u8; 32] = field_bytes(row, "minter").try_into().unwrap();
    let revision = payload.route_revision;
    let amount = payload.amount;

    let t0 = 1_790_000_000;
    let chain = SyntheticTonChainV1::testnet([0x54; 32]);
    let state = fixture_state(&fixture, amount);
    let mut block = state.block(BlockHeader::new(
        std::num::NonZeroU64::new(5).unwrap(),
        None,
        None,
        u64::from(t0 + 2_000) * 1_000,
        0,
    ));
    let mut setup = block.transaction_for_fastpq_testing(Hash::new(b"ton-testnet-escrow"));
    install_value_route(
        &mut setup,
        network,
        revision,
        SccpRouteActivationV1::Bidirectional,
        amount,
    );
    bind_ton_minter(&mut setup, network, revision, minter, 0);
    fund(&mut setup, network, revision, amount);
    light_clients::initialize(
        &mut setup,
        &SccpInitializeLightClientActionV1 {
            network,
            expected: SccpLcInitExpectationV1::Absent,
            params: SccpLightClientParamsV1::defaults_for(network).unwrap(),
            bootstrap: chain.bootstrap(100, 0, t0, t0 + 65_536),
        },
        [1; 32],
    )
    .unwrap();
    let id = payload.message_id(setup.network_id().as_bytes()).unwrap();
    assert_eq!(id.as_slice(), field_bytes(row, "message_id"));
    let escrow = escrow_of(&setup, network);
    assert_eq!(xor_balance(&*setup.world, &recipient), 0);
    assert_eq!(xor_balance(&*setup.world, &escrow), amount);
    setup.apply();

    let event = SyntheticTonEventV1::Transfer {
        message_id: id,
        nonce: payload.nonce,
        sender: payload.sender.bytes[4..].try_into().unwrap(),
        amount,
        payload: payload_bytes.clone(),
    };
    assert_eq!(
        SyntheticTonChainV1::event_body_boc(&event),
        field_bytes(row, "ext_out_body")
    );
    let proof = chain.signed_event_proof(minter, event, t0 + 500);
    let submit = SubmitSccpInboundMessageV1 {
        network,
        revision,
        payload: payload_bytes.clone(),
        proof,
    };
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"ton-testnet-burn"));
    submit.clone().execute(&holder(), &mut tx).unwrap();
    assert_eq!(xor_balance(&*tx.world, &recipient), amount);
    assert_eq!(liability(&tx, network, revision), 0);
    assert_eq!(xor_balance(&*tx.world, &escrow), 0);
    assert_escrow_invariant(&*tx.world, "verified TON testnet burn");
    tx.apply();

    let mut retry = block.transaction_for_fastpq_testing(Hash::new(b"ton-testnet-duplicate"));
    let prior_events = sccp_events(&retry);
    assert!(
        submit
            .execute(&holder(), &mut retry)
            .unwrap_err()
            .to_string()
            .contains("already proven")
    );
    assert_eq!(sccp_events(&retry), prior_events);
    assert_eq!(xor_balance(&*retry.world, &recipient), amount);
    assert_eq!(liability(&retry, network, revision), 0);
    let budget = iroha_allocation::AllocationBudget::new(256_000);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let control = SccpNativeReadControl {
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(30),
        stop: &stop,
    };
    let response = message_metadata::message(&retry, id, &budget, control).unwrap();
    assert!(response.data().is_final());
    let receipt: SccpMessageStatusV1 =
        norito::json::from_str(&norito::json::to_json(response.data()).unwrap()).unwrap();
    let SccpMessageStatusV1::Inbound(receipt) = receipt else {
        panic!("inbound receipt expected")
    };
    assert_eq!(receipt.message_id, id);
    assert_eq!(receipt.record.network, network);
    assert_eq!(receipt.record.revision, revision);
    assert_eq!(receipt.record.payload, payload_bytes);
    assert_eq!(receipt.record.fee_due, 0);
    assert_eq!(receipt.record.source_locator.source_height, 10);
    assert_eq!(receipt.record.source_locator.index_in_block, 0);
    assert_eq!(
        receipt.record.status,
        SccpInboundStatusV1::Released(SccpInboundSettledV1 {
            height: 5,
            payout: amount
        })
    );
}

#[test]
fn ton_testnet_outbound_record_commits_the_minter_leaf_and_reads_back_as_recorded() {
    let network = SccpNetworkV1::TonTestnet;
    // The account id at which the TON contract fixtures place the minter (0:35…35).
    let minter = [0x35; 32];
    let fixture = fixture("payload_v1.json");
    let row = fixture["directions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["label"].as_str() == Some("sora-taira->ton-testnet"))
        .unwrap();
    let expected_bytes = field_bytes(row, "payload");
    let expected = SccpTransferPayloadV1::decode(&expected_bytes).unwrap();
    let state = fixture_state(&fixture, expected.amount);
    let height = 1010; // Signed by the four-member Acton fixture committee.
    // blockX in the Acton fixture certifies T0 minus one minute.
    let timestamp = 1_800_000_000_000 - 60_000;
    let mut block = state.block(BlockHeader::new(
        std::num::NonZeroU64::new(height).unwrap(),
        None,
        None,
        timestamp,
        0,
    ));
    let mut stx = block.transaction_for_fastpq_testing(Hash::new(b"ton-testnet-outbound"));
    install_value_route(
        &mut stx,
        network,
        expected.route_revision,
        SccpRouteActivationV1::Bidirectional,
        expected.amount,
    );
    let mut parameters = store::parameters::get(&*stx.world).unwrap();
    parameters.outbound_ttl_ms = expected.deadline_ms.checked_sub(timestamp).unwrap();
    store::parameters::set(&mut stx, Some(parameters));
    bind_ton_minter(
        &mut stx,
        network,
        expected.route_revision,
        minter,
        expected.nonce,
    );
    let record = |recipient: Vec<u8>| RecordSccpMessage {
        network,
        expected_revision: expected.route_revision,
        amount: Numeric::try_new(expected.amount, 9).unwrap(),
        recipient,
    };
    // §4.4 step 5: the minter itself and a recipient of another codec are refused.
    for refused in [ton_account(minter), vec![0x22; 20]] {
        assert!(
            crate::smartcontracts::isi::sccp::outbound::execute_record(
                record(refused),
                &holder(),
                &mut stx
            )
            .is_err()
        );
    }
    assert!(store::outbound_messages::is_empty(&*stx.world));
    let recipient = expected.recipient.bytes.clone();
    crate::smartcontracts::isi::sccp::outbound::execute_record(
        record(recipient.clone()),
        &holder(),
        &mut stx,
    )
    .expect("record");
    let revision = store::routes::get(&*stx.world, &network).unwrap().revisions[&1].clone();
    assert_eq!(revision.liability, expected.amount);
    assert_eq!(xor_balance(&*stx.world, &holder()), 0);
    assert_eq!(
        xor_balance(&*stx.world, &escrow_of(&stx, network)),
        expected.amount
    );
    assert_escrow_invariant(&*stx.world, "TON testnet outbound");
    let id = *store::outbound_by_nonce::get(
        &*stx.world,
        &(network, 1, revision.next_outbound_nonce - 1),
    )
    .expect("recorded nonce");
    let message = store::outbound_messages::get(&*stx.world, &id)
        .expect("record")
        .clone();
    assert_eq!(message.network, network);
    // The leaf commits the message to this minter, as the minter's own proof check recomputes it.
    assert_eq!(message.leaf, transfer_leaf(&id, &minter));
    let payload = SccpTransferPayloadV1::decode(&message.payload).unwrap();
    assert_eq!((payload.source_domain, payload.dest_domain), (0, 6));
    assert_eq!(payload.route_id, "taira_ton_testnet_xor");
    assert_eq!(payload.recipient.bytes, recipient);
    assert_eq!(message.payload, expected_bytes);
    assert_eq!(id.as_slice(), field_bytes(row, "message_id"));
    assert_eq!(payload.amount, expected.amount);
    let taira = stx.network_id().as_bytes();
    assert_eq!(payload.message_id(taira).unwrap(), id);
    // The same transfer on the TON mainnet lane is another payload with another id.
    let on_mainnet = SccpTransferPayloadV1::outbound(
        SccpNetworkV1::TonMainnet,
        payload.nonce,
        payload.route_revision,
        payload.deadline_ms,
        payload.amount,
        payload.sender.bytes.clone(),
        recipient,
    )
    .unwrap();
    assert_ne!(on_mainnet.message_id(taira).unwrap(), id);

    // What `GET /v1/sccp/messages/{message_id}` serves for it.
    let budget = iroha_allocation::AllocationBudget::new(256_000);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let control = SccpNativeReadControl {
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(30),
        stop: &stop,
    };
    let response = message_metadata::message(&stx, id, &budget, control).unwrap();
    assert!(!response.data().is_final());
    let status: SccpMessageStatusV1 =
        norito::json::from_str(&norito::json::to_json(response.data()).unwrap()).unwrap();
    let SccpMessageStatusV1::Outbound(view) = status else {
        panic!("outbound status expected")
    };
    assert_eq!(view.message_id, id);
    assert_eq!(view.record, message);
    assert!(matches!(
        view.state,
        SccpOutboundStateV1::Recorded(SccpRecordedStateV1 { deadline_ms, .. })
            if deadline_ms == message.deadline_ms
    ));

    let committed = commitment::commit_block(&mut stx, height)
        .unwrap()
        .expect("transfer block");
    assert_eq!(committed.message_count, 1);
    assert_eq!(committed.root, message.leaf);
    assert_eq!(
        commitment::history_root_and_size(&*stx.world),
        (
            iroha_sccp::v1::hashes::history_leaf(height, &committed.root, 1),
            1,
        )
    );
}
