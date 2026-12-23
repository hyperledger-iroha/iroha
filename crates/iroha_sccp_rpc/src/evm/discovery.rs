//! Bounded receipt discovery for a single EVM block too large for eth_getLogs.
//!
//! These checks keep pages consistent across reads of untrusted data. Only
//! the native verifier can establish the authority of a discovered certificate.

use std::{collections::BTreeSet, fmt, str::FromStr};

use iroha_sccp::v1::destination_abi::{TOPIC_CHECKPOINTED, TOPIC_COMMITTEE_ROTATED};
use norito::json::Value;
use sha2::{Digest as _, Sha256};

use super::{DestinationLogPage, EvmBlock, EvmClient, EvmLog, format_quantity, parse_block};
use crate::{RpcError, http::invalid_response, receipt_stream};

// Keep separate bounds on sparse and dense blocks. A busy receipt may itself
// span many pages. Each attempt validates the complete envelope before release.
pub(super) const EVENT_DATA_LIMIT: usize = 4096;
const RECEIPTS_PER_PAGE: usize = 8;
pub(super) const LOGS_PER_PAGE: usize = 16;
const WATCH_LOGS_PER_PAGE: usize = 256;

/// Whether an `eth_getLogs` failure says that a narrower query could succeed.
///
/// Providers limit the matches, the response size and the block range, and use
/// the same codes for quotas and bad parameters. Only the text tells them
/// apart: a code alone must never amplify a rate limit into more queries. A
/// mistaken match costs at most the twelve queries that reach a single block,
/// and a spent poll budget always ends the walk.
pub(super) fn log_capacity_error(error: &RpcError) -> bool {
    match error {
        RpcError::Exhausted { failures } => failures
            .iter()
            .any(|attempt| log_capacity_error(&attempt.error)),
        RpcError::ResponseTooLarge { .. } | RpcError::ResponseTooComplex { .. } => true,
        RpcError::JsonRpc { message, .. }
        | RpcError::Status {
            status: 400 | 413,
            message: Some(message),
            ..
        } => query_too_broad(message),
        _ => false,
    }
}

fn query_too_broad(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| message.contains(word));
    if any(&[
        "rate limit",
        "too many requests",
        "requests per",
        "request limit",
        "quota",
        "credits",
        "daily",
    ]) {
        return false;
    }
    any(&[
        "log response size exceeded",
        "query exceeds max results",
        "query returned more than",
        "query timeout",
        "query timed out",
    ]) || any(&["range", "blocks"])
        && any(&[
            "exceed",
            "too large",
            "too wide",
            "too many",
            "too big",
            "limited to",
            "limit is",
            "range limit",
            "maximum",
            "max ",
            "up to a",
            "ranges over",
        ])
}

/// The receipt-backed part of a single-block discovery page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DestinationReceiptPage {
    /// Timestamp of the block containing the checked receipts, in seconds.
    pub timestamp: u64,
    /// Continue here before advancing the block cursor, even for an empty page.
    pub next: Option<DestinationReceiptCursor>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Position {
    tx: u64,
    first: u64,
    next: u64,
    gas_before: u64,
}

/// Position in a block's ordered receipt walk. The digest detects changed
/// observations across pages. It is neither a signature nor an inclusion proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DestinationReceiptCursor {
    /// Block whose receipt scan must finish before crossing this height.
    pub block: u64,
    position: Position,
    binding: [u8; 32],
    partial: Option<[u8; 32]>,
}

impl DestinationReceiptCursor {
    /// First unconsumed log index in the block, including nonmatching events.
    #[must_use]
    pub const fn next_log_index(self) -> u64 {
        self.position.next
    }
}

impl fmt::Display for DestinationReceiptCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Position {
            tx,
            first,
            next,
            gas_before,
        } = self.position;
        write!(
            f,
            "receipt:{}:{tx}:{first}:{next}:{gas_before}:{}",
            self.block,
            hex::encode(self.binding)
        )?;
        if let Some(partial) = self.partial {
            write!(f, ":{}", hex::encode(partial))?;
        }
        Ok(())
    }
}

impl FromStr for DestinationReceiptCursor {
    type Err = RpcError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || RpcError::InvalidRequest("invalid destination receipt cursor".into());
        // Five decimal u64 values, the tag, seven separators and two digests.
        if text.len() > 242 {
            return Err(invalid());
        }
        let mut parts = text
            .strip_prefix("receipt:")
            .ok_or_else(invalid)?
            .split(':');
        let mut number = || {
            parts
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(invalid)
        };
        let block = number()?;
        let position = Position {
            tx: number()?,
            first: number()?,
            next: number()?,
            gas_before: number()?,
        };
        let mut digest = || {
            let mut bytes = [0; 32];
            hex::decode_to_slice(parts.next().ok_or_else(invalid)?, &mut bytes)
                .map_err(|_| invalid())?;
            Ok::<_, RpcError>(bytes)
        };
        let cursor = Self {
            block,
            position,
            binding: digest()?,
            partial: (position.next > position.first).then(digest).transpose()?,
        };
        if position.next < position.first
            || (position.tx == 0
                && (position.first != 0 || position.gas_before != 0 || position.next == 0))
            || cursor.to_string() != text
        {
            return Err(invalid());
        }
        Ok(cursor)
    }
}

