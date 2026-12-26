//! Large wire receipts are streamed while the retained destination events stay small.

use super::*;
use iroha_sccp::v1::destination_abi::{
    TOPIC_CERTIFICATE, TOPIC_CHECKPOINTED, TOPIC_COMMITTEE_ROTATED,
};
use iroha_sccp_rpc::evm::{DestinationLogPage, format_data};

const HEIGHT: u64 = 10;
const BLOCK: [u8; 32] = [0x33; 32];
const TX: [u8; 32] = [0x44; 32];
const ADDRESS: [u8; 20] = [0x11; 20];
const OTHER: [u8; 20] = [0x22; 20];
const TOPICS: [[u8; 32]; 3] = [
    TOPIC_CERTIFICATE,
    TOPIC_CHECKPOINTED,
    TOPIC_COMMITTEE_ROTATED,
];
// The hex run alone fills the former body cap, before framing or the final byte.
const DIGITS: usize = 64 * 1024 * 1024;

fn client(server: &MockServer) -> EvmClient {
    let set = EndpointSet::parse(&[&server.url()], &[]).unwrap();
    // Allow for decoding tens of millions of digits in a debug build.
    EvmClient::new(transport_with(set, config(Duration::from_secs(180)), 1).0)
}

fn query_limit() -> Reply {
    Reply::rpc_errors(
        r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32000,"message":"Log response size exceeded."}}"#,
    )
}

fn block() -> Reply {
    let mut block = fixture_json("evm/eth_getBlockByNumber_hashes")["result"].clone();
    let fields = block.as_object_mut().unwrap();
    fields.insert("hash".into(), format_data(&BLOCK).into());
    fields.insert("number".into(), format_quantity(HEIGHT).into());
    fields.insert("gasUsed".into(), "0x20000000".into());
    fields.insert("gasLimit".into(), "0x40000000".into());
    fields.insert("transactions".into(), norito::json!([(format_data(&TX))]));
    Reply::rpc_result(&norito::json::to_json(&block).unwrap())
}

fn event(index: u64, topic: [u8; 32]) -> Value {
    norito::json!({
        "address": (format_data(&ADDRESS)), "topics": [(format_data(&topic))],
        "data": "0x1234", "blockNumber": (format_quantity(HEIGHT)),
        "blockHash": (format_data(&BLOCK)), "logIndex": (format_quantity(index)),
        "transactionIndex": "0x0", "transactionHash": (format_data(&TX)), "removed": false
    })
}

