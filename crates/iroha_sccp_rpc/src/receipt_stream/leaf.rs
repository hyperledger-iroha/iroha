//! Receipts-trie values of any size, hashed in bounded memory.
//!
//! RLP writes the length of every list before its content, while JSON delivers
//! the fields of a receipt in any order and never announces a length. A receipt
//! whose logs fit the spool is therefore encoded in one read. The logs of a
//! larger one are only measured by that read: a second read hashes them behind
//! the lengths the first one found ([`hash`]). What is retained never depends
//! on the size of the receipt.
//!
//! Nothing here is trusted. The two reads need not come from the same endpoint,
//! because the block's receipts root covers the resulting leaf.

use iroha_sccp::{
    ethereum_source::{rlp_encode_bytes, rlp_encode_u64},
    v1::hashes::Keccak256,
};
use norito::json::Map;

use super::{
    Json, ReceiptPosition, decode_result, extend, prepend, receipt_bloom, receipt_fields,
    receipt_position, receipt_type,
};
use crate::{RpcError, http::invalid_response, receipt_trie::bytes_prefix};

/// One receipt as its trie leaf needs it.
pub(crate) struct ReceiptLeaf {
    /// Where the endpoint places the receipt.
    pub(crate) position: ReceiptPosition,
    /// The canonical value under the receipts root.
    pub(crate) value: ReceiptValue,
}

/// The canonical encoding of a receipt, or its shape when the spool overflowed.
pub(crate) enum ReceiptValue {
    /// The complete encoding.
    Bytes(Vec<u8>),
    /// Everything a second read needs to hash the encoding in order.
    Outline(Outline),
}

/// The lengths and headers that precede the bytes of an oversized receipt.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Outline {
    /// Encoding up to the first log.
    head: Vec<u8>,
    /// Encoded length of all logs.
    logs: usize,
    /// Logs that do not fit the spool on their own, in receipt order. Each
    /// stands for more than a spool of received bytes, so this stays small.
    large: Vec<LargeLog>,
}

impl Outline {
    /// Length of the complete encoding.
    pub(crate) fn len(&self) -> usize {
        self.head.len().saturating_add(self.logs)
    }
}

/// A log whose header has to be hashed before its payload is read again.
#[derive(Debug, PartialEq, Eq)]
struct LargeLog {
    index: usize,
    head: Vec<u8>,
    data: usize,
}

fn overflow() -> RpcError {
    invalid_response("receipt length overflows")
}

fn changed() -> RpcError {
    invalid_response("a large receipt changed between two reads")
}

/// Read one log, passing its payload on as it arrives. Returns the encoding
/// that precedes the payload and the payload length.
fn read_log(
    json: &mut Json<'_>,
    mut payload: impl FnMut(&[u8]) -> Result<(), RpcError>,
) -> Result<(Vec<u8>, usize), RpcError> {
    json.expect(b'{')?;
    let mut first = true;
    let mut seen = std::collections::BTreeSet::new();
    let mut address = None;
    let mut topics = None;
    let mut data = None;
    while let Some(key) = json.member(&mut first)? {
        if seen.len() >= 64 {
            return Err(json.complexity("receipt log field count exceeds bound"));
        }
        match key.as_str() {
            "address" => address = Some(json.word::<20>("log address")?),
            "topics" => topics = Some(json.topics()?),
            "data" => {
                let mut length = 0_usize;
                let mut lead = None;
                json.hex_chunks(|chunk| {
                    lead = lead.or_else(|| chunk.first().copied());
                    length = length.checked_add(chunk.len()).ok_or_else(overflow)?;
                    payload(chunk)
                })?;
                data = Some((length, lead));
            }
            _ => json.skip(0)?,
        }
        if !seen.insert(key) {
            return Err(invalid_response("receipt log repeats a field"));
        }
    }
    let address = address.ok_or_else(|| invalid_response("missing log address"))?;
    let topics = topics.ok_or_else(|| invalid_response("missing log topics"))?;
    let (length, lead) = data.ok_or_else(|| invalid_response("missing log data"))?;
    let mut fields = rlp_encode_bytes(&address);
    let encoded: Vec<u8> = topics.iter().flat_map(|t| rlp_encode_bytes(t)).collect();
    fields.extend(bytes_prefix(encoded.len(), true));
    fields.extend(encoded);
    // RLP writes a single byte below 0x80 as itself, without a header.
    if length != 1 || lead.is_some_and(|byte| byte >= 0x80) {
        fields.extend(bytes_prefix(length, false));
    }
    let content = fields.len().checked_add(length).ok_or_else(overflow)?;
    let mut head = bytes_prefix(content, true);
    head.extend(fields);
    Ok((head, length))
}

