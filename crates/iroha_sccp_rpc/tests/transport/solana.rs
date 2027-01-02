//! The requests of the Solana JSON-RPC client.

use base64::Engine as _;
use iroha_data_model::{
    bridge::SccpNetworkV1,
    sccp::deployment::{SccpCommitteePinV1, SccpSolanaDeploymentV1},
};
use iroha_sccp::v1::{hashes::keccak256, solana_bridge::SolanaBridgeArgsV1};
use iroha_sccp_rpc::solana::{Commitment, RepairPeer, SolanaClient, base58};

use super::*;

const GENESIS: &str = "4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY";

fn client(server: &MockServer) -> SolanaClient {
    SolanaClient::new(transport(&[server], 1).0)
}

fn json(text: &str) -> Value {
    norito::json::parse_value(text).expect("JSON")
}

fn key(byte: u8) -> String {
    base58::encode(&[byte; 32])
}

#[test]
fn a_head_names_the_cluster() {
    let server = MockServer::answering(|request| {
        let calls = request.json();
        let methods: Vec<_> = calls
            .as_array()
            .expect("batch")
            .iter()
            .map(|call| call["method"].as_str().expect("method").to_owned())
            .collect();
        assert_eq!(methods, ["getSlot", "getGenesisHash"]);
        assert_eq!(calls[0]["params"], json(r#"[{"commitment":"finalized"}]"#));
        Reply::rpc_errors(&format!(
            r#"[{{"jsonrpc":"2.0","id":0,"result":77}},{{"jsonrpc":"2.0","id":0,"result":"{GENESIS}"}}]"#
        ))
    });
    let (slot, genesis) = client(&server).head(Commitment::Finalized).expect("head");
    assert_eq!((slot, base58::encode(&genesis).as_str()), (77, GENESIS));
}

#[test]
fn block_lists_stay_in_the_asked_range() {
    let server = MockServer::start(vec![
        Reply::rpc_result("[5,6,9]"),
        Reply::rpc_result("[5,6,10]"),
        Reply::rpc_result("[6,5]"),
        Reply::rpc_result("null"),
    ]);
    let client = client(&server);
    let blocks = || client.blocks(5, 9, Commitment::Confirmed);
    assert_eq!(blocks().expect("blocks"), [5, 6, 9]);
    for _ in 0..3 {
        assert!(blocks().is_err());
    }
    let (method, params) = rpc_call(&server.requests()[0]);
    assert_eq!(method, "getBlocks");
    assert_eq!(
        Value::Array(params),
        json(r#"[5,9,{"commitment":"confirmed"}]"#)
    );
}

#[test]
fn a_block_names_the_blockhash_before_it() {
    let server = MockServer::start(vec![
        Reply::rpc_result(&format!(
            r#"{{"previousBlockhash":"{}","blockhash":"{}","parentSlot":4,"blockTime":1}}"#,
            key(3),
            key(4)
        )),
        Reply::rpc_result("null"),
    ]);
    let client = client(&server);
    assert_eq!(client.previous_blockhash(5).expect("block"), Some([3; 32]));
    assert_eq!(client.previous_blockhash(6).expect("no block"), None);
    let (method, params) = rpc_call(&server.requests()[0]);
    assert_eq!(method, "getBlock");
    assert_eq!(
        Value::Array(params),
        json(
            r#"[5,{"commitment":"finalized","transactionDetails":"none","rewards":false,
                "maxSupportedTransactionVersion":255}]"#
        )
    );
}

#[test]
fn a_signature_page_has_both_ends() {
    let server = MockServer::start(vec![Reply::rpc_result("[]")]);
    let page = client(&server).signatures_page(&[6; 32], 25, Some("new"), Some("old"));
    assert_eq!(page.expect("page"), []);
    let (_, params) = rpc_call(&server.requests()[0]);
    assert_eq!(
        Value::Array(params),
        json(&format!(
            r#"["{}",{{"commitment":"finalized","limit":25,"before":"new","until":"old"}}]"#,
            key(6)
        ))
    );
}

/// An answer to `getMultipleAccounts` with these owners and contents.
fn accounts(accounts: &[(&str, &[u8])]) -> Reply {
    let entries: Vec<_> = accounts
        .iter()
        .map(|(owner, data)| {
            let data = base64::engine::general_purpose::STANDARD.encode(data);
            format!(r#"{{"owner":"{owner}","data":["{data}","base64"]}}"#)
        })
        .collect();
    Reply::rpc_errors(&format!(
        r#"[{{"jsonrpc":"2.0","id":0,"result":{{"context":{{"slot":1}},"value":[{}]}}}}]"#,
        entries.join(",")
    ))
}

fn bridge() -> (SccpSolanaDeploymentV1, Vec<u8>) {
    let args = SolanaBridgeArgsV1 {
        taira_network_id: [0x11; 32],
        consensus_instance: [0x22; 32],
        network: SccpNetworkV1::SolanaTestnet,
        route_revision: 1,
        max_wrapped_supply: 1_000,
        pin: SccpCommitteePinV1 {
            generation: 3,
            committee_root: [0x33; 32],
            start_height: 77,
            until_ms: 5_000,
        },
    };
    let encoded = args.encode();
    let data = [
        &b"SCCPbrg1"[..],
        &keccak256(&[b"SCCP/SOLANA/CONFIG/V1", &encoded]),
        &[255, 254],
        &encoded,
        &[0x33; 32],
        &3_u64.to_be_bytes(),
        &77_u64.to_be_bytes(),
        &76_u64.to_be_bytes(),
        &5_000_u64.to_be_bytes(),
        &[0; 2 + 24],
    ]
    .concat();
    let program = [7; 32];
    let deployment = SccpSolanaDeploymentV1 {
        program,
        program_hash: [0; 32],
        bridge: args.address(&program).expect("address"),
    };
    (deployment, data)
}

#[test]
fn a_bridge_is_read_with_the_cluster_time() {
    const SYSVARS: &str = "Sysvar1111111111111111111111111111111111111";
    let (deployment, data) = bridge();
    let clock = [[9; 32].as_slice(), &1_700_000_000_i64.to_le_bytes()].concat();
    let before_1970 = [[9; 32].as_slice(), &(-1_i64).to_le_bytes()].concat();
    let ours = key(7);
    let server = MockServer::start(vec![
        accounts(&[(&ours, &data), (SYSVARS, &clock)]),
        accounts(&[(&key(8), &data), (SYSVARS, &clock)]),
        accounts(&[(&ours, &data[1..]), (SYSVARS, &clock)]),
        accounts(&[(&ours, &data), (&ours, &clock)]),
        accounts(&[(&ours, &data), (SYSVARS, &before_1970)]),
        accounts(&[(&ours, &data), (SYSVARS, &clock)]),
    ]);
    let client = client(&server);
    let read = |deployment| client.bridge(SccpNetworkV1::SolanaTestnet, deployment);
    let found = read(&deployment).expect("bridge");
    assert_eq!(found.now_ms, 1_700_000_000_000);
    assert_eq!(found.state.committee.generation, 3);
    for reason in ["owner", "content", "clock owner", "clock"] {
        assert!(read(&deployment).is_err(), "{reason}");
    }
    let other = SccpSolanaDeploymentV1 {
        bridge: [1; 32],
        ..deployment
    };
    assert!(read(&other).is_err(), "another address");
}

#[test]
fn a_program_must_be_final_and_have_the_pinned_code() {
    const LOADER: &str = "BPFLoaderUpgradeab1e11111111111111111111111";
    let (mut deployment, _) = bridge();
    // SHA-256 of `abc`.
    deployment.program_hash = [
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
        0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00,
        0x15, 0xad,
    ];
    let program = [&2_u32.to_le_bytes()[..], &[5; 32]].concat();
    let code = |authority: u8, code: &[u8]| {
        [
            &3_u32.to_le_bytes()[..],
            &[9; 8],
            &[authority],
            &[0; 32],
            code,
        ]
        .concat()
    };
    let (good, padded) = (code(0, b"abc"), code(0, b"abc\0\0"));
    let (upgradable, changed) = (code(1, b"abc"), code(0, b"abd"));
    let cases: [(&str, &[u8], bool); 6] = [
        (LOADER, &good, true),
        (LOADER, &padded, true),
        (LOADER, &upgradable, false),
        (LOADER, &changed, false),
        (LOADER, &good[..40], false),
        (GENESIS, &good, false),
    ];
    for (owner, data, accepted) in cases {
        let server = MockServer::start(vec![
            accounts(&[(LOADER, &program)]),
            accounts(&[(owner, data)]),
        ]);
        assert_eq!(client(&server).check_program(&deployment).is_ok(), accepted);
    }
    let server = MockServer::start(vec![accounts(&[(GENESIS, &program)])]);
    assert!(client(&server).check_program(&deployment).is_err());
}

#[test]
fn an_unknown_transaction_is_no_error() {
    let server = MockServer::start(vec![Reply::rpc_result("null")]);
    assert_eq!(client(&server).transaction("abc").expect("answer"), None);
    let (method, params) = rpc_call(&server.requests()[0]);
    assert_eq!(method, "getTransaction");
    assert_eq!(
        Value::Array(params),
        json(
            r#"["abc",{"commitment":"finalized","encoding":"json",
                "maxSupportedTransactionVersion":255}]"#
        )
    );
}