struct ReceiptBatch {
    logs: Vec<EvmLog>,
    position: Position,
    partial: Option<[u8; 32]>,
}

/// Check every log, including unrelated events that were absent from the filter.
struct Location {
    block: u64,
    block_hash: [u8; 32],
    tx: u64,
    hash: [u8; 32],
}

impl Location {
    fn advance(&self, log: &EvmLog, index: u64) -> Result<u64, RpcError> {
        if log.removed
            || log.log_index != Some(index)
            || log.transaction_index != Some(self.tx)
            || log.transaction_hash != Some(self.hash)
            || log.block_number != Some(self.block)
            || log.block_hash != Some(self.block_hash)
        {
            return Err(invalid_response(
                "receipt log differs from block or transaction order",
            ));
        }
        index
            .checked_add(1)
            .ok_or_else(|| invalid_response("log index overflow"))
    }

    fn matches(&self, receipt: &receipt_stream::ReceiptPosition) -> bool {
        receipt.transaction_hash == self.hash
            && receipt.transaction_index == self.tx
            && receipt.block_hash == self.block_hash
            && receipt.block_number == self.block
    }
}

/// One fetched block fixes the transaction order and the query for the page.
struct Walk<'a> {
    block: &'a EvmBlock,
    address: [u8; 20],
    topics: &'a [[u8; 32]],
    manifest: [u8; 32],
}

impl<'a> Walk<'a> {
    fn new(block: &'a EvmBlock, address: [u8; 20], topics: &'a [[u8; 32]]) -> Self {
        let header = &block.header;
        let manifest = Sha256::new()
            .chain_update(b"iroha.sccp.destination.receipts.v1")
            .chain_update(address)
            .chain_update((topics.len() as u64).to_be_bytes())
            .chain_update(topics.as_flattened())
            .chain_update(header.number.to_be_bytes())
            .chain_update(header.hash)
            .chain_update(header.timestamp.to_be_bytes())
            .chain_update(header.gas_used.to_be_bytes())
            .chain_update(header.transactions_root)
            .chain_update(header.receipts_root)
            .chain_update(block.transactions.as_flattened())
            .finalize()
            .into();
        Self {
            block,
            address,
            topics,
            manifest,
        }
    }

    fn cursor(&self, position: Position, partial: Option<[u8; 32]>) -> DestinationReceiptCursor {
        let mut digest = Sha256::new()
            .chain_update(self.manifest)
            .chain_update(position.tx.to_be_bytes())
            .chain_update(position.first.to_be_bytes())
            .chain_update(position.next.to_be_bytes())
            .chain_update(position.gas_before.to_be_bytes());
        if let Some(receipt) = partial {
            digest.update(receipt);
        }
        DestinationReceiptCursor {
            block: self.block.header.number,
            position,
            binding: digest.finalize().into(),
            partial,
        }
    }

