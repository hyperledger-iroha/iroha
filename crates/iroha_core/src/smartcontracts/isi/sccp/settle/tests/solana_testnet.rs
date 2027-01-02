//! Solana testnet burn proof and release, and the outbound record, through the SCCP
//! instruction and receipt paths.

use super::*;
use crate::smartcontracts::isi::sccp::{
    commitment, inbound, light_clients, outbound, reference_fixture_support, risk,
    test_support::{
        funded_xor_state_with_network, initialize_route_escrows, install_exposure_with_bond,
        mint_route_asset, select_first_verifier,
    },
    transfer_limit,
};
use iroha_data_model::{
    block::BlockHeader,
    isi::sccp::SubmitSccpInboundMessageV1,
    sccp::{
        deployment::{SccpDeploymentV1, SccpSolanaDeploymentV1},
        governance::{SccpInitializeLightClientActionV1, SccpSetOutboundTransferLimitActionV1},
        light_client::SccpLcInitExpectationV1,
    },
};
use iroha_sccp::{
    light_client::proof::SccpSourceProofV1, test_support::solana::SyntheticSolanaClusterV1,
    v1::hashes::transfer_leaf,
};

const SOLANA: SccpNetworkV1 = SccpNetworkV1::SolanaTestnet;
/// A slot of testnet epoch 1130.
const SLOT: u64 = 482_639_825;
const T0: u64 = 1_798_700_000_000;

fn fixture(file: &str) -> norito::json::Value {
    norito::json::from_slice(&std::fs::read(reference_fixture_support::path(file)).unwrap())
        .unwrap()
}

fn field_bytes(row: &norito::json::Value, name: &str) -> Vec<u8> {
    hex::decode(row[name].as_str().unwrap().strip_prefix("0x").unwrap()).unwrap()
}

/// The row of `rows` whose `key` is `value`.
fn row<'a>(rows: &'a norito::json::Value, key: &str, value: &str) -> &'a norito::json::Value {
    rows.as_array()
        .unwrap()
        .iter()
        .find(|row| row[key].as_str() == Some(value))
        .expect("fixture row")
}

/// A state on the fixture's Taira network.
fn fixture_state(fixture: &norito::json::Value) -> State {
    let genesis_hash = field_bytes(fixture, "taira_network_id").try_into().unwrap();
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed(genesis_hash)),
    );
    let state = funded_xor_state_with_network(&holder(), ONE_XOR, Some(network));
    initialize_route_escrows(&state);
    state
}

fn header_at(height: u64, time_ms: u64) -> BlockHeader {
    BlockHeader::new(height.try_into().unwrap(), None, None, time_ms, 0)
}

/// Bind the revision to a bridge of the cluster's program, and install the light client.
fn connect(
    stx: &mut StateTransaction<'_, '_>,
    cluster: &SyntheticSolanaClusterV1,
    bridge: [u8; 32],
    revision: u32,
    nonce: u64,
    time_ms: u64,
) {
    let mut route = store::routes::get(&*stx.world, &SOLANA).unwrap().clone();
    let binding = route.revisions.get_mut(&revision).unwrap();
    binding.deployment = SccpDeploymentV1::Solana(SccpSolanaDeploymentV1 {
        program: cluster.program,
        program_hash: [0x92; 32],
        bridge,
    });
    binding.destination_word = binding.deployment.destination_word();
    binding.next_outbound_nonce = nonce;
    store::routes::insert(stx, SOLANA, route).unwrap();
    let (bootstrap, params) = cluster.bootstrap(SLOT, time_ms);
    select_first_verifier(stx, SOLANA);
    light_clients::initialize(
        stx,
        &SccpInitializeLightClientActionV1 {
            network: SOLANA,
            expected: SccpLcInitExpectationV1::Absent,
            params,
            bootstrap,
        },
        [1; 32],
    )
    .unwrap();
}

