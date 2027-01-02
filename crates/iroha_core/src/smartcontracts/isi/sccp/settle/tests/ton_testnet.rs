//! TON testnet burn proof, release and readback through the SCCP instruction and receipt paths,
//! on the XOR route and on the KUSD route of the same chain.

use super::*;
use crate::smartcontracts::isi::sccp::{
    commitment, inbound, light_clients,
    read::native::{SccpNativeReadControl, message_metadata},
    reference_fixture_support,
    test_support::{funded_xor_state_with_network, mint_route_asset, route_balance},
};
use iroha_data_model::{
    block::BlockHeader,
    isi::sccp::SubmitSccpInboundMessageV1,
    sccp::{
        deployment::{SccpDeploymentV1, SccpTonDeploymentV1},
        governance::{SccpInitializeLightClientActionV1, SccpSetOutboundTransferLimitActionV1},
        light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
    },
};
use iroha_sccp::{
    api::{SccpMessageStatusV1, SccpOutboundStateV1, SccpRecordedStateV1},
    test_support::ton::{SyntheticTonChainV1, SyntheticTonEventV1},
    v1::{hashes::transfer_leaf, network::domain, ton_cell::locked_code_refs},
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

/// A state on the fixture's Taira network whose holder owns 1 XOR, for the staking policy only.
fn fixture_state(fixture: &norito::json::Value) -> State {
    let genesis_hash = field_bytes(fixture, "taira_network_id").try_into().unwrap();
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed(genesis_hash)),
    );
    let state = funded_xor_state_with_network(&holder(), ONE_XOR, Some(network));
    crate::smartcontracts::isi::sccp::test_support::initialize_route_escrows(&state);
    state
}

/// The balance of `account` in the asset the *other* TON testnet route carries.
fn other_balance(
    world: &(impl WorldReadOnly + ?Sized),
    network: SccpNetworkV1,
    account: &AccountId,
) -> u128 {
    let other = if network == SccpNetworkV1::TonTestnetKusd {
        SccpNetworkV1::TonTestnet
    } else {
        SccpNetworkV1::TonTestnetKusd
    };
    route_balance(world, other, account)
}

#[test]
fn ton_testnet_burn_proof_releases_the_fixture_payload_exactly_once() {
    burn_proof_releases_once(SccpNetworkV1::TonTestnet);
}

#[test]
fn ton_testnet_kusd_burn_proof_releases_kusd_exactly_once() {
    burn_proof_releases_once(SccpNetworkV1::TonTestnetKusd);
}

