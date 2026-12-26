//! Bounded single-block discovery from ordered transaction receipts.

use super::*;
use iroha_sccp::v1::destination_abi::{
    TOPIC_CERTIFICATE, TOPIC_CHECKPOINTED, TOPIC_COMMITTEE_ROTATED,
};
use iroha_sccp_rpc::evm::{DestinationLogPage, DestinationReceiptCursor, format_data};

const HEIGHT: u64 = 10;
const BLOCK_HASH: [u8; 32] = [0x33; 32];
const ADDRESS: [u8; 20] = [0x11; 20];
const TOPICS: [[u8; 32]; 3] = [
    TOPIC_CERTIFICATE,
    TOPIC_CHECKPOINTED,
    TOPIC_COMMITTEE_ROTATED,
];
const CAP: usize = 64 * 1024;
const GAS: u64 = 5_000_000;

fn tx(index: u64) -> String {
    format!("0x{:064x}", index + 1)
}

fn set(value: &mut Value, key: &str, field: impl Into<Value>) {
    value
        .as_object_mut()
        .unwrap()
        .insert(key.into(), field.into());
}

fn block(count: u64) -> Value {
    let mut block = fixture_json("evm/eth_getBlockByNumber_hashes")["result"].clone();
    set(&mut block, "hash", format_data(&BLOCK_HASH));
    set(&mut block, "number", format_quantity(HEIGHT));
    set(&mut block, "timestamp", "0x1234");
    set(&mut block, "gasUsed", format_quantity(count * GAS));
    set(
        &mut block,
        "transactions",
        Value::Array((0..count).map(|i| Value::from(tx(i))).collect()),
    );
    block
}

fn log(transaction: u64, index: u64) -> Value {
    norito::json!({
        "address": (format_data(&ADDRESS)), "topics": [(format_data(&TOPIC_CERTIFICATE))],
        "data": "0x1234", "blockNumber": (format_quantity(HEIGHT)),
        "blockHash": (format_data(&BLOCK_HASH)), "logIndex": (format_quantity(index)),
        "transactionIndex": (format_quantity(transaction)),
        "transactionHash": (tx(transaction)), "removed": false
    })
}

fn installation(transaction: u64, index: u64) -> [Value; 2] {
    let mut pair = [log(transaction, index), log(transaction, index + 1)];
    for (event, topic) in pair
        .iter_mut()
        .zip([TOPIC_CHECKPOINTED, TOPIC_COMMITTEE_ROTATED])
    {
        set(event, "topics", norito::json!([(format_data(&topic))]));
    }
    pair
}

fn receipt(index: u64, logs: Vec<Value>) -> Value {
    norito::json!({
        "transactionHash": (tx(index)), "transactionIndex": (format_quantity(index)),
        "blockNumber": (format_quantity(HEIGHT)), "blockHash": (format_data(&BLOCK_HASH)),
        "gasUsed": (format_quantity(GAS)), "cumulativeGasUsed": (format_quantity(GAS * (index + 1))),
        "status": "0x1", "logsBloom": (format_data(&[0; 256])), "logs": (Value::Array(logs))
    })
}

fn answer(value: &Value) -> Reply {
    Reply::rpc_result(&norito::json::to_json(value).unwrap())
}

fn oversized() -> Reply {
    Reply::json(&" ".repeat(CAP + 1))
}

fn limited(server: &MockServer) -> EvmClient {
    let set = EndpointSet::parse(&[&server.url()], &[]).unwrap();
    let cfg = config(Duration::from_secs(5)).with_max_response_bytes(CAP);
    EvmClient::new(transport_with(set, cfg, 1).0)
}

fn start(client: &EvmClient) -> Result<DestinationLogPage, RpcError> {
    client.destination_log_page(
        ADDRESS,
        HEIGHT,
        HEIGHT,
        &TOPICS,
        DestinationLogDirection::Backward,
    )
}

fn provider_error(code: i32, message: &str) -> Reply {
    let error = norito::json!({
        "jsonrpc": "2.0", "id": 0, "error": {"code": (code), "message": (message)}
    });
    Reply::rpc_errors(&norito::json::to_json(&error).unwrap())
}