#[test]
fn a_solana_burn_releases_its_xor_exactly_once() {
    let fixture = fixture("native_transfer_event_v1.json");
    let row = row(&fixture["transfers"], "source_profile", "solana-testnet");
    let payload_bytes = field_bytes(row, "payload");
    let payload = SccpTransferPayloadV1::decode(&payload_bytes).unwrap();
    let recipient = inbound::recipient_account(&payload).expect("creditable Taira account");
    let bridge: [u8; 32] = field_bytes(row, "bridge").try_into().unwrap();
    let (revision, amount) = (payload.route_revision, payload.amount);
    let cluster = SyntheticSolanaClusterV1::new(&[40, 30, 20, 10]);
    let state = fixture_state(&fixture);
    let mut block = state.block(header_at(5, T0 + 60_000));
    let mut setup = block.transaction_for_fastpq_testing(Hash::new(b"solana-escrow"));
    install_value_route(
        &mut setup,
        SOLANA,
        revision,
        SccpRouteActivationV1::Bidirectional,
        10 * amount, // The immediate release allowance is a tenth of the cap.
    );
    connect(&mut setup, &cluster, bridge, revision, 0, T0);
    mint_route_asset(&mut setup, SOLANA, &holder(), amount);
    fund(&mut setup, SOLANA, revision, amount);
    let id = payload.message_id(setup.network_id().as_bytes()).unwrap();
    assert_eq!(id.as_slice(), field_bytes(row, "message_id"));
    let escrow = escrow_of(&setup, SOLANA);
    assert_eq!(route_balance(&*setup.world, SOLANA, &recipient), 0);
    assert_eq!(route_balance(&*setup.world, SOLANA, &escrow), amount);
    setup.apply();

    let submit = |bridge: [u8; 32]| {
        let witness = cluster.witness(bridge, field_bytes(row, "event"));
        let proof = cluster.event_proof(SLOT + 9, T0 + 4_000, &witness);
        SubmitSccpInboundMessageV1 {
            network: SOLANA,
            revision,
            payload: payload_bytes.clone(),
            proof: SccpSourceProofV1::SolanaTestnet(proof).to_bytes().unwrap(),
        }
    };
    // The same event of another bridge of the same program.
    let mut foreign = block.transaction_for_fastpq_testing(Hash::new(b"solana-foreign"));
    assert!(submit([0x48; 32]).execute(&holder(), &mut foreign).is_err());
    assert_eq!(route_balance(&*foreign.world, SOLANA, &recipient), 0);
    drop(foreign);

    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"solana-burn"));
    submit(bridge).execute(&holder(), &mut tx).unwrap();
    assert_eq!(
        risk::get(&*tx.world, (SOLANA, revision)).latest_verified_height,
        SLOT + 9
    );
    assert_eq!(route_balance(&*tx.world, SOLANA, &recipient), amount);
    assert_eq!(route_balance(&*tx.world, SOLANA, &escrow), 0);
    assert_eq!(liability(&tx, SOLANA, revision), 0);
    assert_escrow_invariant(&*tx.world, "verified Solana burn");
    let record = store::inbound_messages::get(&*tx.world, &id).expect("inbound record");
    assert_eq!(record.source_locator.source_height, SLOT + 9);
    tx.apply();

    let mut retry = block.transaction_for_fastpq_testing(Hash::new(b"solana-duplicate"));
    let error = submit(bridge).execute(&holder(), &mut retry).unwrap_err();
    assert!(error.to_string().contains("already proven"), "{error}");
    assert_eq!(route_balance(&*retry.world, SOLANA, &recipient), amount);
}

