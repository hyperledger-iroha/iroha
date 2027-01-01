//! One decoder for borrowed strings, arena strings, raw token text and key hashes.
use super::{
    Arena, Error, HexError, KeyRef, Parser, StrRef, TapeWalker, check_json_string_length,
    exact_string, hex_digit, hex_error, key_hash::KeyHasher, pos_from_offset, preflight,
};

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Parser,
    Tape,
    Content,
}

/// Positions exclude both quotes and refer to the original document.
struct Body<'a> {
    input: &'a str,
    start: usize,
    end: usize,
    source: Source,
    // Only a quoted scan can certify that the body needs no decoding.
    known_plain: bool,
}

impl<'a> Body<'a> {
    fn content(input: &'a str, start: usize) -> Self {
        Self {
            input,
            start,
            end: input.len(),
            source: Source::Content,
            known_plain: false,
        }
    }

    // Locate the terminator before decoding. The parser and tape report
    // different errors for an escape with no closing quote.
    fn quoted(input: &'a str, start: usize, source: Source) -> Result<Self, Error> {
        let bytes = input.as_bytes();
        let mut end = start;
        let mut escaped = false;
        while end < bytes.len() {
            end += preflight::plain_string_prefix(&bytes[end..]);
            match bytes.get(end) {
                Some(b'"') => {
                    return Ok(Self {
                        input,
                        start,
                        end,
                        source,
                        known_plain: !escaped,
                    });
                }
                Some(b'\\') => {
                    escaped = true;
                    end += 2;
                }
                Some(_) => {
                    let (byte, line, col) = pos_from_offset(input, end);
                    return Err(Error::ControlInString { byte, line, col });
                }
                None => break,
            }
        }
        let (byte, line, col) = pos_from_offset(input, input.len());
        if escaped && source == Source::Parser {
            Err(Error::EofEscape { byte, line, col })
        } else {
            Err(Error::UnterminatedString { byte, line, col })
        }
    }

    // No escape expands its source byte count. Emit whole UTF-8 runs so
    // hashing, comparison and string storage can use the same walk.
    fn decode(&self, mut emit: impl FnMut(&str)) -> Result<usize, Error> {
        self.try_decode(|_, chunk| {
            emit(chunk);
            Ok(())
        })
    }

    fn try_decode<E: From<Error>>(
        &self,
        mut emit: impl FnMut(usize, &str) -> Result<(), E>,
    ) -> Result<usize, E> {
        let mut cursor = Parser::new_at(self.input, self.start);
        let mut length = 0;
        while cursor.i < self.end {
            let start = cursor.i;
            while cursor.i < self.end {
                match cursor.s[cursor.i] {
                    b'\\' => break,
                    0..=0x1f => {
                        let (byte, line, col) = cursor.pos_meta(cursor.i);
                        return Err(Error::ControlInString { byte, line, col }.into());
                    }
                    _ => cursor.i += 1,
                }
            }
            if start < cursor.i {
                emit(length, &self.input[start..cursor.i])?;
                length += cursor.i - start;
            }
            if cursor.i == self.end {
                break;
            }
            cursor.i += 1;
            // A tape string reports a short quad at the first digit.
            // A parser diagnoses the closing quote as invalid hex.
            if self.source == Source::Tape && cursor.peek() == Some(b'u') && self.end - cursor.i < 5
            {
                let (byte, line, col) = cursor.pos_meta(cursor.i + 1);
                return Err(Error::EofHex { byte, line, col }.into());
            }
            let ch = cursor.read_escape(Some(self.end))?;
            emit(length, ch.encode_utf8(&mut [0; 4]))?;
            length += ch.len_utf8();
        }
        Ok(length)
    }

    fn reference<'b>(
        &self,
        arena: &'b mut Arena,
        advance: impl FnOnce(usize),
    ) -> Result<StrRef<'a, 'b>, Error> {
        if self.known_plain {
            // Plain fields consume the token before length admission.
            advance(self.end + 1);
            let raw = &self.input[self.start..self.end];
            check_json_string_length(raw.len())?;
            return Ok(StrRef::Borrowed(raw));
        }
        let length = self.decode(|_| {})?;
        check_json_string_length(length)?;
        let start = arena.buf.len();
        arena
            .buf
            .try_reserve(length)
            .map_err(|_| Error::AllocationFailed)?;
        self.decode(|chunk| arena.buf.push_str(chunk))?;
        advance(self.end + 1);
        Ok(StrRef::Owned(&arena.buf[start..]))
    }

    fn hash(&self) -> Result<(u64, usize), Error> {
        let mut hash = KeyHasher::new();
        let length = self.decode(|chunk| {
            for byte in chunk.bytes() {
                hash.update(byte);
            }
        })?;
        Ok((hash.finish(), length))
    }
}

