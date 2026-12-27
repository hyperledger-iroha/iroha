//! Incremental EVM receipt and raw transaction decoding.
//!
//! The JSON reader never holds a body. It passes hex payloads on in chunks,
//! skips unknown members and bounds every string, number and nesting level it
//! does keep. Discovery visits logs one by one ([`visit_logs`]) and proofs turn
//! receipts into trie values ([`leaf`]).

use crate::{
    RpcError,
    evm::{EvmLog, parse_data_array, parse_quantity_u64},
    http::{READ_CHUNK_BYTES, decode_json_rpc_response, invalid_response, optional},
};
use norito::json::{Map, Value};
use sha2::{Digest as _, Sha256};

use std::io::{BufRead as _, BufReader, Read as _};

pub(crate) mod leaf;

/// Where an endpoint places a transaction, and its outcome, without the logs.
/// Nothing here is authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiptPosition {
    /// Transaction hash.
    pub transaction_hash: [u8; 32],
    /// Position of the transaction in its block.
    pub transaction_index: u64,
    /// Block hash.
    pub block_hash: [u8; 32],
    /// Block number.
    pub block_number: u64,
    /// `cumulativeGasUsed`, through this transaction.
    pub cumulative_gas: u64,
    /// `gasUsed` by this transaction.
    pub gas_used: u64,
    /// `status`: 1 for success, 0 for failure.
    pub status: u8,
}

struct Json<'a> {
    endpoint: &'a str,
    input: BufReader<&'a mut dyn std::io::Read>,
    look: Option<u8>,
    metadata_values: usize,
}
impl<'a> Json<'a> {
    fn new(input: &'a mut dyn std::io::Read, endpoint: &'a str) -> Self {
        Self {
            endpoint,
            input: BufReader::with_capacity(READ_CHUNK_BYTES, input),
            look: None,
            metadata_values: 0,
        }
    }
    // Preserve the buffered transport's distinction between an unserved
    // request (bad JSON or excessive metadata) and a bad typed answer.
    fn syntax(&self, detail: &str) -> RpcError {
        RpcError::NotJson {
            endpoint: self.endpoint.to_owned(),
            content_type: None,
            detail: detail.to_owned(),
        }
    }

    fn complexity(&self, detail: &str) -> RpcError {
        RpcError::ResponseTooComplex {
            endpoint: self.endpoint.to_owned(),
            detail: detail.to_owned(),
        }
    }

