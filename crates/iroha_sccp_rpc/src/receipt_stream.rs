//! Incremental EVM receipt and raw transaction decoding with one byte spool and bounded metadata.

use crate::{
    RpcError,
    evm::{EvmLog, parse_data_array, parse_quantity_u64},
    http::{READ_CHUNK_BYTES, decode_json_rpc_response, invalid_response, optional},
    receipt_trie::bytes_prefix,
};
use iroha_sccp::ethereum_source::{rlp_encode_bytes, rlp_encode_u64};
use norito::json::{Map, Value};
use sha2::{Digest as _, Sha256};

use std::io::{BufRead as _, BufReader, Read as _};

pub(crate) mod typed;

/// Consensus receipt bytes plus the original source locator used for RPC consistency checks.
pub struct Receipt {
    pub bytes: Vec<u8>,
    pub transaction_hash: [u8; 32],
    pub transaction_index: u64,
    pub block_hash: [u8; 32],
    pub block_number: u64,
    pub cumulative_gas: u64,
    pub gas_used: u64,
}

/// Receipt identity and gas accounting to bind a streamed log page to its block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReceiptPosition {
    pub transaction_hash: [u8; 32],
    pub transaction_index: u64,
    pub block_hash: [u8; 32],
    pub block_number: u64,
    pub cumulative_gas: u64,
    pub gas_used: u64,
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
        self.hex_chunks(|chunk| append(&mut out, chunk, limit))?;
        Ok(out)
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
            if length <= limit as u64 {
                return append(&mut bytes, chunk, limit);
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

fn append(out: &mut Vec<u8>, bytes: &[u8], limit: usize) -> Result<(), RpcError> {
    if out
        .len()
        .checked_add(bytes.len())
        .is_none_or(|len| len > limit)
    {
        return Err(invalid_response(
            "canonical receipt exceeds its caller byte budget",
        ));
    }
    if out.capacity() - out.len() < bytes.len() {
        let needed = out.len() + bytes.len();
        let capacity = out.capacity().saturating_mul(2).max(needed).min(limit);
        out.try_reserve_exact(capacity - out.len())
            .map_err(|_| invalid_response("receipt allocation unavailable"))?;
    }
    out.extend_from_slice(bytes);
    Ok(())
}
// JSON object order is arbitrary. Stream data straight into the spool,
// then insert the small RLP header once the other fields and lengths are known.
// Only the current tail moves, never the preceding logs.
fn prepend(out: &mut Vec<u8>, start: usize, prefix: &[u8], limit: usize) -> Result<(), RpcError> {
    let old = out.len();
    append(out, prefix, limit)?;
    out.copy_within(start..old, start + prefix.len());
    out[start..start + prefix.len()].copy_from_slice(prefix);
    Ok(())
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

fn logs(json: &mut Json<'_>, limit: usize) -> Result<Vec<u8>, RpcError> {
    json.expect(b'[')?;
    let mut first = true;
    let mut out = Vec::new();
    while json.end_or_next(&mut first, b']')? {
        json.expect(b'{')?;
        let mut field = true;
        let mut address = None;
        let mut topics = None;
        let start = out.len();
        let mut has_data = false;
        let mut seen = std::collections::BTreeSet::new();
        while let Some(key) = json.member(&mut field)? {
            if !seen.insert(key.clone()) {
                return Err(invalid_response("receipt log repeats a field"));
            }
            if seen.len() > 64 {
                return Err(json.complexity("receipt log field count exceeds bound"));
            }
            match key.as_str() {
                "address" => {
                    let bytes = json.hex(20)?;
                    if bytes.len() != 20 {
                        return Err(invalid_response("invalid log address"));
                    }
                    address = Some(rlp_encode_bytes(&bytes));
                }
                "topics" => {
                    json.expect(b'[')?;
                    let mut first = true;
                    let mut bytes = Vec::new();
                    let mut count = 0;
                    while json.end_or_next(&mut first, b']')? {
                        count += 1;
                        if count > 4 {
                            return Err(invalid_response("receipt log has more than four topics"));
                        }
                        let topic = json.hex(32)?;
                        if topic.len() != 32 {
                            return Err(invalid_response("invalid log topic"));
                        }
                        append(&mut bytes, &rlp_encode_bytes(&topic), limit)?;
                    }
                    let prefix = bytes_prefix(bytes.len(), true);
                    prepend(&mut bytes, 0, &prefix, limit)?;
                    topics = Some(bytes);
                }
                "data" => {
                    has_data = true;
                    json.hex_chunks(|chunk| append(&mut out, chunk, limit))?;
                }
                _ => {
                    json.skip(0)?;
                }
            }
        }
        if !has_data {
            return Err(invalid_response("missing log data"));
        }
        let mut fields = address.ok_or_else(|| invalid_response("missing log address"))?;
        append(
            &mut fields,
            &topics.ok_or_else(|| invalid_response("missing log topics"))?,
            limit,
        )?;
        let length = out.len() - start;
        if length != 1 || out[start] >= 128 {
            append(&mut fields, &bytes_prefix(length, false), limit)?;
        }
        let mut prefix = bytes_prefix(fields.len() + length, true);
        append(&mut prefix, &fields, limit)?;
        prepend(&mut out, start, &prefix, limit)?;
    }
    let prefix = bytes_prefix(out.len(), true);
    prepend(&mut out, 0, &prefix, limit)?;
    Ok(out)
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

fn receipt(json: &mut Json<'_>, limit: usize) -> Result<Receipt, RpcError> {
    let (fields, mut bytes) = receipt_fields(json, |json| logs(json, limit))?;
    let position = receipt_position(&fields)?;
    let bloom = receipt_bloom(&fields)?;
    let mut header = rlp_encode_u64(u64::from(position.status));
    append(&mut header, &rlp_encode_u64(position.cumulative_gas), limit)?;
    append(&mut header, &rlp_encode_bytes(&bloom), limit)?;
    let kind = receipt_type(&fields)?;
    let mut prefix = Vec::new();
    if kind > 0 {
        prefix.push(kind);
    }
    append(
        &mut prefix,
        &bytes_prefix(header.len() + bytes.len(), true),
        limit,
    )?;
    append(&mut prefix, &header, limit)?;
    prepend(&mut bytes, 0, &prefix, limit)?;
    Ok(Receipt {
        bytes,
        transaction_hash: position.transaction_hash,
        transaction_index: position.transaction_index,
        block_hash: position.block_hash,
        block_number: position.block_number,
        cumulative_gas: position.cumulative_gas,
        gas_used: position.gas_used,
    })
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

enum LogMode {
    // An unrelated event can exceed this bound. Bind its whole payload.
    Filter(usize),
    // A typed response needs the actual bytes, so stop as soon as it cannot fit.
    Full(usize),
}

fn read_log(json: &mut Json<'_>, mode: LogMode) -> Result<StreamedLog, RpcError> {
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
            "address" => {
                address = Some(
                    json.hex(20)?
                        .try_into()
                        .map_err(|_| invalid_response("invalid log address"))?,
                );
            }
            "topics" => {
                json.expect(b'[')?;
                let mut first = true;
                let mut values = Vec::new();
                while json.end_or_next(&mut first, b']')? {
                    if values.len() == 4 {
                        return Err(invalid_response("receipt log has more than four topics"));
                    }
                    values.push(hash(&json.scalar()?)?);
                }
                topics = Some(values);
            }
            "data" => {
                data = Some(match mode {
                    LogMode::Filter(limit) => json.log_data(limit)?,
                    LogMode::Full(limit) => LogData::Bytes(json.hex(limit)?),
                });
            }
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

/// Visit logs in receipt order, retaining at most limit bytes of each payload.
/// The caller must stage every effect until the entire envelope succeeds and
/// the receipt position matches the selected block and transaction.
pub(crate) fn visit_logs(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    limit: usize,
    mut visit: impl FnMut(StreamedLog) -> Result<(), RpcError>,
) -> Result<ReceiptPosition, RpcError> {
    decode_result(input, id, endpoint, |json| {
        let (fields, empty) = receipt_fields(json, |json| {
            json.expect(b'[')?;
            let mut first = true;
            while json.end_or_next(&mut first, b']')? {
                visit(read_log(json, LogMode::Filter(limit))?)?;
            }
            Ok(first)
        })?;
        let position = receipt_position(&fields)?;
        receipt_bloom(&fields)?;
        receipt_type(&fields)?;
        if position.status == 0 && !empty {
            return Err(invalid_response("failed transaction contains logs"));
        }
        Ok(position)
    })
}

/// Decode one exact JSON-RPC result without materializing the receipt's JSON tree.
pub fn decode(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    limit: usize,
) -> Result<Receipt, RpcError> {
    decode_result(input, id, endpoint, |json| receipt(json, limit))
}

/// Decode raw signed transaction bytes incrementally, without constructing a JSON string copy.
pub fn decode_raw_transaction(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    limit: usize,
) -> Result<Option<Vec<u8>>, RpcError> {
    decode_result(input, id, endpoint, |json| {
        json.ws()?;
        if json.peek()? == Some(b'n') && json.scalar()?.is_null() {
            return Ok(None);
        }
        let raw = json.hex(limit)?;
        if raw.is_empty() {
            return Err(invalid_response("raw transaction is empty"));
        }
        Ok(Some(raw))
    })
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
    json.ws()?;
    if json.peek()?.is_some() {
        return Err(json.syntax("trailing EVM response bytes"));
    }
    decode_json_rpc_response(Value::Object(envelope), Some(id), endpoint)?;
    output.ok_or_else(|| invalid_response("EVM result is absent"))
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let expected =
            crate::evm::parse_receipt(&norito::json::from_str(&receipt).unwrap()).unwrap();
        let wire = format!(r#"{{"result":{receipt},"id":7,"jsonrpc":"2.0"}}"#);
        for maximum in [1, 3, 8192] {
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
                    assert_eq!(log.into_log()?, expected.logs[seen]);
                    seen += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(seen, 1);
            assert_eq!(
                position,
                ReceiptPosition {
                    transaction_hash: expected.transaction_hash,
                    transaction_index: expected.transaction_index,
                    block_hash: expected.block_hash,
                    block_number: expected.block_number,
                    cumulative_gas: expected.cumulative_gas_used,
                    gas_used: expected.gas_used,
                    status: 1,
                }
            );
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
        let parse = |wire: &str| decode(&mut wire.as_bytes(), 7, "test", 4096);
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
                .status,
            0
        );
    }

    #[test]
    fn every_chunk_boundary_preserves_canonical_receipt_rlp_and_json_escapes() {
        for data in ["0x", "0x00", "0x7f", "0x80", "0x010203", r"0\u00783031"] {
            let value = receipt(data);
            let expected =
                crate::evm::parse_receipt(&norito::json::from_str::<Value>(&value).unwrap())
                    .unwrap();
            let wire = format!(r#"{{"result":{value},"id":7,"jsonrpc":"2.0"}}"#);
            for maximum in [1, 2, 3, 7, 8192] {
                let actual = decode(
                    &mut Chunk {
                        bytes: wire.as_bytes(),
                        maximum,
                    },
                    7,
                    "test",
                    4096,
                )
                .unwrap();
                assert_eq!(
                    actual.bytes,
                    crate::builders::ethereum::receipt_rlp(&expected)
                );
                assert_eq!(actual.transaction_hash, expected.transaction_hash);
                assert_eq!(actual.block_hash, expected.block_hash);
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
            let expected = crate::builders::ethereum::receipt_rlp(
                &crate::evm::parse_receipt(&norito::json::from_str::<Value>(&value).unwrap())
                    .unwrap(),
            );
            let wire = format!(r#"{{"result":{value},"id":7,"jsonrpc":"2.0"}}"#);
            // Single bytes take only the per-character path; larger reads cross the bulk path
            // at odd and even buffer boundaries.
            for maximum in [1, 3, 8192, 8193] {
                let decode_with = |budget| {
                    decode(
                        &mut Chunk {
                            bytes: wire.as_bytes(),
                            maximum,
                        },
                        7,
                        "test",
                        budget,
                    )
                };
                assert_eq!(
                    decode_with(expected.len()).unwrap().bytes,
                    expected,
                    "{maximum}"
                );
                assert!(decode_with(expected.len() - 1).is_err(), "{maximum}");
            }
        }
        for data in [
            format!("0x{}0", "ab".repeat(5_000)),
            format!("0x{}g0", "ab".repeat(5_000)),
        ] {
            let wire = format!(r#"{{"result":{},"id":7,"jsonrpc":"2.0"}}"#, receipt(&data));
            for maximum in [1, 8192] {
                assert!(
                    decode(
                        &mut Chunk {
                            bytes: wire.as_bytes(),
                            maximum,
                        },
                        7,
                        "test",
                        1 << 20,
                    )
                    .is_err()
                );
            }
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
            assert!(decode(&mut wire.as_bytes(), 7, "test", 4096).is_err());
        }
        assert!(decode(&mut valid.as_bytes(), 7, "test", 300).is_err());
        let error = r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32601,"message":"missing"}}"#;
        assert!(matches!(
            decode(&mut error.as_bytes(), 7, "test", 4096),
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