/// A validated token body and its exact decoded UTF-8 length.
pub(super) struct MeasuredString<'a> {
    raw: &'a str,
    length: usize,
}

/// Charge decoded UTF-8 bytes once, even when the input can be borrowed.
pub(super) fn admit_string(length: usize) -> Result<(), Error> {
    check_json_string_length(length)?;
    crate::core::reserve_decode_allocation(length).map_err(Error::from_decode_resource)
}

impl<'a> MeasuredString<'a> {
    fn is_plain(&self) -> bool {
        // Every JSON escape, including a surrogate pair, shortens the spelling.
        self.length == self.raw.len()
    }

    pub(super) fn into_string(self) -> Result<String, Error> {
        let bytes = self.write(exact_string::allocate, |bytes, _, chunk| {
            bytes.extend_from_slice(chunk);
            Ok(())
        })?;
        // SAFETY: the shared parser consumes UTF-8 input and validates every escape.
        Ok(unsafe { String::from_utf8_unchecked(bytes) })
    }

    /// Plain strings borrow the input and keep the same logical charge as escaped strings.
    pub(super) fn into_cow(self) -> Result<std::borrow::Cow<'a, str>, Error> {
        if self.is_plain() {
            admit_string(self.length)?;
            Ok(std::borrow::Cow::Borrowed(self.raw))
        } else {
            self.into_string().map(std::borrow::Cow::Owned)
        }
    }

    fn into_buffer<B: AsMut<[u8]>, E: From<Error>>(
        self,
        allocate: impl FnOnce(usize) -> Result<B, E>,
    ) -> Result<B, E> {
        self.write(
            |length| {
                let mut buffer = allocate(length)?;
                if buffer.as_mut().len() != length {
                    return Err(
                        Error::Message("JSON string destination length differs".into()).into(),
                    );
                }
                Ok(buffer)
            },
            |buffer: &mut B, start, chunk| {
                let end = start.checked_add(chunk.len()).ok_or_else(|| {
                    E::from(Error::Message(
                        "JSON string destination length overflow".into(),
                    ))
                })?;
                let destination = buffer.as_mut().get_mut(start..end).ok_or_else(|| {
                    E::from(Error::Message(
                        "JSON string destination length differs".into(),
                    ))
                })?;
                destination.copy_from_slice(chunk);
                Ok(())
            },
        )
    }

    pub(super) fn write<B, E: From<Error>>(
        self,
        allocate: impl FnOnce(usize) -> Result<B, E>,
        mut write: impl FnMut(&mut B, usize, &[u8]) -> Result<(), E>,
    ) -> Result<B, E> {
        let length = self.length;
        admit_string(length)?;
        let mut buffer = allocate(length)?;
        if self.is_plain() {
            write(&mut buffer, 0, self.raw.as_bytes())?;
        } else {
            self.visit_escaped(|offset, chunk| write(&mut buffer, offset, chunk))?;
        }
        Ok(buffer)
    }

    fn visit_escaped<E: From<Error>>(
        &self,
        mut visit: impl FnMut(usize, &[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        let body = Body::content(self.raw, 0);
        let written = body.try_decode(|offset, chunk| visit(offset, chunk.as_bytes()))?;
        if written != self.length {
            return Err(Error::Message("JSON string preflight length differs".into()).into());
        }
        Ok(())
    }
}

impl<'a> Parser<'a> {
    // Measure once for both keys and values. Plain text consumes its closing
    // quote before admission. An escaped token commits only on success.
    pub(super) fn read_string<T, E: From<Error>>(
        &mut self,
        decode: impl FnOnce(MeasuredString<'a>) -> Result<T, E>,
    ) -> Result<T, E> {
        self.expect(b'"')?;
        let mut check = *self;
        let length = check.skip_string_body(usize::MAX)?;
        let text = MeasuredString {
            raw: &self.input()[self.i..check.i - 1],
            length,
        };
        if text.is_plain() {
            self.i = check.i;
        }
        let result = decode(text)?;
        self.i = check.i;
        Ok(result)
    }

    /// Parse a JSON string with escaping support.
    pub fn parse_string(&mut self) -> Result<String, Error> {
        self.read_string(MeasuredString::into_string)
    }

    pub(super) fn parse_hex_array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        // Charge the decoded text and consume its closing quote before reporting
        // any hex errors, just as parsing an owned string would.
        let text = self.read_string(|text| {
            admit_string(text.length)?;
            Ok::<_, Error>(text)
        })?;
        if text.is_plain() {
            return super::decode_hex(text.raw);
        }
        if text.length != N * 2 {
            return Err(hex_error::<N>(HexError::Length, text.length));
        }
        let mut out = [0; N];
        text.visit_escaped(|start, chunk| {
            // An escape can split a digit pair. Keep the high nibble in its
            // final slot and use decoded byte offsets for diagnostics.
            for (offset, &byte) in (start..).zip(chunk) {
                let digit = hex_digit(byte)
                    .ok_or_else(|| hex_error::<N>(HexError::Digit { byte, offset }, text.length))?;
                let slot = out
                    .get_mut(offset / 2)
                    .ok_or_else(|| Error::Message("JSON string preflight length differs".into()))?;
                if offset.is_multiple_of(2) {
                    *slot = digit << 4;
                } else {
                    *slot |= digit;
                }
            }
            Ok::<_, Error>(())
        })?;
        Ok(out)
    }

    /// Decode a string into an exact caller-owned initialized byte destination.
    ///
    /// The ordinary string's exact length and active logical allocation charge are
    /// determined in the same order before `allocate` runs. The callback may refuse
    /// with its original typed local cause. Every byte is initialized through the
    /// shared string decoder; the destination must expose exactly `length` bytes.
    /// This funds no enclosing source, control, key or diagnostic allocation.
    ///
    /// # Errors
    /// Preserves original JSON syntax/resource errors and callback refusals. A caller
    /// destination with a different length is rejected before any copied byte.
    pub fn parse_string_with_buffer<B, E>(
        &mut self,
        allocate: impl FnOnce(usize) -> Result<B, E>,
    ) -> Result<B, E>
    where
        B: AsMut<[u8]>,
        E: From<Error>,
    {
        self.read_string(|text| text.into_buffer(allocate))
    }

    /// Parse a JSON object key and return a borrowed `&str` when no escapes are present,
    /// or an owned `String` otherwise. This avoids allocating in the common fast path.
    ///
    /// Consumes whitespace before the colon and stops immediately after it.
    pub fn parse_key(&mut self) -> Result<KeyRef<'a>, Error> {
        self.parse_key_with_owned(MeasuredString::into_string)
    }
    /// Read a key with an exact caller-owned destination for its escaped text.
    ///
    /// Unescaped keys remain original input borrows and never invoke `allocate`.
    /// Escaped keys use the sole string/escape decoder and its logical charge
    /// before the typed allocation callback. The same key/colon kernel preserves
    /// syntax order; no ordinary String or intermediate Value is constructed.
    /// The caller funds and retains its original destination and decoder context,
    /// and scopes any refunds beyond enclosing State or storage guards.
    ///
    /// # Errors
    /// Preserves original JSON errors and the callback's exact typed refusal.
    /// The destination must expose exactly the decoded length. Refusal retains
    /// no key progress across calls; the enclosing record/source owner controls retry.
    pub fn parse_key_with_buffer<B, E>(
        &mut self,
        allocate: impl FnOnce(usize) -> Result<B, E>,
    ) -> Result<KeyRef<'a, B>, E>
    where
        B: AsMut<[u8]>,
        E: From<Error>,
    {
        self.parse_key_with_owned(|text| text.into_buffer(allocate))
    }
    fn parse_key_with_owned<B, E: From<Error>>(
        &mut self,
        parse_owned: impl FnOnce(MeasuredString<'a>) -> Result<B, E>,
    ) -> Result<KeyRef<'a, B>, E> {
        let key = self.read_string(|text| {
            if text.is_plain() {
                Ok::<_, E>(KeyRef::Borrowed(text.raw))
            } else {
                parse_owned(text).map(KeyRef::Owned)
            }
        })?;
        self.consume_key_colon()?;
        // Borrowed keys validate the colon before length admission. Escaped
        // keys already paid for their destination before reading the colon.
        if let KeyRef::Borrowed(raw) = &key {
            check_json_string_length(raw.len())?;
        }
        Ok(key)
    }
    fn consume_key_colon(&mut self) -> Result<(), Error> {
        // Compact JSON places the colon immediately after the closing quote.
        if self.peek() == Some(b':') {
            self.i += 1;
            return Ok(());
        }
        self.skip_ws();
        if self.bump() == Some(b':') {
            return Ok(());
        }
        let (byte, line, col) = self.pos_meta(self.i);
        Err(Error::WithPos {
            msg: "expected :",
            byte,
            line,
            col,
        })
    }

    /// Decode one string, borrowing unescaped text from the input.
    pub fn parse_string_ref<'b>(&mut self, arena: &'b mut Arena) -> Result<StrRef<'a, 'b>, Error> {
        self.expect(b'"')?;
        Body::quoted(self.input(), self.i, Source::Parser)?.reference(arena, |end| self.i = end)
    }

    /// Hash the decoded UTF-8 bytes of one quoted key, leaving the colon unread.
    pub fn read_key_hash(&mut self) -> Result<u64, Error> {
        self.expect(b'"')?;
        let body = Body::quoted(self.input(), self.i, Source::Parser)?;
        let (hash, length) = body.hash()?;
        if body.known_plain {
            self.i = body.end + 1;
        }
        check_json_string_length(length)?;
        self.i = body.end + 1;
        Ok(hash)
    }
}