    fn byte(&mut self) -> Result<Option<u8>, RpcError> {
        if let Some(byte) = self.look.take() {
            return Ok(Some(byte));
        }
        let mut byte = [0];
        self.input
            .read(&mut byte)
            .map(|n| (n != 0).then_some(byte[0]))
            .map_err(|_| invalid_response("receipt stream read failed"))
    }
    fn need(&mut self) -> Result<u8, RpcError> {
        self.byte()?
            .ok_or_else(|| self.syntax("truncated receipt JSON"))
    }
    fn peek(&mut self) -> Result<Option<u8>, RpcError> {
        if self.look.is_none() {
            self.look = self.byte()?;
        }
        Ok(self.look)
    }
    fn ws(&mut self) -> Result<(), RpcError> {
        while self
            .peek()?
            .is_some_and(|byte| matches!(byte, b' ' | b'\n' | b'\r' | b'\t'))
        {
            self.byte()?;
        }
        Ok(())
    }
    /// Nothing but whitespace may follow the document.
    fn end(&mut self) -> Result<(), RpcError> {
        self.ws()?;
        match self.peek()? {
            None => Ok(()),
            Some(_) => Err(self.syntax("trailing EVM response bytes")),
        }
    }
    fn expect(&mut self, expected: u8) -> Result<(), RpcError> {
        self.ws()?;
        let actual = self.need()?;
        if actual == expected {
            return Ok(());
        }
        if matches!(expected, b'{' | b'[' | b'"')
            && matches!(
                actual,
                b'{' | b'[' | b'"' | b'n' | b't' | b'f' | b'-' | b'0'..=b'9'
            )
        {
            return Err(invalid_response("unexpected receipt JSON type"));
        }
        Err(self.syntax("invalid receipt JSON delimiter"))
    }
    fn end_or_next(&mut self, first: &mut bool, end: u8) -> Result<bool, RpcError> {
        self.ws()?;
        if self.peek()? == Some(end) {
            self.byte()?;
            return Ok(false);
        }
        if !*first {
            self.expect(b',')?;
            self.ws()?;
            if self.peek()? == Some(end) {
                return Err(self.syntax("trailing receipt JSON comma"));
            }
        }
        *first = false;
        Ok(true)
    }
    fn member(&mut self, first: &mut bool) -> Result<Option<String>, RpcError> {
        if !self.end_or_next(first, b'}')? {
            return Ok(None);
        }
        let key = self.text(128)?;
        self.expect(b':')?;
        Ok(Some(key))
    }
    fn hex_digit(byte: u8) -> Result<u8, RpcError> {
        match byte {
            b'0'..=b'9' => Ok(byte - b'0'),
            b'a'..=b'f' => Ok(byte - b'a' + 10),
            b'A'..=b'F' => Ok(byte - b'A' + 10),
            _ => Err(invalid_response("invalid receipt hexadecimal digit")),
        }
    }
    fn unicode(&mut self) -> Result<u16, RpcError> {
        let mut out = 0;
        for _ in 0..4 {
            let digit = Self::hex_digit(self.need()?)
                .map_err(|_| self.syntax("invalid receipt Unicode escape"))?;
            out = (out << 4) | u16::from(digit);
        }
        Ok(out)
    }
    fn character(&mut self) -> Result<Option<char>, RpcError> {
        let byte = self.need()?;
        if byte == b'"' {
            return Ok(None);
        }
        if byte < 32 {
            return Err(self.syntax("control byte in receipt string"));
        }
        if byte == b'\\' {
            return Ok(Some(match self.need()? {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => {
                    let first = self.unicode()?;
                    let point = if (0xd800..=0xdbff).contains(&first) {
                        if self.need()? != b'\\' || self.need()? != b'u' {
                            return Err(self.syntax("missing receipt Unicode surrogate"));
                        }
                        let second = self.unicode()?;
                        if !(0xdc00..=0xdfff).contains(&second) {
                            return Err(self.syntax("invalid receipt Unicode surrogate"));
                        }
                        0x10000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00)
                    } else {
                        u32::from(first)
                    };
                    char::from_u32(point)
                        .ok_or_else(|| self.syntax("invalid receipt Unicode scalar"))?
                }
                _ => return Err(self.syntax("invalid receipt JSON escape")),
            }));
        }
        if byte < 128 {
            return Ok(Some(char::from(byte)));
        }
        let length = match byte {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(self.syntax("invalid receipt UTF-8")),
        };
        let mut bytes = [0; 4];
        bytes[0] = byte;
        for cell in &mut bytes[1..length] {
            *cell = self.need()?;
        }
        let text = std::str::from_utf8(&bytes[..length])
            .map_err(|_| self.syntax("invalid receipt UTF-8"))?;
        Ok(text.chars().next())
    }
    fn text(&mut self, limit: usize) -> Result<String, RpcError> {
        self.expect(b'"')?;
        let mut out = String::new();
        while let Some(ch) = self.character()? {
            if out.len().saturating_add(ch.len_utf8()) > limit {
                return Err(self.complexity("receipt metadata string exceeds its bound"));
            }
            out.push(ch);
        }
        Ok(out)
    }
    /// Deliver decoded bytes in bounded chunks. An odd digit at a read
    /// boundary and escaped characters go through the strict character path.
    fn hex_chunks(
        &mut self,
        mut write: impl FnMut(&[u8]) -> Result<(), RpcError>,
    ) -> Result<(), RpcError> {
        self.expect(b'"')?;
        if self.character()? != Some('0') || self.character()? != Some('x') {
            return Err(invalid_response("receipt hex lacks prefix"));
        }
        let mut decoded = [0_u8; 4096];
        loop {
            if self.look.is_none() {
                let input = self
                    .input
                    .fill_buf()
                    .map_err(|_| invalid_response("receipt stream read failed"))?;
                let (pairs, _) = input.as_chunks::<2>();
                let mut count = 0;
                for (&[high, low], byte) in pairs.iter().zip(&mut decoded) {
                    if !high.is_ascii_hexdigit() || !low.is_ascii_hexdigit() {
                        break;
                    }
                    *byte = (Self::hex_digit(high)? << 4) | Self::hex_digit(low)?;
                    count += 1;
                }
                if count != 0 {
                    write(&decoded[..count])?;
                    self.input.consume(count * 2);
                    continue;
                }
            }
            let Some(first) = self.character()? else {
                return Ok(());
            };
            let second = self
                .character()?
                .ok_or_else(|| invalid_response("odd receipt hex length"))?;
            if !first.is_ascii() || !second.is_ascii() {
                return Err(invalid_response("non-ASCII receipt hex"));
            }
            write(&[(Self::hex_digit(first as u8)? << 4) | Self::hex_digit(second as u8)?])?;
        }
    }

    fn hex(&mut self, limit: usize) -> Result<Vec<u8>, RpcError> {
        let mut out = Vec::new();
        self.hex_chunks(|chunk| {
            extend(&mut out, chunk, limit)?
                .then_some(())
                .ok_or_else(|| invalid_response(format!("hex data exceeds {limit} bytes")))
        })?;
        Ok(out)
    }

    /// Fixed-size data.
    fn word<const N: usize>(&mut self, what: &str) -> Result<[u8; N], RpcError> {
        self.hex(N)?
            .try_into()
            .map_err(|_| invalid_response(format!("invalid {what}")))
    }

    /// The topics of one log.
    fn topics(&mut self) -> Result<Vec<[u8; 32]>, RpcError> {
        self.expect(b'[')?;
        let mut first = true;
        let mut topics = Vec::new();
        while self.end_or_next(&mut first, b']')? {
            if topics.len() == 4 {
                return Err(invalid_response("receipt log has more than four topics"));
            }
            topics.push(self.word("log topic")?);
        }
        Ok(topics)
    }

    /// Whether the next value is `null`, which it then consumes.
    fn null(&mut self) -> Result<bool, RpcError> {
        self.ws()?;
        Ok(self.peek()? == Some(b'n') && self.scalar()?.is_null())
    }

    // The filter fields can follow data. Retain a bounded candidate until
    // its length rules it out, then hash the entire payload incrementally.
    fn log_data(&mut self, limit: usize) -> Result<LogData, RpcError> {
        let mut bytes = Vec::new();
        let mut length = 0_u64;
        let mut spilled = None;
        self.hex_chunks(|chunk| {
            length = length
                .checked_add(chunk.len() as u64)
                .ok_or_else(|| invalid_response("receipt log length overflow"))?;
            if length <= limit as u64 && extend(&mut bytes, chunk, limit)? {
                return Ok(());
            }
            let digest = spilled
                .get_or_insert_with(|| Sha256::new().chain_update(std::mem::take(&mut bytes)));
            digest.update(chunk);
            Ok(())
        })?;
        Ok(match spilled {
            None => LogData::Bytes(bytes),
            Some(digest) => LogData::Digest {
                length,
                hash: digest.finalize().into(),
            },
        })
    }

    // Skip runs of ordinary ASCII without allocating the unknown string.
    // Escapes, control bytes and multi-byte characters still require validation.
    fn skip_string(&mut self) -> Result<(), RpcError> {
        self.expect(b'"')?;
        loop {
            let input = self
                .input
                .fill_buf()
                .map_err(|_| invalid_response("receipt stream read failed"))?;
            let count = input
                .iter()
                .take_while(|&&b| matches!(b, 32..=127) && !matches!(b, b'"' | b'\\'))
                .count();
            self.input.consume(count);
            if self.character()?.is_none() {
                return Ok(());
            }
        }
    }

    fn scalar(&mut self) -> Result<Value, RpcError> {
        self.ws()?;
        if self.peek()? == Some(b'"') {
            return self.text(4096).map(Value::from);
        }
        if matches!(self.peek()?, Some(b'{' | b'[')) {
            return Err(invalid_response("expected a receipt JSON scalar"));
        }
        let mut token = Vec::new();
        while self
            .peek()?
            .is_some_and(|byte| !matches!(byte, b',' | b']' | b'}' | b' ' | b'\n' | b'\r' | b'\t'))
        {
            if token.len() == 128 {
                return Err(self.complexity("receipt scalar exceeds bound"));
            }
            token.push(self.need()?);
        }
        norito::json::from_slice(&token).map_err(|_| self.syntax("invalid receipt JSON scalar"))
    }
    fn skip(&mut self, depth: usize) -> Result<(), RpcError> {
        if depth > 32 {
            return Err(self.complexity("receipt JSON nesting exceeds bound"));
        }
        self.ws()?;
        match self.peek()? {
            Some(b'"') => self.skip_string()?,
            Some(b'{') => {
                self.expect(b'{')?;
                let mut first = true;
                while self.member(&mut first)?.is_some() {
                    self.skip(depth + 1)?;
                }
            }
            Some(b'[') => {
                self.expect(b'[')?;
                let mut first = true;
                while self.end_or_next(&mut first, b']')? {
                    self.skip(depth + 1)?;
                }
            }
            _ => {
                self.scalar()?;
            }
        }
        Ok(())
    }

    fn value(&mut self, depth: usize) -> Result<Value, RpcError> {
        self.metadata_values += 1;
        if self.metadata_values > 128 {
            return Err(self.complexity("receipt envelope metadata exceeds bound"));
        }
        if depth > 32 {
            return Err(self.complexity("receipt JSON nesting exceeds bound"));
        }
        self.ws()?;
        match self.peek()? {
            Some(b'{') => {
                self.expect(b'{')?;
                let mut first = true;
                let mut map = Map::new();
                while let Some(key) = self.member(&mut first)? {
                    if map.contains_key(&key) {
                        return Err(invalid_response("receipt metadata object repeats a key"));
                    }
                    if map.len() >= 64 {
                        return Err(self.complexity("receipt metadata object exceeds bound"));
                    }
                    map.insert(key, self.value(depth + 1)?);
                }
                Ok(Value::Object(map))
            }
            Some(b'[') => {
                self.expect(b'[')?;
                let mut first = true;
                let mut values = Vec::new();
                while self.end_or_next(&mut first, b']')? {
                    if values.len() == 64 {
                        return Err(self.complexity("receipt metadata array exceeds bound"));
                    }
                    values.push(self.value(depth + 1)?);
                }
                Ok(Value::Array(values))
            }
            _ => self.scalar(),
        }
    }
}