#[test]
fn explicit_provider_result_limits_start_receipt_discovery_only_for_pages() {
    for (code, message) in [
        (-32005, "query returned more than 10000 results"),
        (-32000, "Log response size exceeded."),
        (-32602, "query exceeds max results"),
    ] {
        let limit = provider_error(code, message);
        let server = MockServer::start(vec![
            limit.clone(),
            limit,
            answer(&block(1)),
            answer(&receipt(0, vec![log(0, 0)])),
        ]);
        let client = evm(&server);
        assert!(
            client
                .destination_logs(ADDRESS, HEIGHT, HEIGHT, &TOPICS)
                .is_err(),
            "{message}"
        );
        assert_eq!(server.request_count(), 1, "{message}");
        let page = start(&client).unwrap();
        assert!(page.receipts.unwrap().next.is_none());
        assert_eq!(page.logs.len(), 1);
        assert_eq!(page.logs[0].log_index, Some(0));
        let requests = server.requests();
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[0].json()["method"], Value::from("eth_getLogs"));
        assert_eq!(requests[1].json()["method"], Value::from("eth_getLogs"));
        assert_eq!(
            requests[2].json()["method"],
            Value::from("eth_getBlockByNumber")
        );
        assert_eq!(
            requests[3].json()["method"],
            Value::from("eth_getTransactionReceipt")
        );
    }
}

#[test]
fn rate_limits_and_invalid_parameters_never_trigger_a_receipt_walk() {
    for error in [
        provider_error(-32005, "daily request count exceeded, request rate limited"),
        provider_error(-32602, "invalid parameters"),
        provider_error(429, "Too Many Requests"),
        Reply::status(429, "text/plain", b"Too Many Requests"),
    ] {
        let server = MockServer::start(vec![error]);
        assert!(start(&evm(&server)).is_err());
        assert_eq!(server.request_count(), 1);
        assert_eq!(
            server.requests()[0].json()["method"],
            Value::from("eth_getLogs")
        );
    }
}

#[test]
fn a_single_transaction_over_the_log_cap_resumes_without_repeating_the_range_query() {
    let logs: Vec<_> = (0..4097).map(|i| log(0, i)).collect();
    let overfull = Reply::rpc_result(&norito::json::to_json(&logs).unwrap());
    let header = answer(&block(1));
    let body = answer(&receipt(0, logs));
    // Two monitor pages, then drain the same receipt in watch-sized pages.
    // A final short page must release the block without another range query.
    let mut replies = vec![overfull];
    for _ in 0..18 {
        replies.extend([header.clone(), body.clone()]);
    }
    let server = MockServer::start(replies);
    let client = evm(&server);
    let page = start(&client).unwrap();
    assert_eq!((page.from, page.through), (HEIGHT, HEIGHT));
    let receipts = page.receipts.unwrap();
    assert_eq!(receipts.timestamp, 0x1234);
    let cursor = receipts.next.unwrap();
    assert_eq!(cursor.block, HEIGHT);
    let argument = cursor.to_string();
    assert!(argument.starts_with("receipt:"));
    let restored: DestinationReceiptCursor = argument.parse().unwrap();
    assert_eq!(restored, cursor);
    {
        let _poll = client.transport().budget().start(Duration::ZERO);
        assert!(matches!(
            client.resume_destination_log_page(ADDRESS, &TOPICS, restored),
            Err(RpcError::BudgetExhausted { .. })
        ));
        assert_eq!(server.request_count(), 3);
    }
    let next = client
        .resume_destination_log_page(ADDRESS, &TOPICS, restored)
        .unwrap();
    assert_ne!(next.receipts.unwrap().next.unwrap(), cursor);
    assert_eq!((page.logs.len(), next.logs.len()), (16, 16));
    for (i, event) in page.logs.iter().chain(&next.logs).enumerate() {
        assert_eq!(event.log_index, Some(i as u64));
    }
    let mut continuation = next.receipts.unwrap().next;
    let mut index = 32;
    while let Some(cursor) = continuation {
        assert_eq!(cursor.next_log_index(), index);
        let page = client
            .resume_destination_watch_page(ADDRESS, &TOPICS, cursor)
            .unwrap();
        assert_eq!(page.logs.len() as u64, 256.min(4097 - index));
        for event in page.logs {
            assert_eq!(event.log_index, Some(index));
            index += 1;
        }
        continuation = page.receipts.unwrap().next;
    }
    assert_eq!(index, 4097);
    let requests = server.requests();
    assert_eq!(requests.len(), 37);
    assert_eq!(requests[0].json()["method"], Value::from("eth_getLogs"));
    for pair in requests[1..].chunks_exact(2) {
        let block = pair[0].json();
        let receipt = pair[1].json();
        assert_eq!(block["method"], Value::from("eth_getBlockByNumber"));
        assert_eq!(block["params"], norito::json!(["0xa", false]));
        assert_eq!(receipt["method"], Value::from("eth_getTransactionReceipt"));
        assert_eq!(receipt["params"], norito::json!([(tx(0))]));
    }
}

