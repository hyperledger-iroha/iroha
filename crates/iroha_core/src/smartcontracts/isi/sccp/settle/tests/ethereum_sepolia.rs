//! Ethereum Sepolia burn proof and release, and the outbound record, through the SCCP
//! instruction and receipt paths. The synthetic beacon chain runs Sepolia's compiled profile
//! after the Gloas upgrade.

use super::*;
use crate::smartcontracts::isi::sccp::{
    commitment, inbound, light_clients, outbound, reference_fixture_support, risk,
    test_support::{
        funded_xor_state_with_network, initialize_route_escrows, install_exposure_with_bond,
        mint_route_asset, select_first_verifier,
    },
};
use iroha_data_model::{
    block::BlockHeader,
    isi::sccp::SubmitSccpInboundMessageV1,
    sccp::{
        deployment::{SccpDeploymentV1, SccpEvmDeploymentV1},
        governance::SccpInitializeLightClientActionV1,
        inbound::SccpSourceProofBytesV1,
        light_client::{SccpLcInitExpectationV1, SccpLightClientParamsV1},
    },
};
use iroha_sccp::{
    light_client::{
        ethereum::{
            EthereumAncestryV1, EthereumEventSelectorV1, EthereumLogRefV1, EthereumProofAnchorV1,
            EthereumSourceProofV1,
        },
        proof::SccpSourceProofV1,
    },
    test_support::ethereum::{
        SyntheticBeaconChainV1, SyntheticBlockFieldsV1, execution_header_rlp,
        receipt_root_and_proof, successful_receipt, transfer_log,
    },
    v1::{
        evm_abi::TransferToTairaLogV1,
        hashes::{transfer_leaf, word_address},
    },
};

const SEPOLIA: SccpNetworkV1 = SccpNetworkV1::EthereumSepolia;
const T0: u64 = 1_798_700_000_000;
/// Number of the execution block that holds the burn.
const BURN_BLOCK: u64 = 12_446_245;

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

/// Bind the revision to the contract at `address`, and install the light client.
fn connect(
    stx: &mut StateTransaction<'_, '_>,
    chain: &SyntheticBeaconChainV1,
    address: [u8; 20],
    revision: u32,
    nonce: u64,
    time_ms: u64,
) {
    let mut route = store::routes::get(&*stx.world, &SEPOLIA).unwrap().clone();
    let binding = route.revisions.get_mut(&revision).unwrap();
    binding.deployment = SccpDeploymentV1::Evm(SccpEvmDeploymentV1 {
        address,
        runtime_code_hash: [0x92; 32],
    });
    binding.destination_word = binding.deployment.destination_word();
    binding.next_outbound_nonce = nonce;
    store::routes::insert(stx, SEPOLIA, route).unwrap();
    select_first_verifier(stx, SEPOLIA);
    light_clients::initialize(
        stx,
        &SccpInitializeLightClientActionV1 {
            network: SEPOLIA,
            expected: SccpLcInitExpectationV1::Absent,
            params: SccpLightClientParamsV1::defaults_for(SEPOLIA).unwrap(),
            bootstrap: chain.bootstrap_at_unix_ms(time_ms),
        },
        [1; 32],
    )
    .unwrap();
}

/// The burn `log` in a block of `chain` at `time_ms`, finalized by a later sync committee
/// signature.
fn burn_proof(
    chain: &SyntheticBeaconChainV1,
    emitter: [u8; 20],
    log: &TransferToTairaLogV1,
    time_ms: u64,
) -> EthereumSourceProofV1 {
    let receipts = [
        successful_receipt(Vec::new()),
        successful_receipt(vec![transfer_log(emitter, log)]),
    ];
    let (receipts_root, receipt_proof) = receipt_root_and_proof(&receipts, 1);
    let event_header = execution_header_rlp(&SyntheticBlockFieldsV1 {
        parent_hash: [0x51; 32],
        number: BURN_BLOCK,
        timestamp: time_ms / 1_000,
        state_root: [0x52; 32],
        receipts_root,
    });
    let execution = chain.register_header(&event_header);
    let signature_slot = chain.signature_slot_for(&execution) + 1;
    EthereumSourceProofV1 {
        anchor: EthereumProofAnchorV1::FinalityUpdate(Box::new(
            chain.finality_update_for(execution, signature_slot),
        )),
        ancestry: EthereumAncestryV1::SameBlock,
        event_header,
        transaction_index: 1,
        receipt_proof,
        event: EthereumEventSelectorV1::TransferToTaira(EthereumLogRefV1 { log_index: 0 }),
    }
}

