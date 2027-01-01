//! Streaming padded base64 JSON strings for bytes, bare payloads and Norito frames.

use super::{BoundedJsonError, JsonWriteSink, bounded::UnboundedJsonSink};
use crate::core::{NoritoSerialize, write_canonical_to_writer};
use std::io::{self, Write};

const STANDARD_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

#[inline]
pub(super) fn base64_digits([a, b, c]: [u8; 3]) -> [u8; 4] {
    let bits = u32::from_be_bytes([0, a, b, c]);
    let digit = |shift: u32| STANDARD_ALPHABET[((bits >> shift) & 63) as usize];
    [digit(18), digit(12), digit(6), digit(0)]
}

struct Base64Writer<'a> {
    output: &'a mut dyn JsonWriteSink,
    carry: [u8; 3],
    carry_len: usize,
    refusal: Option<BoundedJsonError>,
}
impl<'a> Base64Writer<'a> {
    fn new(output: &'a mut dyn JsonWriteSink) -> Self {
        Self {
            output,
            carry: [0; 3],
            carry_len: 0,
            refusal: None,
        }
    }
    // A short final block is zero-filled before extracting its six-bit digits.
    #[inline]
    fn emit_carry(&mut self) -> Result<(), BoundedJsonError> {
        let mut digits = base64_digits(self.carry);
        digits[self.carry_len + 1..].fill(b'=');
        for digit in digits {
            self.output.push(char::from(digit))?;
        }
        Ok(())
    }
    fn write_bytes(&mut self, mut bytes: &[u8]) -> Result<(), BoundedJsonError> {
        if self.carry_len != 0 {
            let take = (3 - self.carry_len).min(bytes.len());
            self.carry[self.carry_len..self.carry_len + take].copy_from_slice(&bytes[..take]);
            self.carry_len += take;
            bytes = &bytes[take..];
            if self.carry_len != 3 {
                return Ok(());
            }
            self.emit_carry()?;
            self.carry_len = 0;
        }
        let (chunks, remainder) = bytes.as_chunks::<3>();
        if !chunks.is_empty() {
            self.output.write_base64_blocks(chunks)?;
        }
        self.carry[..remainder.len()].copy_from_slice(remainder);
        self.carry_len = remainder.len();
        Ok(())
    }
    fn finish(mut self) -> Result<(), BoundedJsonError> {
        if self.carry_len != 0 {
            self.carry[self.carry_len..].fill(0);
            self.emit_carry()?;
        }
        Ok(())
    }
}

