//! Incremental EVM receipt and raw transaction decoding with one byte spool and bounded metadata.

use crate::{
    RpcError,
    evm::{EvmLog, parse_data_array, parse_quantity_u64},
    http::{decode_json_rpc_response, invalid_response, optional},
};
use iroha_sccp::ethereum_source::{rlp_encode_bytes, rlp_encode_u64};
use norito::json::{Map, Value};
use std::io::{BufRead as _, BufReader, Read as _};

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
    input: BufReader<&'a mut dyn std::io::Read>,
    look: Option<u8>,
    metadata_values: usize,
}
impl<'a> Json<'a> {
    fn new(input: &'a mut dyn std::io::Read) -> Self {
        Self {
            input: BufReader::with_capacity(8192, input),
            look: None,
            metadata_values: 0,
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
            .ok_or_else(|| invalid_response("truncated receipt JSON"))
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
        if self.need()? != expected {
            return Err(invalid_response("invalid receipt JSON delimiter"));
        }
        Ok(())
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
                return Err(invalid_response("trailing receipt JSON comma"));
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
            out = (out << 4) | u16::from(Self::hex_digit(self.need()?)?);
        }
        Ok(out)
    }
    fn character(&mut self) -> Result<Option<char>, RpcError> {
        let byte = self.need()?;
        if byte == b'"' {
            return Ok(None);
        }
        if byte < 32 {
            return Err(invalid_response("control byte in receipt string"));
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
                            return Err(invalid_response("missing receipt Unicode surrogate"));
                        }
                        let second = self.unicode()?;
                        if !(0xdc00..=0xdfff).contains(&second) {
                            return Err(invalid_response("invalid receipt Unicode surrogate"));
                        }
                        0x10000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00)
                    } else {
                        u32::from(first)
                    };
                    char::from_u32(point)
                        .ok_or_else(|| invalid_response("invalid receipt Unicode scalar"))?
                }
                _ => return Err(invalid_response("invalid receipt JSON escape")),
            }));
        }
        if byte < 128 {
            return Ok(Some(char::from(byte)));
        }
        let length = match byte {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(invalid_response("invalid receipt UTF-8")),
        };
        let mut bytes = [0; 4];
        bytes[0] = byte;
        for cell in &mut bytes[1..length] {
            *cell = self.need()?;
        }
        let text = std::str::from_utf8(&bytes[..length])
            .map_err(|_| invalid_response("invalid receipt UTF-8"))?;
        Ok(text.chars().next())
    }
    fn text(&mut self, limit: usize) -> Result<String, RpcError> {
        self.expect(b'"')?;
        let mut out = String::new();
        while let Some(ch) = self.character()? {
            if out.len().saturating_add(ch.len_utf8()) > limit {
                return Err(invalid_response(
                    "receipt metadata string exceeds its bound",
                ));
            }
            out.push(ch);
        }
        Ok(out)
    }
    /// Decode the plain hexadecimal digit pairs at the front of the read buffer in bulk.
    ///
    /// Only pairs of ASCII hex digits are taken here. An escape, the closing quote, an odd
    /// digit or any other byte stays for the per-character path of [`Self::hex`], so every
    /// check runs in the same order with the same outcome. Without this, a multi-mebibyte
    /// receipt costs one buffered read call per character.
    fn hex_pairs(&mut self, out: &mut Vec<u8>, limit: usize) -> Result<(), RpcError> {
        loop {
            let buffer = self
                .input
                .fill_buf()
                .map_err(|_| invalid_response("receipt stream read failed"))?;
            let (pairs, _) = buffer.as_chunks::<2>();
            let plain = pairs
                .iter()
                .take_while(|[high, low]| high.is_ascii_hexdigit() && low.is_ascii_hexdigit())
                .count();
            if plain == 0 {
                return Ok(());
            }
            let taken = plain.min(limit.saturating_sub(out.len()));
            if taken == 0 {
                return Err(invalid_response(
                    "canonical receipt exceeds its caller byte budget",
                ));
            }
            out.try_reserve(taken)
                .map_err(|_| invalid_response("receipt allocation unavailable"))?;
            for &[high, low] in &pairs[..taken] {
                out.push((Self::hex_digit(high)? << 4) | Self::hex_digit(low)?);
            }
            self.input.consume(2 * taken);
        }
    }
    fn hex(&mut self, limit: usize) -> Result<Vec<u8>, RpcError> {
        self.expect(b'"')?;
        if self.character()? != Some('0') || self.character()? != Some('x') {
            return Err(invalid_response("receipt hex lacks prefix"));
        }
        let mut out = Vec::new();
        loop {
            if self.look.is_none() {
                self.hex_pairs(&mut out, limit)?;
            }
            let Some(first) = self.character()? else {
                break;
            };
            let second = self
                .character()?
                .ok_or_else(|| invalid_response("odd receipt hex length"))?;
            if !first.is_ascii() || !second.is_ascii() {
                return Err(invalid_response("non-ASCII receipt hex"));
            }
            if out.len() == limit {
                return Err(invalid_response(
                    "canonical receipt exceeds its caller byte budget",
                ));
            }
            out.try_reserve(1)
                .map_err(|_| invalid_response("receipt allocation unavailable"))?;
            out.push((Self::hex_digit(first as u8)? << 4) | Self::hex_digit(second as u8)?);
        }
        Ok(out)
    }
    fn scalar(&mut self) -> Result<Value, RpcError> {
        self.ws()?;
        if self.peek()? == Some(b'"') {
            return self.text(4096).map(Value::from);
        }
        let mut token = Vec::new();
        while self
            .peek()?
            .is_some_and(|byte| !matches!(byte, b',' | b']' | b'}' | b' ' | b'\n' | b'\r' | b'\t'))
        {
            if token.len() == 128 {
                return Err(invalid_response("receipt scalar exceeds bound"));
            }
            token.push(self.need()?);
        }
        norito::json::from_slice(&token)
            .map_err(|_| invalid_response("invalid receipt JSON scalar"))
    }
    fn skip(&mut self, depth: usize) -> Result<(), RpcError> {
        if depth > 32 {
            return Err(invalid_response("receipt JSON nesting exceeds bound"));
        }
        self.ws()?;
        match self.peek()? {
            Some(b'"') => {
                self.expect(b'"')?;
                while self.character()?.is_some() {}
            }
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
            return Err(invalid_response("receipt envelope metadata exceeds bound"));
        }
        if depth > 32 {
            return Err(invalid_response("receipt JSON nesting exceeds bound"));
        }
        self.ws()?;
        match self.peek()? {
            Some(b'{') => {
                self.expect(b'{')?;
                let mut first = true;
                let mut map = Map::new();
                while let Some(key) = self.member(&mut first)? {
                    if map.len() == 64 || map.contains_key(&key) {
                        return Err(invalid_response(
                            "receipt metadata object exceeds bound or repeats a key",
                        ));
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
                        return Err(invalid_response("receipt metadata array exceeds bound"));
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
    out.try_reserve(bytes.len())
        .map_err(|_| invalid_response("receipt allocation unavailable"))?;
    out.extend_from_slice(bytes);
    Ok(())
}
fn wrap(mut payload: Vec<u8>, list: bool, limit: usize) -> Result<Vec<u8>, RpcError> {
    if !list && payload.len() == 1 && payload[0] < 128 {
        return Ok(payload);
    }
    let mut prefix = [0; 9];
    let length = payload.len();
    let count = if length < 56 {
        prefix[0] = if list { 0xc0 } else { 0x80 }
            + u8::try_from(length)
                .map_err(|_| invalid_response("short RLP receipt length exceeds one byte"))?;
        1
    } else {
        let bytes = length.to_be_bytes();
        let start = bytes
            .iter()
            .position(|byte| *byte != 0)
            .unwrap_or(bytes.len() - 1);
        let n = bytes.len() - start;
        prefix[0] = if list { 0xf7 } else { 0xb7 }
            + u8::try_from(n)
                .map_err(|_| invalid_response("RLP receipt length prefix exceeds one byte"))?;
        prefix[1..=n].copy_from_slice(&bytes[start..]);
        n + 1
    };
    let old = payload.len();
    append(&mut payload, &prefix[..count], limit)?;
    payload.copy_within(0..old, count);
    payload[..count].copy_from_slice(&prefix[..count]);
    Ok(payload)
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
        let mut data = None;
        let mut seen = std::collections::BTreeSet::new();
        while let Some(key) = json.member(&mut field)? {
            if !seen.insert(key.clone()) || seen.len() > 64 {
                return Err(invalid_response(
                    "receipt log repeats a field or exceeds bound",
                ));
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
                    topics = Some(wrap(bytes, true, limit)?);
                }
                "data" => {
                    data = Some(wrap(
                        json.hex(limit.saturating_sub(out.len()))?,
                        false,
                        limit,
                    )?)
                }
                _ => {
                    json.skip(0)?;
                }
            }
        }
        let mut item = address.ok_or_else(|| invalid_response("missing log address"))?;
        append(
            &mut item,
            &topics.ok_or_else(|| invalid_response("missing log topics"))?,
            limit,
        )?;
        append(
            &mut item,
            &data.ok_or_else(|| invalid_response("missing log data"))?,
            limit,
        )?;
        append(&mut out, &wrap(item, true, limit)?, limit)?;
    }
    wrap(out, true, limit)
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
        if fields.contains_key(&key) || fields.len() > 64 {
            return Err(invalid_response("receipt repeats a field or exceeds bound"));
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
    let (fields, encoded_logs) = receipt_fields(json, |json| logs(json, limit))?;
    let position = receipt_position(&fields)?;
    let bloom = receipt_bloom(&fields)?;
    let mut bytes = rlp_encode_u64(u64::from(position.status));
    append(&mut bytes, &rlp_encode_u64(position.cumulative_gas), limit)?;
    append(&mut bytes, &rlp_encode_bytes(&bloom), limit)?;
    append(&mut bytes, &encoded_logs, limit)?;
    bytes = wrap(bytes, true, limit)?;
    let kind = receipt_type(&fields)?;
    if kind > 0 {
        let old = bytes.len();
        append(&mut bytes, &[0], limit)?;
        bytes.copy_within(0..old, 1);
        bytes[0] = kind;
    }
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

fn discovery_log(json: &mut Json<'_>, limit: usize) -> Result<EvmLog, RpcError> {
    json.expect(b'{')?;
    let mut first = true;
    let mut fields = Map::new();
    let mut address = None;
    let mut topics = None;
    let mut data = None;
    while let Some(key) = json.member(&mut first)? {
        if fields.len() == 64 || fields.contains_key(&key) {
            return Err(invalid_response(
                "receipt log repeats a field or exceeds bound",
            ));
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
            "data" => data = Some(json.hex(limit)?),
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
    Ok(EvmLog {
        address: address.ok_or_else(|| invalid_response("missing log address"))?,
        topics: topics.ok_or_else(|| invalid_response("missing log topics"))?,
        data: data.ok_or_else(|| invalid_response("missing log data"))?,
        log_index: optional(&fields, "logIndex").map(word).transpose()?,
        transaction_index: optional(&fields, "transactionIndex")
            .map(word)
            .transpose()?,
        transaction_hash: optional(&fields, "transactionHash").map(hash).transpose()?,
        block_hash: optional(&fields, "blockHash").map(hash).transpose()?,
        block_number: optional(&fields, "blockNumber").map(word).transpose()?,
        removed,
    })
}

/// Visit logs in receipt order under the original transport byte ceiling.
/// The caller must stage every effect until the entire envelope succeeds and
/// the receipt position matches the selected block and transaction.
pub(crate) fn visit_logs(
    input: &mut dyn std::io::Read,
    id: u64,
    endpoint: &str,
    limit: usize,
    mut visit: impl FnMut(EvmLog) -> Result<(), RpcError>,
) -> Result<ReceiptPosition, RpcError> {
    decode_result(input, id, endpoint, |json| {
        let (fields, empty) = receipt_fields(json, |json| {
            json.expect(b'[')?;
            let mut first = true;
            while json.end_or_next(&mut first, b']')? {
                visit(discovery_log(json, limit)?)?;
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
    let mut json = Json::new(input);
    json.expect(b'{')?;
    let mut first = true;
    let mut envelope = Map::new();
    let mut output = None;
    while let Some(key) = json.member(&mut first)? {
        if envelope.contains_key(&key) || envelope.len() > 16 {
            return Err(invalid_response("invalid EVM response envelope"));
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
        return Err(invalid_response("trailing EVM response bytes"));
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
                    assert_eq!(log, expected.logs[seen]);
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
        assert!(visit_logs(&mut wire.as_bytes(), 7, "test", 8_192, |_| unreachable!()).is_err());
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
                assert_eq!(decode_with(1 << 20).unwrap().bytes, expected, "{maximum}");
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