#[test]
fn many_accounts_are_read_in_batches() {
    let server = MockServer::answering(|request| {
        let calls = request.json();
        let answers: Vec<_> = calls
            .as_array()
            .expect("batch")
            .iter()
            .map(|call| {
                assert_eq!(call["method"].as_str(), Some("getMultipleAccounts"));
                let options = &call["params"][1];
                assert_eq!(options["encoding"].as_str(), Some("base64"));
                assert_eq!(options["dataSlice"], json(r#"{"offset":0,"length":2}"#));
                let accounts: Vec<_> = call["params"][0]
                    .as_array()
                    .expect("addresses")
                    .iter()
                    .map(|address| {
                        let owner = address.as_str().expect("address");
                        format!(r#"{{"owner":"{owner}","data":["AQI=","base64"]}}"#)
                    })
                    .collect();
                format!(
                    r#"{{"jsonrpc":"2.0","id":0,"result":{{"value":[{}]}}}}"#,
                    accounts.join(",")
                )
            })
            .collect();
        Reply::rpc_errors(&format!("[{}]", answers.join(",")))
    });
    let addresses: Vec<[u8; 32]> = (0..=250_u8).map(|byte| [byte; 32]).collect();
    let accounts = client(&server).accounts(&addresses, 2).expect("accounts");
    assert_eq!(accounts.len(), 251);
    for (address, account) in addresses.iter().zip(accounts) {
        let account = account.expect("account");
        assert_eq!((&account.owner, &account.data[..]), (address, &[1, 2][..]));
    }
}

#[test]
fn accounts_of_a_program_are_found_by_their_head() {
    let answer = |owner: u8| {
        Reply::rpc_result(&format!(
            r#"[{{"pubkey":"{}","account":{{"owner":"{}","data":["AQI=","base64"]}}}}]"#,
            key(9),
            key(owner)
        ))
    };
    let server = MockServer::start(vec![answer(7), answer(8), Reply::rpc_result("[]")]);
    let client = client(&server);
    let find = || client.program_accounts(&[7; 32], 96, &[6; 32]);
    assert_eq!(find().expect("accounts"), [([9; 32], vec![1, 2])]);
    assert!(find().is_err(), "the account of another program");
    assert_eq!(find().expect("no account"), []);
    let (method, params) = rpc_call(&server.requests()[0]);
    assert_eq!(method, "getProgramAccounts");
    assert_eq!(
        Value::Array(params),
        json(&format!(
            r#"["{}",{{"commitment":"finalized","encoding":"base64","filters":[
                {{"dataSize":96}},{{"memcmp":{{"offset":0,"bytes":"{}"}}}}]}}]"#,
            key(7),
            key(6)
        ))
    );
}

#[test]
fn nodes_without_an_ipv4_repair_port_are_left_out() {
    let node = |byte, repair: &str| {
        format!(
            r#"{{"pubkey":"{}","serveRepair":{repair},"shredVersion":9065}}"#,
            key(byte)
        )
    };
    let server = MockServer::start(vec![Reply::rpc_result(&format!(
        "[{},{},{}]",
        node(1, r#""1.2.3.4:8012""#),
        node(2, "null"),
        node(3, r#""[::1]:8012""#)
    ))]);
    assert_eq!(
        client(&server).repair_peers().expect("peers"),
        [(
            RepairPeer {
                address: "1.2.3.4:8012".parse().expect("address"),
                identity: [1; 32],
            },
            Some(9_065)
        )]
    );
}