#[test]
fn an_empty_receipt_page_resumes_at_the_first_unread_transaction() {
    let header = answer(&block(9));
    // Even a filtered-out log advances the global log index across empty transactions.
    let mut foreign = log(0, 0);
    set(&mut foreign, "address", format_data(&[0x44; 20]));
    let mut replies = vec![
        oversized(),
        header.clone(),
        answer(&receipt(0, vec![foreign])),
    ];
    replies.extend((1..8).map(|i| answer(&receipt(i, Vec::new()))));
    let mut unrelated = log(8, 1);
    set(
        &mut unrelated,
        "topics",
        norito::json!([(format_data(&[0x55; 32]))]),
    );
    replies.extend([header, answer(&receipt(8, vec![unrelated, log(8, 2)]))]);
    let server = MockServer::start(replies);
    let client = limited(&server);
    let page = start(&client).unwrap();
    assert!(page.logs.is_empty());
    assert_eq!(server.request_count(), 10);
    let cursor = page.receipts.unwrap().next.unwrap();
    assert_eq!(cursor.next_log_index(), 1);
    let next = client
        .resume_destination_log_page(ADDRESS, &TOPICS, cursor)
        .unwrap();
    assert_eq!(next.logs.len(), 1);
    assert_eq!(next.logs[0].log_index, Some(2));
    assert_eq!(next.logs[0].transaction_index, Some(8));
    assert!(next.receipts.unwrap().next.is_none());
    assert_eq!(server.request_count(), 12);
    let receipts: Vec<_> = server
        .requests()
        .iter()
        .map(Recorded::json)
        .filter(|request| request["method"].as_str() == Some("eth_getTransactionReceipt"))
        .map(|request| request["params"][0].clone())
        .collect();
    assert_eq!(
        receipts,
        (0..9).map(|i| Value::from(tx(i))).collect::<Vec<_>>()
    );
}

#[test]
fn a_partial_receipt_finishes_on_the_last_log_without_an_extra_page() {
    let header = answer(&block(1));
    let body = answer(&receipt(0, (0..33).map(|i| log(0, i)).collect()));
    let server = MockServer::start(vec![
        oversized(),
        header.clone(),
        body.clone(),
        header.clone(),
        body.clone(),
        header,
        body,
    ]);
    let client = limited(&server);
    let mut page = start(&client).unwrap();
    let mut indices = Vec::new();
    for expected in [16, 32] {
        indices.extend(page.logs.iter().map(|log| log.log_index.unwrap()));
        let cursor = page.receipts.unwrap().next.unwrap();
        assert_eq!(cursor.next_log_index(), expected);
        page = client
            .resume_destination_log_page(ADDRESS, &TOPICS, cursor)
            .unwrap();
    }
    assert!(page.receipts.unwrap().next.is_none());
    assert_eq!(page.logs.len(), 1);
    indices.push(page.logs[0].log_index.unwrap());
    assert_eq!(indices, (0..33).collect::<Vec<_>>());
    assert_eq!(server.request_count(), 7);
}

#[test]
fn a_watch_resumes_a_discovery_cursor_with_a_larger_page() {
    let header = answer(&block(1));
    let body = answer(&receipt(0, (0..116).map(|i| log(0, i)).collect()));
    let server = MockServer::start(vec![
        oversized(),
        header.clone(),
        body.clone(),
        header,
        body,
    ]);
    let client = limited(&server);
    let page = start(&client).unwrap();
    assert_eq!(page.logs.len(), 16);
    let cursor = page.receipts.unwrap().next.unwrap();
    let rest = client
        .resume_destination_watch_page(ADDRESS, &TOPICS, cursor)
        .unwrap();
    assert!(rest.receipts.unwrap().next.is_none());
    let indices: Vec<_> = rest.logs.iter().map(|log| log.log_index.unwrap()).collect();
    assert_eq!(indices, (16..116).collect::<Vec<_>>());
    assert_eq!(server.request_count(), 5);
}