/// Append `bytes` unless `out` would grow past `limit`, which leaves it as it
/// was and answers `false`. Growth is geometric but never reserves past `limit`.
fn extend(out: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<bool, RpcError> {
    let Some(needed) = out
        .len()
        .checked_add(bytes.len())
        .filter(|needed| *needed <= limit)
    else {
        return Ok(false);
    };
    if needed > out.capacity() {
        let capacity = out.capacity().saturating_mul(2).max(needed).min(limit);
        out.try_reserve_exact(capacity - out.len())
            .map_err(|_| invalid_response("receipt allocation unavailable"))?;
    }
    out.extend_from_slice(bytes);
    Ok(true)
}

/// Insert a header in front of the tail that starts at `start`, under the same
/// rule as [`extend`]. A payload can precede the fields its header encodes.
/// Only that payload moves, never the logs before it.
fn prepend(out: &mut Vec<u8>, start: usize, prefix: &[u8], limit: usize) -> Result<bool, RpcError> {
    let old = out.len();
    if !extend(out, prefix, limit)? {
        return Ok(false);
    }
    out.copy_within(start..old, start + prefix.len());
    out[start..start + prefix.len()].copy_from_slice(prefix);
    Ok(true)
}

fn word(value: &Value) -> Result<u64, RpcError> {
    parse_quantity_u64(
        value
            .as_str()
            .ok_or_else(|| invalid_response("receipt quantity is not text"))?,
    )
    .map_err(|_| invalid_response("invalid receipt quantity"))
}
fn hash(value: &Value) -> Result<[u8; 32], RpcError> {
    parse_data_array(
        value
            .as_str()
            .ok_or_else(|| invalid_response("receipt hash is not text"))?,
    )
    .map_err(|_| invalid_response("invalid receipt hash"))
}
fn required<'a>(map: &'a Map, name: &str) -> Result<&'a Value, RpcError> {
    map.get(name)
        .ok_or_else(|| invalid_response("missing receipt field"))
}