fn burn_proof_releases_once(network: SccpNetworkV1) {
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
    let state = fixture_state(&fixture);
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
        10 * amount, // The immediate release allowance is a tenth of the cap.
    );
    bind_ton_minter(&mut setup, network, revision, minter, 0);
    mint_route_asset(&mut setup, network, &holder(), amount);
    fund(&mut setup, network, revision, amount);
    light_clients::initialize(
        &mut setup,
        &SccpInitializeLightClientActionV1 {
            network: network.source_chain(),
            expected: SccpLcInitExpectationV1::Absent,
            params: SccpLightClientParamsV1::defaults_for(network.source_chain()).unwrap(),
            bootstrap: chain.bootstrap(100, 0, t0, t0 + 65_536),
        },
        [1; 32],
    )
    .unwrap();
    let id = payload.message_id(setup.network_id().as_bytes()).unwrap();
    assert_eq!(id.as_slice(), field_bytes(row, "message_id"));
    let escrow = escrow_of(&setup, network);
    assert_eq!(route_balance(&*setup.world, network, &recipient), 0);
    assert_eq!(route_balance(&*setup.world, network, &escrow), amount);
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
    assert_eq!(
        crate::smartcontracts::isi::sccp::risk::get(&*tx.world, (network, revision))
            .latest_verified_height,
        150,
        "masterchain registration fixes the proof height even for a shard burn"
    );
    assert_eq!(route_balance(&*tx.world, network, &recipient), amount);
    assert_eq!(other_balance(&*tx.world, network, &recipient), 0);
    assert_eq!(liability(&tx, network, revision), 0);
    assert_eq!(route_balance(&*tx.world, network, &escrow), 0);
    assert!(
        store::light_clients::get(&*tx.world, &SccpNetworkV1::TonTestnetKusd).is_none(),
        "a route that shares a chain has no light client of its own"
    );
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
    assert_eq!(route_balance(&*retry.world, network, &recipient), amount);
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
fn ton_testnet_kusd_transfer_limit_and_shared_xor_stake_bound() {
    use crate::smartcontracts::isi::sccp::{leaves, test_support::install_exposure_with_bond};
    use iroha_data_model::parameter::sccp_transfer_limits::DEFAULT_MAX_AMOUNT as LIMIT;

    let xor = SccpNetworkV1::TonTestnet;
    let kusd = SccpNetworkV1::TonTestnetKusd;
    let state = fixture_state(&fixture("payload_v1.json"));
    let height = 1010;
    let timestamp = 1_800_000_000_000 - 60_000;
    let mut block = state.block(BlockHeader::new(
        std::num::NonZeroU64::new(height).unwrap(),
        None,
        None,
        timestamp,
        0,
    ));
    let mut stx = block.transaction_for_fastpq_testing(Hash::new(b"ton-testnet-shared-stake"));
    for (network, minter) in [(xor, 0x35), (kusd, 0x36)] {
        install_value_route(
            &mut stx,
            network,
            1,
            SccpRouteActivationV1::Bidirectional,
            2 * LIMIT,
        );
        bind_ton_minter(&mut stx, network, 1, [minter; 32], 0);
        mint_route_asset(&mut stx, network, &holder(), 2 * LIMIT);
    }
    // Two of four self-bonds cover 2 * LIMIT across both routes. Use one live TON client.
    install_exposure_with_bond(&mut stx, ETH, LIMIT, 10_000);
    let t0 = u32::try_from(timestamp / 1_000).unwrap() - 2_000;
    light_clients::initialize(
        &mut stx,
        &SccpInitializeLightClientActionV1 {
            network: xor,
            expected: SccpLcInitExpectationV1::Absent,
            params: SccpLightClientParamsV1::defaults_for(xor).unwrap(),
            bootstrap: SyntheticTonChainV1::testnet([0x54; 32]).bootstrap(100, 0, t0, t0 + 65_536),
        },
        [1; 32],
    )
    .unwrap();

    let record = |network, amount: u128| RecordSccpMessage {
        network,
        expected_revision: 1,
        amount: Numeric::try_new(amount, 9).unwrap(),
        recipient: ton_account([0x22; 32]),
    };
    let initial = [xor, kusd].map(|network| route_balance(&*stx.world, network, &holder()));
    let check = |tx: &StateTransaction<'_, '_>, positions: [(u128, u64); 2], count: usize| {
        for ((network, held), (locked, nonce)) in
            [xor, kusd].into_iter().zip(initial).zip(positions)
        {
            let route = store::routes::get(&*tx.world, &network).unwrap();
            let revision = &route.revisions[&1];
            assert_eq!(revision.liability, locked);
            assert_eq!(revision.next_outbound_nonce, nonce);
            assert_eq!(route_balance(&*tx.world, network, &holder()), held - locked);
            assert_eq!(route_balance(&*tx.world, network, &route.escrow), locked);
        }
        assert_eq!(leaves::leaf_count_at(&*tx.world, height), count);
        assert_escrow_invariant(&*tx.world, "TON testnet shared stake");
    };

    let error = record(kusd, LIMIT + 1)
        .execute(&holder(), &mut stx)
        .unwrap_err();
    assert!(error.to_string().contains("above the transfer limit"));
    check(&stx, [(0, 0), (0, 0)], 0);

    record(kusd, LIMIT).execute(&holder(), &mut stx).unwrap();
    check(&stx, [(0, 0), (LIMIT, 1)], 1);
    record(xor, LIMIT - ONE_XOR)
        .execute(&holder(), &mut stx)
        .unwrap();
    let near_limit = [(LIMIT - ONE_XOR, 1), (LIMIT, 1)];
    check(&stx, near_limit, 2);

    // Either route would exceed shared collateral by one base unit, despite ample supply caps.
    for network in [xor, kusd] {
        let error = record(network, ONE_XOR + 1)
            .execute(&holder(), &mut stx)
            .unwrap_err();
        assert!(error.to_string().contains("aggregate SCCP locked value"));
        check(&stx, near_limit, 2);
    }
    record(xor, ONE_XOR).execute(&holder(), &mut stx).unwrap();
    check(&stx, [(LIMIT, 2), (LIMIT, 1)], 3);
}