#[test]
fn a_sepolia_burn_releases_its_xor_exactly_once() {
    let fixture = fixture("native_transfer_event_v1.json");
    let row = row(&fixture["transfers"], "source_profile", "ethereum-sepolia");
    let payload_bytes = field_bytes(row, "payload");
    let payload = SccpTransferPayloadV1::decode(&payload_bytes).unwrap();
    let recipient = inbound::recipient_account(&payload).expect("creditable Taira account");
    let contract: [u8; 20] = field_bytes(&row["log"], "address").try_into().unwrap();
    let (revision, amount) = (payload.route_revision, payload.amount);
    let state = fixture_state(&fixture);
    let chain = SyntheticBeaconChainV1::sepolia();
    let mut block = state.block(header_at(5, T0 + 60_000));
    let mut setup = block.transaction_for_fastpq_testing(Hash::new(b"sepolia-escrow"));
    install_value_route(
        &mut setup,
        SEPOLIA,
        revision,
        SccpRouteActivationV1::Bidirectional,
        10 * amount, // The immediate release allowance is a tenth of the cap.
    );
    connect(&mut setup, &chain, contract, revision, 0, T0);
    mint_route_asset(&mut setup, SEPOLIA, &holder(), amount);
    fund(&mut setup, SEPOLIA, revision, amount);
    let id = payload.message_id(setup.network_id().as_bytes()).unwrap();
    assert_eq!(id.as_slice(), field_bytes(row, "message_id"));
    let escrow = escrow_of(&setup, SEPOLIA);
    assert_ne!(escrow, escrow_of(&setup, ETH), "one escrow per route");
    assert_eq!(route_balance(&*setup.world, SEPOLIA, &recipient), 0);
    assert_eq!(route_balance(&*setup.world, SEPOLIA, &escrow), amount);
    setup.apply();

    let log = TransferToTairaLogV1 {
        message_id: id,
        sender: payload.sender.bytes.clone().try_into().unwrap(),
        nonce: payload.nonce,
        payload: payload_bytes.clone(),
    };
    let proof = |chain: &SyntheticBeaconChainV1, emitter| burn_proof(chain, emitter, &log, T0);
    let submit = |network, proof: SccpSourceProofBytesV1| SubmitSccpInboundMessageV1 {
        network,
        revision,
        payload: payload_bytes.clone(),
        proof,
    };
    let sepolia = |proof| {
        SccpSourceProofV1::EthereumSepolia(proof)
            .to_bytes()
            .unwrap()
    };
    let mainnet = |proof| SccpSourceProofV1::Ethereum(proof).to_bytes().unwrap();
    // Another contract, a proof framed for mainnet, the same proof on the mainnet route, and a
    // block that the sync committee of a chain with mainnet's domain signed.
    for (name, refused) in [
        (
            "contract",
            submit(SEPOLIA, sepolia(proof(&chain, [0x48; 20]))),
        ),
        ("frame", submit(SEPOLIA, mainnet(proof(&chain, contract)))),
        ("route", submit(ETH, sepolia(proof(&chain, contract)))),
        (
            "chain",
            submit(
                SEPOLIA,
                sepolia(proof(&SyntheticBeaconChainV1::mainnet(), contract)),
            ),
        ),
    ] {
        let mut foreign = block.transaction_for_fastpq_testing(Hash::new(name.as_bytes()));
        assert!(
            refused.execute(&holder(), &mut foreign).is_err(),
            "{name} is refused"
        );
        assert_eq!(route_balance(&*foreign.world, SEPOLIA, &recipient), 0);
    }

    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"sepolia-burn"));
    submit(SEPOLIA, sepolia(proof(&chain, contract)))
        .execute(&holder(), &mut tx)
        .unwrap();
    assert_eq!(
        risk::get(&*tx.world, (SEPOLIA, revision)).latest_verified_height,
        BURN_BLOCK
    );
    assert_eq!(route_balance(&*tx.world, SEPOLIA, &recipient), amount);
    assert_eq!(route_balance(&*tx.world, SEPOLIA, &escrow), 0);
    assert_eq!(liability(&tx, SEPOLIA, revision), 0);
    assert_escrow_invariant(&*tx.world, "verified Sepolia burn");
    let record = store::inbound_messages::get(&*tx.world, &id).expect("inbound record");
    assert_eq!(record.source_locator.source_height, BURN_BLOCK);
    tx.apply();

    let mut retry = block.transaction_for_fastpq_testing(Hash::new(b"sepolia-duplicate"));
    let error = submit(SEPOLIA, sepolia(proof(&chain, contract)))
        .execute(&holder(), &mut retry)
        .unwrap_err();
    assert!(error.to_string().contains("already proven"), "{error}");
    assert_eq!(route_balance(&*retry.world, SEPOLIA, &recipient), amount);
}