/// The encoding before the first log of a receipt with `logs` bytes of logs.
fn head(fields: &Map, position: &ReceiptPosition, logs: usize) -> Result<Vec<u8>, RpcError> {
    let mut body = rlp_encode_u64(u64::from(position.status));
    body.extend(rlp_encode_u64(position.cumulative_gas));
    body.extend(rlp_encode_bytes(&receipt_bloom(fields)?));
    body.extend(bytes_prefix(logs, true));
    let content = body.len().checked_add(logs).ok_or_else(overflow)?;
    let mut head = match receipt_type(fields)? {
        0 => Vec::new(),
        kind => vec![kind],
    };
    head.extend(bytes_prefix(content, true));
    head.extend(body);
    Ok(head)
}

/// Read one receipt object, spooling up to `spool` bytes of encoded logs.
pub(super) fn read(json: &mut Json<'_>, spool: usize) -> Result<ReceiptLeaf, RpcError> {
    let (fields, (bytes, logs, large)) = receipt_fields(json, |json| {
        json.expect(b'[')?;
        let mut first = true;
        let mut kept = Some(Vec::new());
        let mut total = 0_usize;
        let mut large = Vec::new();
        let mut index = 0;
        while json.end_or_next(&mut first, b']')? {
            let start = kept.as_ref().map_or(0, Vec::len);
            let (head, data) = read_log(json, |chunk| {
                if let Some(bytes) = &mut kept
                    && !extend(bytes, chunk, spool)?
                {
                    kept = None;
                }
                Ok(())
            })?;
            if let Some(bytes) = &mut kept
                && !prepend(bytes, start, &head, spool)?
            {
                kept = None;
            }
            let length = head.len().checked_add(data).ok_or_else(overflow)?;
            total = total.checked_add(length).ok_or_else(overflow)?;
            if length > spool {
                large.push(LargeLog { index, head, data });
            }
            index += 1;
        }
        Ok((kept, total, large))
    })?;
    let position = receipt_position(&fields)?;
    let head = head(&fields, &position, logs)?;
    let value = match bytes {
        Some(mut bytes) => {
            let limit = head.len().saturating_add(bytes.len());
            prepend(&mut bytes, 0, &head, limit)?;
            ReceiptValue::Bytes(bytes)
        }
        None => ReceiptValue::Outline(Outline { head, logs, large }),
    };
    Ok(ReceiptLeaf { position, value })
}

/// Decode one receipt answer into its leaf value. `None` means the endpoint
/// does not know the transaction.
pub(crate) fn decode(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    spool: usize,
) -> Result<Option<ReceiptLeaf>, RpcError> {
    decode_result(input, id, endpoint, |json| {
        if json.null()? {
            return Ok(None);
        }
        read(json, spool).map(Some)
    })
}

/// Read an oversized receipt again and hash `prefix` followed by its encoding.
/// No more than one log that fits `spool` is held at a time.
pub(crate) fn hash(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    spool: usize,
    prefix: &[u8],
    outline: &Outline,
) -> Result<Option<[u8; 32]>, RpcError> {
    let mut hasher = Keccak256::new();
    hasher.update(prefix);
    hasher.update(&outline.head);
    let found = decode_result(input, id, endpoint, |json| {
        if json.null()? {
            return Ok(false);
        }
        let (fields, ()) = receipt_fields(json, |json| replay(json, spool, outline, &mut hasher))?;
        let position = receipt_position(&fields)?;
        if head(&fields, &position, outline.logs)? != outline.head {
            return Err(changed());
        }
        Ok(true)
    })?;
    Ok(found.then(|| hasher.finalize()))
}

fn replay(
    json: &mut Json<'_>,
    spool: usize,
    outline: &Outline,
    hasher: &mut Keccak256,
) -> Result<(), RpcError> {
    json.expect(b'[')?;
    let mut first = true;
    let mut large = outline.large.iter().peekable();
    let mut buffer = Vec::new();
    let mut total = 0_usize;
    let mut index = 0;
    while json.end_or_next(&mut first, b']')? {
        let (head, data) = if let Some(known) = large.next_if(|log| log.index == index) {
            hasher.update(&known.head);
            let mut left = known.data;
            let (head, data) = read_log(json, |chunk| {
                left = left.checked_sub(chunk.len()).ok_or_else(changed)?;
                hasher.update(chunk);
                Ok(())
            })?;
            if head != known.head || data != known.data {
                return Err(changed());
            }
            (head, data)
        } else {
            buffer.clear();
            let (head, data) = read_log(json, |chunk| {
                extend(&mut buffer, chunk, spool)?
                    .then_some(())
                    .ok_or_else(changed)
            })?;
            hasher.update(&head);
            hasher.update(&buffer);
            (head, data)
        };
        total = head
            .len()
            .checked_add(data)
            .and_then(|length| total.checked_add(length))
            .filter(|total| *total <= outline.logs)
            .ok_or_else(changed)?;
        index += 1;
    }
    if total != outline.logs || large.next().is_some() {
        return Err(changed());
    }
    Ok(())
}
