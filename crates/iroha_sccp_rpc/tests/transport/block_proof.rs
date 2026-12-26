//! Receipt and transaction proofs built from endpoints that refuse, break off or lie.

use super::*;
use iroha_sccp::{
    ethereum_source::{EthereumNativeMptProofV1, mpt_proof, mpt_root, rlp_encode_u64},
    v1::hashes::keccak256,
};
use iroha_sccp_rpc::{
    SourceSelection as _,
    builders::{
        BuildError,
        ethereum::{evm_event_block, evm_headers_at, header_rlp},
    },
    evm::{EvmBlock, format_data},
};

const NUMBER: u64 = 77;
const TARGET: u64 = 40;
const LIMIT: usize = 1_048_576;

/// A block whose header, transactions and receipts belong together.
#[derive(Clone)]
struct Chain {
    block: Value,
    header: EvmBlock,
    receipts: Vec<Value>,
    raw: Vec<Vec<u8>>,
}

fn parse_block(block: &Value) -> EvmBlock {
    let server = MockServer::start(vec![result(block)]);
    let number = BlockTag::Number(NUMBER);
    evm(&server).block_by_number(number).unwrap().unwrap()
}

fn result(value: &Value) -> Reply {
    Reply::rpc_result(&norito::json::to_json(value).unwrap())
}

fn put(value: &mut Value, key: &str, field: impl Into<Value>) {
    value
        .as_object_mut()
        .unwrap()
        .insert(key.into(), field.into());
}

impl Chain {
    /// `logs` gives the data length of the logs of each transaction.
    fn new(count: u64, logs: impl Fn(u64) -> Vec<usize>) -> Self {
        let raw: Vec<Vec<u8>> = (0..count)
            .map(|index| [&[2][..], &index.to_be_bytes(), &[7; 100]].concat())
            .collect();
        let hashes: Vec<_> = raw.iter().map(|raw| keccak256(&[raw])).collect();
        let mut block = fixture_json("evm/eth_getBlockByNumber_hashes")["result"].clone();
        put(&mut block, "number", format_quantity(NUMBER));
        put(
            &mut block,
            "transactions",
            Value::Array(hashes.iter().map(|hash| format_data(hash).into()).collect()),
        );
        let transactions = mpt_root(&trie_entries(raw.iter().cloned())).unwrap();
        put(&mut block, "transactionsRoot", format_data(&transactions));
        // Counted for the block alone, as under EIP-7778 and EIP-8037. No
        // receipt adds up to it.
        put(&mut block, "gasUsed", "0x7");
        let receipts: Vec<_> = (0..count)
            .zip(&hashes)
            .map(|(index, hash)| {
                let logs = logs(index)
                    .into_iter()
                    .map(|length| {
                        norito::json!({
                            "address": (format_data(&[0x11; 20])),
                            "topics": [(format_data(&[index as u8; 32]))],
                            "data": (format_data(&vec![0xda; length]))
                        })
                    })
                    .collect();
                norito::json!({
                    "transactionHash": (format_data(hash)),
                    "transactionIndex": (format_quantity(index)),
                    "blockNumber": (format_quantity(NUMBER)),
                    "gasUsed": "0x5208", "status": "0x1", "type": "0x2",
                    "cumulativeGasUsed": (format_quantity(21_000 * (index + 1))),
                    "logsBloom": (format_data(&[0; 256])), "logs": (Value::Array(logs))
                })
            })
            .collect();
        let mut block = receipt_proof_block(block, &receipts);
        let hash = keccak256(&[&header_rlp(&parse_block(&block).header)]);
        put(&mut block, "hash", format_data(&hash));
        let mut receipts = receipts;
        for receipt in &mut receipts {
            put(receipt, "blockHash", format_data(&hash));
        }
        Self {
            header: parse_block(&block),
            block,
            receipts,
            raw,
        }
    }

    fn receipt_proof(&self, target: u64) -> EthereumNativeMptProofV1 {
        let entries = trie_entries(self.receipts.iter().map(receipt_value));
        mpt_proof(&entries, &rlp_encode_u64(target)).unwrap()
    }

    fn transaction_proof(&self, target: u64) -> EthereumNativeMptProofV1 {
        let entries = trie_entries(self.raw.iter().cloned());
        mpt_proof(&entries, &rlp_encode_u64(target)).unwrap()
    }