    // All state written here belongs to one transport attempt. In particular,
    // a failed envelope or a retry cannot leak staged logs into the next one.
    fn receipt(
        &self,
        client: &EvmClient,
        position: Position,
        hash: &[u8; 32],
        remaining: usize,
        resume: Option<DestinationReceiptCursor>,
    ) -> Result<ReceiptBatch, RpcError> {
        let header = &self.block.header;
        let location = Location {
            block: header.number,
            block_hash: header.hash,
            tx: position.tx,
            hash: *hash,
        };
        let batch = client.read_receipt(hash, |input, id, endpoint| {
            let mut logs: Vec<EvmLog> = Vec::new();
            let mut index = position.first;
            let mut more = None;
            let mut digest = Sha256::new();
            let receipt =
                receipt_stream::visit_logs(input, id, endpoint, EVENT_DATA_LIMIT, |event| {
                    let log = event.metadata();
                    let here = index;
                    index = location.advance(log, here)?;
                    event.bind(&mut digest);
                    if log.address != self.address
                        || !log.topics.first().is_some_and(|t| self.topics.contains(t))
                    {
                        return Ok(());
                    }
                    let log = event.into_log()?;
                    if here < position.next || more.is_some() {
                        return Ok(());
                    }
                    // A pair can extend the page by one row. They must be
                    // actual neighbours in this same successful receipt.
                    let paired = log.topics.first() == Some(&TOPIC_COMMITTEE_ROTATED)
                        && logs.last().is_some_and(|prior| {
                            prior.topics.first() == Some(&TOPIC_CHECKPOINTED)
                                && prior.log_index.and_then(|n| n.checked_add(1)) == Some(here)
                        });
                    if logs.len() < remaining || paired {
                        logs.push(log);
                    } else {
                        more = Some(here);
                    }
                    Ok(())
                })?;
            let Some(receipt) = receipt else {
                return Ok(None);
            };
            // The header's gas_used is no reference for this: EIP-7778 and
            // EIP-8037 count gas for the block that no receipt reports.
            if !location.matches(&receipt)
                || receipt.cumulative_gas.checked_sub(position.gas_before) != Some(receipt.gas_used)
            {
                return Err(invalid_response(
                    "receipt differs from selected block, transaction or gas progression",
                ));
            }
            digest.update(receipt.cumulative_gas.to_be_bytes());
            digest.update([receipt.status]);
            let fingerprint: [u8; 32] = digest.finalize().into();
            if let Some(cursor) = resume
                && position.next != position.first
                && (cursor != self.cursor(position, Some(fingerprint))
                    || logs.first().and_then(|log| log.log_index) != Some(position.next))
            {
                return Err(RpcError::DestinationChanged {
                    block: header.number,
                });
            }
            if let Some(next) = more {
                return Ok(Some(ReceiptBatch {
                    logs,
                    position: Position { next, ..position },
                    partial: Some(fingerprint),
                }));
            }
            let next = Position {
                tx: position.tx + 1,
                first: index,
                next: index,
                gas_before: receipt.cumulative_gas,
            };
            Ok(Some(ReceiptBatch {
                logs,
                position: next,
                partial: None,
            }))
        })?;
        batch.ok_or_else(|| invalid_response("no endpoint has a receipt of the destination block"))
    }
}

impl EvmClient {
    /// Check the filtered history of one successful transaction against its
    /// complete receipt without materializing unrelated logs. The caller checks
    /// the adjacency and meaning of checkpoint and rotation events.
    ///
    /// # Errors
    /// Refuses an absent transaction, missing positions, inconsistent receipt,
    /// mismatched filter results or failed transport. No receipt is a proof.
    pub fn check_destination_receipt(
        &self,
        hash: &[u8; 32],
        address: [u8; 20],
        topics: &[[u8; 32]],
        history: &[EvmLog],
    ) -> Result<(), RpcError> {
        let reported = history
            .iter()
            .filter(|log| log.transaction_hash.as_ref() == Some(hash));
        let invalid = || invalid_response("missing or conflicting successful rotation receipt");
        let first = reported.clone().next().ok_or_else(invalid)?;
        let location = Location {
            block: first.block_number.ok_or_else(invalid)?,
            block_hash: first.block_hash.ok_or_else(invalid)?,
            tx: first.transaction_index.ok_or_else(invalid)?,
            hash: *hash,
        };
        self.read_receipt(hash, |input, id, endpoint| {
            let mut expected = reported.clone();
            let mut next = None;
            let receipt =
                receipt_stream::visit_logs(input, id, endpoint, EVENT_DATA_LIMIT, |event| {
                    let log = event.metadata();
                    let index = next.or(log.log_index).ok_or_else(invalid)?;
                    next = Some(location.advance(log, index)?);
                    if log.address == address
                        && log
                            .topics
                            .first()
                            .is_some_and(|topic| topics.contains(topic))
                        && expected.next() != Some(&event.into_log()?)
                    {
                        return Err(invalid());
                    }
                    Ok(())
                })?;
            let Some(receipt) = receipt else {
                return Ok(None);
            };
            if receipt.status != 1 || !location.matches(&receipt) || expected.next().is_some() {
                return Err(invalid());
            }
            Ok(Some(()))
        })?
        .ok_or_else(invalid)
    }

    /// Continue the receipt walk for the same destination and ordered topic set.
    /// A continuation can point into a single transaction. Its whole receipt is
    /// read and checked again, and only new matches are returned.
    ///
    /// # Errors
    /// Rejects a changed cursor or observation, missing or inconsistent receipts,
    /// malformed records and transport failures. The caller retains its input
    /// cursor on failure or restarts the block on a changed observation.
    pub fn resume_destination_log_page(
        &self,
        address: [u8; 20],
        topics: &[[u8; 32]],
        cursor: DestinationReceiptCursor,
    ) -> Result<DestinationLogPage, RpcError> {
        self.receipt_page(address, topics, cursor.block, Some(cursor), LOGS_PER_PAGE)
    }