#[test]
fn a_checkpoint_and_rotation_stay_together_at_the_page_edge() {
    let mut logs: Vec<_> = (0..19).map(|i| log(0, i)).collect();
    set(
        &mut logs[15],
        "topics",
        norito::json!([(format_data(&TOPIC_CHECKPOINTED))]),
    );
    set(
        &mut logs[16],
        "topics",
        norito::json!([(format_data(&TOPIC_COMMITTEE_ROTATED))]),
    );
    let header = answer(&block(1));
    let body = answer(&receipt(0, logs));
    let server = MockServer::start(vec![
        oversized(),
        header.clone(),
        body.clone(),
        header,
        body,
    ]);
    let client = limited(&server);
    let first = start(&client).unwrap();
    let second = client
        .resume_destination_log_page(ADDRESS, &TOPICS, first.receipts.unwrap().next.unwrap())
        .unwrap();
    assert!(second.receipts.unwrap().next.is_none());
    assert_eq!(first.logs.len(), 17);
    let indices: Vec<_> = first
        .logs
        .iter()
        .chain(&second.logs)
        .map(|log| log.log_index.unwrap())
        .collect();
    assert_eq!(indices, (0..19).collect::<Vec<_>>());
}

#[test]
fn the_seventeenth_rotation_in_one_block_starts_a_receipt_walk() {
    let logs: Vec<_> = (0..17).flat_map(|i| installation(0, i * 2)).collect();
    let server = MockServer::start(vec![
        answer(&Value::Array(logs[..32].to_vec())),
        answer(&Value::Array(logs.clone())),
        answer(&block(1)),
        answer(&receipt(0, logs)),
    ]);
    let client = limited(&server);
    let direct = start(&client).unwrap();
    assert!(direct.receipts.is_none());
    assert_eq!(direct.logs.len(), 32);
    let page = start(&client).unwrap();
    assert_eq!(page.logs, direct.logs[..16]);
    assert_eq!(page.receipts.unwrap().next.unwrap().next_log_index(), 16);
    assert_eq!(server.request_count(), 4);
}

#[test]
fn a_receipt_cursor_cannot_continue_if_the_replacement_block_is_empty() {
    let logs = (0..17).map(|i| log(0, i)).collect();
    let server = MockServer::start(vec![
        oversized(),
        answer(&block(1)),
        answer(&receipt(0, logs)),
        answer(&block(0)),
    ]);
    let client = limited(&server);
    let cursor = start(&client).unwrap().receipts.unwrap().next.unwrap();
    assert!(matches!(
        client.resume_destination_log_page(ADDRESS, &TOPICS, cursor),
        Err(RpcError::DestinationChanged { block: HEIGHT })
    ));
    assert_eq!(server.request_count(), 4);
}

#[test]
fn a_streamed_rotation_receipt_checks_only_its_transaction_in_filtered_history() {
    // The selected transaction starts at global index 4 and emits more than
    // 4,096 unrelated logs before installing the new committee.
    let pair = installation(1, 4102);
    let mut logs = vec![log(1, 4)];
    logs.extend((5..4102).map(|i| {
        let mut other = log(1, i);
        if i % 2 == 0 {
            set(&mut other, "address", format_data(&[0x55; 20]));
        } else {
            set(
                &mut other,
                "topics",
                norito::json!([(format_data(&[0x66; 32]))]),
            );
        }
        other
    }));
    logs.extend(pair.clone());
    let mut reported = vec![log(0, 3), log(1, 4)];
    reported.extend(pair);
    reported.push(log(2, 4104));
    let server = MockServer::start(vec![
        answer(&Value::Array(reported)),
        answer(&receipt(1, logs)),
    ]);
    let client = evm(&server);
    let history = client
        .destination_logs(ADDRESS, HEIGHT, HEIGHT, &TOPICS)
        .unwrap();
    let hash = history[1].transaction_hash.unwrap();
    client
        .check_destination_receipt(&hash, ADDRESS, &TOPICS, &history)
        .unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].json()["method"],
        Value::from("eth_getTransactionReceipt")
    );
    assert_eq!(requests[1].json()["params"], norito::json!([(tx(1))]));
}