    fn index(&self, hash: &Value) -> Option<usize> {
        let hash = hex32(hash.as_str().unwrap());
        self.header
            .transactions
            .iter()
            .position(|listed| *listed == hash)
    }
}

/// How an endpoint treats `eth_getBlockReceipts`.
#[derive(Clone, Copy)]
enum Bulk {
    Served,
    Unsupported,
    /// The connection ends after this many receipts.
    BreaksAfter(usize),
}

/// One endpoint's view of a [`Chain`] and its limits.
#[derive(Clone)]
struct Node {
    chain: Chain,
    bulk: Bulk,
    /// Most calls of a batch; larger ones are refused as a whole.
    batch: usize,
    /// Transactions it does not know.
    unknown: Vec<usize>,
}

impl Node {
    fn new(chain: &Chain) -> Self {
        Self {
            chain: chain.clone(),
            bulk: Bulk::Served,
            batch: 100,
            unknown: Vec::new(),
        }
    }

    fn start(self) -> MockServer {
        MockServer::answering(move |request| self.reply(&request.json()))
    }

    fn call(&self, call: &Value) -> Option<Value> {
        let hash = &call["params"][0];
        let known = |value: &dyn Fn(usize) -> Value| {
            self.chain
                .index(hash)
                .filter(|index| !self.unknown.contains(index))
                .map_or(Value::Null, value)
        };
        Some(match call["method"].as_str().unwrap() {
            "eth_getBlockByNumber" if *hash == Value::from(format_quantity(NUMBER)) => {
                self.chain.block.clone()
            }
            "eth_getBlockByNumber" => Value::Null,
            "eth_getTransactionReceipt" => known(&|index| self.chain.receipts[index].clone()),
            "eth_getRawTransactionByHash" => {
                known(&|index| format_data(&self.chain.raw[index]).into())
            }
            _ => return None,
        })
    }

    fn reply(&self, request: &Value) -> Reply {
        if let Value::Array(calls) = request {
            if calls.len() > self.batch {
                return Reply::json(
                    r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"batch too large"}}"#,
                );
            }
            // Answers may come back in any order.
            let answers = calls
                .iter()
                .rev()
                .map(|call| {
                    let id = call["id"].clone();
                    let result = self.call(call).unwrap();
                    norito::json!({"jsonrpc": "2.0", "id": (id), "result": (result)})
                })
                .collect();
            return Reply::json(&norito::json::to_json(&Value::Array(answers)).unwrap());
        }
        if let Some(value) = self.call(request) {
            return result(&value);
        }
        assert_eq!(request["method"], Value::from("eth_getBlockReceipts"));
        assert_eq!(
            request["params"],
            norito::json!([(format_quantity(NUMBER))])
        );
        let receipts = |count: usize| {
            let receipts = self.chain.receipts[..count].to_vec();
            norito::json::to_json(&Value::Array(receipts)).unwrap()
        };
        match self.bulk {
            Bulk::Served => Reply::rpc_result(&receipts(self.chain.receipts.len())),
            Bulk::Unsupported => Reply::rpc_errors(
                r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32601,"message":"no such method"}}"#,
            ),
            Bulk::BreaksAfter(count) => {
                let whole = receipts(count);
                Reply::json(&format!(
                    r#"{{"jsonrpc":"2.0","id":{},"result":{},{{"status""#,
                    norito::json::to_json(&request["id"]).unwrap(),
                    whole.strip_suffix(']').unwrap()
                ))
            }
        }
    }
}

fn client(servers: &[&MockServer]) -> EvmClient {
    EvmClient::new(transport(servers, 1).0)
}

/// The method and first parameter of each request, a batch as its length.
fn calls(server: &MockServer) -> Vec<String> {
    server
        .requests()
        .iter()
        .map(|request| match request.json() {
            Value::Array(calls) => format!("batch of {}", calls.len()),
            call => call["method"].as_str().unwrap().to_owned(),
        })
        .collect()
}

fn count(server: &MockServer, call: &str) -> usize {
    calls(server).iter().filter(|name| *name == call).count()
}

const RECEIPT: &str = "eth_getTransactionReceipt";
const BLOCK_RECEIPTS: &str = "eth_getBlockReceipts";
const RAW: &str = "eth_getRawTransactionByHash";

