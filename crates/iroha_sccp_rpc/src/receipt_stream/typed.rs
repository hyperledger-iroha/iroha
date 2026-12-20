//! Materialize one EVM receipt under a budget for its retained log storage.

use super::{Json, LogMode, decode_result, invalid_response, read_log, receipt_fields};
use crate::{
    RpcError,
    evm::{EvmLog, EvmReceipt, parse_receipt_fields},
};

/// Preserve the ordinary receipt result, including a pending transaction's
/// null response. Only the typed output survives the streaming decoder.
pub(crate) fn decode(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    output_limit: usize,
) -> Result<Option<EvmReceipt>, RpcError> {
    decode_result(input, id, endpoint, |json| {
        json.ws()?;
        if json.peek()? == Some(b'n') && json.scalar()?.is_null() {
            return Ok(None);
        }
        let (fields, logs) = receipt_fields(json, |json| read_logs(json, output_limit))?;
        parse_receipt_fields(&fields, logs).map(Some)
    })
}

// The receipt's scalar fields are inline. Charge the backing allocations
// for the log array and both nested vectors, including their spare capacity.
fn read_logs(json: &mut Json<'_>, mut remaining: usize) -> Result<Vec<EvmLog>, RpcError> {
    const ROW: usize = size_of::<EvmLog>();
    let over_budget = || invalid_response("decoded receipt exceeds its output budget");
    let mut logs = Vec::new();
    json.expect(b'[')?;
    let mut first = true;
    while json.end_or_next(&mut first, b']')? {
        let grow = logs.len() == logs.capacity();
        let data_limit = if grow {
            remaining.checked_sub(ROW).ok_or_else(over_budget)?
        } else {
            remaining
        };
        let mut log = read_log(json, LogMode::Full(data_limit))?.into_log()?;
        // Capacity depends on the transport's read boundaries. Compact the
        // retained vectors so a fragmented read cannot exhaust the budget
        // earlier than the same receipt delivered in one chunk.
        log.data.shrink_to_fit();
        log.topics.shrink_to_fit();
        let topics = log
            .topics
            .capacity()
            .checked_mul(size_of::<[u8; 32]>())
            .ok_or_else(over_budget)?;
        remaining = remaining
            .checked_sub(topics)
            .and_then(|left| left.checked_sub(log.data.capacity()))
            .ok_or_else(over_budget)?;
        if grow {
            let available = remaining / ROW;
            if available == 0 {
                return Err(over_budget());
            }
            // Grow geometrically for many small logs, reserving at most half
            // the remaining storage for extra rows near the budget boundary.
            let additional = logs.len().min(available / 2).max(1);
            logs.try_reserve_exact(additional)
                .map_err(|_| invalid_response("receipt log allocation unavailable"))?;
            let reserved = (logs.capacity() - logs.len())
                .checked_mul(ROW)
                .ok_or_else(over_budget)?;
            remaining = remaining.checked_sub(reserved).ok_or_else(over_budget)?;
        }
        logs.push(log);
    }
    Ok(logs)
}

#[cfg(test)]
mod tests {
    use norito::json::{Value, from_str, to_json};

    use super::*;
    use crate::evm::parse_receipt;

    const SINGLE: &str =
        include_str!("../../../../fixtures/sccp/rpc/transport/evm/eth_getTransactionReceipt.json");

    #[test]
    fn typed_receipts_match_buffered_results_including_locators_and_blob_fields() {
        let single: Value = from_str(SINGLE).unwrap();
        let block: Value = from_str(include_str!(
            "../../../../fixtures/sccp/rpc/transport/evm/eth_getBlockReceipts.json"
        ))
        .unwrap();
        for receipt in block["result"]
            .as_array()
            .unwrap()
            .iter()
            .chain([&single["result"]])
        {
            let wire = format!(
                r#"{{"result":{},"id":6,"jsonrpc":"2.0"}}"#,
                to_json(receipt).unwrap()
            );
            let decoded = decode(&mut wire.as_bytes(), 6, "test", 64 * 1024).unwrap();
            assert_eq!(decoded, Some(parse_receipt(receipt).unwrap()));
        }
        let pending = include_bytes!(
            "../../../../fixtures/sccp/rpc/transport/evm/eth_getTransactionReceipt_null.json"
        );
        assert!(
            decode(&mut pending.as_slice(), 14, "test", 0)
                .unwrap()
                .is_none()
        );
    }

    fn response(logs: Vec<Value>) -> String {
        let mut fixture: Value = from_str(SINGLE).unwrap();
        let receipt = fixture
            .as_object_mut()
            .unwrap()
            .get_mut("result")
            .unwrap()
            .as_object_mut()
            .unwrap();
        receipt.remove("status");
        receipt.insert("root".into(), Value::from(format!("0x{}", "ab".repeat(32))));
        receipt.insert("logs".into(), Value::Array(logs));
        receipt.insert("ignored".into(), Value::from("x".repeat(8193)));
        to_json(&fixture).unwrap()
    }

    #[test]
    fn output_budget_charges_rows_topics_and_data_but_skips_unknown_fields() {
        let empty = response(vec![]);
        let receipt = decode(&mut empty.as_bytes(), 6, "test", 0)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.state_root, Some([0xab; 32]));
        assert_eq!(receipt.status, None);
        let row = size_of::<EvmLog>();
        let log = norito::json!({ "address": (format!("0x{}", "11".repeat(20))), "topics": [], "data": "0x" });
        let wire = response(vec![log.clone(); 32]);
        let receipt = decode(&mut wire.as_bytes(), 6, "test", 32 * row)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.logs.len(), 32);
        assert!(decode(&mut wire.as_bytes(), 6, "test", 32 * row - 1).is_err());

        let mut topics = log.clone();
        topics.as_object_mut().unwrap().insert(
            "topics".into(),
            norito::json!([(format!("0x{}", "33".repeat(32)))]),
        );
        let mut data = log;
        data.as_object_mut().unwrap().insert(
            "data".into(),
            Value::from(format!("0x{}", "55".repeat(8193))),
        );
        for (event, bytes) in [(topics, 32), (data, 8193)] {
            let wire = response(vec![event; 2]);
            assert!(decode(&mut wire.as_bytes(), 6, "test", 2 * (row + bytes) - 1).is_err());
            let receipt = decode(&mut wire.as_bytes(), 6, "test", 2 * (row + bytes))
                .unwrap()
                .unwrap();
            assert_eq!(receipt.logs.len(), 2);
            assert_eq!(
                receipt.logs[0].data.len() + receipt.logs[0].topics.len() * 32,
                bytes
            );
        }
    }

    #[test]
    fn typed_receipt_rejects_malformed_fields_and_envelopes() {
        for bad in [
            SINGLE.replace(r#""effectiveGasPrice":""#, r#""effectiveGasPrice":"0x0"#),
            SINGLE.replace(r#""data":"#, r#""data":"0x","data":"#),
            SINGLE.replace(r#""logs":"#, r#""logs":[],"logs":"#),
            SINGLE.replace(r#""id":6"#, r#""id":7"#),
            format!("{SINGLE} false"),
        ] {
            assert!(decode(&mut bad.as_bytes(), 6, "test", 64 * 1024).is_err());
        }
    }
}