#[test]
fn a_cached_installation_requires_the_exact_successful_receipt_history() {
    let pair = installation(1, 7);
    let mut full = vec![log(1, 6)];
    full.extend(pair.clone());
    let cached = receipt(1, pair.to_vec());
    let server = MockServer::start(vec![answer(&Value::Array(full.clone())), answer(&cached)]);
    let client = limited(&server);
    let history = client
        .destination_logs(ADDRESS, HEIGHT, HEIGHT, &TOPICS)
        .unwrap();
    let hash = history[1].transaction_hash.unwrap();
    let reported = &history[1..];
    assert!(
        client
            .check_destination_receipt(&[0xff; 32], ADDRESS, &TOPICS, reported)
            .is_err()
    );
    assert_eq!(server.request_count(), 1);
    client
        .check_destination_receipt(&hash, ADDRESS, &TOPICS, reported)
        .unwrap();
    let reject = |bad: Value, case: &str| {
        let server = MockServer::start(vec![answer(&bad)]);
        assert!(
            limited(&server)
                .check_destination_receipt(&hash, ADDRESS, &TOPICS, reported)
                .is_err(),
            "{case}"
        );
        assert_eq!(server.request_count(), 1);
    };
    for (field, value) in [
        ("status", "0x0".to_owned()),
        ("transactionIndex", "0x2".to_owned()),
        ("transactionHash", tx(2)),
        ("blockNumber", "0xb".to_owned()),
        ("blockHash", format_data(&[0x44; 32])),
    ] {
        let mut bad = cached.clone();
        set(&mut bad, field, value);
        reject(bad, field);
    }
    reject(Value::Null, "missing receipt");
    reject(receipt(1, full), "omitted certificate");
    reject(receipt(1, vec![pair[0].clone()]), "missing rotation");
    let mut reversed = pair.clone();
    reversed.swap(0, 1);
    set(&mut reversed[0], "logIndex", "0x7");
    set(&mut reversed[1], "logIndex", "0x8");
    reject(receipt(1, reversed.to_vec()), "reordered events");
    let mut repeated = pair.to_vec();
    repeated.extend(installation(1, 9));
    reject(receipt(1, repeated), "extra installation");
    let mut interrupted = pair.to_vec();
    interrupted.insert(1, log(1, 8));
    set(&mut interrupted[2], "logIndex", "0x9");
    reject(receipt(1, interrupted), "intervening certificate");
    for (field, value) in [
        ("address", format_data(&[0x44; 20])),
        ("data", "0x5678".to_owned()),
        ("transactionIndex", "0x2".to_owned()),
        ("transactionHash", tx(2)),
        ("logIndex", "0x9".to_owned()),
    ] {
        let mut bad = pair.to_vec();
        set(&mut bad[1], field, value);
        reject(receipt(1, bad), field);
    }
    // A matching pair cannot excuse bad metadata or gaps in filtered-out logs.
    for (field, value) in [
        ("removed", Value::from(true)),
        ("logIndex", Value::from("0xa")),
        ("transactionIndex", Value::from("0x2")),
        ("transactionHash", Value::from(tx(2))),
        ("blockHash", Value::from(format_data(&[0x44; 32]))),
        ("blockNumber", Value::from("0xb")),
    ] {
        let mut trailing = log(1, 9);
        set(&mut trailing, "address", format_data(&[0x44; 20]));
        set(&mut trailing, field, value);
        let mut bad = pair.to_vec();
        bad.push(trailing);
        reject(receipt(1, bad), field);
    }
}

#[test]
fn a_resume_rejects_a_reorg_changed_manifest_or_changed_receipt_even_after_the_cursor() {
    let original = block(1);
    let header = answer(&original);
    let logs: Vec<_> = (0..18).map(|i| log(0, i)).collect();
    let body = answer(&receipt(0, logs.clone()));
    let mut changed_hash = original.clone();
    set(&mut changed_hash, "hash", format_data(&[0x44; 32]));
    let mut changed_list = original;
    set(&mut changed_list, "transactions", norito::json!([(tx(1))]));
    let mut replies = vec![
        oversized(),
        header.clone(),
        body.clone(),
        header.clone(),
        header.clone(),
        answer(&changed_hash),
        answer(&changed_list),
    ];
    for index in [0, 17] {
        let mut changed = logs.clone();
        set(&mut changed[index], "data", "0x5678");
        replies.extend([header.clone(), answer(&receipt(0, changed))]);
    }
    replies.extend([header, body]);
    let server = MockServer::start(replies);
    let client = limited(&server);
    let cursor = start(&client).unwrap().receipts.unwrap().next.unwrap();
    // Address, topic set, block hash and transaction order are pinned before
    // reopening a receipt. Both the consumed prefix and unread suffix are pinned too.
    for (address, topics, expected_count) in [
        ([0x77; 20], TOPICS.as_slice(), 4),
        (ADDRESS, &TOPICS[..1], 5),
        (ADDRESS, &TOPICS, 6),
        (ADDRESS, &TOPICS, 7),
        (ADDRESS, &TOPICS, 9),
        (ADDRESS, &TOPICS, 11),
    ] {
        assert!(matches!(
            client.resume_destination_log_page(address, topics, cursor),
            Err(RpcError::DestinationChanged { block: HEIGHT })
        ));
        assert_eq!(server.request_count(), expected_count);
    }
    let recovered = client
        .resume_destination_log_page(ADDRESS, &TOPICS, cursor)
        .unwrap();
    assert_eq!(recovered.logs.len(), 2);
    assert_eq!(recovered.logs[0].log_index, Some(16));
    assert!(recovered.receipts.unwrap().next.is_none());
}