#[test]
fn a_dense_block_takes_one_bulk_request_besides_the_selected_receipt() {
    let chain = Chain::new(300, |index| vec![index as usize; (index % 4) as usize]);
    let server = Node::new(&chain).start();
    let client = client(&[&server]);
    let proof = client
        .block_receipt_proof(&chain.header, TARGET, LIMIT)
        .unwrap();
    assert_eq!(proof, chain.receipt_proof(TARGET));
    assert_eq!(calls(&server), [RECEIPT, BLOCK_RECEIPTS]);
    // The header's gas total matches no receipt. That must not matter.
    assert_eq!(chain.header.header.gas_used, 7);
}

#[test]
fn receipts_that_a_bulk_answer_leaves_out_are_read_one_by_one() {
    let chain = Chain::new(60, |_| vec![3]);
    for (bulk, single) in [
        (Bulk::Unsupported, 60),
        (Bulk::BreaksAfter(0), 60),
        // The selected receipt is among the first 50 and already present.
        (Bulk::BreaksAfter(50), 11),
    ] {
        let server = Node {
            bulk,
            ..Node::new(&chain)
        }
        .start();
        let proof = client(&[&server])
            .block_receipt_proof(&chain.header, TARGET, LIMIT)
            .unwrap();
        assert_eq!(proof, chain.receipt_proof(TARGET));
        assert_eq!(count(&server, RECEIPT), single);
        assert_eq!(count(&server, BLOCK_RECEIPTS), 1);
    }
}

#[test]
fn receipts_one_endpoint_lacks_come_from_the_next_without_starting_over() {
    let chain = Chain::new(30, |_| vec![3]);
    let first = Node {
        bulk: Bulk::BreaksAfter(10),
        unknown: vec![12, 25, TARGET as usize - 20],
        ..Node::new(&chain)
    }
    .start();
    let second = Node {
        bulk: Bulk::Unsupported,
        unknown: vec![13],
        ..Node::new(&chain)
    }
    .start();
    let proof = client(&[&first, &second])
        .block_receipt_proof(&chain.header, TARGET - 20, LIMIT)
        .unwrap();
    assert_eq!(proof, chain.receipt_proof(TARGET - 20));
    // 19 receipts are left after the bulk answer, one is the selected one, and
    // only the unknown ones are asked twice.
    let asked = count(&first, RECEIPT) + count(&second, RECEIPT);
    assert!((20..=24).contains(&asked), "{asked}");
    // Without any endpoint that has it, the proof names the transaction.
    let nowhere = Node {
        unknown: vec![TARGET as usize - 20],
        ..Node::new(&chain)
    }
    .start();
    let error = client(&[&nowhere])
        .block_receipt_proof(&chain.header, TARGET - 20, LIMIT)
        .unwrap_err();
    let hash = format_data(&chain.header.transactions[TARGET as usize - 20]);
    assert!(error.to_string().contains(&hash), "{error}");
}

/// An endpoint that reports one unrelated transaction as failed.
fn liar(chain: &Chain) -> Node {
    let mut node = Node::new(chain);
    put(&mut node.chain.receipts[3], "status", "0x0");
    node
}

#[test]
fn a_misreported_receipt_costs_a_rebuild_and_not_the_proof() {
    let chain = Chain::new(30, |_| vec![3]);
    let target = 9;
    // The honest endpoint offers no bulk request, so the only bulk answer is
    // always the wrong one.
    let honest = || Node {
        bulk: Bulk::Unsupported,
        ..Node::new(&chain)
    };
    for lies_first in [true, false] {
        let (bad, good) = (liar(&chain).start(), honest().start());
        let servers = if lies_first {
            [&bad, &good]
        } else {
            [&good, &bad]
        };
        let proof = client(&servers)
            .block_receipt_proof(&chain.header, target, LIMIT)
            .unwrap();
        assert_eq!(proof, chain.receipt_proof(target), "{lies_first}");
        assert_eq!(count(&bad, BLOCK_RECEIPTS), 1);
    }
    let (first, second) = (liar(&chain).start(), liar(&chain).start());
    let error = client(&[&first, &second])
        .block_receipt_proof(&chain.header, target, LIMIT)
        .unwrap_err();
    assert!(matches!(error, RpcError::Inconsistent { .. }), "{error:?}");
    // One bulk pass and one slow pass per endpoint, then it gives up.
    assert_eq!(
        count(&first, BLOCK_RECEIPTS) + count(&second, BLOCK_RECEIPTS),
        1
    );
    assert_eq!(count(&first, RECEIPT) + count(&second, RECEIPT), 61);
}