#[test]
fn a_transfer_to_solana_locks_its_xor_and_commits_the_bridge_leaf() {
    let fixture = fixture("payload_v1.json");
    let row = row(
        &fixture["directions"],
        "label",
        "sora-taira->solana-testnet",
    );
    let expected_bytes = field_bytes(row, "payload");
    let expected = SccpTransferPayloadV1::decode(&expected_bytes).unwrap();
    assert_eq!(expected.amount, u128::from(u64::MAX));
    let state = fixture_state(&fixture);
    let height = 1010; // Signed by the fixture committee.
    let time_ms = 1_800_000_000_000 - 60_000;
    let mut block = state.block(header_at(height, time_ms));
    let mut stx = block.transaction_for_fastpq_testing(Hash::new(b"solana-outbound"));
    install_value_route(
        &mut stx,
        SOLANA,
        expected.route_revision,
        SccpRouteActivationV1::Bidirectional,
        expected.amount,
    );
    let mut parameters = store::parameters::get(&*stx.world).unwrap();
    parameters.outbound_ttl_ms = expected.deadline_ms - time_ms;
    store::parameters::set(&mut stx, Some(parameters));
    mint_route_asset(&mut stx, SOLANA, &holder(), expected.amount);
    let held = route_balance(&*stx.world, SOLANA, &holder());
    install_exposure_with_bond(&mut stx, ETH, expected.amount, 10_000);
    let cluster = SyntheticSolanaClusterV1::new(&[40, 30, 20, 10]);
    let bridge = [0x47; 32];
    connect(
        &mut stx,
        &cluster,
        bridge,
        expected.route_revision,
        expected.nonce,
        time_ms - 60_000,
    );
    let record = |recipient: Vec<u8>, amount: u128| RecordSccpMessage {
        network: SOLANA,
        expected_revision: expected.route_revision,
        amount: Numeric::try_new(amount, 9).unwrap(),
        recipient,
    };
    // The starting limit refuses the largest SPL amount. The Parliament removes the limit of this
    // route here, so that it cannot hide the refusals below.
    let error = outbound::execute_record(
        record(expected.recipient.bytes.clone(), expected.amount),
        &holder(),
        &mut stx,
    )
    .expect_err("the vector exceeds the starting limit");
    assert!(error.to_string().contains("above the transfer limit"));
    transfer_limit::set(
        &mut stx,
        SccpSetOutboundTransferLimitActionV1 {
            network: SOLANA,
            max_amount: None,
        },
    )
    .expect("remove the route limit");
    // The bridge, its program, the zero address, an address of another chain, and more than an
    // SPL token's supply.
    for (recipient, amount) in [
        (bridge.to_vec(), ONE_XOR),
        (cluster.program.to_vec(), ONE_XOR),
        (vec![0; 32], ONE_XOR),
        (vec![0x22; 20], ONE_XOR),
        (expected.recipient.bytes.clone(), 1 << 64),
    ] {
        outbound::execute_record(record(recipient, amount), &holder(), &mut stx)
            .expect_err("refused");
    }
    assert!(store::outbound_messages::is_empty(&*stx.world));
    outbound::execute_record(
        record(expected.recipient.bytes.clone(), expected.amount),
        &holder(),
        &mut stx,
    )
    .expect("record");
    assert_eq!(liability(&stx, SOLANA, 1), expected.amount);
    assert_eq!(
        route_balance(&*stx.world, SOLANA, &holder()),
        held - expected.amount
    );
    assert_escrow_invariant(&*stx.world, "transfer to Solana");
    let id = *store::outbound_by_nonce::get(&*stx.world, &(SOLANA, 1, expected.nonce))
        .expect("recorded nonce");
    let message = store::outbound_messages::get(&*stx.world, &id)
        .expect("record")
        .clone();
    assert_eq!(message.payload, expected_bytes);
    assert_eq!(id.as_slice(), field_bytes(row, "message_id"));
    // The leaf commits the message to this bridge, as the Solana program recomputes it.
    assert_eq!(message.leaf, transfer_leaf(&id, &bridge));
    let committed = commitment::commit_block(&mut stx, height)
        .unwrap()
        .expect("transfer block");
    assert_eq!((committed.message_count, committed.root), (1, message.leaf));
}