// Proof construction encodes the logs as RLP. Discovery consumes them individually.
// Both read the same receipt fields, including those following the logs array.
fn receipt_fields<T>(
    json: &mut Json<'_>,
    mut read_logs: impl FnMut(&mut Json<'_>) -> Result<T, RpcError>,
) -> Result<(Map, T), RpcError> {
    json.expect(b'{')?;
    let mut first = true;
    let mut fields = Map::new();
    let mut output = None;
    while let Some(key) = json.member(&mut first)? {
        if fields.contains_key(&key) {
            return Err(invalid_response("receipt repeats a field"));
        }
        if fields.len() >= 64 {
            return Err(json.complexity("receipt field count exceeds bound"));
        }
        if key == "logs" {
            output = Some(read_logs(json)?);
            fields.insert(key, Value::Null);
        } else if matches!(
            key.as_str(),
            "status"
                | "cumulativeGasUsed"
                | "logsBloom"
                | "type"
                | "transactionHash"
                | "transactionIndex"
                | "blockHash"
                | "blockNumber"
                | "gasUsed"
                | "root"
                | "effectiveGasPrice"
                | "from"
                | "to"
                | "contractAddress"
                | "blobGasUsed"
                | "blobGasPrice"
        ) {
            fields.insert(key, json.scalar()?);
        } else {
            json.skip(0)?;
            fields.insert(key, Value::Null);
        }
    }
    Ok((
        fields,
        output.ok_or_else(|| invalid_response("missing receipt logs"))?,
    ))
}

fn receipt_position(fields: &Map) -> Result<ReceiptPosition, RpcError> {
    let status = match word(required(fields, "status")?)? {
        0 => 0,
        1 => 1,
        _ => return Err(invalid_response("invalid receipt status")),
    };
    Ok(ReceiptPosition {
        transaction_hash: hash(required(fields, "transactionHash")?)?,
        transaction_index: word(required(fields, "transactionIndex")?)?,
        block_hash: hash(required(fields, "blockHash")?)?,
        block_number: word(required(fields, "blockNumber")?)?,
        cumulative_gas: word(required(fields, "cumulativeGasUsed")?)?,
        gas_used: word(required(fields, "gasUsed")?)?,
        status,
    })
}

fn receipt_bloom(fields: &Map) -> Result<Vec<u8>, RpcError> {
    let bloom = crate::evm::parse_data(
        required(fields, "logsBloom")?
            .as_str()
            .ok_or_else(|| invalid_response("receipt bloom is not text"))?,
    )
    .map_err(|_| invalid_response("invalid bloom hex"))?;
    if bloom.len() != 256 {
        return Err(invalid_response("invalid receipt bloom length"));
    }
    Ok(bloom)
}

fn receipt_type(fields: &Map) -> Result<u8, RpcError> {
    let kind = fields.get("type").map(word).transpose()?.unwrap_or(0);
    u8::try_from(kind)
        .ok()
        .filter(|kind| *kind <= 127)
        .ok_or_else(|| invalid_response("invalid typed receipt prefix"))
}

enum LogData {
    Bytes(Vec<u8>),
    Digest { length: u64, hash: [u8; 32] },
}

/// Metadata is available for every event. Only a fully retained event may
/// be published, even if a large unrelated payload preceded the filter fields.
pub(crate) struct StreamedLog {
    metadata: EvmLog,
    data: LogData,
}

impl StreamedLog {
    /// The locator, emitter and topics only. Use into_log for a complete log.
    pub(crate) fn metadata(&self) -> &EvmLog {
        &self.metadata
    }

    /// Whether the data was within the reader's limit, so that `into_log` succeeds.
    pub(crate) fn is_whole(&self) -> bool {
        matches!(self.data, LogData::Bytes(_))
    }

    /// Bind the whole receipt to a continuation, including excluded events.
    /// Length determines whether raw bytes or a fixed-size digest follows.
    pub(crate) fn bind(&self, digest: &mut Sha256) {
        digest.update(self.metadata.address);
        digest.update((self.metadata.topics.len() as u64).to_be_bytes());
        digest.update(self.metadata.topics.as_flattened());
        match &self.data {
            LogData::Bytes(data) => {
                digest.update((data.len() as u64).to_be_bytes());
                digest.update(data);
            }
            LogData::Digest { length, hash } => {
                digest.update(length.to_be_bytes());
                digest.update(hash);
            }
        }
    }

    pub(crate) fn into_log(self) -> Result<EvmLog, RpcError> {
        let LogData::Bytes(data) = self.data else {
            return Err(invalid_response("receipt log exceeds retained data limit"));
        };
        Ok(EvmLog {
            data,
            ..self.metadata
        })
    }
}

fn read_log(json: &mut Json<'_>, limit: usize) -> Result<StreamedLog, RpcError> {
    json.expect(b'{')?;
    let mut first = true;
    let mut fields = Map::new();
    let mut address = None;
    let mut topics = None;
    let mut data = None;
    while let Some(key) = json.member(&mut first)? {
        if fields.contains_key(&key) {
            return Err(invalid_response("receipt log repeats a field"));
        }
        if fields.len() >= 64 {
            return Err(json.complexity("receipt log field count exceeds bound"));
        }
        match key.as_str() {
            "address" => address = Some(json.word("log address")?),
            "topics" => topics = Some(json.topics()?),
            // An unrelated event can exceed the limit. Bind its whole payload.
            "data" => data = Some(json.log_data(limit)?),
            "logIndex" | "transactionIndex" | "transactionHash" | "blockHash" | "blockNumber"
            | "removed" => {
                fields.insert(key, json.scalar()?);
                continue;
            }
            _ => json.skip(0)?,
        }
        fields.insert(key, Value::Null);
    }
    let removed = match optional(&fields, "removed") {
        None => false,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid_response("log.removed is not a boolean"))?,
    };
    let metadata = EvmLog {
        address: address.ok_or_else(|| invalid_response("missing log address"))?,
        topics: topics.ok_or_else(|| invalid_response("missing log topics"))?,
        data: Vec::new(),
        log_index: optional(&fields, "logIndex").map(word).transpose()?,
        transaction_index: optional(&fields, "transactionIndex")
            .map(word)
            .transpose()?,
        transaction_hash: optional(&fields, "transactionHash").map(hash).transpose()?,
        block_hash: optional(&fields, "blockHash").map(hash).transpose()?,
        block_number: optional(&fields, "blockNumber").map(word).transpose()?,
        removed,
    };
    Ok(StreamedLog {
        metadata,
        data: data.ok_or_else(|| invalid_response("missing log data"))?,
    })
}

/// Read the position of one receipt without decoding its logs. `None` means the
/// endpoint does not know the transaction.
pub(crate) fn position(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
) -> Result<Option<ReceiptPosition>, RpcError> {
    decode_result(input, id, endpoint, |json| {
        if json.null()? {
            return Ok(None);
        }
        let (fields, ()) = receipt_fields(json, |json| json.skip(0))?;
        receipt_position(&fields).map(Some)
    })
}

/// Visit logs in receipt order, retaining at most limit bytes of each payload.
/// `None` means the endpoint does not know the transaction. The caller must
/// stage every effect until the entire envelope succeeds and the receipt
/// position matches the selected block and transaction.
pub(crate) fn visit_logs(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    limit: usize,
    mut visit: impl FnMut(StreamedLog) -> Result<(), RpcError>,
) -> Result<Option<ReceiptPosition>, RpcError> {
    decode_result(input, id, endpoint, |json| {
        if json.null()? {
            return Ok(None);
        }
        let (fields, empty) = receipt_fields(json, |json| {
            json.expect(b'[')?;
            let mut first = true;
            while json.end_or_next(&mut first, b']')? {
                visit(read_log(json, limit)?)?;
            }
            Ok(first)
        })?;
        let position = receipt_position(&fields)?;
        receipt_bloom(&fields)?;
        receipt_type(&fields)?;
        if position.status == 0 && !empty {
            return Err(invalid_response("failed transaction contains logs"));
        }
        Ok(Some(position))
    })
}

/// Read a complete `eth_getBlockReceipts` answer, visiting each receipt before
/// the next one is read. `false` means the endpoint does not know the block.
/// Leaves may be kept from an answer that later breaks off, because only the
/// receipts root establishes them.
pub(crate) fn visit_block_receipts(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    spool: usize,
    mut visit: impl FnMut(leaf::ReceiptLeaf) -> Result<(), RpcError>,
) -> Result<bool, RpcError> {
    decode_result(input, id, endpoint, |json| {
        if json.null()? {
            return Ok(false);
        }
        json.expect(b'[')?;
        let mut first = true;
        while json.end_or_next(&mut first, b']')? {
            visit(leaf::read(json, spool)?)?;
        }
        Ok(true)
    })
}