impl<'a> TapeWalker<'a> {
    /// Read a string and advance past any following JSON whitespace.
    pub fn parse_string_ref_inline<'b>(
        &mut self,
        arena: &'b mut Arena,
    ) -> Result<StrRef<'a, 'b>, Error> {
        self.skip_ws_raw();
        if self.input.as_bytes().get(self.raw) != Some(&b'"') {
            let (byte, line, col) = pos_from_offset(self.input, self.raw.min(self.input.len()));
            return Err(Error::WithPos {
                msg: "expected string",
                byte,
                line,
                col,
            });
        }
        Body::quoted(self.input, self.raw + 1, Source::Tape)?.reference(arena, |end| {
            self.raw = end;
            self.skip_ws();
        })
    }

    /// Hash an object key without allocating. Validate the following colon
    /// and leave it for the caller to consume.
    pub fn read_key_hash(&mut self) -> Result<u64, Error> {
        self.key_hash_and_colon().map(|(hash, _)| hash)
    }

    /// Read a field name and its colon in one pass, leaving the value unread.
    /// Confirm a hash hit with [Self::last_key_matches].
    pub fn read_field_hash(&mut self) -> Result<u64, Error> {
        let (hash, colon) = self.key_hash_and_colon()?;
        self.raw = colon + 1;
        self.idx += 1;
        Ok(hash)
    }

    fn key_hash_and_colon(&mut self) -> Result<(u64, usize), Error> {
        self.skip_ws();
        let Some((open, b'"')) = self.next_struct().filter(|&(off, _)| off == self.raw) else {
            let (byte, line, col) = pos_from_offset(self.input, self.raw);
            return Err(Error::ExpectedKeyHashQuote { byte, line, col });
        };
        let Some((close, b'"')) = self.next_struct().filter(|&(off, _)| off > open) else {
            let (byte, line, col) = pos_from_offset(self.input, self.raw);
            return Err(Error::UnterminatedKey { byte, line, col });
        };
        let body = Body::content(&self.input[..close], open + 1);
        let (hash, length) = body.hash()?;
        self.last_key_lo = open + 1;
        self.last_key_hi = close;
        self.raw = close + 1;
        let colon = self.check_colon(close)?;
        check_json_string_length(length)?;
        Ok((hash, colon))
    }

    /// Compare the decoded key after a hash hit. The raw key spelling
    /// remains available for diagnostics through [Self::last_key].
    pub fn last_key_matches(&self, expected: &str) -> bool {
        let raw = self.last_key();
        if !raw.as_bytes().contains(&b'\\') {
            return raw == expected;
        }
        let mut remaining = Some(expected);
        Body::content(raw, 0)
            .decode(|chunk| {
                remaining = remaining.and_then(|text| text.strip_prefix(chunk));
            })
            .is_ok()
            && remaining == Some("")
    }
}

