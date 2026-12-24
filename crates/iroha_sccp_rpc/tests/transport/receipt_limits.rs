//! Single receipt streaming keeps wire, decoded output and selected proof budgets separate.

use super::*;
use iroha_sccp_rpc::http::DEFAULT_MAX_RESPONSE_BYTES;

fn padded(receipt: &Value, digits: usize) -> Reply {
    let mut result = receipt.clone();
    result
        .as_object_mut()
        .unwrap()
        .insert("provider_metadata".into(), Value::from("<zeros>"));
    Reply::rpc_with_zeros(&norito::json::to_json(&result).unwrap(), digits)
}

#[test]
fn a_large_wire_receipt_yields_the_same_typed_result_and_proof() {
    let (block, receipts) = receipt_visit_fixture();
    let block = receipt_proof_block(block, &receipts);
    let hash = hex32(receipts[0]["transactionHash"].as_str().unwrap());
    let normal = |value| Reply::rpc_result(&norito::json::to_json(value).unwrap());
    let server = MockServer::start(vec![
        normal(&block),
        normal(&receipts[0]),
        normal(&receipts[0]),
        normal(&receipts[1]),
        padded(&receipts[0], DEFAULT_MAX_RESPONSE_BYTES),
        padded(&receipts[0], DEFAULT_MAX_RESPONSE_BYTES).close_delimited(),
        normal(&receipts[1]),
    ]);
    let set = EndpointSet::parse(&[&server.url()], &[]).unwrap();
    let client = EvmClient::new(transport_with(set, config(Duration::from_secs(180)), 1).0);
    let block = client
        .block_by_number(BlockTag::Number(0x18d_af08))
        .unwrap()
        .unwrap();
    let expected = client.receipt_position(&hash).unwrap().unwrap();
    let proof = client.block_receipt_proof(&block, 0, 1_048_576).unwrap();
    assert_eq!(client.receipt_position(&hash).unwrap().unwrap(), expected);
    assert_eq!(
        client.block_receipt_proof(&block, 0, 1_048_576).unwrap(),
        proof
    );
    assert_eq!(server.request_count(), 7);
}

#[test]
fn explicit_wire_limits_fail_over_before_publishing_an_oversized_receipt() {
    let (_, receipts) = receipt_visit_fixture();
    let reference = &receipts[0];
    let hash = hex32(reference["transactionHash"].as_str().unwrap());
    let normal = norito::json::to_json(reference).unwrap();
    let cap = normal.len() + 1024;
    for close_delimited in [false, true] {
        let mut conflicting = reference.clone();
        conflicting
            .as_object_mut()
            .unwrap()
            .insert("status".into(), Value::from("0x0"));
        let answer = padded(&conflicting, cap);
        let first = MockServer::start(vec![if close_delimited {
            answer.close_delimited()
        } else {
            answer
        }]);
        let second = MockServer::start(vec![Reply::rpc_result(&normal)]);
        let set = EndpointSet::parse(&[&first.url(), &second.url()], &[]).unwrap();
        let client = EvmClient::new(
            transport_with(
                set,
                config(Duration::from_secs(5)).with_max_response_bytes(cap),
                1,
            )
            .0,
        );
        let receipt = client.receipt_position(&hash).unwrap().unwrap();
        assert_eq!(receipt.status, 1);
        assert_eq!((first.request_count(), second.request_count()), (1, 1));
    }
}

#[test]
fn single_receipt_preserves_same_request_failover_for_non_json_and_excess_metadata() {
    let (_, receipts) = receipt_visit_fixture();
    let receipt = &receipts[0];
    let hash = hex32(receipt["transactionHash"].as_str().unwrap());
    let answer = Reply::rpc_result(&norito::json::to_json(receipt).unwrap());
    let too_deep = format!(r#"{{"extra":{}0{}}}"#, "[".repeat(34), "]".repeat(34));
    for bad in [
        Reply::status(200, "text/html", b"<html>temporarily unavailable</html>"),
        Reply::json(""),
        Reply::json(r#"{"jsonrpc":"2.0","id":1,"result":{"logs":["#),
        Reply::status(
            200,
            "application/json",
            b"{\"result\":{\"extra\":\"\xff\"}}",
        ),
        Reply::rpc_result(&too_deep),
    ] {
        let first = MockServer::start(vec![bad]);
        let second = MockServer::start(vec![answer.clone()]);
        let client = EvmClient::new(transport(&[&first, &second], 1).0);
        let result = client.receipt_position(&hash).unwrap().unwrap();
        assert_eq!(result.transaction_hash, hash);
        assert_eq!((first.request_count(), second.request_count()), (1, 1));
    }
    // Valid JSON that is no receipt only discredits the endpoint that served
    // it. The call asks each of the others once, and refuses if none is left.
    let malformed = || Reply::rpc_result(r#"{"logs":[],"status":"0x2"}"#);
    for (last, refused) in [(answer, false), (malformed(), true)] {
        let first = MockServer::start(vec![malformed()]);
        let second = MockServer::start(vec![last]);
        let client = EvmClient::new(transport(&[&first, &second], 1).0);
        match client.receipt_position(&hash) {
            Ok(Some(found)) => assert!(!refused && found.transaction_hash == hash),
            Err(RpcError::InvalidResponse { .. }) => assert!(refused),
            other => panic!("unexpected answer {other:?}"),
        }
        assert_eq!((first.request_count(), second.request_count()), (1, 1));
    }
}

#[test]
fn an_explicit_default_sized_wire_cap_still_checks_the_announced_length() {
    let (_, receipts) = receipt_visit_fixture();
    let server = MockServer::start(vec![padded(&receipts[0], DEFAULT_MAX_RESPONSE_BYTES)]);
    let set = EndpointSet::parse(&[&server.url()], &[]).unwrap();
    let client = EvmClient::new(
        transport_with(
            set,
            HttpConfig::default().with_max_response_bytes(DEFAULT_MAX_RESPONSE_BYTES),
            1,
        )
        .0,
    );
    let error = client.receipt_position(&[0; 32]).unwrap_err();
    assert!(matches!(
        error.last_failure(),
        RpcError::ResponseTooLarge {
            limit: DEFAULT_MAX_RESPONSE_BYTES,
            ..
        }
    ));
}