/// Decode raw signed transaction bytes incrementally, without constructing a JSON string copy.
pub(crate) fn decode_raw_transaction(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    limit: usize,
) -> Result<Option<Vec<u8>>, RpcError> {
    decode_result(input, id, endpoint, |json| raw_transaction(json, limit))
}

fn raw_transaction(json: &mut Json<'_>, limit: usize) -> Result<Option<Vec<u8>>, RpcError> {
    if json.null()? {
        return Ok(None);
    }
    let raw = json.hex(limit)?;
    if raw.is_empty() {
        return Err(invalid_response("raw transaction is empty"));
    }
    Ok(Some(raw))
}

/// Read a batch of raw transactions, visiting each before the next one is
/// read. Errors and unknown transactions are left out. A raw transaction names
/// itself by its hash, so its response id is not needed to place it.
pub(crate) fn visit_raw_transactions(
    input: &mut dyn std::io::Read,
    endpoint: &str,
    limit: usize,
    mut visit: impl FnMut(Vec<u8>) -> Result<(), RpcError>,
) -> Result<(), RpcError> {
    let mut json = Json::new(input, endpoint);
    json.expect(b'[')?;
    let mut first = true;
    while json.end_or_next(&mut first, b']')? {
        json.expect(b'{')?;
        let mut member = true;
        let mut answered = false;
        while let Some(key) = json.member(&mut member)? {
            if key != "result" {
                json.skip(0)?;
            } else if std::mem::replace(&mut answered, true) {
                return Err(invalid_response("a JSON-RPC answer repeats its result"));
            } else if let Some(raw) = raw_transaction(&mut json, limit)? {
                visit(raw)?;
            }
        }
    }
    json.end()
}