/// Decode the raw contents of a JSON string, excluding the surrounding quotes.
/// Invalid escapes, unpaired surrogates and unescaped controls are rejected.
pub fn unescape_json_string(s: &str) -> Result<String, Error> {
    let mut text = String::new();
    text.try_reserve(s.len())
        .map_err(|_| Error::AllocationFailed)?;
    Body::content(s, 0).decode(|chunk| text.push_str(chunk))?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_digit_accepts_only_ascii_hexadecimal() {
        for byte in 0..=u8::MAX {
            let expected = char::from(byte).to_digit(16).map(|digit| digit as u8);
            assert_eq!(hex_digit(byte), expected, "byte {byte}");
        }
    }

    #[test]
    fn hex_array_errors_match_an_owned_string_and_consume_the_same_token() {
        for source in [
            r#""Z12",0"#,
            r#""\u005A12",0"#,
            r#""00Zx",0"#,
            r#""0\u0030\u005Ax",0"#,
            r#""0é0",0"#,
            r#""0\u00E90",0"#,
            r#""\uD83D\uDE00",0"#,
            r#""Z0\q",0"#,
            r#""Z\u0xyz",0"#,
        ] {
            let mut reference = Parser::new(source);
            let expected = reference
                .parse_string()
                .and_then(|text| crate::json::decode_hex::<2>(&text))
                .unwrap_err();
            let mut parser = Parser::new(source);
            let actual = parser.parse_hex_array::<2>().unwrap_err();
            assert_eq!(format!("{actual:?}"), format!("{expected:?}"), "{source}");
            assert_eq!(parser.position(), reference.position(), "{source}");
        }
    }
}