fn receipt(events: &[Value], address: [u8; 20], digits: usize, tail: &str) -> Reply {
    // Wire field order matters. The decoder has to bound the data even
    // before it learns whether the log belongs to the destination.
    let mut last = event(events.len() as u64, TOPIC_CERTIFICATE);
    let fields = last.as_object_mut().unwrap();
    fields.insert("address".into(), format_data(&address).into());
    fields.remove("data");
    let metadata = norito::json::to_json(&last).unwrap();
    let last = format!(
        r#"{{"data":"0x<zeros>{tail}",{}"#,
        metadata.strip_prefix('{').unwrap()
    );
    let mut logs = events.to_vec();
    logs.push("<last>".into());
    let receipt = norito::json!({
        "transactionHash": (format_data(&TX)), "transactionIndex": "0x0",
        "blockNumber": (format_quantity(HEIGHT)), "blockHash": (format_data(&BLOCK)),
        "gasUsed": "0x20000000", "cumulativeGasUsed": "0x20000000",
        "status": "0x1", "logsBloom": (format_data(&[0; 256])), "logs": (Value::Array(logs))
    });
    let result = norito::json::to_json(&receipt)
        .unwrap()
        .replace(r#""<last>""#, &last);
    Reply::rpc_with_zeros(&result, digits)
}

fn discover(client: &EvmClient) -> Result<DestinationLogPage, RpcError> {
    client.destination_log_page(
        ADDRESS,
        HEIGHT,
        HEIGHT,
        &TOPICS,
        DestinationLogDirection::Forward,
    )
}

#[test]
fn discovery_binds_the_last_byte_of_an_unrelated_log_beyond_64_mib() {
    let events: Vec<_> = (0..17).map(|i| event(i, TOPIC_CERTIFICATE)).collect();
    let server = MockServer::start(vec![
        query_limit(),
        block(),
        receipt(&events, OTHER, DIGITS, "ab"),
        block(),
        receipt(&events, OTHER, DIGITS, "ac").close_delimited(),
    ]);
    let client = client(&server);
    let page = discover(&client).unwrap();
    assert_eq!(page.logs.len(), 16);
    assert_eq!(page.logs[15].log_index, Some(15));
    let cursor = page.receipts.unwrap().next.unwrap();
    assert_eq!(cursor.next_log_index(), 16);
    assert!(matches!(
        client.resume_destination_log_page(ADDRESS, &TOPICS, cursor),
        Err(RpcError::DestinationChanged { block: HEIGHT })
    ));
    assert_eq!(server.request_count(), 5);
}

#[test]
fn rotation_verification_accepts_a_large_close_delimited_receipt() {
    let events = vec![
        event(0, TOPIC_CHECKPOINTED),
        event(1, TOPIC_COMMITTEE_ROTATED),
    ];
    let server = MockServer::start(vec![
        Reply::rpc_result(&norito::json::to_json(&events).unwrap()),
        // Even the decoded unrelated data exceeds 64 MiB.
        receipt(&events, OTHER, 2 * DIGITS, "ab").close_delimited(),
    ]);
    let client = client(&server);
    let history = client
        .destination_logs(ADDRESS, HEIGHT, HEIGHT, &TOPICS)
        .unwrap();
    assert_eq!(history.len(), 2);
    client
        .check_destination_receipt(&TX, ADDRESS, &TOPICS, &history)
        .unwrap();
    assert_eq!(server.request_count(), 2);
}

#[test]
fn a_valid_prefix_does_not_hide_oversized_matches_or_invalid_discarded_data() {
    let events = [event(0, TOPIC_CERTIFICATE)];
    for (address, tail) in [(ADDRESS, "ab"), (OTHER, "az"), (OTHER, "a")] {
        // Exercise a buffer boundary and a final byte beyond the retained prefix.
        let server = MockServer::start(vec![
            query_limit(),
            block(),
            receipt(&events, address, 8192, tail),
        ]);
        let error = discover(&client(&server)).unwrap_err();
        assert!(
            matches!(error, RpcError::InvalidResponse { .. }),
            "{error:?}"
        );
        assert_eq!(server.request_count(), 3);
    }
}

/// The header of an RLP string or list with a payload of `length` bytes.
fn rlp_header(length: usize, list: bool) -> Vec<u8> {
    let base = if list { 0xc0 } else { 0x80 };
    if length < 56 {
        return vec![base + u8::try_from(length).unwrap()];
    }
    let bytes: Vec<u8> = length
        .to_be_bytes()
        .into_iter()
        .skip_while(|byte| *byte == 0)
        .collect();
    let mut header = vec![base + 55 + u8::try_from(bytes.len()).unwrap()];
    header.extend(bytes);
    header
}

/// Hash of the trie leaf at index 1 whose receipt has one log of `length` data
/// bytes: zeros and a last byte `tail`. Hashed in parts, so that the fixture
/// needs no more memory than the code under test.
fn huge_leaf(length: usize, tail: u8) -> [u8; 32] {
    use iroha_sccp::ethereum_source::{rlp_encode_bytes, rlp_encode_u64};
    let log = [
        rlp_encode_bytes(&OTHER),
        vec![0xc0],
        rlp_header(length, false),
    ]
    .concat();
    let logs = [rlp_header(log.len() + length, true), log].concat();
    let fields = [
        vec![1],
        rlp_encode_u64(0x2000_0000),
        rlp_encode_bytes(&[0; 256]),
        rlp_header(logs.len() + length, true),
        logs,
    ]
    .concat();
    let receipt = [vec![2], rlp_header(fields.len() + length, true), fields].concat();
    // The path of index 1 below the root branch is the odd leaf nibble 1.
    let value = [
        vec![0x31],
        rlp_header(receipt.len() + length, false),
        receipt,
    ]
    .concat();
    let prefix = [rlp_header(value.len() + length, true), value].concat();
    let mut hasher = iroha_sccp::v1::hashes::Keccak256::new();
    hasher.update(&prefix);
    let zeros = vec![0; 64 * 1024];
    let mut left = length - 1;
    while left > 0 {
        let part = left.min(zeros.len());
        hasher.update(&zeros[..part]);
        left -= part;
    }
    hasher.update(&[tail]);
    hasher.finalize()
}

#[test]
fn a_receipt_is_proven_beside_one_that_no_buffer_could_hold() {
    use iroha_sccp::{
        ethereum_source::{EthereumReceiptV1, encode_receipt, rlp_encode_bytes, rlp_encode_list},
        v1::hashes::keccak256,
    };
    const SMALL: [u8; 32] = [0x55; 32];
    let small = encode_receipt(
        &EthereumReceiptV1 {
            tx_type: 2,
            success: true,
            cumulative_gas_used: 21_000,
            logs: Vec::new(),
        },
        &[0; 256],
    );
    let leaf = rlp_encode_list(&[vec![0x30], rlp_encode_bytes(&small)]);
    let mut children = vec![rlp_encode_bytes(&[]); 17];
    children[0] = rlp_encode_bytes(&huge_leaf(DIGITS / 2 + 1, 0xab));
    children[8] = rlp_encode_bytes(&keccak256(&[&leaf]));
    let root = rlp_encode_list(&children);

    let mut block = fixture_json("evm/eth_getBlockByNumber_hashes")["result"].clone();
    let fields = block.as_object_mut().unwrap();
    fields.insert("hash".into(), format_data(&BLOCK).into());
    fields.insert("number".into(), format_quantity(HEIGHT).into());
    fields.insert(
        "receiptsRoot".into(),
        format_data(&keccak256(&[&root])).into(),
    );
    fields.insert(
        "transactions".into(),
        norito::json!([(format_data(&SMALL)), (format_data(&TX))]),
    );
    let receipt = |hash: [u8; 32], index: u64, gas: u64, logs: Value| {
        norito::json::to_json(&norito::json!({
            "type": "0x2", "status": "0x1", "logs": (logs),
            "transactionHash": (format_data(&hash)),
            "transactionIndex": (format_quantity(index)),
            "blockNumber": (format_quantity(HEIGHT)), "blockHash": (format_data(&BLOCK)),
            "gasUsed": (format_quantity(gas)), "cumulativeGasUsed": (format_quantity(gas)),
            "logsBloom": (format_data(&[0; 256]))
        }))
        .unwrap()
    };
    let huge = |tail: &str| {
        let data = format!("0x<zeros>{tail}");
        let log = norito::json!({"address": (format_data(&OTHER)), "topics": [], "data": (data)});
        let text = receipt(TX, 1, 0x2000_0000, Value::Array(vec![log]));
        Reply::rpc_with_zeros(&text, DIGITS)
    };
    let server = MockServer::start(vec![
        Reply::rpc_result(&norito::json::to_json(&block).unwrap()),
        Reply::rpc_result(&receipt(SMALL, 0, 21_000, Value::Array(Vec::new()))),
        // Its lengths come from the first read and its hash from the second.
        huge("ab"),
        huge("ab").close_delimited(),
    ]);
    let client = client(&server);
    let block = client
        .block_by_number(BlockTag::Number(HEIGHT))
        .unwrap()
        .unwrap();
    let proof = client.block_receipt_proof(&block, 0, 4_096).unwrap();
    assert_eq!(proof.nodes, [root, leaf]);
    assert_eq!(server.request_count(), 4);
}
