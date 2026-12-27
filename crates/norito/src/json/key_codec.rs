//! Canonical string-key codecs for persisted typed maps.
//!
//! The serialization owner supplies the key contract independently of any map engine.

use crate::json::{self, BoundedJsonError, JsonObjectKey, JsonWriteSink};

/// Helper trait for converting storage keys to and from their JSON string representation.
pub trait JsonKeyCodec: Sized {
    /// Write the canonical JSON string representation of this key to `out`.
    fn encode_json_key(&self, out: &mut String);
    /// Write this same canonical quoted key through a checked sink.
    ///
    /// Unmigrated key codecs refuse before formatting or allocating any scratch.
    fn encode_json_key_to(&self, _out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        Err(BoundedJsonError::Unsupported)
    }
    /// Parse a key from a JSON string representation.
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error>;
}
impl JsonKeyCodec for String {
    fn encode_json_key(&self, out: &mut String) {
        json::write_json_string(self, out);
    }
    fn encode_json_key_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        json::write_json_string_to(self, out)
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        Ok(encoded.to_owned())
    }
}
impl JsonKeyCodec for u64 {
    fn encode_json_key(&self, out: &mut String) {
        json::write_with_unbounded_sink(out, |sink| self.encode_json_key_to(sink));
    }
    fn encode_json_key_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        json::write_json_object_key_to(self, out)
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        encoded
            .parse::<u64>()
            .map_err(|err| json::Error::Message(format!("invalid map key `{encoded}`: {err}")))
    }
}
impl<const N: usize> JsonKeyCodec for [u8; N] {
    fn encode_json_key(&self, out: &mut String) {
        json::FastJsonWrite::write_json(self, out);
    }
    fn encode_json_key_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        json::write_upper_hex_json_string_to(self, out)
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        json::decode_hex_array(encoded).map_err(|error| {
            json::Error::Message(match error {
                json::HexError::Length => {
                    format!("expected {} hex digits, got {}", N * 2, encoded.len())
                }
                json::HexError::Digit { byte, .. } => {
                    format!("invalid hex digit `{}`", char::from(byte))
                }
            })
        })
    }
}
// Persisted tuples have a text prefix followed by zero or more unsigned numbers.
// The coordinate form nests a complete quoted key in its first field.
const SEPARATOR: &str = "\u{1f}";

fn write_tuple_key(
    out: &mut dyn JsonWriteSink,
    fields: &[&str],
    numbers: &[u64],
) -> Result<(), BoundedJsonError> {
    out.push('"')?;
    for (index, field) in fields.iter().enumerate() {
        if index != 0 {
            out.write_string_content(SEPARATOR)?;
        }
        out.write_string_content(field)?;
    }
    finish_tuple_key(out, numbers)
}

fn finish_tuple_key(out: &mut dyn JsonWriteSink, numbers: &[u64]) -> Result<(), BoundedJsonError> {
    for number in numbers {
        out.write_string_content(SEPARATOR)?;
        number.visit_json_key_text_checked(|digits| out.push_str(digits))?;
    }
    out.push('"')
}

fn split_pair<'a>(text: &'a str, missing: &str) -> Result<(&'a str, &'a str), json::Error> {
    text.split_once(SEPARATOR)
        .ok_or_else(|| json::Error::Message(missing.into()))
}

fn split_triple<'a>(
    text: &'a str,
    missing: &str,
) -> Result<(&'a str, &'a str, &'a str), json::Error> {
    let (first, tail) = split_pair(text, missing)?;
    let (second, third) = split_pair(tail, missing)?;
    Ok((first, second, third))
}