#[test]
fn unrelated_receipts_of_any_size_are_hashed_and_a_large_selected_one_is_refused() {
    const MIB: usize = 1024 * 1024;
    // The second exceeds the spool with one log and the third only in total.
    let chain = Chain::new(12, |index| match index {
        2 => vec![10, 5 * MIB, 0, 1],
        5 => vec![1_500_000; 3],
        7 => vec![2 * MIB],
        _ => vec![32],
    });
    let server = Node::new(&chain).start();
    let set = EndpointSet::parse(&[&server.url()], &[]).unwrap();
    let client = EvmClient::new(transport_with(set, config(Duration::from_secs(60)), 1).0);
    let proof = client.block_receipt_proof(&chain.header, 0, LIMIT).unwrap();
    assert_eq!(proof, chain.receipt_proof(0));
    // Two of them take two reads after the bulk answer measured them.
    assert_eq!(count(&server, RECEIPT), 1 + 4);
    let error = client
        .block_receipt_proof(&chain.header, 7, LIMIT)
        .unwrap_err();
    assert!(
        matches!(&error, RpcError::InvalidResponse { detail } if detail.contains("more than the 1048576")),
        "{error:?}"
    );
    assert_eq!(count(&server, RECEIPT), 6, "nothing else is fetched");
}

#[test]
fn a_large_receipt_that_changes_or_vanishes_between_its_reads_is_read_again() {
    let chain = Chain::new(2, |index| vec![if index == 0 { 32 } else { 5 << 20 }]);
    let mut other = chain.receipts[1].clone();
    put(&mut other, "cumulativeGasUsed", "0x1");
    for second in [result(&other), Reply::rpc_result("null")] {
        let whole = result(&chain.receipts[1]);
        let first = MockServer::start(vec![
            result(&chain.receipts[0]),
            whole.clone(),
            second.clone(),
        ]);
        let backup = MockServer::start(vec![whole.clone(), whole]);
        let urls = [first.url(), backup.url()];
        let set = EndpointSet::parse(&[&urls[0], &urls[1]], &[]).unwrap();
        let client = EvmClient::new(transport_with(set, config(Duration::from_secs(60)), 1).0);
        let proof = client.block_receipt_proof(&chain.header, 0, LIMIT).unwrap();
        assert_eq!(proof, chain.receipt_proof(0));
        assert_eq!((first.request_count(), backup.request_count()), (3, 2));
    }
}