#[test]
fn ton_testnet_outbound_record_commits_the_minter_leaf_and_reads_back_as_recorded() {
    outbound_record_locks_and_commits(SccpNetworkV1::TonTestnet, "taira_ton_testnet_xor");
}

#[test]
fn ton_testnet_kusd_outbound_record_locks_kusd_and_commits_the_minter_leaf() {
    outbound_record_locks_and_commits(SccpNetworkV1::TonTestnetKusd, "taira_ton_testnet_kusd");
}

fn outbound_record_locks_and_commits(network: SccpNetworkV1, route_id: &str) {
    // The account id at which the TON contract fixtures place the minter (0:35…35).
    let minter = [0x35; 32];
    let fixture = fixture("payload_v1.json");
    let row = fixture["directions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row["label"].as_str() == Some(&*format!("sora-taira->{}", network.profile_key()))
        })
        .unwrap();
    let expected_bytes = field_bytes(row, "payload");
    let expected = SccpTransferPayloadV1::decode(&expected_bytes).unwrap();
    let state = fixture_state(&fixture);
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
    mint_route_asset(&mut stx, network, &holder(), expected.amount);
    let (held, untouched) = (
        route_balance(&*stx.world, network, &holder()),
        other_balance(&*stx.world, network, &holder()),
    );
    // This vector transfers the maximum 96-bit amount. Back the full cap even at this
    // boundary and use a separate, fresh TON testnet client for the destination.
    crate::smartcontracts::isi::sccp::test_support::install_exposure_with_bond(
        &mut stx,
        ETH,
        expected.amount,
        10_000,
    );
    let t0 = u32::try_from(timestamp / 1_000).unwrap() - 2_000;
    light_clients::initialize(
        &mut stx,
        &SccpInitializeLightClientActionV1 {
            network: network.source_chain(),
            expected: SccpLcInitExpectationV1::Absent,
            params: SccpLightClientParamsV1::defaults_for(network.source_chain()).unwrap(),
            bootstrap: SyntheticTonChainV1::testnet([0x54; 32]).bootstrap(100, 0, t0, t0 + 65_536),
        },
        [1; 32],
    )
    .unwrap();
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
    // The default limit rejects the 96-bit vector. Enact the exact boundary on this route
    // before checking recipients so the amount check cannot mask their rejection.
    let recipient = expected.recipient.bytes.clone();
    let error = crate::smartcontracts::isi::sccp::outbound::execute_record(
        record(recipient.clone()),
        &holder(),
        &mut stx,
    )
    .expect_err("the vector exceeds the default limit");
    assert!(error.to_string().contains("above the transfer limit"));
    crate::smartcontracts::isi::sccp::transfer_limit::set(
        &mut stx,
        SccpSetOutboundTransferLimitActionV1 {
            network,
            max_amount: Some(expected.amount),
        },
    )
    .expect("raise the route limit to the vector amount");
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
    crate::smartcontracts::isi::sccp::outbound::execute_record(
        record(recipient.clone()),
        &holder(),
        &mut stx,
    )
    .expect("record");
    let revision = store::routes::get(&*stx.world, &network).unwrap().revisions[&1].clone();
    assert_eq!(revision.liability, expected.amount);
    assert_eq!(
        route_balance(&*stx.world, network, &holder()),
        held - expected.amount
    );
    assert_eq!(
        other_balance(&*stx.world, network, &holder()),
        untouched,
        "a transfer on one route leaves the other route's asset alone"
    );
    assert_eq!(
        route_balance(&*stx.world, network, &escrow_of(&stx, network)),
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
    assert_eq!(
        (payload.source_domain, payload.dest_domain),
        (0, domain(network))
    );
    assert_eq!(payload.route_id, route_id);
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