impl<K: JsonKeyCodec> JsonKeyCodec for (K, u64, u64) {
    fn encode_json_key(&self, out: &mut String) {
        // K may only support ordinary output. Retain just its quoted key.
        let mut first = String::new();
        self.0.encode_json_key(&mut first);
        // Reserve the unescaped length plus two quotes and two separators.
        let digits = |n: u64| n.max(1).ilog10() as usize + 1;
        out.reserve(first.len() + 4 + digits(self.1) + digits(self.2));
        json::write_with_unbounded_sink(out, |sink| {
            write_tuple_key(sink, &[&first], &[self.1, self.2])
        });
    }
    fn encode_json_key_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        out.push('"')?;
        self.0.encode_json_key_to(&mut EscapedKeySink(out))?;
        finish_tuple_key(out, &[self.1, self.2])
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        let invalid =
            || json::Error::Message("expected a quoted key and two u64 coordinates".into());
        let (prefix, third) = encoded.rsplit_once(SEPARATOR).ok_or_else(invalid)?;
        let (first, second) = prefix.rsplit_once(SEPARATOR).ok_or_else(invalid)?;
        let first: String = json::from_str(first)?;
        Ok((
            K::decode_json_key(&first)?,
            u64::decode_json_key(second)?,
            u64::decode_json_key(third)?,
        ))
    }
}
impl JsonKeyCodec for (String, String) {
    fn encode_json_key(&self, out: &mut String) {
        json::write_with_unbounded_sink(out, |sink| self.encode_json_key_to(sink));
    }
    fn encode_json_key_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_tuple_key(out, &[&self.0, &self.1], &[])
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        let (left, right) = split_pair(
            encoded,
            "expected contract tuple key to contain unit separator",
        )?;
        Ok((left.to_owned(), right.to_owned()))
    }
}
impl JsonKeyCodec for (String, String, String) {
    fn encode_json_key(&self, out: &mut String) {
        json::write_with_unbounded_sink(out, |sink| self.encode_json_key_to(sink));
    }
    fn encode_json_key_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_tuple_key(out, &[&self.0, &self.1, &self.2], &[])
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        let (first, second, third) = split_triple(
            encoded,
            "expected triple tuple key to contain unit separator",
        )?;
        Ok((first.to_owned(), second.to_owned(), third.to_owned()))
    }
}
impl JsonKeyCodec for (String, u32) {
    fn encode_json_key(&self, out: &mut String) {
        json::write_with_unbounded_sink(out, |sink| self.encode_json_key_to(sink));
    }
    fn encode_json_key_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_tuple_key(out, &[&self.0], &[u64::from(self.1)])
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        let (left, right) = split_pair(
            encoded,
            "expected circuit tuple key to contain unit separator",
        )?;
        let version = right.parse::<u32>().map_err(|err| {
            json::Error::Message(format!("invalid circuit version `{right}`: {err}"))
        })?;
        Ok((left.to_owned(), version))
    }
}
impl JsonKeyCodec for (String, String, u16) {
    fn encode_json_key(&self, out: &mut String) {
        json::write_with_unbounded_sink(out, |sink| self.encode_json_key_to(sink));
    }
    fn encode_json_key_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
        write_tuple_key(out, &[&self.0, &self.1], &[u64::from(self.2)])
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        let (first, second, third) = split_triple(
            encoded,
            "expected inrou replica tuple key to contain unit separator",
        )?;
        let replica_slot = third.parse::<u16>().map_err(|err| {
            json::Error::Message(format!("invalid inrou replica slot `{third}`: {err}"))
        })?;
        Ok((first.to_owned(), second.to_owned(), replica_slot))
    }
}

// Escape each chunk as it arrives, including the nested key's own quotes.
struct EscapedKeySink<'a>(&'a mut dyn JsonWriteSink);
impl JsonWriteSink for EscapedKeySink<'_> {
    fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
        let mut encoded = [0; 4];
        self.0.write_string_content(value.encode_utf8(&mut encoded))
    }
    fn push_str(&mut self, value: &str) -> Result<(), BoundedJsonError> {
        self.0.write_string_content(value)
    }
}

/// Stream one typed JSON value as the contents of a quoted persisted-map key.
///
/// The value's checked serializer feeds the same escaping walker used by ordinary
/// JSON strings, without allocating an intermediate JSON representation.
///
/// # Errors
/// Returns the value serializer's or destination's original refusal.
#[doc(hidden)]
pub fn write_json_value_as_string_to<T: json::JsonSerialize + ?Sized>(
    value: &T,
    out: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    out.push('"')?;
    value.json_serialize_to(&mut EscapedKeySink(out))?;
    out.push('"')
}

#[cfg(test)]
mod tests;