fn decode_result<T>(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    mut decode: impl FnMut(&mut Json<'_>) -> Result<T, RpcError>,
) -> Result<T, RpcError> {
    let mut json = Json::new(input, endpoint);
    json.expect(b'{')?;
    let mut first = true;
    let mut envelope = Map::new();
    let mut output = None;
    while let Some(key) = json.member(&mut first)? {
        if envelope.contains_key(&key) {
            return Err(invalid_response("invalid EVM response envelope"));
        }
        if envelope.len() >= 16 {
            return Err(json.complexity("EVM response field count exceeds bound"));
        }
        if key == "result" {
            output = Some(decode(&mut json)?);
            envelope.insert(key, Value::Null);
        } else {
            envelope.insert(key, json.value(0)?);
        }
    }
    json.end()?;
    decode_json_rpc_response(Value::Object(envelope), Some(id), endpoint)?;
    output.ok_or_else(|| invalid_response("EVM result is absent"))
}

#[cfg(test)]
mod tests {
    use super::{
        leaf::{ReceiptLeaf, ReceiptValue},
        *,
    };
    use iroha_sccp::ethereum_source::{EthereumLogV1, EthereumReceiptV1, encode_receipt};

    /// The canonical encoding of a receipt, from the JSON tree and the
    /// verifier's own codec instead of the streaming reader.
    fn encoded(receipt: &str) -> Vec<u8> {
        fn text<'a>(value: &'a Value, key: &str) -> &'a str {
            value.get(key).and_then(Value::as_str).unwrap()
        }
        let value: Value = norito::json::from_str(receipt).unwrap();
        let logs = value.get("logs").and_then(Value::as_array).unwrap();
        encode_receipt(
            &EthereumReceiptV1 {
                tx_type: u8::try_from(parse_quantity_u64(text(&value, "type")).unwrap()).unwrap(),
                success: text(&value, "status") == "0x1",
                cumulative_gas_used: parse_quantity_u64(text(&value, "cumulativeGasUsed")).unwrap(),
                logs: logs
                    .iter()
                    .map(|log| EthereumLogV1 {
                        address: parse_data_array(text(log, "address")).unwrap(),
                        topics: log
                            .get("topics")
                            .and_then(Value::as_array)
                            .unwrap()
                            .iter()
                            .map(|topic| parse_data_array(topic.as_str().unwrap()).unwrap())
                            .collect(),
                        data: crate::evm::parse_data(text(log, "data")).unwrap(),
                    })
                    .collect(),
            },
            &parse_data_array(text(&value, "logsBloom")).unwrap(),
        )
    }

    fn envelope(receipt: &str) -> String {
        format!(r#"{{"result":{receipt},"id":7,"jsonrpc":"2.0"}}"#)
    }

    fn decode(wire: &str, maximum: usize, spool: usize) -> Result<ReceiptLeaf, RpcError> {
        let mut input = Chunk {
            bytes: wire.as_bytes(),
            maximum,
        };
        leaf::decode(&mut input, 7, "test", spool).map(|leaf| leaf.expect("a mined transaction"))
    }

    fn bytes(leaf: ReceiptLeaf) -> Vec<u8> {
        match leaf.value {
            ReceiptValue::Bytes(bytes) => bytes,
            ReceiptValue::Outline(_) => panic!("the receipt fits the spool"),
        }
    }

    fn receipt(data: &str) -> String {
        format!(
            r#"{{"status":"0x1","type":"0x2","cumulativeGasUsed":"0x5208","logsBloom":"0x{}","logs":[{{"data":"{}","topics":["0x{}"],"address":"0x{}","ignored":{{"nested":[null,true,false,"é😀"]}}}}],"transactionHash":"0x{}","transactionIndex":"0x0","blockHash":"0x{}","blockNumber":"0x1","gasUsed":"0x5208"}}"#,
            "00".repeat(256),
            data,
            "22".repeat(32),
            "33".repeat(20),
            "44".repeat(32),
            "55".repeat(32)
        )
    }
    struct Chunk<'a> {
        bytes: &'a [u8],
        maximum: usize,
    }
    impl std::io::Read for Chunk<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let count = out.len().min(self.maximum).min(self.bytes.len());
            out[..count].copy_from_slice(&self.bytes[..count]);
            self.bytes = &self.bytes[count..];
            Ok(count)
        }
    }

    #[test]
    fn discovery_stream_preserves_positions_and_large_log_data_across_chunks() {
        let receipt = receipt(&format!("0x{}", "ab".repeat(8_193))).replace(
            r#""ignored":"#,
            &format!(
                r#""removed":true,"logIndex":"0x12","transactionIndex":"0x0","transactionHash":"0x{}","blockHash":"0x{}","blockNumber":"0x1","ignored":"#,
                "44".repeat(32), "55".repeat(32)
            ),
        );
        let expected_log = EvmLog {
            address: [0x33; 20],
            topics: vec![[0x22; 32]],
            data: vec![0xab; 8_193],
            log_index: Some(0x12),
            transaction_index: Some(0),
            transaction_hash: Some([0x44; 32]),
            block_hash: Some([0x55; 32]),
            block_number: Some(1),
            removed: true,
        };
        let expected = ReceiptPosition {
            transaction_hash: [0x44; 32],
            transaction_index: 0,
            block_hash: [0x55; 32],
            block_number: 1,
            cumulative_gas: 21_000,
            gas_used: 21_000,
            status: 1,
        };
        let wire = envelope(&receipt);
        for maximum in [1, 3, 8192] {
            let mut input = Chunk {
                bytes: wire.as_bytes(),
                maximum,
            };
            assert_eq!(position(&mut input, 7, "test").unwrap(), Some(expected));
            let mut seen = 0;
            let position = visit_logs(
                &mut Chunk {
                    bytes: wire.as_bytes(),
                    maximum,
                },
                7,
                "test",
                8_193,
                |log| {
                    assert_eq!(log.into_log()?, expected_log);
                    seen += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(seen, 1);
            assert_eq!(position, Some(expected));
        }
        assert!(
            visit_logs(&mut wire.as_bytes(), 7, "test", 8_192, |log| log
                .into_log()
                .map(drop))
            .is_err()
        );
    }

    #[test]
    fn discovery_binds_decoded_log_bytes_independently_of_fragmentation() {
        let bind = |data: &str, maximum| {
            let wire = format!(r#"{{"result":{},"id":7,"jsonrpc":"2.0"}}"#, receipt(data));
            let mut digest = Sha256::new();
            visit_logs(
                &mut Chunk {
                    bytes: wire.as_bytes(),
                    maximum,
                },
                7,
                "test",
                4096,
                |event| {
                    event.bind(&mut digest);
                    assert!(event.into_log().is_err());
                    Ok(())
                },
            )
            .unwrap();
            digest.finalize()
        };
        let prefix = "AB".repeat(4096);
        let plain = format!("0x{prefix}ff");
        let escaped = format!(r"0x{prefix}\u0046F");
        let expected = bind(&plain, 8192);
        for maximum in [1, 3, 1024, 8191, 8192] {
            assert_eq!(bind(&escaped, maximum), expected);
            assert_ne!(bind(&format!("0x{prefix}fe"), maximum), expected);
        }
    }

    #[test]
    fn streaming_checks_the_exact_field_bounds_and_skipped_string_syntax() {
        use std::fmt::Write as _;

        let fields = |count: usize| {
            let mut extra = String::new();
            for i in 0..count {
                write!(&mut extra, r#""extra{i}":0,"#).unwrap();
            }
            extra
        };
        let body = receipt("0xab");
        let response = |extra: usize, metadata: usize| {
            // The fixture has ten receipt fields and three envelope fields.
            format!(
                r#"{{{}"id":7,"jsonrpc":"2.0","result":{{{}{}}}"#,
                fields(metadata),
                fields(extra),
                &body[1..]
            )
        };
        let parse = |wire: &str| decode(wire, 8192, 4096);
        assert!(parse(&response(54, 13)).is_ok());
        for wire in [response(55, 13), response(54, 14)] {
            assert!(matches!(
                parse(&wire),
                Err(RpcError::ResponseTooComplex { .. })
            ));
        }
        for suffix in [r"\z", r"\uD800", r"\u0zzz", "\n"] {
            let malformed = response(0, 0).replace("é😀", &format!("{}{suffix}", "a".repeat(8193)));
            assert!(matches!(parse(&malformed), Err(RpcError::NotJson { .. })));
        }
    }

    #[test]
    fn discovery_visits_past_the_range_row_limit_and_stops_on_refusal() {
        let log = format!(
            r#"{{"address":"0x{}","topics":[],"data":"0x"}},"#,
            "11".repeat(20)
        );
        let receipt =
            receipt("0xff").replace(r#""logs":["#, &format!(r#""logs":[{}"#, log.repeat(4096)));
        let wire = format!(r#"{{"result":{receipt},"id":7,"jsonrpc":"2.0"}}"#);
        let mut seen = 0;
        visit_logs(&mut wire.as_bytes(), 7, "test", wire.len(), |log| {
            let log = log.into_log()?;
            assert!(log.log_index.is_none());
            assert!(!log.removed);
            if seen == 4096 {
                assert_eq!(log.data, [0xff]);
            } else {
                assert!(log.data.is_empty());
            }
            seen += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, 4097);
        let mut attempts = 0;
        let error = visit_logs(&mut wire.as_bytes(), 7, "test", wire.len(), |_| {
            attempts += 1;
            Err(invalid_response("visitor refused"))
        })
        .unwrap_err();
        assert_eq!(attempts, 1);
        assert!(
            matches!(error, RpcError::InvalidResponse { detail } if detail == "visitor refused")
        );
    }

    #[test]
    fn discovery_refuses_invalid_logs_receipts_and_envelopes() {
        let wire = format!(r#"{{"result":{},"id":7,"jsonrpc":"2.0"}}"#, receipt("0x01"));
        let read = |wire: &str| visit_logs(&mut wire.as_bytes(), 7, "test", wire.len(), |_| Ok(()));
        let topic = format!(r#""0x{}""#, "22".repeat(32));
        for invalid in [
            wire.replace(&topic, &[topic.as_str(); 5].join(",")),
            wire.replace(&topic, r#""0x00""#),
            wire.replace(r#""address":"#, r#""wrong":"#),
            wire.replace(r#""data":"#, r#""data":"0x","data":"#),
            wire.replace(r#""data":"#, r#""removed":1,"data":"#),
            wire.replace(r#""data":"#, r#""logIndex":"0x00","data":"#),
            wire.replace(r#""logs":"#, r#""logs":[],"logs":"#),
            wire.replace(r#""logs":"#, r#""unrelated":"#),
            wire.replace(r#""status":"0x1""#, r#""status":"0x0""#),
            wire.replace(r#""transactionHash":"#, r#""missing":"#),
            wire.replace(r#""type":"0x2""#, r#""type":"0x80""#),
            wire.replace(r#""gasUsed":"#, r#""gasUsed":"0x0","gasUsed":"#),
            wire.replace(r#""id":7"#, r#""id":8"#),
            format!("{wire}null"),
        ] {
            assert!(read(&invalid).is_err(), "{invalid}");
        }
        let mut failed: Value = norito::json::from_str(&wire).unwrap();
        let fields = failed
            .as_object_mut()
            .unwrap()
            .get_mut("result")
            .unwrap()
            .as_object_mut()
            .unwrap();
        fields.insert("logs".into(), Value::Array(Vec::new()));
        fields.insert("status".into(), Value::from("0x0"));
        assert_eq!(
            read(&norito::json::to_json(&failed).unwrap())
                .unwrap()
                .map(|position| position.status),
            Some(0)
        );
    }

    #[test]
    fn every_chunk_boundary_preserves_canonical_receipt_rlp_and_json_escapes() {
        for data in ["0x", "0x00", "0x7f", "0x80", "0x010203", r"0\u00783031"] {
            let value = receipt(data);
            let expected = encoded(&value);
            for maximum in [1, 2, 3, 7, 8192] {
                let actual = decode(&envelope(&value), maximum, 4096).unwrap();
                assert_eq!(actual.position.transaction_hash, [0x44; 32]);
                assert_eq!(actual.position.block_hash, [0x55; 32]);
                assert_eq!(bytes(actual), expected);
            }
        }
    }
    #[test]
    fn bulk_hex_pairs_decode_exactly_like_single_characters() {
        let long = format!("0x{}", "0aF9".repeat(5_000));
        for data in [
            long.as_str(),
            r"0x\u0030\u0031aB",
            r"0xab\u0063d",
            "0xABcd12",
        ] {
            let value = receipt(data);
            let expected = encoded(&value);
            // Single bytes take only the per-character path; larger reads cross the bulk path
            // at odd and even buffer boundaries.
            for maximum in [1, 3, 8192, 8193] {
                let decoded = decode(&envelope(&value), maximum, expected.len()).unwrap();
                assert_eq!(bytes(decoded), expected, "{maximum}");
            }
        }
        for data in [
            format!("0x{}0", "ab".repeat(5_000)),
            format!("0x{}g0", "ab".repeat(5_000)),
        ] {
            for maximum in [1, 8192] {
                assert!(decode(&envelope(&receipt(&data)), maximum, 1 << 20).is_err());
            }
        }
    }

    /// Three logs, of which the middle one exceeds a 200-byte spool on its own.
    fn large_receipt(middle: &str) -> String {
        let log = |data: &str, topics: usize| {
            let topics = vec![format!(r#""0x{}""#, "66".repeat(32)); topics].join(",");
            format!(
                r#"{{"data":"0x{data}","address":"0x{}","topics":[{topics}]}}"#,
                "77".repeat(20)
            )
        };
        receipt("0x05").replace(
            r#""logs":["#,
            &format!(
                r#""logs":[{},{},{},"#,
                log("", 0),
                log(middle, 4),
                log("7f", 1)
            ),
        )
    }

    fn hash_twice(first: &str, second: &str, spool: usize, maximum: usize) -> Option<[u8; 32]> {
        let ReceiptValue::Outline(outline) =
            decode(&envelope(first), maximum, spool).unwrap().value
        else {
            panic!("the receipt exceeds the spool");
        };
        assert_eq!(outline.len(), encoded(first).len());
        let wire = envelope(second);
        let mut input = Chunk {
            bytes: wire.as_bytes(),
            maximum,
        };
        leaf::hash(&mut input, 7, "test", spool, b"prefix", &outline).unwrap_or(None)
    }

    #[test]
    fn receipts_beyond_the_spool_hash_like_their_whole_encoding() {
        let value = large_receipt(&"9c".repeat(5_000));
        let whole = encoded(&value);
        let expected = iroha_sccp::v1::hashes::keccak256(&[b"prefix", &whole]);
        // The logs take 24, 5,161, 58 and 58 bytes. The last two spools hold each
        // of them and overflow only on their total.
        for spool in [0, 10, 200, 5_160, 5_161, 5_300] {
            for maximum in [1, 3, 8192] {
                assert_eq!(
                    hash_twice(&value, &value, spool, maximum),
                    Some(expected),
                    "spool {spool}, chunks of {maximum}"
                );
            }
        }
        let kept = decode(&envelope(&value), 8192, 5_301).unwrap();
        assert_eq!(bytes(kept), whole);
    }

    #[test]
    fn a_receipt_that_changes_between_the_two_reads_is_refused() {
        let first = large_receipt(&"9c".repeat(5_000));
        for second in [
            // Another length, before and after the large payload was announced.
            large_receipt(&"9c".repeat(4_999)),
            large_receipt(&"9c".repeat(5_001)),
            // Equal lengths with another log header, order, status or gas.
            first.replacen(&"66".repeat(32), &"67".repeat(32), 1),
            first.replace(r#""status":"0x1""#, r#""status":"0x0""#),
            first.replace(
                r#""cumulativeGasUsed":"0x5208""#,
                r#""cumulativeGasUsed":"0x5209""#,
            ),
            // Logs missing, extra or malformed.
            receipt("0x05"),
            first.replace(
                r#""logs":["#,
                &format!(
                    r#""logs":[{{"address":"0x{}","topics":[],"data":"0x"}},"#,
                    "11".repeat(20)
                ),
            ),
            first.replace("9c9c", "9cz9"),
        ] {
            assert_eq!(hash_twice(&first, &second, 200, 8192), None);
        }
        // Equal lengths with other payload bytes hash to another leaf, which
        // the receipts root refuses.
        let changed = large_receipt(&format!("{}9d", "9c".repeat(4_999)));
        let hashes = [&first, &changed].map(|second| hash_twice(&first, second, 200, 8192));
        assert!(hashes[1].is_some() && hashes[0] != hashes[1]);
        // The transaction can also vanish.
        assert_eq!(hash_twice(&first, "null", 200, 8192), None);
    }

    #[test]
    fn block_receipts_arrive_one_by_one_and_keep_those_before_a_break() {
        let receipts = [receipt("0x01"), receipt("0x02"), receipt("0x03")];
        let valid = envelope(&format!("[{}]", receipts.join(",")));
        let read = |wire: &str, maximum| {
            let mut values = Vec::new();
            let mut input = Chunk {
                bytes: wire.as_bytes(),
                maximum,
            };
            let end = visit_block_receipts(&mut input, 7, "test", 4096, |leaf| {
                values.push(bytes(leaf));
                Ok(())
            });
            (values, end)
        };
        for maximum in [1, 5, 8192] {
            let (values, end) = read(&valid, maximum);
            assert!(end.unwrap());
            assert_eq!(values, receipts.each_ref().map(|receipt| encoded(receipt)));
        }
        let cut = valid.rfind(r#"{"status""#).unwrap();
        let (values, end) = read(&valid[..cut + 40], 8192);
        assert_eq!(values.len(), 2);
        assert!(matches!(end, Err(RpcError::NotJson { .. })));
        let (values, end) = read(&envelope("null"), 8192);
        assert!(values.is_empty() && !end.unwrap());
        for broken in [envelope("{}"), envelope(&receipts[0]), envelope("[null]")] {
            assert!(read(&broken, 8192).1.is_err());
        }
    }

    #[test]
    fn raw_transaction_batches_skip_errors_and_refuse_malformed_answers() {
        let answer = |id: u64, body: &str| format!(r#"{{"jsonrpc":"2.0",{body},"id":{id}}}"#);
        let read = |wire: &str| {
            let mut seen = Vec::new();
            let end = visit_raw_transactions(&mut wire.as_bytes(), "test", 4, |raw| {
                seen.push(raw);
                Ok(())
            });
            (seen, end)
        };
        // Any order, with a refused, an unknown and an unanswered call.
        let wire = format!(
            "[{},{},{},{}] ",
            answer(9, r#""result":"0x02c0""#),
            answer(
                3,
                r#""error":{"code":-32000,"message":"limit","data":[1,{"a":null}]}"#
            ),
            answer(4, r#""result":null"#),
            answer(7, r#""result":"0x01020304""#),
        );
        let (seen, end) = read(&wire);
        end.unwrap();
        assert_eq!(seen, [vec![2, 0xc0], vec![1, 2, 3, 4]]);
        assert!(read("[]").1.is_ok());
        for broken in [
            "{}".to_owned(),
            wire[..wire.len() - 2].to_owned(),
            format!("{wire}null"),
            format!("[{}]", answer(1, r#""result":"0x""#)),
            format!("[{}]", answer(1, r#""result":"0x0102030405""#)),
            format!("[{}]", answer(1, r#""result":"0x01","result":"0x01""#)),
        ] {
            assert!(read(&broken).1.is_err(), "{broken}");
        }
    }

    #[test]
    fn malformed_streams_and_selected_proof_limits_refuse_without_suffix_acceptance() {
        let value = receipt("0x010203");
        let valid = format!(r#"{{"result":{value},"id":7,"jsonrpc":"2.0"}}"#);
        for wire in [
            format!("{valid}null"),
            valid.replace("\"id\":7", "\"id\":8"),
            valid.replace("0x010203", "0x0"),
            valid.replace("0x010203", r"0x\uD800"),
            valid.replace("\"status\":\"0x1\"", "\"status\":\"0x2\""),
            valid.replace("\"id\":7", "\"id\":7,\"id\":7"),
            valid[..valid.len() - 1].to_owned(),
        ] {
            assert!(decode(&wire, 8192, 4096).is_err());
        }
        let error = r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32601,"message":"missing"}}"#;
        assert!(matches!(
            decode(error, 8192, 4096),
            Err(RpcError::JsonRpc { code: -32601, .. })
        ));
    }
    #[test]
    fn raw_transaction_stream_preserves_bytes_across_chunks_and_escapes() {
        for text in ["0x00", "0x7f", "0x80", "0x02c0", r"0\u007830324330"] {
            let raw: String = norito::json::from_str(&format!("\"{text}\"")).unwrap();
            let expected = crate::evm::parse_data(&raw).unwrap();
            let wire = format!(r#"{{"result":"{text}","id":7,"jsonrpc":"2.0"}}"#);
            for maximum in [1, 2, 3, 7, 8192] {
                let actual = decode_raw_transaction(
                    &mut Chunk {
                        bytes: wire.as_bytes(),
                        maximum,
                    },
                    7,
                    "test",
                    expected.len(),
                )
                .unwrap();
                assert_eq!(actual, Some(expected.clone()));
            }
        }
        let wire = br#"{"result":null,"id":7,"jsonrpc":"2.0"}"#;
        assert_eq!(
            decode_raw_transaction(&mut wire.as_slice(), 7, "test", 0).unwrap(),
            None
        );
    }

    #[test]
    fn raw_transaction_stream_rejects_envelope_hex_and_budget_substitutions() {
        let valid = r#"{"result":"0x02c0","id":7,"jsonrpc":"2.0"}"#;
        for wire in [
            format!("{valid}null"),
            valid.replace("\"id\":7", "\"id\":8"),
            valid.replace("\"id\":7", "\"id\":7,\"id\":7"),
            valid.replace("0x02c0", "0x0"),
            valid.replace("0x02c0", "0x"),
            valid.replace("0x02c0", "0xz0"),
            valid.replace("0x02c0", r"0x\uD800"),
            valid.replace("\"0x02c0\"", "{}"),
            valid.replace("\"result\":", "\"missing\":"),
            valid.replace("\"result\":", "\"result\":null,\"result\":"),
            valid[..valid.len() - 1].to_owned(),
        ] {
            assert!(
                decode_raw_transaction(&mut wire.as_bytes(), 7, "test", 4096).is_err(),
                "{wire}"
            );
        }
        assert!(decode_raw_transaction(&mut valid.as_bytes(), 7, "test", 1).is_err());
        let error = r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32601,"message":"missing"}}"#;
        assert!(matches!(
            decode_raw_transaction(&mut error.as_bytes(), 7, "test", 4096),
            Err(RpcError::JsonRpc { code: -32601, .. })
        ));
    }
}