    /// Continue a node watch with up to 256 matching events and one adjacent
    /// rotation. This avoids fetching a large receipt once per 16 CLI positions.
    ///
    /// # Errors
    /// The same checks as [`Self::resume_destination_log_page`] apply.
    pub fn resume_destination_watch_page(
        &self,
        address: [u8; 20],
        topics: &[[u8; 32]],
        cursor: DestinationReceiptCursor,
    ) -> Result<DestinationLogPage, RpcError> {
        self.receipt_page(
            address,
            topics,
            cursor.block,
            Some(cursor),
            WATCH_LOGS_PER_PAGE,
        )
    }

    pub(super) fn receipt_page(
        &self,
        address: [u8; 20],
        topics: &[[u8; 32]],
        number: u64,
        mut resume: Option<DestinationReceiptCursor>,
        log_limit: usize,
    ) -> Result<DestinationLogPage, RpcError> {
        if topics.is_empty() || topics.len() > 4 {
            return Err(RpcError::InvalidRequest(
                "invalid destination topic count".into(),
            ));
        }
        let read = || {
            self.transport.json_rpc_then(
                "eth_getBlockByNumber",
                vec![Value::from(format_quantity(number)), Value::from(false)],
                |value| {
                    let Some(block) = parse_block(value)? else {
                        return Ok(None);
                    };
                    let mut seen = BTreeSet::new();
                    if block.header.number != number
                        || (resume.is_none() && block.transactions.is_empty())
                        || block.transactions.iter().any(|hash| !seen.insert(*hash))
                    {
                        return Err(invalid_response(
                            "invalid destination block or transaction list",
                        ));
                    }
                    Ok(Some(block))
                },
            )
        };
        let block = self
            .transport
            .ask_each(read)?
            .ok_or_else(|| invalid_response("destination block unavailable"))?;
        let walk = Walk::new(&block, address, topics);
        let mut position = resume.map_or_else(Position::default, |cursor| cursor.position);
        let count = block.transactions.len() as u64;
        if position.tx >= count || resume.is_some_and(|c| c != walk.cursor(position, c.partial)) {
            return Err(RpcError::DestinationChanged { block: number });
        }
        let mut logs = Vec::new();
        let mut partial = None;
        for _ in 0..RECEIPTS_PER_PAGE {
            let hash = &block.transactions[position.tx as usize];
            let batch =
                walk.receipt(self, position, hash, log_limit - logs.len(), resume.take())?;
            logs.extend(batch.logs);
            position = batch.position;
            partial = batch.partial;
            if partial.is_some() || logs.len() >= log_limit || position.tx == count {
                break;
            }
        }
        let next = (position.tx < count).then(|| walk.cursor(position, partial));
        Ok(DestinationLogPage {
            from: number,
            through: number,
            logs,
            receipts: Some(DestinationReceiptPage {
                timestamp: block.header.timestamp,
                next,
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_text_has_one_canonical_form_at_and_inside_transaction_boundaries() {
        let binding = "ef".repeat(32);
        let receipt = "ab".repeat(32);
        let max = u64::MAX;
        for (text, index) in [
            (format!("receipt:0:1:0:0:21000:{binding}"), 0),
            (format!("receipt:1:0:0:16:0:{binding}:{receipt}"), 16),
            (
                format!(
                    "receipt:{max}:{max}:{}:{max}:{max}:{binding}:{receipt}",
                    max - 1
                ),
                max,
            ),
        ] {
            let cursor: DestinationReceiptCursor = text.parse().unwrap();
            assert_eq!(cursor.to_string(), text);
            assert_eq!(cursor.next_log_index(), index);
        }
        for text in [
            format!("receipt:0:0:0:0:0:{binding}"),
            format!("receipt:1:0:0:1:1:{binding}:{receipt}"),
            format!("receipt:1:0:1:2:0:{binding}:{receipt}"),
            format!("receipt:1:2:3:2:1:{binding}"),
            format!("receipt:1:1:1:2:1:{binding}"),
            format!("receipt:1:1:1:1:1:{binding}:{receipt}"),
            format!("receipt:01:1:1:1:1:{binding}"),
            format!("receipt:1:1:1:1:1:{}", binding.to_uppercase()),
            format!("receipt:1:1:1:1:1:{binding}:"),
            format!("receipt:1:1:1:1:1:{binding}{receipt}{receipt}{receipt}"),
            "receipt:1:1:1:1:1:zz".to_owned(),
        ] {
            assert!(
                matches!(
                    text.parse::<DestinationReceiptCursor>(),
                    Err(RpcError::InvalidRequest(_))
                ),
                "{text}"
            );
        }
    }
}