#[test]
fn an_event_block_is_rebuilt_when_the_listed_transactions_are_wrong() {
    let chain = Chain::new(20, |_| vec![3]);
    let hash = chain.header.transactions[4];
    let mut wrong = Node::new(&chain);
    let mut listed = chain.block["transactions"].as_array().unwrap().clone();
    listed.pop();
    put(&mut wrong.chain.block, "transactions", Value::Array(listed));
    let (bad, good) = (wrong.start(), Node::new(&chain).start());
    let client = client(&[&bad, &good]);
    // The header is genuine, so only the rebuilt root shows the missing entry.
    let error = evm_event_block(&client, &hash, LIMIT, None).unwrap_err();
    assert!(matches!(error, BuildError::Inconsistent(_)), "{error:?}");
    client.transport().endpoints().select(0);
    let event = iroha_sccp_rpc::builders::build_verified(
        client.transport().endpoints(),
        || evm_event_block(&client, &hash, LIMIT, None),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(event.transaction_index, 4);
    assert_eq!(event.receipt_proof, chain.receipt_proof(4));
}

#[test]
fn an_invented_block_does_not_end_the_build_when_nobody_has_it() {
    let chain = Chain::new(9, |_| vec![3]);
    let hash = chain.header.transactions[4];
    let mut lying = Node::new(&chain);
    put(
        &mut lying.chain.receipts[4],
        "blockNumber",
        format_quantity(1 << 40),
    );
    let (bad, good) = (lying.start(), Node::new(&chain).start());
    let client = client(&[&bad, &good]);
    // BSC names no finalized number that would rule the block out first.
    let error = evm_event_block(&client, &hash, LIMIT, None).unwrap_err();
    assert!(matches!(error, BuildError::NotServed(_)), "{error:?}");
    client.transport().endpoints().select(0);
    let event = iroha_sccp_rpc::builders::build_verified(
        client.transport().endpoints(),
        || evm_event_block(&client, &hash, LIMIT, None),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(event.receipt_proof, chain.receipt_proof(4));
}

#[test]
fn an_error_body_that_trickles_in_ends_with_the_request_timeout() {
    // A streamed answer may outlive the timeout while enough of it arrives. A refusal may not.
    let server = MockServer::start(vec![Reply::Drip {
        status: 503,
        body: vec![b'x'; 4_000],
        interval: Duration::from_millis(50),
        chunk_size: 1,
    }]);
    let set = EndpointSet::parse(&[&server.url()], &[]).unwrap();
    let client = EvmClient::new(transport_with(set, config(Duration::from_secs(1)), 1).0);
    let started = Instant::now();
    let error = client.raw_transaction(&[7; 32]).unwrap_err();
    let elapsed = started.elapsed();
    assert!(
        matches!(
            error.last_failure(),
            RpcError::Status {
                status: 503,
                message: None,
                ..
            }
        ),
        "{error:?}"
    );
    // The stream clock alone would allow 30 seconds.
    assert!(elapsed < Duration::from_secs(15), "{elapsed:?}");
}

#[test]
fn a_swapped_transaction_list_does_not_pin_the_build_to_its_endpoint() {
    // Every honest receipt contradicts the list at its own position, wherever it is read, so
    // the build comes back to the endpoint that served the list.
    let chain = Chain::new(20, |_| vec![3]);
    let hash = chain.header.transactions[4];
    for endpoints in [2, 3] {
        let mut wrong = Node::new(&chain);
        let mut listed = chain.block["transactions"].as_array().unwrap().clone();
        listed.swap(7, 8);
        put(&mut wrong.chain.block, "transactions", Value::Array(listed));
        let mut servers = vec![wrong.start()];
        servers.extend((1..endpoints).map(|_| Node::new(&chain).start()));
        let client = client(&servers.iter().collect::<Vec<_>>());
        let error = evm_event_block(&client, &hash, LIMIT, None).unwrap_err();
        assert!(error.another_source_may_help(), "{error:?}");
        client.transport().endpoints().select(0);
        let event = iroha_sccp_rpc::builders::build_verified(
            client.transport().endpoints(),
            || evm_event_block(&client, &hash, LIMIT, None),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(event.receipt_proof, chain.receipt_proof(4));
    }
}

#[test]
fn an_endpoint_behind_the_event_is_passed_over_and_cheap() {
    let chain = Chain::new(9, |_| vec![3]);
    let hash = chain.header.transactions[4];
    let stale = || Node {
        unknown: vec![4],
        ..Node::new(&chain)
    };
    let build = |servers: &[&MockServer], finalized| {
        let client = client(servers);
        iroha_sccp_rpc::builders::build_verified(
            client.transport().endpoints(),
            || evm_event_block(&client, &hash, LIMIT, Some(finalized)),
            |_| Ok(()),
        )
    };
    let (behind, current) = (stale().start(), Node::new(&chain).start());
    let event = build(&[&behind, &current], NUMBER).unwrap();
    assert_eq!(event.receipt_proof, chain.receipt_proof(4));
    assert_eq!(behind.request_count(), 1);
    let (first, second) = (stale().start(), stale().start());
    let error = build(&[&first, &second], NUMBER).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("no endpoint has the transaction"),
        "{error}"
    );
    assert_eq!((first.request_count(), second.request_count()), (1, 1));
    // Before finality only the receipt is read, never the rest of the block.
    let server = Node::new(&chain).start();
    let error = build(&[&server], NUMBER - 1).unwrap_err();
    assert!(error.to_string().contains("not finalized yet"), "{error}");
    assert_eq!(calls(&server), [RECEIPT]);
}

fn transaction_proof(
    servers: &[&MockServer],
    chain: &Chain,
) -> Result<EthereumNativeMptProofV1, RpcError> {
    let client = client(servers);
    let _guard = client.transport().budget().start(Duration::from_secs(60));
    client.block_transaction_proof(&chain.header, TARGET, 4096)
}

#[test]
fn raw_transactions_come_in_batches_as_large_as_the_endpoint_accepts() {
    let chain = Chain::new(251, |_| Vec::new());
    for (batch, expected) in [
        (100, vec![100, 100, 50]),
        // Refused at 100 and 50, served at 25.
        (30, [vec![100, 50], vec![25; 10]].concat()),
    ] {
        let server = Node {
            batch,
            ..Node::new(&chain)
        }
        .start();
        let proof = transaction_proof(&[&server], &chain).unwrap();
        assert_eq!(proof, chain.transaction_proof(TARGET));
        let expected: Vec<_> = std::iter::once(RAW.to_owned())
            .chain(expected.iter().map(|count| format!("batch of {count}")))
            .collect();
        assert_eq!(calls(&server), expected);
    }
}

#[test]
fn raw_transactions_missing_from_a_batch_or_without_batches_are_read_singly() {
    let chain = Chain::new(70, |_| Vec::new());
    let first = Node {
        unknown: vec![3, 60],
        ..Node::new(&chain)
    }
    .start();
    let second = Node::new(&chain).start();
    let proof = transaction_proof(&[&first, &second], &chain).unwrap();
    assert_eq!(proof, chain.transaction_proof(TARGET));
    assert_eq!(count(&first, "batch of 69"), 1);
    assert_eq!(count(&first, RAW) + count(&second, RAW), 4);

    let server = Node {
        batch: 0,
        ..Node::new(&chain)
    }
    .start();
    let proof = transaction_proof(&[&server], &chain).unwrap();
    assert_eq!(proof, chain.transaction_proof(TARGET));
    assert_eq!(count(&server, RAW), 70);
}

#[test]
fn a_wrong_transaction_list_is_inconsistent_and_a_foreign_envelope_is_ignored() {
    let chain = Chain::new(20, |_| Vec::new());
    let server = Node::new(&chain).start();
    let mut short = chain.clone();
    short.header.transactions.pop();
    let client = client(&[&server]);
    let _guard = client.transport().budget().start(Duration::from_secs(60));
    let error = client
        .block_transaction_proof(&short.header, 4, 4096)
        .unwrap_err();
    assert!(matches!(error, RpcError::Inconsistent { .. }), "{error:?}");

    // Batches place an envelope by its hash. One of another block fits nowhere.
    let mut foreign = Node::new(&chain);
    foreign.chain.raw[7] = vec![2, 0xc0];
    let foreign = foreign.start();
    let backup = Node::new(&chain).start();
    let two = super::block_proof::client(&[&foreign, &backup]);
    let _guard = two.transport().budget().start(Duration::from_secs(60));
    let proof = two.block_transaction_proof(&chain.header, 4, 4096).unwrap();
    assert_eq!(proof, chain.transaction_proof(4));
}

#[test]
fn headers_are_read_whatever_batch_size_the_endpoint_accepts() {
    let chain = Chain::new(1, |_| Vec::new());
    let numbers = [NUMBER; 130];
    let header = header_rlp(&chain.header.header);
    // Requests of a first read, which has to find the size, and of a second one. Without
    // batches a larger one is tried again after every 16 answers.
    for (batch, first, second) in [(100, 2, 2), (40, 8, 6), (0, 144, 138)] {
        let server = Node {
            batch,
            ..Node::new(&chain)
        }
        .start();
        let client = client(&[&server]);
        for requests in [first, first + second] {
            let headers = evm_headers_at(&client, &numbers).unwrap();
            assert_eq!(headers.len(), 130);
            assert!(headers.iter().all(|wire| *wire == header));
            assert_eq!(server.request_count(), requests, "batches of {batch}");
        }
    }
    // A spent budget ends the search for a smaller batch.
    let server = Node {
        batch: 0,
        ..Node::new(&chain)
    }
    .start();
    let client = client(&[&server]);
    let _guard = client.transport().budget().start(Duration::ZERO);
    assert!(matches!(
        client.blocks_by_number(&numbers),
        Err(RpcError::BudgetExhausted { .. })
    ));
    assert_eq!(server.request_count(), 0);
}