impl Write for Base64Writer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.refusal.is_some() {
            return Err(io::ErrorKind::Other.into());
        }
        if let Err(error) = self.write_bytes(bytes) {
            self.refusal = Some(error);
            // Keep the typed refusal without allocating another error to signal it.
            return Err(io::ErrorKind::Other.into());
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn write_base64_string<T, E>(
    output: &mut dyn JsonWriteSink,
    write: impl FnOnce(&mut Base64Writer<'_>) -> Result<T, E>,
) -> Result<(), BoundedJsonError> {
    output.push('"')?;
    let mut writer = Base64Writer::new(output);
    let result = write(&mut writer);
    // A serializer can swallow an I/O error. Never pad or close a refused stream.
    if let Some(error) = writer.refusal {
        return Err(error);
    }
    result.map_err(|_| BoundedJsonError::LengthMismatch)?;
    writer.finish()?;
    output.push('"')
}

/// Stream bytes as one padded standard-base64 JSON string.
pub fn write_base64_json_to(
    bytes: &[u8],
    output: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    write_base64_string(output, |writer| writer.write_all(bytes))
}
/// Unbounded-destination counterpart of [`write_base64_json_to`].
pub fn write_base64_json(bytes: &[u8], output: &mut String) {
    output.reserve(bytes.len().div_ceil(3) * 4 + 2);
    let mut sink = UnboundedJsonSink::new(output);
    write_base64_json_to(bytes, &mut sink).expect("base64 JSON serialization must succeed");
}
/// Stream a value's fixed-layout bare Norito bytes as padded standard-base64 JSON.
///
/// This preserves [`crate::codec::Encode::encode`] bytes without retaining the
/// complete bare payload or an encoded string.
pub fn write_bare_norito_base64_json_to<T: NoritoSerialize>(
    value: &T,
    output: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    write_base64_string(output, |writer| {
        crate::codec::encode_adaptive_into(value, writer)
    })
}
/// Unbounded-destination counterpart of [`write_bare_norito_base64_json_to`].
pub fn write_bare_norito_base64_json<T: NoritoSerialize>(value: &T, output: &mut String) {
    let mut sink = UnboundedJsonSink::new(output);
    write_bare_norito_base64_json_to(value, &mut sink)
        .expect("bare Norito base64 JSON serialization must succeed");
}
/// Stream a canonical Norito frame as one padded standard-base64 JSON string.
///
/// The encoder retains only a three-byte base64 carry. Canonical framing is count-first and rejects
/// length, checksum, or layout-flag drift before this function reports success. An error may leave
/// a partial string in `output`; callers must discard the enclosing response.
pub fn write_canonical_base64_json_to<T: NoritoSerialize>(
    value: &T,
    output: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    write_base64_string(output, |writer| write_canonical_to_writer(value, writer))
}
/// Stream a Norito frame using the active layout flags as padded base64 JSON.
///
/// This preserves [`crate::to_bytes`] output while retaining only a three-byte
/// base64 carry. Serializer-internal scratch must be audited separately.
#[doc(hidden)]
pub fn write_frame_base64_json_to<T: NoritoSerialize>(
    value: &T,
    output: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    write_base64_string(output, |writer| {
        crate::core::write_frame_to_writer(value, writer)
    })
}
/// Unbounded-destination counterpart of [`write_canonical_base64_json_to`].
///
/// This keeps ordinary JSON bytes identical while avoiding a second
/// frame-sized byte vector and base64 string. It panics only if the audited
/// canonical serializer fails, as required by the infallible `JsonSerialize` interface.
pub fn write_canonical_base64_json<T: NoritoSerialize>(value: &T, output: &mut String) {
    let mut sink = UnboundedJsonSink::new(output);
    write_canonical_base64_json_to(value, &mut sink)
        .expect("canonical Norito base64 JSON serialization must succeed");
}
#[cfg(test)]
mod tests {
    use super::*;
    fn encode_chunks(bytes: &[u8], chunk: usize) -> String {
        let mut output = String::new();
        let mut sink = UnboundedJsonSink::new(&mut output);
        let mut writer = Base64Writer::new(&mut sink);
        for part in bytes.chunks(chunk) {
            writer.write_all(part).expect("encode base64 chunk");
            writer.write_all(&[]).expect("empty writes retain carry");
        }
        writer.finish().expect("finish base64");
        output
    }
    #[test]
    fn base64_writer_matches_padded_standard_vectors_across_chunk_boundaries() {
        for chunk in 1..=5 {
            assert_eq!(encode_chunks(b"", chunk), "");
            assert_eq!(encode_chunks(b"f", chunk), "Zg==");
            assert_eq!(encode_chunks(b"fo", chunk), "Zm8=");
            assert_eq!(encode_chunks(b"foo", chunk), "Zm9v");
            assert_eq!(encode_chunks(b"foob", chunk), "Zm9vYg==");
            assert_eq!(encode_chunks(b"fooba", chunk), "Zm9vYmE=");
            assert_eq!(encode_chunks(b"foobar", chunk), "Zm9vYmFy");
        }
    }
    #[test]
    fn base64_blocks_and_carry_match_across_large_writes() {
        for len in [3309_usize, 65536] {
            let mut bytes = [0xfb, 0xff, 0].repeat(len.div_ceil(3));
            bytes.truncate(len);
            let expected = "+/8A".repeat(len / 3) + ["", "+w==", "+/8="][len % 3];
            for chunk in [1, 2, 3, 7, 64, 1024, len] {
                assert_eq!(encode_chunks(&bytes, chunk), expected);
            }
        }
    }
    #[test]
    fn canonical_base64_json_has_closed_output_bound() {
        let value = vec![1_u64, 2, 3];
        let mut expected = String::new();
        write_canonical_base64_json(&value, &mut expected);
        assert_eq!(
            super::super::to_json_bounded(&CanonicalBase64(&value), expected.len())
                .expect("exact output bound"),
            expected
        );
        assert_eq!(
            super::super::to_json_bounded(&CanonicalBase64(&value), expected.len() - 1),
            Err(BoundedJsonError::BodyTooLarge)
        );
    }
    #[test]
    fn bare_base64_stops_even_when_the_serializer_ignores_a_refusal() {
        struct IgnoreError(usize);
        impl crate::NoritoSchema for IgnoreError {
            fn nominal_name() -> String {
                "test.IgnoreError".into()
            }
        }
        impl crate::SerializePayload for IgnoreError {
            fn serialize(&self, out: &mut crate::Encoder<'_>) -> Result<(), crate::Error> {
                // Continue writing after the first block's refusal.
                for chunk in b"abcdef".chunks(self.0) {
                    let _ = out.write_all(chunk);
                }
                Ok(())
            }
        }

        struct RefuseSecond(usize);
        impl JsonWriteSink for RefuseSecond {
            fn push(&mut self, _: char) -> Result<(), BoundedJsonError> {
                self.0 += 1;
                if self.0 == 2 {
                    return Err(BoundedJsonError::AllocationFailed);
                }
                Ok(())
            }
            fn push_str(&mut self, _: &str) -> Result<(), BoundedJsonError> {
                unreachable!("base64 emits one character at a time")
            }
        }

        // Complete the first block both from the carry and from a single write.
        for chunk in 1..=3 {
            let mut sink = RefuseSecond(0);
            assert_eq!(
                write_bare_norito_base64_json_to(&IgnoreError(chunk), &mut sink),
                Err(BoundedJsonError::AllocationFailed)
            );
            assert_eq!(sink.0, 2);
        }
    }
    #[test]
    fn bare_norito_base64_json_matches_buffered_encode() {
        use crate::codec::Encode as _;
        let value = vec![1_u64, 2, 3];
        let mut expected = String::new();
        write_base64_json(&value.encode(), &mut expected);
        let mut actual = String::new();
        write_bare_norito_base64_json(&value, &mut actual);
        assert_eq!(actual, expected);
    }
    #[test]
    fn frame_base64_json_matches_buffered_frame_and_preserves_sink_errors() {
        struct Framed<'a>(&'a Vec<u64>);
        impl super::super::JsonSerialize for Framed<'_> {
            fn json_serialize(&self, out: &mut String) {
                write_base64_json(&crate::to_bytes(self.0).unwrap(), out);
            }
            fn json_serialize_to(
                &self,
                out: &mut dyn JsonWriteSink,
            ) -> Result<(), BoundedJsonError> {
                write_frame_base64_json_to(self.0, out)
            }
        }
        let value = vec![1_u64, 255, u64::MAX];
        for flags in [
            crate::core::default_encode_flags(),
            crate::core::default_encode_flags() ^ crate::core::header_flags::COMPACT_LEN,
        ] {
            let _flags = crate::core::DecodeFlagsGuard::enter(flags);
            let expected = super::super::to_json(&Framed(&value)).unwrap();
            assert_eq!(
                super::super::to_json_bounded(&Framed(&value), expected.len()).unwrap(),
                expected
            );
            assert_eq!(
                super::super::to_json_bounded(&Framed(&value), expected.len() - 1),
                Err(BoundedJsonError::BodyTooLarge)
            );
        }
    }
    struct CanonicalBase64<'a, T>(&'a T);
    impl<T: NoritoSerialize> super::super::JsonSerialize for CanonicalBase64<'_, T> {
        fn json_serialize(&self, output: &mut String) {
            write_canonical_base64_json(self.0, output);
        }
        fn json_serialize_to(
            &self,
            output: &mut dyn JsonWriteSink,
        ) -> Result<(), BoundedJsonError> {
            write_canonical_base64_json_to(self.0, output)
        }
    }
}