#[test]
fn a_transfer_to_sepolia_locks_its_xor_and_commits_the_contract_leaf() {
    let fixture = fixture("payload_v1.json");
    let row = row(
        &fixture["directions"],
        "label",
        "sora-taira->ethereum-sepolia",
    );
    let expected_bytes = field_bytes(row, "payload");
    let expected = SccpTransferPayloadV1::decode(&expected_bytes).unwrap();
    let state = fixture_state(&fixture);
    let height = 1010; // Signed by the fixture committee.
    let time_ms = 1_800_000_000_000 - 60_000;
    let mut block = state.block(header_at(height, time_ms));
    let mut stx = block.transaction_for_fastpq_testing(Hash::new(b"sepolia-outbound"));
    install_value_route(
        &mut stx,
        SEPOLIA,
        expected.route_revision,
        SccpRouteActivationV1::Bidirectional,
        expected.amount,
    );
    let mut parameters = store::parameters::get(&*stx.world).unwrap();
    parameters.outbound_ttl_ms = expected.deadline_ms - time_ms;
    store::parameters::set(&mut stx, Some(parameters));
    mint_route_asset(&mut stx, SEPOLIA, &holder(), expected.amount);
    let held = route_balance(&*stx.world, SEPOLIA, &holder());
    install_exposure_with_bond(&mut stx, ETH, expected.amount, 10_000);
    let chain = SyntheticBeaconChainV1::sepolia();
    let contract = [0x48; 20];
    connect(
        &mut stx,
        &chain,
        contract,
        expected.route_revision,
        expected.nonce,
        time_ms - 60_000,
    );
    let record = |recipient: Vec<u8>, amount: u128| RecordSccpMessage {
        network: SEPOLIA,
        expected_revision: expected.route_revision,
        amount: Numeric::try_new(amount, 9).unwrap(),
        recipient,
    };
    // The contract itself, the zero address and an address of another chain.
    for recipient in [contract.to_vec(), vec![0; 20], vec![0x22; 32]] {
        outbound::execute_record(record(recipient, ONE_XOR), &holder(), &mut stx)
            .expect_err("refused");
    }
    assert!(store::outbound_messages::is_empty(&*stx.world));
    outbound::execute_record(
        record(expected.recipient.bytes.clone(), expected.amount),
        &holder(),
        &mut stx,
    )
    .expect("record");
    assert_eq!(liability(&stx, SEPOLIA, 1), expected.amount);
    assert_eq!(
        route_balance(&*stx.world, SEPOLIA, &holder()),
        held - expected.amount
    );
    assert_escrow_invariant(&*stx.world, "transfer to Sepolia");
    let id = *store::outbound_by_nonce::get(&*stx.world, &(SEPOLIA, 1, expected.nonce))
        .expect("recorded nonce");
    let message = store::outbound_messages::get(&*stx.world, &id)
        .expect("record")
        .clone();
    assert_eq!(message.payload, expected_bytes);
    assert_eq!(id.as_slice(), field_bytes(row, "message_id"));
    // The leaf commits the message to this contract, as the contract recomputes it.
    assert_eq!(message.leaf, transfer_leaf(&id, &word_address(&contract)));
    let committed = commitment::commit_block(&mut stx, height)
        .unwrap()
        .expect("transfer block");
    assert_eq!((committed.message_count, committed.root), (1, message.leaf));
}