#[test]
fn malformed_receipts_cannot_publish_a_valid_prefix_or_a_continuation() {
    let header = answer(&block(1));
    for (field, value) in [
        ("removed", Value::from(true)),
        ("logIndex", Value::from("0x10")),
        ("logIndex", Value::Null),
        ("transactionIndex", Value::from("0x1")),
        ("transactionHash", Value::from(tx(1))),
        ("blockHash", Value::from(format_data(&[0x44; 32]))),
        ("blockNumber", Value::from("0xb")),
    ] {
        let mut logs: Vec<_> = (0..18).map(|i| log(0, i)).collect();
        set(&mut logs[17], field, value);
        let server =
            MockServer::start(vec![oversized(), header.clone(), answer(&receipt(0, logs))]);
        assert!(start(&limited(&server)).is_err(), "{field}");
        assert_eq!(server.request_count(), 3);
    }
    for (field, value) in [
        ("status", "0x0"),
        ("logsBloom", "0x00"),
        ("cumulativeGasUsed", "0x1"),
        ("gasUsed", "0x1"),
        ("transactionIndex", "0x1"),
        ("blockNumber", "0xb"),
    ] {
        let mut bad = receipt(0, vec![log(0, 0)]);
        set(&mut bad, field, value);
        let server = MockServer::start(vec![oversized(), header.clone(), answer(&bad)]);
        assert!(start(&limited(&server)).is_err(), "{field}");
    }
    for unavailable in [Reply::rpc_result("null"), oversized().close_delimited()] {
        let server = MockServer::start(vec![oversized(), header.clone(), unavailable]);
        assert!(start(&limited(&server)).is_err());
        assert_eq!(server.request_count(), 3);
    }
}

#[test]
fn the_header_may_count_block_gas_differently_from_the_receipts() {
    // EIP-7778 leaves refunds out of the header's gas and EIP-8037 counts state gas apart, so
    // the last receipt's cumulative gas no longer equals `gasUsed` of the header. What the
    // receipts say about each other still has to add up.
    let mut paid = receipt(0, vec![log(0, 0)]);
    for key in ["gasUsed", "cumulativeGasUsed"] {
        set(&mut paid, key, format_quantity(GAS - 1));
    }
    let server = MockServer::start(vec![oversized(), answer(&block(1)), answer(&paid)]);
    assert_eq!(start(&limited(&server)).unwrap().logs.len(), 1);
}

#[test]
fn a_receipt_walk_cannot_renew_the_log_query_deadline() {
    let mut replies = vec![oversized(), answer(&block(8))];
    for index in 0..8 {
        let result = norito::json::to_json(&receipt(index, vec![])).unwrap();
        replies.push(Reply::split_result(
            index as usize + 3,
            &result,
            Duration::from_millis(350),
        ));
    }
    let server = MockServer::start(replies);
    let client = limited(&server);
    let budget = client.transport().budget().clone();
    let _guard = budget.start(Duration::from_millis(1500));
    let deadline = budget.deadline().unwrap();
    let error = start(&client).unwrap_err();
    assert!(
        matches!(error.last_failure(), RpcError::Timeout { .. }),
        "{error:?}"
    );
    assert_eq!(budget.deadline(), Some(deadline));
    assert!(Instant::now() >= deadline);
    // The log query, block and at least one receipt fit, but not all eight.
    assert!(
        (4..10).contains(&server.request_count()),
        "{}",
        server.request_count()
    );
}
