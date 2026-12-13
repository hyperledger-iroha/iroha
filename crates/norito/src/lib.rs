//! Norito serialization framework.
//!
//! Provides deterministic serialization and zero-copy deserialization for common Rust data
//! structures. Derive macros are always available through [`norito::derive`].
//!
//! Layout selection
//! - Norito primarily uses an Array-of-Structs (AoS) layout via derives.
//! - For some homogeneous sequences we expose an adaptive API that can choose a
//!   columnar layout internally for better cache locality and size. See
//!   `norito::columnar` adaptive helpers. For small inputs (AoS path), those
//!   helpers use compact, ad-hoc AoS formats that honor runtime decode flags
//!   (`COMPACT_LEN` varints when enabled; u64 otherwise).
//!
//! Checksum: payloads carry a CRC64-XZ checksum (ECMA polynomial `0x42F0E1EBA9EA3693`, reflected
//! with init/xor all ones) computed by [`core::simd_crc64`].
//! [`hardware_crc64`] enables the SIMD-accelerated path when available, while
//! [`crc64_fallback`] forces the portable table implementation.
//!
//! V1 layout selection
//! - Header-framed decoders (`deserialize_stream`, `decode_from_bytes`,
//!   `decode_from_reader`) validate the Norito header, require the fixed v1
//!   minor (`VERSION_MINOR = 0x00`), and apply the header flag byte as the
//!   authoritative layout selection (unknown bits are rejected). Bare,
//!   headerless decoders (`codec::Decode`) are internal-only for hashing/bench
//!   scenarios and use the fixed v1 default flags.
//! - V1 has exactly two layouts: `COMPACT_LEN` (`0x02`, default) and
//!   fixed-width per-value prefixes (`0x00`). Every other header bit is
//!   rejected. Sequence count headers are always fixed `u64`.
//!
//! Helpers
//! - [`SerializePayload`] owns object-safe bare serialization and size hints.
//!   Borrowed field adapters can derive this contract without a frame identity.
//!   [`NoritoSerialize`] adds the typed frame contract used by framed encoders.
//! - [`encode_canonical`], [`decode_canonical`], and
//!   [`decode_canonical_with_limits`] provide exact uncompressed V1 boundaries
//!   with payload-derived decode budgets and byte-for-byte re-encoding checks.
//! - `norito::core::frame_bare_with_header_flags<T>(payload, flags)` prefixes a
//!   headerless (“bare”) payload with a Norito header that exactly matches the
//!   supplied layout flags. `norito::codec::encode_with_header_flags(value)`
//!   returns both the bare payload and the recorded flags so callers can persist
//!   the metadata alongside the bytes without relying on thread-local state.
#[cfg(any(
    feature = "metal-crc64",
    feature = "cuda-crc64",
    feature = "metal-stage1",
    feature = "cuda-stage1",
    all(
        feature = "gpu-compression",
        not(all(target_os = "macos", target_arch = "aarch64"))
    )
))]
mod accelerator;
mod norito_mutation_guard;

extern crate self as norito;

// Reuse the integration controls in the owning libtest so mutation switches never
// need to enter a non-test dependency. Exactly one test-only allocator is shared.
#[cfg(all(test, feature = "json"))]
#[path = "../tests/support/json_cleanup_comb.rs"]
mod json_cleanup_comb;
#[cfg(all(test, feature = "json"))]
mod json_cleanup_stack_tests;
#[cfg(all(test, feature = "json"))]
#[path = "../tests/json_from_value_fast.rs"]
mod json_from_value_fast;
#[cfg(all(test, feature = "json"))]
#[path = "../tests/json_parse_string_allocations.rs"]
mod json_parse_string_allocations;
use std::{
    collections::{BTreeMap, HashMap},
    io::{Read, Write},
    sync::OnceLock,
};
// std imported selectively where needed
pub mod aos;
pub mod columnar;
pub mod core;
pub mod schema;
pub use schema::identity::NoritoSchema;
pub mod streaming;
#[cfg(feature = "compression")]
pub mod wire_archive;
pub use core::{
    Archived, ArchivedBox, Compression, CompressionConfig, DecodeLimits, DeserializePayload,
    Encoder, Error, NoritoDeserialize, NoritoSerialize, SerializePayload, crc64_fallback,
    default_encode_flags, from_bytes, from_compressed_bytes, hardware_crc64, to_bytes,
    to_bytes_auto, to_bytes_in, to_compressed_bytes, to_storage_bytes, with_decode_limits,
    with_decode_limits_scope,
};
#[doc(hidden)]
pub use core::{SequencePlan, SequenceSpan, plan_binary_sequence};
#[doc(hidden)]
#[inline]
pub fn debug_trace_enabled() -> bool {
    // Environment-based trace toggles are limited to debug/test builds; release
    // builds ignore the flag to keep runtime behaviour config-driven.
    #[cfg(test)]
    {
        std::env::var_os("NORITO_TRACE").is_some()
    }
    #[cfg(all(debug_assertions, not(test)))]
    {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        *ENABLED.get_or_init(|| std::env::var_os("NORITO_TRACE").is_some())
    }
    #[cfg(not(any(test, debug_assertions)))]
    {
        false
    }
}
mod debug_trace;
pub use debug_trace::trace_struct_decode;
#[cfg(test)]
mod trace_tests {
    use super::debug_trace_enabled;
    use std::env;
    #[test]
    fn debug_trace_follows_env_flag() {
        let env_enabled = env::var_os("NORITO_TRACE").is_some();
        assert_eq!(debug_trace_enabled(), env_enabled);
    }
}
// Re-export selected JSON traits at the crate root for convenience
pub use self::json::FastJsonWrite;
pub mod yaml;
pub mod derive {
    pub use norito_derive::{
        Decode, DeserializePayload, Encode, FastJson, FastJsonWrite, JsonDeserialize,
        JsonSerialize, NoritoDeserialize, NoritoSchema, NoritoSerialize, SerializePayload,
    };
}
pub use derive::*;
/// Bare Norito `Encode` and `Decode` traits used for compact payloads without a Norito header.
pub mod codec {
    pub use super::Error;
    use super::{DeserializePayload, SerializePayload, core};
    pub use crate::derive::{Decode, Encode};
    use std::io::{Read, Write};
    struct CountingWriter<'a, W: Write> {
        inner: &'a mut W,
        bytes_written: usize,
    }
    impl<'a, W: Write> CountingWriter<'a, W> {
        fn new(inner: &'a mut W) -> Self {
            Self {
                inner,
                bytes_written: 0,
            }
        }
        fn bytes_written(&self) -> usize {
            self.bytes_written
        }
    }
    impl<W: Write> Write for CountingWriter<'_, W> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let written = self.inner.write(buf)?;
            self.bytes_written = self.bytes_written.saturating_add(written);
            Ok(written)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }
    /// Encode values into bytes using Norito.
    pub trait Encode: SerializePayload + Sized {
        /// Encode `self` into a new `Vec<u8>` without compression.
        ///
        /// Uses the fixed v1 bare layout (no adaptive layout flags).
        fn encode(&self) -> Vec<u8> {
            encode_adaptive(self)
        }
        /// Encode `self` into the given writer without compression.
        fn encode_to<W: Write>(&self, writer: &mut W) {
            encode_adaptive_into(self, writer).expect("encoding should not fail");
        }
        /// Return the encoded length for `self` without allocating a buffer.
        fn encoded_len(&self) -> usize {
            let mut sink = std::io::sink();
            encode_adaptive_into(self, &mut sink).expect("encoding should not fail")
        }
    }
    impl<T: SerializePayload + Sized> Encode for T {}
    /// Input stream for decoding.
    pub trait Input: Read {}
    impl<T: Read> Input for T {}
    /// Decode values from a byte stream produced by [`Encode`].
    pub trait Decode: for<'de> DeserializePayload<'de> + SerializePayload + Sized {
        /// Attempt to decode `Self` from the given input.
        fn decode<I: Input>(input: &mut I) -> Result<Self, Error> {
            // Ensure a clean thread-local decode state for headerless payloads.
            core::reset_decode_state();
            let mut buf = Vec::new();
            input.read_to_end(&mut buf)?;
            decode_adaptive::<Self>(&buf)
        }
    }
    impl<T> Decode for T where T: for<'de> DeserializePayload<'de> + SerializePayload + Sized {}
    /// Bare encode using the fixed v1 layout flags.
    pub fn encode_adaptive<T: SerializePayload>(value: &T) -> Vec<u8> {
        encode_adaptive_with_flags(value, core::default_encode_flags())
    }
    fn encode_adaptive_with_flags<T: SerializePayload>(value: &T, flags: u8) -> Vec<u8> {
        core::validate_header_flags(flags).expect("adaptive encode flags must be supported");
        #[cfg(debug_assertions)]
        if crate::debug_trace_enabled() {
            eprintln!("norito.codec.encode_adaptive: flags=0x{flags:02x}");
        }
        let _flags = core::DecodeFlagsGuard::enter(flags);
        let (payload, _final_flags) =
            core::encode_bare_with_flags(value).expect("bare Norito encoding should succeed");
        #[cfg(debug_assertions)]
        if crate::debug_trace_enabled() {
            eprintln!("norito.codec.encode_adaptive: final_flags=0x{_final_flags:02x}");
        }
        payload
    }
    /// Bare encode into the provided writer using the fixed v1 layout flags.
    ///
    /// Returns the number of payload bytes written.
    pub fn encode_adaptive_into<T: SerializePayload, W: Write>(
        value: &T,
        writer: &mut W,
    ) -> Result<usize, Error> {
        encode_adaptive_into_with_flags(value, writer, core::default_encode_flags())
    }
    fn encode_adaptive_into_with_flags<T: SerializePayload, W: Write>(
        value: &T,
        writer: &mut W,
        flags: u8,
    ) -> Result<usize, Error> {
        core::validate_header_flags(flags)?;
        #[cfg(debug_assertions)]
        if crate::debug_trace_enabled() {
            eprintln!("norito.codec.encode_adaptive_into: flags=0x{flags:02x}");
        }
        let mut counting = CountingWriter::new(writer);
        {
            let _fg = core::DecodeFlagsGuard::enter(flags);
            let mut encoder = core::Encoder::new(&mut counting);
            SerializePayload::serialize(value, &mut encoder)?;
        }
        let payload_len = counting.bytes_written();
        Ok(payload_len)
    }
    /// Verify that a value emits exactly the supplied fixed V1 bare payload.
    ///
    /// The comparison borrows the original bytes and streams serialization over
    /// them without allocating another output buffer. It uses the same fixed
    /// layout as [`Encode::encode`] and preserves the surrounding encode context.
    /// Custom serializers remain responsible for any allocations they perform.
    ///
    /// # Errors
    /// Returns [`Error::NonCanonicalEncoding`] for changed bytes, an overrun, or
    /// an unconsumed suffix. Serializer errors are preserved when no byte mismatch
    /// occurred.
    pub fn verify_exact_payload<T: SerializePayload>(
        value: &T,
        expected: &[u8],
    ) -> Result<(), Error> {
        verify_exact_payload_with_layout(value, expected, core::WireLayout::Compact)
    }
    /// Compare `value`'s bare encoding in an explicit layout with `expected`.
    ///
    /// [`core::WireLayout::Compact`] is exactly [`verify_exact_payload`].
    ///
    /// # Errors
    /// As [`verify_exact_payload`].
    pub fn verify_exact_payload_with_layout<T: SerializePayload>(
        value: &T,
        expected: &[u8],
        layout: core::WireLayout,
    ) -> Result<(), Error> {
        let _context = core::EncodeContextGuard::enter();
        let (result, exact) = {
            let _flags = core::DecodeFlagsGuard::enter(layout.code());
            core::compare_payload(value, expected)
        };
        if exact.mismatched() {
            return Err(Error::NonCanonicalEncoding);
        }
        result?;
        if !exact.is_complete() {
            return Err(Error::NonCanonicalEncoding);
        }
        Ok(())
    }
    #[cfg(test)]
    #[allow(clippy::items_after_test_module)]
    mod encode_tests {
        use super::Encode;
        use crate::SerializePayload;
        use std::sync::atomic::{AtomicUsize, Ordering};
        static HINT_CALLS: AtomicUsize = AtomicUsize::new(0);
        static EXACT_CALLS: AtomicUsize = AtomicUsize::new(0);
        #[derive(Clone, Copy)]
        struct Hinted(u8);

        impl SerializePayload for Hinted {
            fn serialize(
                &self,
                encoder: &mut crate::core::Encoder<'_>,
            ) -> Result<(), crate::Error> {
                encoder.write_all(&[self.0])?;
                Ok(())
            }
            fn encoded_len_hint(&self) -> Option<usize> {
                HINT_CALLS.fetch_add(1, Ordering::Relaxed);
                Some(1)
            }
            fn encoded_len_exact(&self) -> Option<usize> {
                None
            }
        }
        struct ExactLenOnly(u8);

        impl SerializePayload for ExactLenOnly {
            fn serialize(
                &self,
                encoder: &mut crate::core::Encoder<'_>,
            ) -> Result<(), crate::Error> {
                encoder.write_all(&[self.0])?;
                Ok(())
            }
            fn encoded_len_exact(&self) -> Option<usize> {
                EXACT_CALLS.fetch_add(1, Ordering::Relaxed);
                Some(1)
            }
        }
        struct HugeHint(u8);

        impl SerializePayload for HugeHint {
            fn serialize(
                &self,
                encoder: &mut crate::core::Encoder<'_>,
            ) -> Result<(), crate::Error> {
                encoder.write_all(&[self.0])?;
                Ok(())
            }
            fn encoded_len_hint(&self) -> Option<usize> {
                Some(usize::MAX)
            }
        }
        struct AlwaysFails;

        impl SerializePayload for AlwaysFails {
            fn serialize(
                &self,
                _encoder: &mut crate::core::Encoder<'_>,
            ) -> Result<(), crate::Error> {
                Err(crate::Error::Message(
                    "intentional serializer failure".into(),
                ))
            }
        }
        #[test]
        fn encode_to_matches_encode() {
            let value = vec![1u8, 2, 3, 4, 5];
            let bytes = value.encode();
            let mut out = Vec::new();
            value.encode_to(&mut out);
            assert_eq!(bytes, out);
        }
        #[test]
        fn encoded_len_matches_encoded_bytes() {
            let value = (42u32, vec![7u8, 8, 9]);
            let bytes = value.encode();
            assert_eq!(value.encoded_len(), bytes.len());
        }
        #[test]
        fn encoded_len_counts_serialized_bytes_instead_of_trusting_exact_len() {
            EXACT_CALLS.store(0, Ordering::Relaxed);
            let value = ExactLenOnly(7);
            assert_eq!(value.encoded_len(), 1);
            assert_eq!(EXACT_CALLS.load(Ordering::Relaxed), 0);
        }
        #[test]
        fn seq_encoding_does_not_trust_length_hints() {
            HINT_CALLS.store(0, Ordering::Relaxed);
            let items = vec![Hinted(1), Hinted(2), Hinted(3)];
            assert_eq!(items.encode().last(), Some(&3));
            assert_eq!(HINT_CALLS.load(Ordering::Relaxed), 0);
        }
        #[test]
        fn huge_length_hint_is_capped_before_reservation() {
            assert_eq!(HugeHint(9).encode(), vec![9]);
        }
        #[test]
        fn exact_bare_payload_verifier_checks_every_byte_and_complete_length() {
            let value = (42_u32, vec!["first".to_owned(), "second".to_owned()]);
            let original = value.encode();
            super::verify_exact_payload(&value, &original).unwrap();
            let mut changed = original.clone();
            *changed.last_mut().unwrap() ^= 1;
            assert!(matches!(
                super::verify_exact_payload(&value, &changed),
                Err(crate::Error::NonCanonicalEncoding)
            ));
            assert!(matches!(
                super::verify_exact_payload(&value, &original[..original.len() - 1]),
                Err(crate::Error::NonCanonicalEncoding)
            ));
            let mut extended = original.clone();
            extended.push(0);
            assert!(matches!(
                super::verify_exact_payload(&value, &extended),
                Err(crate::Error::NonCanonicalEncoding)
            ));
            super::verify_exact_payload(&(), &[]).unwrap();
        }
        #[test]
        fn exact_bare_payload_verifier_preserves_ambient_flags_and_encode_context() {
            let value = vec![1_u8, 2, 3];
            let original = value.encode();
            let alternate =
                crate::core::default_encode_flags() ^ crate::core::header_flags::COMPACT_LEN;
            let _flags = crate::core::DecodeFlagsGuard::enter(alternate);
            let _context = crate::core::EncodeContextGuard::enter();
            crate::core::note_compact_len_emitted();
            super::verify_exact_payload(&value, &original).unwrap();
            assert_eq!(crate::core::effective_decode_flags(), Some(alternate));
            assert!(crate::core::compact_len_used());
            assert!(super::verify_exact_payload(&value, &[]).is_err());
            assert_eq!(crate::core::effective_decode_flags(), Some(alternate));
            assert!(crate::core::compact_len_used());
        }
        #[test]
        fn exact_bare_payload_verifier_preserves_original_serializer_errors() {
            let error = super::verify_exact_payload(&AlwaysFails, b"remaining")
                .expect_err("serializer failure is not an observed byte mismatch");
            assert!(matches!(
                error,
                crate::Error::Message(message) if message == "intentional serializer failure"
            ));
        }
        #[test]
        fn adaptive_writer_propagates_serializer_errors() {
            let mut out = Vec::new();
            let error = super::encode_adaptive_into(&AlwaysFails, &mut out)
                .expect_err("fallible writer API must propagate serializer errors");
            assert!(
                matches!(error, crate::Error::Message(message) if message == "intentional serializer failure")
            );
            assert!(out.is_empty());
        }
    }
    /// Encode `value` and return both the bare payload and the exact header flags required
    /// to frame it for header-based decoding.
    pub fn encode_with_header_flags<T: SerializePayload>(value: &T) -> (Vec<u8>, u8) {
        let (payload, flags) =
            core::encode_bare_with_flags(value).expect("encode_with_header_flags should succeed");
        (payload, flags)
    }
    /// Bare decode using the fixed v1 layout flags.
    pub fn decode_adaptive<T>(bytes: &[u8]) -> Result<T, Error>
    where
        T: for<'de> DeserializePayload<'de> + SerializePayload,
    {
        core::reset_decode_state();
        let flags = core::default_encode_flags();
        if crate::debug_trace_enabled() {
            eprintln!(
                "norito.codec.decode_adaptive: len={} align={} ptr={:?}",
                bytes.len(),
                core::archived_payload_align::<T>(),
                bytes.as_ptr()
            );
        }
        let _reset = DecodeResetGuard;
        let _flags = core::DecodeFlagsGuard::enter(flags);
        crate::with_decode_limits(crate::canonical_decode_limits(bytes.len()), || {
            super::decode_payload_exact(bytes)
        })
    }
    /// Bare encode in an explicit layout.
    ///
    /// A headerless payload carries no layout of its own, so its owner names the
    /// layout (for example through a wire version byte).
    /// [`core::WireLayout::Compact`] produces exactly [`encode_adaptive`]'s bytes.
    ///
    /// # Errors
    /// Returns the serialization error.
    pub fn encode_bare_with_layout<T: SerializePayload>(
        value: &T,
        layout: core::WireLayout,
    ) -> Result<Vec<u8>, Error> {
        let _flags = core::DecodeFlagsGuard::enter(layout.code());
        core::encode_bare_with_flags(value).map(|(payload, _)| payload)
    }
    /// Bare decode of one exact payload in an explicit layout.
    ///
    /// Payload-derived limits apply and the decoder must consume every byte.
    /// [`core::WireLayout::Compact`] decodes exactly as [`decode_adaptive`].
    ///
    /// # Errors
    /// Returns the decode, consumption or resource error.
    pub fn decode_bare_with_layout<T>(bytes: &[u8], layout: core::WireLayout) -> Result<T, Error>
    where
        T: for<'de> DeserializePayload<'de> + SerializePayload,
    {
        core::reset_decode_state();
        let _reset = DecodeResetGuard;
        let _flags = core::DecodeFlagsGuard::enter(layout.code());
        crate::with_decode_limits(crate::canonical_decode_limits(bytes.len()), || {
            super::decode_payload_exact(bytes)
        })
    }
    /// Bare decode from an exact slice using a type-provided slice decoder.
    ///
    /// Unlike [`Decode::decode`], this avoids copying when the caller already has the full payload
    /// in memory. The type's [`core::DecodeFromSlice`] implementation must prove that all bytes are
    /// consumed. Payload-derived resource limits are always active, so an encoded sequence length
    /// cannot request more elements or allocation than the complete input can justify.
    /// The fixed-layout decode restores the caller's payload context and layout state;
    /// enclosing resource scopes remain active throughout the attempt.
    pub fn decode_exact_from_slice<T>(bytes: &[u8]) -> Result<T, Error>
    where
        T: for<'de> DeserializePayload<'de> + for<'de> core::DecodeFromSlice<'de>,
    {
        let _state = core::IsolatedDecodeGuard::enter();
        crate::with_decode_limits(crate::canonical_decode_limits(bytes.len()), || {
            decode_exact_from_slice_under_active_limits(bytes)
        })
    }
    /// Bare decode from an exact slice under additional schema-specific limits.
    ///
    /// The caller-provided limits compose with the payload-derived defaults by taking the stricter
    /// bound in every dimension. This lets protocol boundaries constrain their exact maximum vector
    /// counts without losing the generic allocation-bomb protection.
    /// Caller decoder context is restored on success or failure, without resetting its
    /// enclosing resource counters.
    pub fn decode_exact_from_slice_with_limits<T>(
        bytes: &[u8],
        limits: crate::DecodeLimits,
    ) -> Result<T, Error>
    where
        T: for<'de> DeserializePayload<'de> + for<'de> core::DecodeFromSlice<'de>,
    {
        let _state = core::IsolatedDecodeGuard::enter();
        crate::with_decode_limits(crate::canonical_decode_limits(bytes.len()), || {
            crate::with_decode_limits(limits, || {
                decode_exact_from_slice_under_active_limits(bytes)
            })
        })
    }
    fn decode_exact_from_slice_under_active_limits<T>(bytes: &[u8]) -> Result<T, Error>
    where
        T: for<'de> DeserializePayload<'de> + for<'de> core::DecodeFromSlice<'de>,
    {
        let (value, used) = core::decode_field_canonical_from_slice::<T>(bytes)?;
        if used != bytes.len() {
            return Err(Error::LengthMismatch);
        }
        Ok(value)
    }
    struct DecodeResetGuard;
    impl Drop for DecodeResetGuard {
        fn drop(&mut self) {
            crate::core::reset_decode_state();
        }
    }
    /// Decode values ensuring the input contains no trailing bytes.
    pub trait DecodeAll: Decode {
        /// Decode `Self` from `input` verifying that the entire stream is consumed.
        fn decode_all<I: Input>(input: &mut I) -> Result<Self, Error> {
            // The bare decoder enforces exact payload consumption.
            <Self as Decode>::decode(input)
        }
    }
    impl<T: Decode> DecodeAll for T {}
}
/// Telemetry helpers aggregating Norito metrics for easy ingestion.
pub mod telemetry {
    /// Reset all Norito telemetry buckets (columnar and compression).
    /// Intended for examples/benches/tests.
    pub fn reset_all() {
        crate::columnar::adaptive_metrics_reset();
        crate::core::compression_metrics_reset();
    }
    /// Build a compact JSON value aggregating columnar and compression telemetry.
    pub fn snapshot_json_value() -> crate::json::Value {
        let mut root = crate::json::Map::new();
        root.insert(
            "columnar".into(),
            crate::columnar::adaptive_metrics_json_value(),
        );
        root.insert(
            "compression".into(),
            crate::core::compression_metrics_json_value(),
        );
        crate::json::Value::Object(root)
    }
    /// Serialize the aggregated telemetry snapshot into a compact JSON string.
    pub fn snapshot_json_string() -> String {
        let v = snapshot_json_value();
        crate::json::to_string(&v).unwrap_or_else(|_| String::from("{}"))
    }
    /// JSON: compute fieldwise delta for the aggregated telemetry map.
    pub fn snapshot_delta_json(
        prev: &crate::json::Value,
        curr: &crate::json::Value,
    ) -> crate::json::Value {
        use crate::json::Value;
        let mut out = crate::json::Map::new();
        let empty = crate::json::Map::new();
        let p = prev.as_object().unwrap_or(&empty);
        let c = curr.as_object().unwrap_or(&empty);
        out.insert(
            "columnar".into(),
            crate::columnar::adaptive_metrics_delta_json(
                p.get("columnar").unwrap_or(&Value::Null),
                c.get("columnar").unwrap_or(&Value::Null),
            ),
        );
        out.insert(
            "compression".into(),
            crate::core::compression_metrics_delta_json(
                p.get("compression").unwrap_or(&Value::Null),
                c.get("compression").unwrap_or(&Value::Null),
            ),
        );
        Value::Object(out)
    }
}
/// Minimal JSON serialization/deserialization helpers without `serde`.
///
/// This module implements a compact JSON writer and a simple, recursive-descent
/// parser that covers a subset of JSON sufficient for benchmarking and common
/// Norito demos: numbers (integers and simple floats), booleans, strings with
/// escaping, `null`, arrays, and user-defined objects via manual trait impls.
///
/// Types implement [`JsonSerialize`] and/or [`JsonDeserialize`] to participate
/// in the JSON codec. Container impls are provided for `Option<T>` and
/// `Vec<T>`. Object encoding/decoding is done in user code by writing keys and
/// dispatching field decoders with the [`json::Parser`]. For zero‑copy streaming,
/// use the token [`json::Reader`] and convert borrowed string slices into owned
/// `String`s with [`json::unescape_json_string`] when needed.
///
/// Notes and limitations:
/// - The token `Reader` yields borrowed string slices without unescaping; users
///   should parse/unescape as needed.
/// - Unicode escapes (`\uXXXX`) are decoded to Unicode scalars, including
///   surrogate pairs (two `\u` sequences representing one code point) which are
///   combined into a single character when valid.
/// - Leading zeros in numbers are rejected to match JSON rules.
/// - Number parsing is conservative and aims for correctness over breadth for
///   benchmarking scenarios.
pub mod json {
    use std::cell::Cell;
    use url::Url;
    #[cfg(test)]
    mod decode_depth_tests;
    mod exact_string;
    mod key_codec;
    mod key_hash;
    mod value_depth;
    #[cfg(test)]
    mod value_depth_tests;
    pub use super::{
        JsonDeserialize as Deserialize, JsonDeserialize, JsonSerialize as Serialize, JsonSerialize,
    };
    pub use key_codec::{JsonKeyCodec, write_json_value_as_string_to};
    /// Maximum structural nesting accepted while constructing a JSON [`Value`].
    ///
    /// The extra structural level covers a required boundary envelope around a value at the
    /// codec's recursively owned value limit. Kotodama's larger logical type budget uses a flat
    /// node tape and therefore does not consume one JSON parser frame per logical type level.
    pub const MAX_JSON_VALUE_NESTING_DEPTH: usize = crate::core::MAX_VALUE_NESTING_DEPTH + 1;
    thread_local! {
        static OWNED_VALUE_DECODE_DEPTH: Cell<usize> = const { Cell::new(0) };
    }
    struct OwnedValueDecodeDepthGuard;
    impl OwnedValueDecodeDepthGuard {
        fn enter() -> Result<Self, Error> {
            OWNED_VALUE_DECODE_DEPTH.with(|depth| {
                let next = depth.get().saturating_add(1);
                if next > crate::core::MAX_VALUE_NESTING_DEPTH {
                    return Err(Error::NestingDepthExceeded {
                        depth: next,
                        limit: crate::core::MAX_VALUE_NESTING_DEPTH,
                        context: "owned JSON value",
                    });
                }
                depth.set(next);
                Ok(Self)
            })
        }
    }
    impl Drop for OwnedValueDecodeDepthGuard {
        fn drop(&mut self) {
            OWNED_VALUE_DECODE_DEPTH.with(|depth| {
                debug_assert!(depth.get() > 0, "owned JSON decode depth underflow");
                depth.set(depth.get().saturating_sub(1));
            });
        }
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum UnexpectedToken {
        Char(char),
        Eof,
    }
    impl std::fmt::Display for UnexpectedToken {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                UnexpectedToken::Char(c) => write!(f, "character `{c}`"),
                UnexpectedToken::Eof => write!(f, "end of input"),
            }
        }
    }
    // Dedicated error type for Norito JSON helpers (parser/writer/tape).
    #[derive(Debug, thiserror::Error, Clone)]
    pub enum Error {
        #[error("JSON error: {msg} at byte {byte} (line {line}, col {col})")]
        WithPos {
            msg: &'static str,
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unexpected {found} at byte {byte} (line {line}, col {col})")]
        UnexpectedCharacter {
            found: UnexpectedToken,
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected digits at byte {byte} (line {line}, col {col})")]
        ExpectedDigits {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected frac digits at byte {byte} (line {line}, col {col})")]
        ExpectedFracDigits {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected exp digits at byte {byte} (line {line}, col {col})")]
        ExpectedExpDigits {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unexpected value at byte {byte} (line {line}, col {col})")]
        UnexpectedValue {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unexpected quote at byte {byte} (line {line}, col {col})")]
        UnexpectedQuote {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unexpected comma at byte {byte} (line {line}, col {col})")]
        UnexpectedComma {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unexpected ':' at byte {byte} (line {line}, col {col})")]
        UnexpectedColon {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unexpected object end at byte {byte} (line {line}, col {col})")]
        UnexpectedObjectEnd {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unexpected array end at byte {byte} (line {line}, col {col})")]
        UnexpectedArrayEnd {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: u64 overflow at byte {byte} (line {line}, col {col})")]
        U64Overflow {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unterminated string at byte {byte} (line {line}, col {col})")]
        UnterminatedString {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unexpected eof at byte {byte} (line {line}, col {col})")]
        UnexpectedEof {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: eof escape at byte {byte} (line {line}, col {col})")]
        EofEscape {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: eof hex at byte {byte} (line {line}, col {col})")]
        EofHex {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: invalid hex at byte {byte} (line {line}, col {col})")]
        InvalidHex {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: control in string at byte {byte} (line {line}, col {col})")]
        ControlInString {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected null at byte {byte} (line {line}, col {col})")]
        ExpectedNull {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected bool at byte {byte} (line {line}, col {col})")]
        ExpectedBool {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: trailing characters at byte {byte} (line {line}, col {col})")]
        TrailingCharacters {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected object start at byte {byte} (line {line}, col {col})")]
        ExpectedObjectStart {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected object end at byte {byte} (line {line}, col {col})")]
        ExpectedObjectEnd {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected array start at byte {byte} (line {line}, col {col})")]
        ExpectedArrayStart {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected array end at byte {byte} (line {line}, col {col})")]
        ExpectedArrayEnd {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected key string at byte {byte} (line {line}, col {col})")]
        ExpectedKeyString {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected key quote at byte {byte} (line {line}, col {col})")]
        ExpectedKeyHashQuote {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: unterminated key at byte {byte} (line {line}, col {col})")]
        UnterminatedKey {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected ':' at byte {byte} (line {line}, col {col})")]
        ExpectedColon {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected , or ] at byte {byte} (line {line}, col {col})")]
        ExpectedCommaOrArrayEnd {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: expected , or }} at byte {byte} (line {line}, col {col})")]
        ExpectedCommaOrObjectEnd {
            byte: usize,
            line: usize,
            col: usize,
        },
        #[error("JSON error: invalid field `{field}`: {message}")]
        InvalidField { field: String, message: String },
        #[error("JSON error: missing field `{field}`")]
        MissingField { field: String },
        #[error("JSON error: unknown field `{field}`")]
        UnknownField { field: String },
        #[error("JSON error: duplicate field `{field}`")]
        DuplicateField { field: String },
        #[error("{context} nesting depth {depth} exceeds limit {limit}")]
        NestingDepthExceeded {
            depth: usize,
            limit: usize,
            context: &'static str,
        },
        /// A checked bound or resource owner refused work without recorded decoder fields.
        #[error("JSON decode resource limit exceeded")]
        DecodeResourceLimit,
        /// Exact unscoped binary decoder resource fields, without observer provenance.
        #[error(transparent)]
        DecodeResource(crate::core::DecodeResourceError),
        /// Original resource refusal retained across a canonical binary/JSON boundary.
        #[error(transparent)]
        ScopedDecodeResource(crate::core::ScopedDecodeResourceError),
        /// A fallible allocation needed by the JSON decoder failed without a recorded size.
        #[error("JSON decode allocation failed")]
        AllocationFailed,
        /// A known canonical feature has no implementation in the local decoder.
        #[error("unsupported feature: {0}")]
        UnsupportedFeature(&'static str),
        #[error("invalid utf8")]
        InvalidUtf8,
        #[error("{0}")]
        Message(String),
    }
    /// Take a required field from a derived object's presence slot.
    ///
    /// # Errors
    /// Returns the missing field's wire name if the decoder never saw its key.
    #[doc(hidden)]
    pub fn required_field<T>(slot: Option<T>, key: &str) -> Result<T, Error> {
        slot.ok_or_else(|| Error::missing_field(key))
    }

    impl Error {
        #[cold]
        #[inline(never)]
        pub fn missing_field(field: impl Into<String>) -> Self {
            Self::MissingField {
                field: field.into(),
            }
        }
        #[cold]
        #[inline(never)]
        pub fn duplicate_field(field: impl Into<String>) -> Self {
            Self::DuplicateField {
                field: field.into(),
            }
        }
        #[cold]
        #[inline(never)]
        pub fn unknown_field(field: impl Into<String>) -> Self {
            Self::UnknownField {
                field: field.into(),
            }
        }
        /// Return whether decoding stopped at a caller-provided resource bound.
        #[doc(hidden)]
        #[must_use]
        pub const fn is_decode_resource_limit(&self) -> bool {
            matches!(
                self,
                Self::DecodeResourceLimit
                    | Self::ScopedDecodeResource(_)
                    | Self::DecodeResource(_)
                    | Self::AllocationFailed
                    | Self::NestingDepthExceeded { .. }
            )
        }
        /// Preserve exact resource fields and any original private scope identity.
        ///
        /// Non-resource errors keep their terminal diagnostic; they never become allocator
        /// refusals. Field-only errors do not acquire a canonical observer identity.
        #[doc(hidden)]
        pub fn from_decode_resource(error: crate::core::Error) -> Self {
            match error {
                crate::core::Error::UnsupportedFeature(feature) => {
                    Self::UnsupportedFeature(feature)
                }
                crate::core::Error::ScopedDecodeResource(origin) => {
                    Self::ScopedDecodeResource(origin)
                }
                error => match error.decode_resource_error() {
                    Some(_) if cfg!(all(test, sumeragi_norito_mutation = "NC4")) => {
                        Self::DecodeResourceLimit
                    }
                    Some(resource) => Self::DecodeResource(resource),
                    None if cfg!(all(test, sumeragi_norito_mutation = "NC5")) => {
                        Self::AllocationFailed
                    }
                    None => Self::Message(error.to_string()),
                },
            }
        }
        /// Preserve an original scoped refusal when returning to binary decoding.
        ///
        /// Other JSON errors retain their JSON category. A native allocation failure has no
        /// recorded byte count; zero reports that unavailable size without inventing a scope.
        #[doc(hidden)]
        pub fn into_core_error(self) -> crate::core::Error {
            match self {
                Self::UnsupportedFeature(feature) => {
                    crate::core::Error::UnsupportedFeature(feature)
                }
                Self::ScopedDecodeResource(origin) => {
                    crate::core::Error::ScopedDecodeResource(origin)
                }
                Self::DecodeResource(resource) => resource.into(),
                Self::AllocationFailed => crate::core::Error::AllocationFailed { bytes: 0 },
                error => crate::core::Error::Json(error),
            }
        }
    }
    mod bounded;
    mod bounded_frame_hex;
    mod canonical;
    mod canonical_base64;
    mod escape;
    #[doc(hidden)]
    pub use canonical::validate_canonical_json_with_buffer;
    mod validated;
    pub use bounded::{
        BoundedJsonError, FastJsonWrite, JsonWriteSink, bounded_json_value_len_at_depth,
        to_json_bounded, to_json_bounded_boxed, visit_json_display_text, write_json_display_to,
        write_json_object_key_to, write_json_string_content_to, write_json_string_to,
        write_json_unbounded,
    };
    #[doc(hidden)]
    pub use bounded::{
        write_json_container, write_json_field_prefix, write_json_field_value,
        write_json_named_field, write_json_unit_variant, write_json_variant_header,
    };
    pub use bounded_frame_hex::{write_canonical_json_hex_to, write_frame_json_hex_to};
    #[doc(hidden)]
    pub use canonical_base64::{
        write_bare_norito_base64_json, write_bare_norito_base64_json_to, write_base64_json,
        write_base64_json_to, write_canonical_base64_json, write_canonical_base64_json_to,
        write_frame_base64_json_to, write_with_unbounded_sink,
    };
    #[doc(hidden)]
    pub use validated::write_validated_json_to;
    /// Stream bytes as one uppercase-hex JSON string through a checked sink.
    #[doc(hidden)]
    pub fn write_upper_hex_json_string_to(
        bytes: &[u8],
        output: &mut dyn JsonWriteSink,
    ) -> Result<(), BoundedJsonError> {
        bounded::write_hex_to(bytes, output)
    }
    impl From<String> for Error {
        fn from(s: String) -> Self {
            Error::Message(s)
        }
    }
    impl From<&str> for Error {
        fn from(s: &str) -> Self {
            Error::Message(s.to_owned())
        }
    }
    impl From<super::Error> for Error {
        fn from(e: super::Error) -> Self {
            Self::from_decode_resource(e)
        }
    }
    pub mod value {
        pub use super::RawValue;
        use super::{Error, Value, parse_value, to_json};
        pub fn to_raw_value(value: &Value) -> Result<Box<RawValue>, Error> {
            let json = to_json(value)?;
            Ok(Box::new(RawValue::from_string(json)))
        }
        pub fn from_raw_value(raw: &RawValue) -> Result<Value, Error> {
            parse_value(raw.get())
        }
        pub fn from_value<T: super::JsonDeserialize>(value: Value) -> Result<T, Error> {
            super::from_value(value)
        }
        pub fn to_value<T: super::JsonSerialize>(value: &T) -> Result<Value, Error> {
            super::to_value(value)
        }
    }
    // Diagnostic columns count bytes, even for offsets inside a UTF-8 scalar.
    #[cold]
    #[inline(never)]
    pub(crate) fn pos_from_offset(s: &str, pos: usize) -> (usize, usize, usize) {
        let mut line = 1;
        let mut col = 1;
        for &byte in &s.as_bytes()[..pos.min(s.len())] {
            if byte == b'\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
        }
        (pos, line, col)
    }
    pub mod native {
        use super::ValueIndex;
        use core::mem;
        use std::{collections::BTreeMap, ops::Index};
        #[derive(Debug, Clone, Copy)]
        pub enum Number {
            I64(i64),
            U64(u64),
            U128(u128),
            F64(f64),
        }
        const F64_TWO_POW_63: f64 = f64::from_bits((1023_u64 + 63) << 52);
        const F64_TWO_POW_64: f64 = f64::from_bits((1023_u64 + 64) << 52);
        const F64_TWO_POW_128: f64 = f64::from_bits((1023_u64 + 128) << 52);

        fn i64_equals_f64(integer: i64, float: f64) -> bool {
            float.is_finite()
                && float.fract() == 0.0
                && (-F64_TWO_POW_63..F64_TWO_POW_63).contains(&float)
                && (float as i64) == integer
        }

        fn u64_equals_f64(integer: u64, float: f64) -> bool {
            float.is_finite()
                && float.fract() == 0.0
                && (0.0..F64_TWO_POW_64).contains(&float)
                && (float as u64) == integer
        }

        fn u128_equals_f64(integer: u128, float: f64) -> bool {
            float.is_finite()
                && float.fract() == 0.0
                && (0.0..F64_TWO_POW_128).contains(&float)
                && (float as u128) == integer
        }

        impl Number {
            pub fn as_i64(&self) -> Option<i64> {
                match self {
                    Number::I64(v) => Some(*v),
                    Number::U64(v) => i64::try_from(*v).ok(),
                    Number::U128(v) => i64::try_from(*v).ok(),
                    Number::F64(_) => None,
                }
            }
            pub fn as_u64(&self) -> Option<u64> {
                match self {
                    Number::U64(v) => Some(*v),
                    Number::U128(v) => u64::try_from(*v).ok(),
                    Number::I64(v) if *v >= 0 => Some(*v as u64),
                    _ => None,
                }
            }
            pub fn as_u128(&self) -> Option<u128> {
                match self {
                    Number::U64(v) => Some(u128::from(*v)),
                    Number::U128(v) => Some(*v),
                    Number::I64(v) if *v >= 0 => Some(*v as u128),
                    _ => None,
                }
            }
            pub fn as_f64(&self) -> Option<f64> {
                match self {
                    Number::F64(v) => Some(*v),
                    Number::I64(v) => Some(*v as f64),
                    Number::U64(v) => Some(*v as f64),
                    Number::U128(v) => Some(*v as f64),
                }
            }
            pub fn from_f64(v: f64) -> Option<Self> {
                if v.is_finite() {
                    Some(Number::F64(v))
                } else {
                    None
                }
            }
        }
        impl From<i64> for Number {
            fn from(v: i64) -> Self {
                Number::I64(v)
            }
        }
        impl From<u64> for Number {
            fn from(v: u64) -> Self {
                Number::U64(v)
            }
        }
        impl From<u128> for Number {
            fn from(v: u128) -> Self {
                Number::U128(v)
            }
        }
        impl From<f64> for Number {
            fn from(v: f64) -> Self {
                Number::F64(v)
            }
        }
        impl PartialEq for Number {
            fn eq(&self, other: &Self) -> bool {
                match (self, other) {
                    (Number::I64(a), Number::I64(b)) => a == b,
                    (Number::U64(a), Number::U64(b)) => a == b,
                    (Number::U128(a), Number::U128(b)) => a == b,
                    (Number::F64(a), Number::F64(b)) => a == b,
                    (Number::I64(a), Number::U64(b)) => *a >= 0 && (*a as u64) == *b,
                    (Number::U64(a), Number::I64(b)) => *b >= 0 && *a == (*b as u64),
                    (Number::I64(a), Number::U128(b)) => *a >= 0 && (*a as u128) == *b,
                    (Number::U128(a), Number::I64(b)) => *b >= 0 && *a == (*b as u128),
                    (Number::U64(a), Number::U128(b)) => u128::from(*a) == *b,
                    (Number::U128(a), Number::U64(b)) => *a == u128::from(*b),
                    (Number::I64(a), Number::F64(b)) => i64_equals_f64(*a, *b),
                    (Number::F64(a), Number::I64(b)) => i64_equals_f64(*b, *a),
                    (Number::U64(a), Number::F64(b)) => u64_equals_f64(*a, *b),
                    (Number::F64(a), Number::U64(b)) => u64_equals_f64(*b, *a),
                    (Number::U128(a), Number::F64(b)) => u128_equals_f64(*a, *b),
                    (Number::F64(a), Number::U128(b)) => u128_equals_f64(*b, *a),
                }
            }
        }
        pub type Map = BTreeMap<String, Value>;
        fn decode_pointer_segment(segment: &str) -> Option<String> {
            if !segment.contains('~') {
                return Some(segment.to_owned());
            }
            let mut out = String::with_capacity(segment.len());
            let mut chars = segment.chars();
            while let Some(ch) = chars.next() {
                if ch == '~' {
                    match chars.next() {
                        Some('0') => out.push('~'),
                        Some('1') => out.push('/'),
                        _ => return None,
                    }
                } else {
                    out.push(ch);
                }
            }
            Some(out)
        }
        /// One owned native JSON value.
        ///
        /// Parsing and parse-error cleanup are iterative, but the public derived `Clone`, `Debug`,
        /// equality, and ordinary owner drop surfaces remain recursive. Callers handling
        /// adversarial values near [`super::MAX_JSON_VALUE_NESTING_DEPTH`] on a constrained stack
        /// must consume or dismantle them with an iterative walker or enforce their own shallower
        /// depth guard.
        #[derive(Debug, Clone, PartialEq)]
        pub enum Value {
            Null,
            Bool(bool),
            Number(Number),
            String(String),
            Array(Vec<Value>),
            Object(Map),
        }
        impl Eq for Value {}
        impl Value {
            pub fn is_null(&self) -> bool {
                matches!(self, Value::Null)
            }
            pub fn is_bool(&self) -> bool {
                matches!(self, Value::Bool(_))
            }
            pub fn is_number(&self) -> bool {
                matches!(self, Value::Number(_))
            }
            pub fn is_string(&self) -> bool {
                matches!(self, Value::String(_))
            }
            pub fn is_array(&self) -> bool {
                matches!(self, Value::Array(_))
            }
            pub fn is_object(&self) -> bool {
                matches!(self, Value::Object(_))
            }
            pub fn as_array(&self) -> Option<&Vec<Value>> {
                if let Value::Array(a) = self {
                    Some(a)
                } else {
                    None
                }
            }
            pub fn as_array_mut(&mut self) -> Option<&mut Vec<Value>> {
                if let Value::Array(a) = self {
                    Some(a)
                } else {
                    None
                }
            }
            pub fn as_object(&self) -> Option<&Map> {
                if let Value::Object(map) = self {
                    Some(map)
                } else {
                    None
                }
            }
            pub fn as_object_mut(&mut self) -> Option<&mut Map> {
                if let Value::Object(map) = self {
                    Some(map)
                } else {
                    None
                }
            }
            pub fn get<I>(&self, index: I) -> Option<&Value>
            where
                I: ValueIndex,
            {
                index.index_into(self)
            }
            pub fn get_mut<I>(&mut self, index: I) -> Option<&mut Value>
            where
                I: ValueIndex,
            {
                index.index_into_mut(self)
            }
            pub fn as_str(&self) -> Option<&str> {
                if let Value::String(s) = self {
                    Some(s)
                } else {
                    None
                }
            }
            pub fn as_bool(&self) -> Option<bool> {
                if let Value::Bool(b) = self {
                    Some(*b)
                } else {
                    None
                }
            }
            pub fn as_u64(&self) -> Option<u64> {
                if let Value::Number(n) = self {
                    n.as_u64()
                } else {
                    None
                }
            }
            pub fn as_u128(&self) -> Option<u128> {
                if let Value::Number(n) = self {
                    n.as_u128()
                } else {
                    None
                }
            }
            pub fn as_i64(&self) -> Option<i64> {
                if let Value::Number(n) = self {
                    n.as_i64()
                } else {
                    None
                }
            }
            pub fn as_f64(&self) -> Option<f64> {
                if let Value::Number(n) = self {
                    n.as_f64()
                } else {
                    None
                }
            }
            pub fn pointer(&self, pointer: &str) -> Option<&Value> {
                if pointer.is_empty() {
                    return Some(self);
                }
                if !pointer.starts_with('/') {
                    return None;
                }
                let mut current = self;
                for segment in pointer.split('/').skip(1) {
                    let key = decode_pointer_segment(segment)?;
                    match current {
                        Value::Object(map) => {
                            current = map.get(key.as_str())?;
                        }
                        Value::Array(arr) => {
                            let idx = key.parse::<usize>().ok()?;
                            current = arr.get(idx)?;
                        }
                        _ => return None,
                    }
                }
                Some(current)
            }
            pub fn pointer_mut(&mut self, pointer: &str) -> Option<&mut Value> {
                if pointer.is_empty() {
                    return Some(self);
                }
                if !pointer.starts_with('/') {
                    return None;
                }
                let mut current = self;
                for segment in pointer.split('/').skip(1) {
                    let key = decode_pointer_segment(segment)?;
                    match current {
                        Value::Object(map) => {
                            current = map.get_mut(key.as_str())?;
                        }
                        Value::Array(arr) => {
                            let idx = key.parse::<usize>().ok()?;
                            current = arr.get_mut(idx)?;
                        }
                        _ => return None,
                    }
                }
                Some(current)
            }
            pub fn take(&mut self) -> Value {
                mem::replace(self, Value::Null)
            }
        }
        impl From<bool> for Value {
            fn from(v: bool) -> Self {
                Value::Bool(v)
            }
        }
        impl From<u64> for Value {
            fn from(v: u64) -> Self {
                Value::Number(Number::U64(v))
            }
        }
        impl From<u128> for Value {
            fn from(v: u128) -> Self {
                Value::Number(Number::U128(v))
            }
        }
        impl From<u32> for Value {
            fn from(v: u32) -> Self {
                Value::Number(Number::U64(v as u64))
            }
        }
        impl From<u16> for Value {
            fn from(v: u16) -> Self {
                Value::Number(Number::U64(v as u64))
            }
        }
        impl From<u8> for Value {
            fn from(v: u8) -> Self {
                Value::Number(Number::U64(v as u64))
            }
        }
        impl From<i64> for Value {
            fn from(v: i64) -> Self {
                Value::Number(Number::I64(v))
            }
        }
        impl From<i32> for Value {
            fn from(v: i32) -> Self {
                Value::Number(Number::I64(v as i64))
            }
        }
        impl From<i16> for Value {
            fn from(v: i16) -> Self {
                Value::Number(Number::I64(v as i64))
            }
        }
        impl From<i8> for Value {
            fn from(v: i8) -> Self {
                Value::Number(Number::I64(v as i64))
            }
        }
        impl From<usize> for Value {
            fn from(v: usize) -> Self {
                Value::Number(Number::U64(v as u64))
            }
        }
        impl From<isize> for Value {
            fn from(v: isize) -> Self {
                Value::Number(Number::I64(v as i64))
            }
        }
        impl From<f64> for Value {
            fn from(v: f64) -> Self {
                Value::Number(Number::F64(v))
            }
        }
        impl From<String> for Value {
            fn from(v: String) -> Self {
                Value::String(v)
            }
        }
        impl From<&str> for Value {
            fn from(v: &str) -> Self {
                Value::String(v.to_string())
            }
        }
        impl From<Vec<Value>> for Value {
            fn from(v: Vec<Value>) -> Self {
                Value::Array(v)
            }
        }
        impl From<Map> for Value {
            fn from(map: Map) -> Self {
                Value::Object(map)
            }
        }
        static NULL: Value = Value::Null;
        impl Index<&str> for Value {
            type Output = Value;
            fn index(&self, index: &str) -> &Self::Output {
                if let Value::Object(map) = self {
                    map.get(index).unwrap_or(&NULL)
                } else {
                    &NULL
                }
            }
        }
        impl Index<usize> for Value {
            type Output = Value;
            fn index(&self, idx: usize) -> &Self::Output {
                if let Value::Array(a) = self {
                    a.get(idx).unwrap_or(&NULL)
                } else {
                    &NULL
                }
            }
        }
    }
    pub trait ValueIndex {
        fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value>;
        fn index_into_mut<'a>(&self, value: &'a mut Value) -> Option<&'a mut Value>;
    }
    impl ValueIndex for &str {
        fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value> {
            if let Value::Object(map) = value {
                map.get(*self)
            } else {
                None
            }
        }
        fn index_into_mut<'a>(&self, value: &'a mut Value) -> Option<&'a mut Value> {
            if let Value::Object(map) = value {
                map.get_mut(*self)
            } else {
                None
            }
        }
    }
    impl ValueIndex for String {
        fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value> {
            if let Value::Object(map) = value {
                map.get(self.as_str())
            } else {
                None
            }
        }
        fn index_into_mut<'a>(&self, value: &'a mut Value) -> Option<&'a mut Value> {
            if let Value::Object(map) = value {
                map.get_mut(self.as_str())
            } else {
                None
            }
        }
    }
    impl ValueIndex for usize {
        fn index_into<'a>(&self, value: &'a Value) -> Option<&'a Value> {
            if let Value::Array(arr) = value {
                arr.get(*self)
            } else {
                None
            }
        }
        fn index_into_mut<'a>(&self, value: &'a mut Value) -> Option<&'a mut Value> {
            if let Value::Array(arr) = value {
                arr.get_mut(*self)
            } else {
                None
            }
        }
    }
    pub type Map = native::Map;
    pub type Number = native::Number;
    pub type Value = native::Value;
    #[macro_export]
    macro_rules! json {
        (null) => { $crate::json::Value::Null };
        ([$($elem:tt),* $(,)?]) => {{
            let values = vec![$($crate::json!($elem)),*];
            $crate::json::Value::Array(values)
        }};
        ({$($key:literal : $val:tt),* $(,)?}) => {{
            let mut map = $crate::json::Map::new();
            $( map.insert($key.to_string(), $crate::json!($val)); )*
            $crate::json::Value::Object(map)
        }};
        ($other:expr) => {{
            match $crate::json::to_value(&$other) {
                Ok(value) => value,
                Err(err) => panic!("norito::json! failed to serialize expression: {err}"),
            }
        }};
    }
    mod schema_support {
        use super::{JsonSerialize, Map, Number, Value};
        use core::any::TypeId;
        use iroha_schema::{
            ArrayMeta, BitmapMask, BitmapMeta, EnumMeta, EnumVariant, FixedMeta, FloatMode, Ident,
            IntMode, IntoSchema, MapMeta, MetaMap, MetaMapEntry, Metadata, NamedFieldsMeta,
            ResultMeta, TypeId as SchemaTypeId, UnnamedFieldsMeta,
        };
        use std::collections::{BTreeMap, btree_map::Entry as BTreeEntry};
        type EntryMap = BTreeMap<TypeId, MetaMapEntry>;
        impl JsonSerialize for MetaMap {
            fn json_serialize(&self, out: &mut String) {
                let entries: EntryMap = self.clone().into_iter().collect();
                let mut sorted: BTreeMap<String, Value> = BTreeMap::new();
                let mut duplicates: BTreeMap<String, Vec<Value>> = BTreeMap::new();
                for entry in entries.values() {
                    let value = metadata_to_value(&entry.metadata, &entries);
                    match sorted.entry(entry.type_name.clone()) {
                        BTreeEntry::Vacant(slot) => {
                            slot.insert(value);
                        }
                        BTreeEntry::Occupied(slot) => {
                            if slot.get() != &value {
                                let dup = duplicates
                                    .entry(entry.type_name.clone())
                                    .or_insert_with(|| vec![slot.get().clone()]);
                                dup.push(value);
                            }
                        }
                    }
                }
                assert!(
                    duplicates.is_empty(),
                    "Duplicate type names: {duplicates:#?}"
                );
                let mut map = Map::new();
                for (type_name, value) in sorted {
                    map.insert(type_name, value);
                }
                Value::Object(map).json_serialize(out);
            }
        }
        fn metadata_to_value(meta: &Metadata, entries: &EntryMap) -> Value {
            match meta {
                Metadata::String => {
                    Value::String(lookup(entries, TypeId::of::<String>(), "Metadata::String"))
                }
                Metadata::Bool => {
                    Value::String(lookup(entries, TypeId::of::<bool>(), "Metadata::Bool"))
                }
                Metadata::Option(inner) => single_entry(
                    "Option",
                    Value::String(lookup(entries, *inner, "Metadata::Option")),
                ),
                Metadata::Int(mode) => single_entry("Int", int_mode_to_value(*mode)),
                Metadata::Float(mode) => single_entry("Float", float_mode_to_value(*mode)),
                Metadata::Tuple(tuple) => tuple_metadata_to_value(tuple, entries),
                Metadata::Struct(named) => {
                    single_entry("Struct", struct_fields_to_value(named, entries))
                }
                Metadata::Enum(enum_meta) => {
                    single_entry("Enum", enum_variants_to_value(enum_meta, entries))
                }
                Metadata::FixedPoint(fixed) => {
                    single_entry("FixedPoint", fixed_meta_to_value(fixed, entries))
                }
                Metadata::Array(array) => {
                    single_entry("Array", array_meta_to_value(array, entries))
                }
                Metadata::Vec(vec_meta) => single_entry(
                    "Vec",
                    Value::String(lookup(entries, vec_meta.ty, "Metadata::Vec")),
                ),
                Metadata::Map(map_meta) => {
                    single_entry("Map", map_meta_to_value(map_meta, entries))
                }
                Metadata::Result(result) => {
                    single_entry("Result", result_meta_to_value(result, entries))
                }
                Metadata::Bitmap(bitmap) => {
                    single_entry("Bitmap", bitmap_meta_to_value(bitmap, entries))
                }
            }
        }
        fn lookup(entries: &EntryMap, type_id: TypeId, context: &'static str) -> String {
            entries
                .get(&type_id)
                .map(|entry| entry.type_name.clone())
                .unwrap_or_else(|| {
                    panic!("Failed to find type id `{type_id:?}` while serializing {context}")
                })
        }
        fn tuple_metadata_to_value(meta: &UnnamedFieldsMeta, entries: &EntryMap) -> Value {
            match meta.types.as_slice() {
                [] => Value::Null,
                [ty] => Value::String(lookup(entries, *ty, "Tuple::Single")),
                types => {
                    let items = types
                        .iter()
                        .map(|ty| Value::String(lookup(entries, *ty, "Tuple::Multi")))
                        .collect();
                    single_entry("Tuple", Value::Array(items))
                }
            }
        }
        fn struct_fields_to_value(meta: &NamedFieldsMeta, entries: &EntryMap) -> Value {
            let mut out = Vec::with_capacity(meta.declarations.len());
            for decl in &meta.declarations {
                let mut field = Map::new();
                field.insert("name".to_owned(), Value::String(decl.name.clone()));
                field.insert(
                    "type".to_owned(),
                    Value::String(lookup(entries, decl.ty, "StructDecl")),
                );
                out.push(Value::Object(field));
            }
            Value::Array(out)
        }
        fn enum_variants_to_value(meta: &EnumMeta, entries: &EntryMap) -> Value {
            let mut out = Vec::with_capacity(meta.variants.len());
            for EnumVariant {
                tag,
                discriminant,
                ty,
            } in &meta.variants
            {
                let mut variant = Map::new();
                variant.insert("tag".to_owned(), Value::String(tag.clone()));
                variant.insert(
                    "discriminant".to_owned(),
                    Value::from(u64::from(*discriminant)),
                );
                if let Some(type_id) = ty {
                    variant.insert(
                        "type".to_owned(),
                        Value::String(lookup(entries, *type_id, "EnumDecl")),
                    );
                }
                out.push(Value::Object(variant));
            }
            Value::Array(out)
        }
        fn fixed_meta_to_value(meta: &FixedMeta, entries: &EntryMap) -> Value {
            let mut obj = Map::new();
            obj.insert(
                "base".to_owned(),
                Value::String(lookup(entries, meta.base, "FixedPoint::base")),
            );
            obj.insert(
                "decimal_places".to_owned(),
                Value::from(u64::from(meta.decimal_places)),
            );
            Value::Object(obj)
        }
        fn array_meta_to_value(meta: &ArrayMeta, entries: &EntryMap) -> Value {
            let mut obj = Map::new();
            obj.insert(
                "type".to_owned(),
                Value::String(lookup(entries, meta.ty, "ArrayMeta::type")),
            );
            obj.insert("len".to_owned(), u128_to_value(meta.len));
            Value::Object(obj)
        }
        fn map_meta_to_value(meta: &MapMeta, entries: &EntryMap) -> Value {
            let mut obj = Map::new();
            obj.insert(
                "key".to_owned(),
                Value::String(lookup(entries, meta.key, "MapMeta::key")),
            );
            obj.insert(
                "value".to_owned(),
                Value::String(lookup(entries, meta.value, "MapMeta::value")),
            );
            Value::Object(obj)
        }
        fn result_meta_to_value(meta: &ResultMeta, entries: &EntryMap) -> Value {
            let mut obj = Map::new();
            obj.insert(
                "ok".to_owned(),
                Value::String(lookup(entries, meta.ok, "ResultMeta::ok")),
            );
            obj.insert(
                "err".to_owned(),
                Value::String(lookup(entries, meta.err, "ResultMeta::err")),
            );
            Value::Object(obj)
        }
        fn bitmap_meta_to_value(meta: &BitmapMeta, entries: &EntryMap) -> Value {
            let mut obj = Map::new();
            obj.insert(
                "repr".to_owned(),
                Value::String(lookup(entries, meta.repr, "BitmapMeta::repr")),
            );
            obj.insert("masks".to_owned(), bitmap_masks_to_value(&meta.masks));
            Value::Object(obj)
        }
        fn bitmap_masks_to_value(masks: &[BitmapMask]) -> Value {
            let mut out = Vec::with_capacity(masks.len());
            for mask in masks {
                let mut obj = Map::new();
                obj.insert("name".to_owned(), Value::String(mask.name.clone()));
                obj.insert("mask".to_owned(), Value::from(mask.mask));
                out.push(Value::Object(obj));
            }
            Value::Array(out)
        }
        fn int_mode_to_value(mode: IntMode) -> Value {
            match mode {
                IntMode::FixedWidth => Value::String("FixedWidth".to_owned()),
                IntMode::Compact => Value::String("Compact".to_owned()),
            }
        }
        fn float_mode_to_value(mode: FloatMode) -> Value {
            match mode {
                FloatMode::Binary32 => Value::String("Binary32".to_owned()),
                FloatMode::Binary64 => Value::String("Binary64".to_owned()),
            }
        }
        #[inline]
        fn type_name_of<T>() -> Ident {
            core::any::type_name::<T>().to_owned()
        }
        impl SchemaTypeId for Number {
            fn id() -> Ident {
                type_name_of::<Self>()
            }
        }
        impl IntoSchema for Number {
            fn type_name() -> Ident {
                type_name_of::<Self>()
            }
            fn update_schema_map(map: &mut MetaMap) {
                if map.contains_key::<Self>() {
                    return;
                }
                let variants = vec![
                    EnumVariant {
                        tag: "I64".to_owned(),
                        discriminant: 0,
                        ty: Some(TypeId::of::<i64>()),
                    },
                    EnumVariant {
                        tag: "U64".to_owned(),
                        discriminant: 1,
                        ty: Some(TypeId::of::<u64>()),
                    },
                    EnumVariant {
                        tag: "U128".to_owned(),
                        discriminant: 2,
                        ty: Some(TypeId::of::<u128>()),
                    },
                    EnumVariant {
                        tag: "F64".to_owned(),
                        discriminant: 3,
                        ty: Some(TypeId::of::<f64>()),
                    },
                ];
                map.insert::<Self>(Metadata::Enum(EnumMeta { variants }));
                <i64 as IntoSchema>::update_schema_map(map);
                <u64 as IntoSchema>::update_schema_map(map);
                <u128 as IntoSchema>::update_schema_map(map);
                <f64 as IntoSchema>::update_schema_map(map);
            }
        }
        impl SchemaTypeId for Value {
            fn id() -> Ident {
                type_name_of::<Self>()
            }
        }
        impl IntoSchema for Value {
            fn type_name() -> Ident {
                type_name_of::<Self>()
            }
            fn update_schema_map(map: &mut MetaMap) {
                if map.contains_key::<Self>() {
                    return;
                }
                let variants = vec![
                    EnumVariant {
                        tag: "Null".to_owned(),
                        discriminant: 0,
                        ty: None,
                    },
                    EnumVariant {
                        tag: "Bool".to_owned(),
                        discriminant: 1,
                        ty: Some(TypeId::of::<bool>()),
                    },
                    EnumVariant {
                        tag: "Number".to_owned(),
                        discriminant: 2,
                        ty: Some(TypeId::of::<Number>()),
                    },
                    EnumVariant {
                        tag: "String".to_owned(),
                        discriminant: 3,
                        ty: Some(TypeId::of::<String>()),
                    },
                    EnumVariant {
                        tag: "Array".to_owned(),
                        discriminant: 4,
                        ty: Some(TypeId::of::<Vec<Value>>()),
                    },
                    EnumVariant {
                        tag: "Object".to_owned(),
                        discriminant: 5,
                        ty: Some(TypeId::of::<Map>()),
                    },
                ];
                map.insert::<Self>(Metadata::Enum(EnumMeta { variants }));
                <bool as IntoSchema>::update_schema_map(map);
                <Number as IntoSchema>::update_schema_map(map);
                <String as IntoSchema>::update_schema_map(map);
                <Vec<Value> as IntoSchema>::update_schema_map(map);
                <std::collections::BTreeMap<String, Value> as IntoSchema>::update_schema_map(map);
            }
        }
        fn u128_to_value(len: u128) -> Value {
            Value::from(len)
        }
        fn single_entry(key: &str, value: Value) -> Value {
            let mut map = Map::new();
            map.insert(key.to_owned(), value);
            Value::Object(map)
        }
    }
    /// Compute a compile-time key hash for JSON object field dispatch.
    ///
    /// The hash function mirrors `TapeWalker::read_key_hash` on plain ASCII keys without escapes.
    /// For typical field identifiers (letters, digits, `_`), this matches exactly. When the
    /// `crc-key-hash` feature is enabled we use a software CRC32C update and widen to 64 bits using
    /// a fixed avalanche to minimize collisions. Otherwise we default to 64-bit FNV-1a.
    pub const fn key_hash_const(s: &str) -> u64 {
        key_hash::hash_const(s)
    }

    #[inline]
    fn write_f64_json(x: f64, out: &mut String) {
        if !x.is_finite() {
            out.push_str("null");
            return;
        }
        let mut buffer = ryu::Buffer::new();
        let formatted = buffer.format_finite(x);
        if let Some(exp_index) = formatted.as_bytes().iter().position(|byte| *byte == b'e') {
            out.push_str(&formatted[..=exp_index]);
            match formatted.as_bytes().get(exp_index + 1) {
                Some(b'+') | Some(b'-') => out.push_str(&formatted[exp_index + 1..]),
                Some(_) => {
                    out.push('+');
                    out.push_str(&formatted[exp_index + 1..]);
                }
                None => {}
            }
        } else {
            out.push_str(formatted);
        }
    }
    // Native variants for Value
    fn write_value_to_string(v: &Value, out: &mut String, pretty: bool, depth: usize) {
        use native::Value as V;
        enum Task<'a> {
            Value(&'a Value, usize),
            Array {
                values: &'a [Value],
                index: usize,
                depth: usize,
            },
            Object {
                entries: std::collections::btree_map::Iter<'a, String, Value>,
                first: bool,
                depth: usize,
            },
        }
        fn write_line_indent(out: &mut String, depth: usize) {
            out.push('\n');
            for _ in 0..depth {
                out.push_str("  ");
            }
        }
        let mut tasks = vec![Task::Value(v, depth)];
        while let Some(task) = tasks.pop() {
            match task {
                Task::Value(value, depth) => match value {
                    V::Null => out.push_str("null"),
                    V::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
                    V::Number(value) => match value {
                        native::Number::I64(value) => out.push_str(&value.to_string()),
                        native::Number::U64(value) => out.push_str(&value.to_string()),
                        native::Number::U128(value) => out.push_str(&value.to_string()),
                        native::Number::F64(value) => write_f64_json(*value, out),
                    },
                    V::String(value) => write_json_string(value, out),
                    V::Array(values) => {
                        out.push('[');
                        if values.is_empty() {
                            out.push(']');
                        } else {
                            tasks.push(Task::Array {
                                values,
                                index: 0,
                                depth,
                            });
                        }
                    }
                    V::Object(values) => {
                        out.push('{');
                        if values.is_empty() {
                            out.push('}');
                        } else {
                            tasks.push(Task::Object {
                                entries: values.iter(),
                                first: true,
                                depth,
                            });
                        }
                    }
                },
                Task::Array {
                    values,
                    index,
                    depth,
                } => {
                    let Some(value) = values.get(index) else {
                        if pretty {
                            write_line_indent(out, depth);
                        }
                        out.push(']');
                        continue;
                    };
                    if index != 0 {
                        out.push(',');
                    }
                    if pretty {
                        write_line_indent(out, depth + 1);
                    }
                    tasks.push(Task::Array {
                        values,
                        index: index + 1,
                        depth,
                    });
                    tasks.push(Task::Value(value, depth + 1));
                }
                Task::Object {
                    mut entries,
                    first,
                    depth,
                } => {
                    let Some((key, value)) = entries.next() else {
                        if pretty {
                            write_line_indent(out, depth);
                        }
                        out.push('}');
                        continue;
                    };
                    if !first {
                        out.push(',');
                    }
                    if pretty {
                        write_line_indent(out, depth + 1);
                    }
                    write_json_string(key, out);
                    out.push(':');
                    if pretty {
                        out.push(' ');
                    }
                    tasks.push(Task::Object {
                        entries,
                        first: false,
                        depth,
                    });
                    tasks.push(Task::Value(value, depth + 1));
                }
            }
        }
    }
    /// serde-style API: serialize any `JsonSerialize` payload to a compact string.
    pub fn to_string<T: JsonSerialize + ?Sized>(value: &T) -> Result<String, Error> {
        to_json(value)
    }
    /// serde-style API: serialize any `JsonSerialize` payload to a pretty string.
    pub fn to_string_pretty<T: JsonSerialize + ?Sized>(value: &T) -> Result<String, Error> {
        to_json_pretty(value)
    }
    pub fn to_vec<T: JsonSerialize + ?Sized>(value: &T) -> Result<Vec<u8>, Error> {
        Ok(to_json(value)?.into_bytes())
    }
    /// serde-style API: serialize to a pretty-printed `Vec<u8>` (alloc-only helper).
    pub fn to_vec_pretty<T: JsonSerialize + ?Sized>(value: &T) -> Result<Vec<u8>, Error> {
        Ok(to_json_pretty(value)?.into_bytes())
    }
    /// Parse a typed value directly from `&str` using Norito's native JSON stack.
    ///
    /// This path intentionally avoids first constructing a recursive [`Value`]
    /// tree, reducing allocations and allowing type-specific depth guards to
    /// reject hostile input before domain objects are returned.
    pub fn from_str<T: JsonDeserialize>(s: &str) -> Result<T, Error> {
        from_json(s)
    }
    /// Parse from a UTF‑8 byte slice using Norito's native parser.
    ///
    /// This is the byte-slice counterpart of the direct typed [`from_str`]
    /// path and does not build an owned [`Value`] intermediate.
    pub fn from_slice<T: JsonDeserialize>(bytes: &[u8]) -> Result<T, Error> {
        let s = std::str::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)?;
        from_str(s)
    }
    /// Alias for `from_slice` for convenience.
    pub fn from_bytes<T: JsonDeserialize>(bytes: &[u8]) -> Result<T, Error> {
        from_slice(bytes)
    }
    /// Convert a native JSON `Value` into `T` using `JsonDeserialize`.
    pub fn from_value<T: JsonDeserialize>(v: Value) -> Result<T, Error> {
        let result = value_depth::ensure(&v).and_then(|()| T::json_from_value(&v));
        drop_json_value_iteratively(v);
        result
    }
    /// Convert `value` into a native JSON `Value` using `JsonSerialize`.
    pub fn to_value<T: JsonSerialize + ?Sized>(value: &T) -> Result<Value, Error> {
        let json = to_json(value)?;
        parse_value(&json)
    }
    /// Convenience: parse a JSON `Value` from `&str` using Norito's parser.
    pub fn parse_value(s: &str) -> Result<Value, Error> {
        let mut parser = super::json::Parser::new(s);
        let mut value = IterativeValueDropGuard::new(parse_value_internal(&mut parser, 1)?);
        parser.skip_ws();
        if !parser.eof() {
            let (byte, line, col) = parser.pos_meta(parser.position());
            return Err(Error::TrailingCharacters { byte, line, col });
        }
        Ok(value.take())
    }
    /// Validate one complete JSON document without constructing an owned recursive [`Value`] tree.
    ///
    /// This uses the same bounded grammar as [`parse_value`], including strict
    /// number, escape, surrogate, duplicate-key, and trailing-byte checks.
    pub fn validate_json(s: &str) -> Result<(), Error> {
        validate_json_at_depth(s, 1)
    }
    /// Validate one complete JSON document whose root will be embedded at
    /// `root_depth` in a larger document.
    ///
    /// The root of a standalone document has depth 1. Callers that splice a validated fragment into
    /// an already-open object or array pass the fragment's eventual root depth so the global V1
    /// nesting limit remains enforceable without allocating the enclosing document.
    #[doc(hidden)]
    pub fn validate_json_at_depth(s: &str, root_depth: usize) -> Result<(), Error> {
        if root_depth == 0 {
            return Err(Error::Message(
                "JSON root depth must be at least 1".to_owned(),
            ));
        }
        let mut parser = Parser::new(s);
        parser.skip_value_at_depth(root_depth)?;
        parser.skip_ws();
        if !parser.eof() {
            let (byte, line, col) = parser.pos_meta(parser.position());
            return Err(Error::TrailingCharacters { byte, line, col });
        }
        Ok(())
    }
    fn ensure_json_value_depth(depth: usize) -> Result<(), Error> {
        if depth > MAX_JSON_VALUE_NESTING_DEPTH {
            return Err(Error::NestingDepthExceeded {
                depth,
                limit: MAX_JSON_VALUE_NESTING_DEPTH,
                context: "JSON value",
            });
        }
        if cfg!(all(test, sumeragi_norito_mutation = "NC6")) {
            return Ok(());
        }
        // JSON counts its root at one; the shared budget counts nested values beyond it.
        crate::core::checked_decode_depth(depth.saturating_sub(1))
            .map(|_| ())
            .map_err(Error::from_decode_resource)
    }
    fn try_decode_vec_with_capacity<T>(entries: usize) -> Result<Vec<T>, Error> {
        let requested_bytes = entries
            .checked_mul(core::mem::size_of::<T>())
            .ok_or_else(|| Error::DecodeResourceLimit)?;
        crate::core::reserve_decode_allocation(requested_bytes)
            .map_err(Error::from_decode_resource)?;
        exact_string::allocate(entries)
    }
    fn check_json_string_length(length: usize) -> Result<(), Error> {
        if cfg!(all(test, sumeragi_norito_mutation = "NC14")) {
            return Ok(());
        }
        let length = u64::try_from(length).map_err(|_| Error::DecodeResourceLimit)?;
        crate::core::check_decode_field_length(length).map_err(Error::from_decode_resource)
    }
    fn try_decode_string_copy(value: &str) -> Result<String, Error> {
        check_json_string_length(value.len())?;
        crate::core::reserve_decode_allocation(value.len()).map_err(Error::from_decode_resource)?;
        let mut decoded = exact_string::allocate(value.len())?;
        decoded.extend_from_slice(value.as_bytes());
        // SAFETY: `value` is UTF-8 and was copied without modification.
        Ok(unsafe { String::from_utf8_unchecked(decoded) })
    }
    mod number;
    mod value_drop;
    pub use value_drop::drop_json_value_iteratively;
    use value_drop::{IterativeValueDropGuard, ValueParseFrame, ValueParseState};
    fn parse_value_internal(p: &mut Parser<'_>, depth: usize) -> Result<Value, Error> {
        enum AttachAction {
            ParseNext(usize),
            Close,
        }
        p.skip_ws();
        let (profile, _) = preflight::value_profile_at_depth(p.input(), p.position(), depth)
            .map_err(|error| p.lexical_preflight_error(error))?;
        ensure_json_value_depth(profile.max_nesting_depth())?;
        let frame_capacity = profile.max_nesting_depth().saturating_sub(depth);
        let mut state = ValueParseState::with_frame_capacity(frame_capacity)?;
        let mut next_depth = depth;
        'parse: loop {
            ensure_json_value_depth(next_depth)?;
            p.skip_ws();
            state.completed = match p.peek() {
                Some(b'"') => Some(Value::String(p.parse_string()?)),
                Some(b'n') => {
                    p.parse_null()?;
                    Some(Value::Null)
                }
                Some(b't') | Some(b'f') => Some(Value::Bool(p.parse_bool()?)),
                Some(b'[') => {
                    let entries = p.preflight_container_entries(b'[')?;
                    let values = try_decode_vec_with_capacity(entries)?;
                    p.bump();
                    p.skip_ws();
                    if p.peek() == Some(b']') {
                        p.bump();
                        Some(Value::Array(values))
                    } else {
                        let child_depth = next_depth.saturating_add(1);
                        state.frames.push(ValueParseFrame::Array {
                            values,
                            child_depth,
                        });
                        next_depth = child_depth;
                        continue 'parse;
                    }
                }
                Some(b'{') => {
                    let entries = p.preflight_container_entries(b'{')?;
                    crate::core::reserve_decode_btree_allocation::<String, Value>(entries)
                        .map_err(Error::from_decode_resource)?;
                    p.bump();
                    p.skip_ws();
                    if p.peek() == Some(b'}') {
                        p.bump();
                        Some(Value::Object(Map::new()))
                    } else {
                        let key = p.parse_object_key()?;
                        let child_depth = next_depth.saturating_add(1);
                        state.frames.push(ValueParseFrame::Object {
                            values: Map::new(),
                            key: Some(key),
                            child_depth,
                        });
                        next_depth = child_depth;
                        continue 'parse;
                    }
                }
                Some(b'-') | Some(b'0'..=b'9') => {
                    Some(Value::Number(number::parse(p, number::Target::Value)?))
                }
                Some(_) => return Err(p.err_unexpected_char()),
                None => {
                    let (byte, line, col) = p.pos_meta(p.position());
                    return Err(Error::UnexpectedEof { byte, line, col });
                }
            };
            loop {
                let mut completed = IterativeValueDropGuard::new(state.take_completed());
                if state.frames.is_empty() {
                    return Ok(completed.take());
                }
                let action = match state
                    .frames
                    .last_mut()
                    .expect("non-empty iterative JSON frame stack")
                {
                    ValueParseFrame::Array {
                        values,
                        child_depth,
                    } => {
                        values.push(completed.take());
                        p.skip_ws();
                        match p.peek() {
                            Some(b',') => {
                                p.bump();
                                p.skip_ws();
                                AttachAction::ParseNext(*child_depth)
                            }
                            Some(b']') => {
                                p.bump();
                                AttachAction::Close
                            }
                            _ => {
                                let (byte, line, col) = p.pos_meta(p.position());
                                return Err(Error::ExpectedCommaOrArrayEnd { byte, line, col });
                            }
                        }
                    }
                    ValueParseFrame::Object {
                        values,
                        key: pending_key,
                        child_depth,
                    } => {
                        let key = pending_key
                            .take()
                            .expect("iterative JSON object frame has no pending key");
                        if values.contains_key(&key) {
                            return Err(Error::duplicate_field(key));
                        }
                        values.insert(key, completed.take());
                        p.skip_ws();
                        match p.peek() {
                            Some(b',') => {
                                p.bump();
                                p.skip_ws();
                                *pending_key = Some(p.parse_object_key()?);
                                AttachAction::ParseNext(*child_depth)
                            }
                            Some(b'}') => {
                                p.bump();
                                AttachAction::Close
                            }
                            _ => {
                                let (byte, line, col) = p.pos_meta(p.position());
                                return Err(Error::ExpectedCommaOrObjectEnd { byte, line, col });
                            }
                        }
                    }
                };
                match action {
                    AttachAction::ParseNext(depth) => {
                        next_depth = depth;
                        continue 'parse;
                    }
                    AttachAction::Close => {
                        let frame = state
                            .frames
                            .pop()
                            .expect("iterative JSON frame stack became empty");
                        state.completed = Some(frame.finish());
                    }
                }
            }
        }
    }
    /// Convenience: parse a JSON `Value` from a byte slice.
    pub fn from_slice_value(bytes: &[u8]) -> Result<Value, Error> {
        let s = std::str::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)?;
        parse_value(s)
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::json;
        #[test]
        fn core_resource_errors_roundtrip_exact_fields_without_fresh_scope() {
            use crate::core::{
                DecodeAttemptErrorKind, DecodeResourceError, classify_decode_attempt,
            };
            let originals = [
                DecodeResourceError::ArchiveLengthExceeded {
                    length: 29,
                    limit: 23,
                },
                DecodeResourceError::SequenceLengthExceeded {
                    length: 7,
                    limit: 5,
                },
                DecodeResourceError::FieldLengthExceeded {
                    length: 19,
                    limit: 17,
                },
                DecodeResourceError::TotalElementsExceeded {
                    attempted: 13,
                    limit: 11,
                },
                DecodeResourceError::TotalAllocationExceeded {
                    attempted: 137,
                    limit: 131,
                },
                DecodeResourceError::AllocationFailed { bytes: 149 },
                DecodeResourceError::NestingDepthExceeded {
                    depth: 3,
                    limit: 2,
                    context: "typed JSON fixture",
                },
            ];
            for original in originals {
                let implicit = Error::from(crate::Error::from(original));
                assert!(
                    implicit.is_decode_resource_limit(),
                    "JSON must retain every actual resource refusal field without a scope"
                );
                assert_eq!(
                    implicit.into_core_error().decode_resource_error(),
                    Some(original),
                    "JSON must retain every actual resource refusal field without a scope"
                );
                let error = Error::from_decode_resource(original.into());
                assert!(error.is_decode_resource_limit());
                let restored = error.into_core_error();
                assert_eq!(
                    restored.decode_resource_error(),
                    Some(original),
                    "JSON must retain every actual resource refusal field without a scope"
                );
                let expected = if matches!(original, DecodeResourceError::AllocationFailed { .. }) {
                    DecodeAttemptErrorKind::Allocator
                } else {
                    DecodeAttemptErrorKind::Invalid
                };
                assert_eq!(
                    classify_decode_attempt(|| Err::<(), _>(restored))
                        .unwrap_err()
                        .kind(),
                    expected,
                    "copied resource fields cannot establish an enclosing observer origin"
                );
            }
        }
        #[test]
        fn known_unsupported_feature_retains_binary_json_error_identity() {
            let feature = "known canonical test algorithm";
            let json = Error::from_decode_resource(crate::Error::UnsupportedFeature(feature));
            assert!(matches!(&json, Error::UnsupportedFeature(actual) if *actual == feature));
            assert!(!json.is_decode_resource_limit());
            let restored = json.into_core_error();
            assert!(
                matches!(&restored, crate::Error::UnsupportedFeature(actual) if *actual == feature)
            );
            let attempt =
                crate::core::classify_decode_attempt(|| Err::<(), _>(restored)).unwrap_err();
            assert_eq!(attempt.kind(), crate::core::DecodeAttemptErrorKind::Invalid);
            assert!(attempt.local_refusal().is_none());
            assert!(
                matches!(attempt.into_error(), crate::Error::UnsupportedFeature(actual) if actual == feature)
            );
        }
        #[test]
        fn non_resource_core_errors_cannot_become_json_allocator_refusals() {
            use crate::core::{DecodeAttemptErrorKind, classify_decode_attempt};
            for original in [crate::Error::InvalidMagic, crate::Error::LengthMismatch] {
                let diagnostic = original.to_string();
                let error = Error::from_decode_resource(original);
                assert!(
                    !error.is_decode_resource_limit(),
                    "malformed input is not allocation pressure"
                );
                assert_eq!(error.to_string(), diagnostic);
                let error = error.into_core_error();
                assert!(error.decode_resource_error().is_none());
                assert_eq!(
                    classify_decode_attempt(|| Err::<(), _>(error))
                        .unwrap_err()
                        .kind(),
                    DecodeAttemptErrorKind::Invalid
                );
            }
        }
        #[test]
        fn direct_json_parser_retains_unscoped_fields_and_same_input_retry() {
            let pool = iroha_allocation::AllocationBudget::new(65_536);
            let limits =
                crate::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
            let original = crate::core::DecodeBudgetContext::try_new_owned(limits, &pool).unwrap();
            let baseline = pool.reserved_bytes();
            let input = r#""retained""#;
            let refusal = original
                .with(|| Parser::new(input).parse_string())
                .unwrap_err();
            assert_eq!(
                refusal.into_core_error().decode_resource_error(),
                Some(crate::core::DecodeResourceError::TotalAllocationExceeded {
                    attempted: 8,
                    limit: 0
                }),
                "the actual direct parser must preserve its exact unobserved allocation refusal"
            );
            assert_eq!(pool.reserved_bytes(), baseline);
            assert_eq!(Parser::new(input).parse_string().unwrap(), "retained");
            drop(original);
            assert_eq!(pool.reserved_bytes(), 0);
        }
        #[test]
        fn json_resource_conversion_keeps_scoped_identity_and_rejects_saved_origin() {
            use crate::core::{DecodeAttemptErrorKind, classify_decode_attempt};
            let pool = iroha_allocation::AllocationBudget::new(65_536);
            let limits =
                crate::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
            let original = crate::core::DecodeBudgetContext::try_new_owned(limits, &pool).unwrap();
            let baseline = pool.reserved_bytes();
            let mut saved = None;
            let refusal = original
                .with(|| {
                    classify_decode_attempt(|| {
                        let error = crate::core::reserve_decode_allocation(1).unwrap_err();
                        let crate::Error::ScopedDecodeResource(origin) = &error else {
                            panic!("genuine original observer error");
                        };
                        saved = Some(origin.clone());
                        Err::<(), _>(Error::from_decode_resource(error).into_core_error())
                    })
                })
                .unwrap_err();
            assert_eq!(refusal.kind(), DecodeAttemptErrorKind::EnclosingLimit);
            let crate::Error::ScopedDecodeResource(restored) = refusal.into_error() else {
                panic!("JSON conversion must retain its original private scope");
            };
            let saved = saved.unwrap();
            assert_eq!(restored, saved);
            let replay = original
                .with(|| {
                    classify_decode_attempt(|| {
                        drop(crate::core::reserve_decode_allocation(1).unwrap_err());
                        Err::<(), _>(
                            Error::from_decode_resource(crate::Error::ScopedDecodeResource(saved))
                                .into_core_error(),
                        )
                    })
                })
                .unwrap_err();
            assert_eq!(replay.kind(), DecodeAttemptErrorKind::Invalid);
            drop(replay);
            drop(restored);
            assert_eq!(pool.reserved_bytes(), baseline);
            drop(original);
            assert_eq!(pool.reserved_bytes(), 0);
        }
        #[test]
        fn owned_value_decode_depth_guard_is_bounded_and_restores() {
            let guards = (0..crate::core::MAX_VALUE_NESTING_DEPTH)
                .map(|_| OwnedValueDecodeDepthGuard::enter().expect("depth within JSON limit"))
                .collect::<Vec<_>>();
            assert!(matches!(
                OwnedValueDecodeDepthGuard::enter(),
                Err(Error::NestingDepthExceeded {
                    depth,
                    limit: crate::core::MAX_VALUE_NESTING_DEPTH,
                    context: "owned JSON value",
                }) if depth == crate::core::MAX_VALUE_NESTING_DEPTH + 1
            ));
            drop(guards);
            OwnedValueDecodeDepthGuard::enter().expect("failed guard must restore JSON depth");
        }
        #[test]
        fn value_parser_enforces_structural_nesting_limit() {
            let at_limit = format!(
                "{}null{}",
                "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1),
                "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1)
            );
            let value = parse_value(&at_limit).expect("JSON nesting at the limit must decode");
            drop_json_value_iteratively(value);
            let over_limit = format!(
                "{}null{}",
                "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH),
                "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH)
            );
            match parse_value(&over_limit) {
                Err(Error::NestingDepthExceeded {
                    depth,
                    limit: MAX_JSON_VALUE_NESTING_DEPTH,
                    context: "JSON value",
                }) if depth == MAX_JSON_VALUE_NESTING_DEPTH + 1 => {}
                Ok(value) => {
                    drop_json_value_iteratively(value);
                    panic!("owned parser accepted over-limit nesting");
                }
                Err(error) => panic!("owned parser returned wrong over-limit error: {error}"),
            }
            assert!(matches!(
                validate_json(&over_limit),
                Err(Error::NestingDepthExceeded {
                    depth,
                    limit: MAX_JSON_VALUE_NESTING_DEPTH,
                    context: "JSON value",
                }) if depth == MAX_JSON_VALUE_NESTING_DEPTH + 1
            ));
        }
        #[test]
        fn iterative_skip_enforces_structural_nesting_limit() {
            let at_limit = format!(
                "{}null{}",
                "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1),
                "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1)
            );
            Parser::new(&at_limit)
                .skip_value()
                .expect("iterative skip must accept JSON nesting at the limit");
            let over_limit = format!(
                "{}null{}",
                "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH),
                "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH)
            );
            assert!(matches!(
                Parser::new(&over_limit).skip_value(),
                Err(Error::NestingDepthExceeded {
                    depth,
                    limit: MAX_JSON_VALUE_NESTING_DEPTH,
                    context: "JSON value",
                }) if depth == MAX_JSON_VALUE_NESTING_DEPTH + 1
            ));
        }
        #[test]
        fn tape_typed_read_syncs_only_on_success_and_checks_the_enclosing_depth() {
            let mut walker = TapeWalker::new("[12,false]");
            walker.sync_to_raw(1);
            assert_eq!(walker.deserialize_value::<u64>().unwrap(), 12);
            assert_eq!(walker.raw_pos(), 3);
            walker.sync_to_raw(4);
            assert!(walker.deserialize_value::<u64>().is_err());
            assert_eq!(walker.raw_pos(), 4);
            assert!(!walker.deserialize_value::<bool>().unwrap());
            assert_eq!(walker.raw_pos(), 9);

            let nesting = MAX_JSON_VALUE_NESTING_DEPTH;
            let too_deep = format!("{}0{}", "[".repeat(nesting), "]".repeat(nesting));
            let mut walker = TapeWalker::new(&too_deep);
            walker.sync_to_raw(nesting);
            assert!(walker.deserialize_value::<u64>().is_err());
            assert_eq!(walker.raw_pos(), nesting);
        }
        #[test]
        fn tape_walker_skip_reuses_strict_bounded_value_walk() {
            let at_limit = format!(
                "{}null{}",
                "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1),
                "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1)
            );
            let mut walker = TapeWalker::new(&at_limit);
            walker
                .skip_value()
                .expect("fast skip must accept JSON nesting at the limit");
            assert_eq!(walker.raw_pos(), at_limit.len());
            let over_limit = format!(
                "{}null{}",
                "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH),
                "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH)
            );
            let mut walker = TapeWalker::new(&over_limit);
            assert!(matches!(
                walker.skip_value(),
                Err(Error::NestingDepthExceeded {
                    depth,
                    limit: MAX_JSON_VALUE_NESTING_DEPTH,
                    context: "JSON value",
                }) if depth == MAX_JSON_VALUE_NESTING_DEPTH + 1
            ));
            for malformed in ["[}", r#"{"key":]}"#, "[1 2]", r#"{"key":1,"key":2}"#] {
                let mut walker = TapeWalker::new(malformed);
                assert!(
                    walker.skip_value().is_err(),
                    "fast skip accepted malformed JSON {malformed:?}"
                );
            }
        }
        #[test]
        fn canonical_document_depth_scan_is_quote_aware_and_caps_at_first_failure() {
            assert_eq!(document_json_value_depth("   \n\t"), 0);
            assert_eq!(document_json_value_depth("null"), 1);
            assert_eq!(document_json_value_depth("{}"), 1);
            assert_eq!(
                document_json_value_depth(r#"{"text":"[[[{{{]]]}}}"}"#),
                2,
                "container punctuation inside a JSON string must not affect depth"
            );
            assert_eq!(
                document_json_value_depth(r#"{"text":"\\\"[[["}"#),
                2,
                "an escaped quote must keep following punctuation inside the string"
            );
            assert_eq!(
                document_json_value_depth(r#"{"text":"\\\\","nested":[null]}"#),
                3,
                "an even backslash run must leave the following quote unescaped"
            );
            let far_over_limit = format!(
                "{}null{}",
                "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH + 64),
                "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH + 64)
            );
            assert_eq!(
                document_json_value_depth(&far_over_limit),
                MAX_JSON_VALUE_NESTING_DEPTH + 1,
                "depth errors must report the first forbidden level"
            );
        }
        #[test]
        fn reader_enforces_complete_document_depth() {
            let at_limit = format!(
                "{}null{}",
                "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1),
                "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH - 1)
            );
            let mut reader = Reader::new(&at_limit);
            let mut token_count = 0_usize;
            while reader
                .next_token()
                .expect("Reader must accept a document at the depth limit")
                .is_some()
            {
                token_count += 1;
            }
            assert_eq!(token_count, 2 * MAX_JSON_VALUE_NESTING_DEPTH - 1);
            let over_limit = format!(
                "{}null{}",
                "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH),
                "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH)
            );
            let mut reader = Reader::new(&over_limit);
            assert!(matches!(
                reader.next_token(),
                Err(Error::NestingDepthExceeded {
                    depth,
                    limit: MAX_JSON_VALUE_NESTING_DEPTH,
                    context: "JSON value",
                }) if depth == MAX_JSON_VALUE_NESTING_DEPTH + 1
            ));
        }
        #[test]
        fn strict_validator_accounts_for_an_enclosing_document_depth() {
            let root_depth = 4;
            let wrappers = MAX_JSON_VALUE_NESTING_DEPTH - root_depth;
            let at_limit = format!("{}null{}", "[".repeat(wrappers), "]".repeat(wrappers));
            validate_json_at_depth(&at_limit, root_depth)
                .expect("fragment at the enclosing-document depth boundary must pass");
            let over_limit = format!("[{at_limit}]");
            assert!(matches!(
                validate_json_at_depth(&over_limit, root_depth),
                Err(Error::NestingDepthExceeded {
                    depth,
                    limit: MAX_JSON_VALUE_NESTING_DEPTH,
                    context: "JSON value",
                }) if depth == MAX_JSON_VALUE_NESTING_DEPTH + 1
            ));
            assert_eq!(
                validate_json_at_depth("null", 0)
                    .expect_err("zero is not a valid JSON root depth")
                    .to_string(),
                "JSON root depth must be at least 1"
            );
        }
        #[test]
        fn strict_validator_matches_owned_parser_for_edge_grammar() {
            for valid in [
                "null",
                "-0",
                "-0.0",
                "1.25e-3",
                r#""\uD834\uDD1E""#,
                r#"{"a":1,"b":[true,false,null]}"#,
            ] {
                validate_json(valid).unwrap_or_else(|error| {
                    panic!("validator rejected valid JSON {valid:?}: {error}")
                });
                let value = parse_value(valid).unwrap_or_else(|error| {
                    panic!("owned parser rejected valid JSON {valid:?}: {error}")
                });
                drop_json_value_iteratively(value);
            }
            for invalid in [
                "01",
                "1.",
                "1e",
                r#""\q""#,
                r#""\u12xz""#,
                r#""\uD834""#,
                r#""\uDD1E""#,
                r#"{"a":1,"a":2}"#,
                r#"{"a":1,"\u0061":2}"#,
                "[1,]",
                r#"{"a":1,}"#,
                "true false",
            ] {
                assert!(
                    validate_json(invalid).is_err(),
                    "validator accepted invalid JSON {invalid:?}"
                );
                assert!(
                    parse_value(invalid).is_err(),
                    "owned parser accepted invalid JSON {invalid:?}"
                );
            }
            for invalid in [r#""\uDD1E""#, r#"{"a":1,"a":}"#] {
                let validator_error =
                    validate_json(invalid).expect_err("validator must reject diagnostic fixture");
                let parser_error =
                    parse_value(invalid).expect_err("owned parser must reject diagnostic fixture");
                assert_eq!(
                    validator_error.to_string(),
                    parser_error.to_string(),
                    "validator/parser diagnostic drift for {invalid:?}"
                );
            }
        }
        #[test]
        fn iterative_parser_and_error_cleanup_fit_a_128k_stack() {
            let worker = std::thread::Builder::new()
                .name("norito-json-iterative-boundary".into())
                .stack_size(128 * 1024)
                .spawn(|| -> Result<(), String> {
                    let wrappers = crate::core::MAX_VALUE_NESTING_DEPTH - 1;
                    let at_255 = format!("{}null{}", "[".repeat(wrappers), "]".repeat(wrappers));
                    validate_json(&at_255).map_err(|error| error.to_string())?;
                    let value = parse_value(&at_255).map_err(|error| error.to_string())?;
                    let mut cursor = &value;
                    for _ in 0..wrappers {
                        let Value::Array(items) = cursor else {
                            return Err("boundary JSON stopped being an array".to_owned());
                        };
                        if items.len() != 1 {
                            return Err("boundary JSON array is not unary".to_owned());
                        }
                        cursor = &items[0];
                    }
                    if !cursor.is_null() {
                        return Err("boundary JSON leaf is not null".to_owned());
                    }
                    let rendered = to_json(&value).map_err(|error| error.to_string())?;
                    if rendered != at_255 {
                        return Err("iterative JSON writer changed the boundary value".to_owned());
                    }
                    drop_json_value_iteratively(value);
                    let value = from_json::<Value>(&at_255).map_err(|error| error.to_string())?;
                    let raw = from_value::<RawValue>(value).map_err(|error| error.to_string())?;
                    if raw.get() != at_255 {
                        return Err("owned Value conversion changed boundary JSON".to_owned());
                    }
                    let trailing = format!("{at_255} null");
                    match from_json::<Value>(&trailing) {
                        Err(Error::TrailingCharacters { .. }) => {}
                        Ok(value) => {
                            drop_json_value_iteratively(value);
                            return Err(
                                "typed Value parser accepted trailing characters".to_owned()
                            );
                        }
                        Err(error) => {
                            return Err(format!(
                                "typed Value parser returned the wrong trailing error: {error}"
                            ));
                        }
                    }
                    let invalid_256th_wrapper = format!("[{at_255},]");
                    if validate_json(&invalid_256th_wrapper).is_ok() {
                        return Err("validator accepted a trailing comma".to_owned());
                    }
                    if let Ok(value) = parse_value(&invalid_256th_wrapper) {
                        drop_json_value_iteratively(value);
                        return Err("owned parser accepted a trailing comma".to_owned());
                    }
                    let over_limit = format!(
                        "{}null{}",
                        "[".repeat(MAX_JSON_VALUE_NESTING_DEPTH),
                        "]".repeat(MAX_JSON_VALUE_NESTING_DEPTH)
                    );
                    match parse_value(&over_limit) {
                        Err(Error::NestingDepthExceeded { .. }) => {}
                        Ok(value) => {
                            drop_json_value_iteratively(value);
                            return Err("owned parser accepted over-limit nesting".to_owned());
                        }
                        Err(error) => {
                            return Err(format!(
                                "owned parser returned the wrong over-limit error: {error}"
                            ));
                        }
                    }
                    Ok(())
                })
                .map_err(|error| error.to_string())
                .expect("spawn 128KiB JSON parser test");
            worker
                .join()
                .expect("128KiB JSON parser thread")
                .expect("iterative JSON parser boundary");
        }
        #[test]
        fn parse_value_str_and_bytes_match() {
            let s = "{\"k\": [1, true, \"x\"]}";
            let v1 = parse_value(s).expect("parse_value");
            let v2 = from_slice_value(s.as_bytes()).expect("from_slice_value");
            assert_eq!(v1, v2);
        }
        #[test]
        fn json_serialize_from_reference() {
            let value = "hello".to_string();
            let rendered = to_json(&&value).expect("serialize reference");
            assert_eq!(rendered, "\"hello\"");
        }
        #[test]
        fn finite_f64_json_roundtrips_exact_bits_and_overflow_is_rejected() {
            for value in [
                0.0,
                -0.0,
                1.0,
                -1.0,
                f64::from_bits(1),
                f64::MIN_POSITIVE,
                core::f64::consts::PI,
                f64::MAX,
                f64::MIN,
            ] {
                let encoded = to_json(&value).expect("finite float must serialize");
                let decoded =
                    from_json::<f64>(&encoded).expect("serialized finite float must decode");
                assert_eq!(
                    decoded.to_bits(),
                    value.to_bits(),
                    "float JSON changed exact bits for {value:?} via {encoded}"
                );
                let mut walker = TapeWalker::new(&encoded);
                let fast_decoded = walker
                    .parse_f64_inline()
                    .expect("fast parser must accept serialized finite float");
                assert_eq!(
                    fast_decoded.to_bits(),
                    value.to_bits(),
                    "fast float JSON changed exact bits for {value:?} via {encoded}"
                );
            }
            for overflow in ["1e309", "-1e309"] {
                assert!(
                    from_json::<f64>(overflow).is_err(),
                    "typed parser accepted non-finite overflow {overflow}"
                );
                let mut walker = TapeWalker::new(overflow);
                assert!(
                    walker.parse_f64_inline().is_err(),
                    "fast parser accepted non-finite overflow {overflow}"
                );
            }
        }
        #[test]
        fn fast_writer_handles_reference_fields() {
            use crate::derive::JsonSerialize;
            #[derive(JsonSerialize)]
            struct Borrowed<'a> {
                field: &'a u32,
            }
            let inner = 42u32;
            let borrowed = Borrowed { field: &inner };
            let rendered = to_json(&borrowed).expect("serialize borrowed struct");
            assert_eq!(rendered, "{\"field\":42}");
        }
        #[test]
        fn object_macro_basic() {
            let value = json!({"key": 1u32, "flag": true});
            let string = to_json(&value).expect("json render");
            assert_eq!(string, "{\"flag\":true,\"key\":1}");
            let alt = norito::json!({"another": 2u32});
            let alt_string = to_json(&alt).expect("json render alt");
            assert_eq!(alt_string, "{\"another\":2}");
        }
        #[test]
        fn helpers_convert_to_value() {
            let value = crate::json::to_value(&42u32).expect("to_value");
            assert_eq!(
                value,
                crate::json::Value::Number(crate::json::Number::U64(42))
            );
            let array = crate::json::array([1u32, 2u32]).expect("array helper");
            assert_eq!(
                array,
                crate::json::Value::Array(vec![json!(1u32), json!(2u32)])
            );
            let object = crate::json::object([
                ("alpha", crate::json::Value::from(1u32)),
                ("beta", crate::json::Value::from(true)),
            ])
            .expect("object helper");
            assert_eq!(object["alpha"], json!(1u32));
            assert_eq!(object["beta"], json!(true));
        }
        #[test]
        fn pretty_writer_handles_multibyte_strings() {
            let sample: String = [
                '\u{ff87}', '\u{ff88}', '\u{ff8a}', '\u{ff8b}', '\u{ff8c}', '\u{ff8d}', '\u{ff8e}',
                '\u{ff8f}', '\u{ff90}', '\u{ff91}', '\u{ff92}', '\u{ff93}', '\u{ff94}', '\u{ff95}',
                '\u{ff96}', '\u{ff97}',
            ]
            .iter()
            .copied()
            .collect();
            let value =
                json::object([("input", Value::from(sample.clone()))]).expect("object render");
            let rendered = json::to_string_pretty(&value).expect("json render with multibyte");
            let reparsed: Value = json::from_str(&rendered).expect("parse pretty-printed output");
            assert_eq!(reparsed["input"], Value::from(sample));
        }
        #[test]
        fn string_writer_emits_utf8_for_astral_scalars() {
            let mut rendered = String::new();
            write_json_string("emoji 😀", &mut rendered);
            assert_eq!(rendered, "\"emoji 😀\"");
        }
        #[test]
        fn string_writer_emits_utf8_for_line_separators() {
            let sample = format!("left{}\u{2029}right", '\u{2028}');
            let mut rendered = String::new();
            write_json_string(&sample, &mut rendered);
            assert_eq!(rendered, format!("\"{sample}\""));
        }
        #[test]
        fn string_writer_escapes_identically_on_every_path() {
            // Short strings take the scalar path; long ASCII strings take the
            // SIMD paths where the build enables them. All must agree.
            for padding in [0usize, 7, 15, 16, 31, 32, 63, 64] {
                let pad = "x".repeat(padding);
                let input = format!("{pad}a\u{08}b\u{0C}c\u{0B}\"\\\n{pad}\u{08}\u{0C}");
                let expected = format!("\"{pad}a\\bb\\fc\\u000b\\\"\\\\\\n{pad}\\b\\f\"");
                let mut rendered = String::new();
                write_json_string(&input, &mut rendered);
                assert_eq!(rendered, expected, "padding {padding}");
                let checked = to_json_bounded(&input, expected.len()).unwrap();
                assert_eq!(checked, expected, "checked padding {padding}");
            }
        }
        #[test]
        fn diagnostic_positions_count_bytes_and_preserve_the_requested_offset() {
            let input = "é\n🦀\r\nz";
            let parser = Parser::new(input);
            for (offset, line, column) in [
                (0, 1, 1),
                (1, 1, 2),
                (2, 1, 3),
                (3, 2, 1),
                (4, 2, 2),
                (7, 2, 5),
                (8, 2, 6),
                (9, 3, 1),
                (10, 3, 2),
                (usize::MAX, 3, 2),
            ] {
                assert_eq!(pos_from_offset(input, offset), (offset, line, column));
                assert_eq!(parser.pos_meta(offset), (offset, line, column));
            }
        }
        #[test]
        fn string_writer_uses_lowercase_hex_for_control_escapes() {
            let mut rendered = String::new();
            write_json_string("a\u{000b}b", &mut rendered);
            assert_eq!(rendered, "\"a\\u000bb\"");
        }
        #[test]
        fn unicode_escapes_preserve_write_boundaries_and_error_positions() {
            let input = r#""A\u0062\uD83D\uDE80\u0000Z""#;
            let mut parser = Parser::new(input);
            let chunks = parser
                .parse_string_with_output(
                    |_| Ok(Vec::new()),
                    |chunks, offset, bytes| {
                        chunks.push((offset, bytes.to_vec()));
                        Ok::<_, Error>(())
                    },
                )
                .unwrap();
            assert_eq!(
                chunks,
                [(0, "A"), (1, "b"), (2, "🚀"), (6, "\0"), (7, "Z")]
                    .map(|(offset, text)| (offset, text.as_bytes().to_vec()))
            );
            assert_eq!(parser.position(), input.len());
            assert_eq!(Parser::new(input).skip_string_bounded(8).unwrap(), 8);

            for (input, label, byte, skip_end) in [
                (r#""\u123"#, "eof hex", 6, 6),
                (r#""\u0x00""#, "invalid hex", 4, 5),
                (r#""\uDC00""#, "unexpected low surrogate", 6, 7),
                (r#""\uD800""#, "expected low surrogate", 7, 7),
                (r#""\uD800\x""#, "expected \\u for low surrogate", 9, 9),
                (r#""\uD800\u12"#, "eof hex", 11, 11),
                (r#""\uD800\uDC0x""#, "invalid hex", 12, 13),
                (r#""\uD800\u0041""#, "invalid low surrogate", 12, 13),
            ] {
                let mut parser = Parser::new(input);
                let mut skip = Parser::new(input);
                for error in [
                    parser.parse_string().unwrap_err(),
                    skip.skip_string().unwrap_err(),
                ] {
                    let actual = match error {
                        Error::EofHex { byte, line, col } => ("eof hex", byte, line, col),
                        Error::InvalidHex { byte, line, col } => ("invalid hex", byte, line, col),
                        Error::WithPos {
                            msg,
                            byte,
                            line,
                            col,
                        } => (msg, byte, line, col),
                        other => panic!("unexpected diagnostic for {input:?}: {other:?}"),
                    };
                    assert_eq!(actual, (label, byte, 1, byte + 1));
                }
                assert_eq!(parser.position(), 1, "preflight refused {input:?}");
                assert_eq!(skip.position(), skip_end, "{input:?}");
            }
        }

        #[test]
        fn typed_numbers_preserve_utf8_boundaries_and_cursor_on_overflow() {
            let mut p = Parser::new_at("é -9223372036854775808π", 2);
            assert_eq!(i64::json_deserialize(&mut p).unwrap(), i64::MIN);
            assert_eq!(p.input_from_pos(), "π");

            let mut p = Parser::new_at("é 1.25e2π", 2);
            assert_eq!(f64::json_deserialize(&mut p).unwrap(), 125.0);
            assert_eq!(p.input_from_pos(), "π");

            let mut p = Parser::new("18446744073709551615,");
            assert_eq!(p.parse_u64().unwrap(), u64::MAX);
            assert_eq!(p.input_from_pos(), ",");
            let mut p = Parser::new(" 00018446744073709551616");
            assert!(matches!(
                p.parse_u64(),
                Err(Error::U64Overflow { byte: 1, .. })
            ));
            assert_eq!(p.position(), 1);
        }

        #[test]
        fn unescape_json_string_preserves_utf8_bytes() {
            let raw = format!("price: {}\\nend", '\u{00A2}');
            let out = unescape_json_string(&raw).expect("unescape");
            let expected = format!("price: {}\nend", '\u{00A2}');
            assert_eq!(out, expected);
        }
        #[test]
        fn parse_u64_rejects_leading_zero() {
            let mut parser = Parser::new("01");
            let err = parser
                .parse_u64()
                .expect_err("leading zero should be rejected");
            match err {
                Error::WithPos { msg, .. } => assert_eq!(msg, Parser::LEADING_ZERO_MSG),
                other => panic!("unexpected error variant: {other:?}"),
            }
        }
        #[test]
        fn parse_i64_from_parser_rejects_leading_zero() {
            let mut parser = Parser::new("-012");
            let err = i64::json_deserialize(&mut parser)
                .expect_err("leading zero in signed number should be rejected");
            match err {
                Error::WithPos { msg, .. } => assert_eq!(msg, Parser::LEADING_ZERO_MSG),
                other => panic!("unexpected error variant: {other:?}"),
            }
        }
        #[test]
        fn parse_number_token_rejects_leading_zero() {
            for sample in ["01", "-012"] {
                let mut parser = Parser::new(sample);
                let err = number::parse(&mut parser, number::Target::Visitor)
                    .expect_err("leading zero in Value parser should be rejected");
                match err {
                    Error::WithPos { msg, .. } => assert_eq!(msg, Parser::LEADING_ZERO_MSG),
                    other => panic!("unexpected error variant for {sample:?}: {other:?}"),
                }
            }
        }
        #[test]
        fn parse_value_rejects_leading_zero() {
            for sample in ["01", "-012"] {
                let err = parse_value(sample).expect_err("leading zero should be rejected");
                match err {
                    Error::WithPos { msg, .. } => assert_eq!(msg, Parser::LEADING_ZERO_MSG),
                    other => panic!("unexpected error variant for {sample:?}: {other:?}"),
                }
            }
        }
    }
    /// Write JSON to an `io::Write` sink.
    #[cfg(feature = "json-std-io")]
    pub fn to_writer<W: std::io::Write, T: JsonSerialize>(
        mut writer: W,
        value: &T,
    ) -> Result<(), Error> {
        let json = to_json(value)?;
        writer
            .write_all(json.as_bytes())
            .map_err(|e| Error::Message(e.to_string()))
    }
    /// Write pretty-printed JSON to an `io::Write` sink.
    #[cfg(feature = "json-std-io")]
    pub fn to_writer_pretty<W: std::io::Write, T: JsonSerialize>(
        mut writer: W,
        value: &T,
    ) -> Result<(), Error> {
        let json = to_json_pretty(value)?;
        writer
            .write_all(json.as_bytes())
            .map_err(|e| Error::Message(e.to_string()))
    }
    /// Parse JSON from an `io::Read` source.
    #[cfg(feature = "json-std-io")]
    pub fn from_reader<R: std::io::Read, T: JsonDeserialize>(mut reader: R) -> Result<T, Error> {
        let mut buf = String::new();
        reader
            .read_to_string(&mut buf)
            .map_err(|e| Error::Message(e.to_string()))?;
        from_str(&buf)
    }
    /// Reusable storage for decoded JSON strings containing escapes.
    #[derive(Default)]
    pub struct Arena {
        buf: String,
    }
    impl Arena {
        /// Start with empty storage.
        pub fn new() -> Self {
            Self::default()
        }
        /// Release all stored text and retain capacity for reuse.
        pub fn clear(&mut self) {
            self.buf.clear();
        }
    }
    /// Serialize a JSON string with canonical escaping into an existing destination.
    pub fn write_json_string(s: &str, out: &mut String) {
        out.reserve(s.len() + 2);
        out.push('"');
        escape::write_content(s, out);
        out.push('"');
    }
    /// A type whose values have one injective canonical JSON object-key text.
    ///
    /// Implementations provide unescaped key text in bounded chunks. The map
    /// serializer applies Norito's canonical JSON string escaping exactly once.
    ///
    /// Composite and optional values intentionally do not implement this trait.
    ///
    /// ```compile_fail
    /// use std::collections::BTreeMap;
    /// let values = BTreeMap::from([(vec![1_u8], 1_u8)]);
    /// let _ = norito::json::to_json(&values);
    /// ```
    ///
    /// ```compile_fail
    /// use std::collections::BTreeMap;
    /// let values = BTreeMap::from([(("left".to_owned(), "right".to_owned()), 1_u8)]);
    /// let _ = norito::json::to_json(&values);
    /// ```
    ///
    /// ```compile_fail
    /// use std::collections::BTreeMap;
    /// let values = BTreeMap::from([(Some("value".to_owned()), 1_u8)]);
    /// let _ = norito::json::to_json(&values);
    /// ```
    pub trait JsonObjectKey {
        /// Visit the canonical unescaped object-key text.
        ///
        /// Concatenating every visited chunk must produce one injective canonical
        /// representation. Implementations can only return errors from `visitor`.
        fn visit_json_key_text<E>(
            &self,
            visitor: impl FnMut(&str) -> Result<(), E>,
        ) -> Result<(), E>;

        /// Visit the key text through a checked serialization path.
        ///
        /// Types whose canonical key conversion can fail override this method.
        fn visit_json_key_text_checked(
            &self,
            visitor: impl FnMut(&str) -> Result<(), BoundedJsonError>,
        ) -> Result<(), BoundedJsonError> {
            self.visit_json_key_text(visitor)
        }
    }

    /// An owned JSON object key that can be reconstructed from canonical key text.
    pub trait JsonObjectKeyOwned: JsonObjectKey + Sized {
        /// Parse one unescaped JSON object-key string.
        fn from_json_key_text(key: &str) -> Result<Self, Error>;
    }

    /// Trait for types that can be serialized to JSON.
    pub trait JsonSerialize {
        /// Serialize `self` into `out` as JSON.
        fn json_serialize(&self, out: &mut String);
        /// Serialize `self` into a checked JSON sink.
        ///
        /// Manual serializers retain their ordinary behaviour but fail closed
        /// for bounded sinks until they explicitly implement this method.
        fn json_serialize_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
            let Some(unbounded) = out.unbounded_output() else {
                return Err(BoundedJsonError::Unsupported);
            };
            self.json_serialize(unbounded);
            Ok(())
        }
    }
    #[inline]
    fn encode_hex(bytes: &[u8], out: &mut String) {
        const LOOKUP: &[u8; 16] = b"0123456789ABCDEF";
        out.reserve(bytes.len() * 2 + 2);
        out.push('"');
        for &byte in bytes {
            out.push(LOOKUP[(byte >> 4) as usize] as char);
            out.push(LOOKUP[(byte & 0x0f) as usize] as char);
        }
        out.push('"');
    }
    fn decode_hex<const N: usize>(s: &str) -> Result<[u8; N], Error> {
        if s.len() != N * 2 {
            return Err(Error::Message(format!(
                "expected {N} byte hex string, got length {}",
                s.len()
            )));
        }
        let mut out = [0u8; N];
        let bytes = s.as_bytes();
        for i in 0..N {
            let hi = decode_nibble(bytes[2 * i]).ok_or_else(|| {
                Error::Message(format!(
                    "invalid hex digit `{}` at position {}",
                    bytes[2 * i] as char,
                    2 * i
                ))
            })?;
            let lo = decode_nibble(bytes[2 * i + 1]).ok_or_else(|| {
                Error::Message(format!(
                    "invalid hex digit `{}` at position {}",
                    bytes[2 * i + 1] as char,
                    2 * i + 1
                ))
            })?;
            out[i] = (hi << 4) | lo;
        }
        Ok(out)
    }
    #[inline]
    const fn decode_nibble(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    const U128_DECIMAL_DIGITS: usize = 39;

    /// Write digit pairs backwards, using one wide division per pair.
    #[inline(never)]
    fn format_u128_decimal(mut value: u128, buffer: &mut [u8; U128_DECIMAL_DIGITS]) -> &str {
        let mut start = buffer.len();
        while value >= 100 {
            let pair = (value % 100) as u8;
            value /= 100;
            start -= 2;
            buffer[start] = b'0' + pair / 10;
            buffer[start + 1] = b'0' + pair % 10;
        }
        let leading = value as u8;
        start -= 1;
        buffer[start] = b'0' + leading % 10;
        if leading >= 10 {
            start -= 1;
            buffer[start] = b'0' + leading / 10;
        }
        // SAFETY: every byte in this suffix was written above as an ASCII digit.
        unsafe { std::str::from_utf8_unchecked(&buffer[start..]) }
    }

    #[inline]
    fn write_u128_json(out: &mut String, value: u128) {
        if value < 10 {
            out.push(char::from(b'0' + value as u8));
        } else {
            out.push_str(format_u128_decimal(value, &mut [0; U128_DECIMAL_DIGITS]));
        }
    }
    #[inline]
    fn write_u64_json(out: &mut String, v: u64) {
        write_u128_json(out, v as u128)
    }
    #[inline]
    fn write_i64_json(out: &mut String, v: i64) {
        if v >= 0 {
            write_u64_json(out, v as u64);
        } else {
            out.push('-');
            write_u64_json(out, v.unsigned_abs());
        }
    }
    impl<T: JsonDeserialize> JsonDeserialize for Box<T> {
        fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, Error> {
            let _depth_guard = OwnedValueDecodeDepthGuard::enter()?;
            crate::core::reserve_decode_box_allocation::<T>()
                .map_err(Error::from_decode_resource)?;
            let value = T::json_deserialize(parser)?;
            Ok(Box::new(value))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            value_depth::ensure(value)?;
            let _depth_guard = OwnedValueDecodeDepthGuard::enter()?;
            crate::core::reserve_decode_box_allocation::<T>()
                .map_err(Error::from_decode_resource)?;
            T::json_from_value(value).map(Box::new)
        }
    }
    impl JsonDeserialize for Box<str> {
        fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, Error> {
            let string = String::json_deserialize(parser)?;
            Ok(string.into_boxed_str())
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if let Some(s) = value.as_str() {
                return try_decode_string_copy(s).map(String::into_boxed_str);
            }
            String::json_from_value(value).map(String::into_boxed_str)
        }
    }
    impl JsonObjectKey for Box<str> {
        fn visit_json_key_text<E>(
            &self,
            visitor: impl FnMut(&str) -> Result<(), E>,
        ) -> Result<(), E> {
            self.as_ref().visit_json_key_text(visitor)
        }
    }
    impl JsonObjectKeyOwned for Box<str> {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            try_decode_string_copy(key).map(String::into_boxed_str)
        }
    }
    /// Serialize `value` into a compact JSON string.
    pub fn to_json<T: JsonSerialize + ?Sized>(value: &T) -> Result<String, Error> {
        let mut out = String::new();
        value.json_serialize(&mut out);
        Ok(out)
    }
    /// Build a Norito JSON array from an iterator of serializable values.
    pub fn array<T, I>(values: I) -> Result<Value, Error>
    where
        T: JsonSerialize,
        I: IntoIterator<Item = T>,
    {
        let mut out = Vec::new();
        for item in values {
            out.push(to_value(&item)?);
        }
        Ok(Value::Array(out))
    }
    /// Build a Norito JSON object from key/value pairs.
    pub fn object<K, V, I>(pairs: I) -> Result<Value, Error>
    where
        K: Into<String>,
        V: JsonSerialize,
        I: IntoIterator<Item = (K, V)>,
    {
        let mut map = Map::new();
        for (key, value) in pairs {
            map.insert(key.into(), to_value(&value)?);
        }
        Ok(Value::Object(map))
    }
    /// Serialize `value` into a compact JSON string using the fast typed writer.
    ///
    /// Alias for `to_json` kept for symmetry with `to_json_pretty`.
    pub fn to_json_fast<T: JsonSerialize + ?Sized>(value: &T) -> Result<String, Error> {
        to_json(value)
    }
    /// Pretty-print the JSON representation of `value` deterministically.
    ///
    /// Rules:
    /// - Two-space indentation
    /// - Newlines after `,`, `[` and `{` when appropriate
    /// - Canonical escaping preserved from the typed writer
    pub fn to_json_pretty<T: JsonSerialize + ?Sized>(value: &T) -> Result<String, Error> {
        let minified = to_json(value)?;
        Ok(pretty_format_minified_json(&minified))
    }
    /// Pretty-format a minified JSON string without reparsing.
    fn pretty_format_minified_json(input: &str) -> String {
        let bytes = input.as_bytes();
        let mut out = String::with_capacity(input.len() + input.len() / 4);
        let mut indent = 0usize;
        let mut i = 0usize;
        while i < bytes.len() {
            match bytes[i] {
                b' ' | b'\n' | b'\r' | b'\t' => {
                    i += 1; // drop whitespace
                }
                b'"' => {
                    let start = i;
                    i += 1;
                    while i < bytes.len() {
                        match bytes[i] {
                            b'\\' => {
                                i += 1;
                                if i < bytes.len() {
                                    i += 1;
                                }
                            }
                            b'"' => {
                                i += 1;
                                break;
                            }
                            _ => i += 1,
                        }
                    }
                    out.push_str(&input[start..i]);
                }
                b'{' | b'[' => {
                    let open = bytes[i];
                    let close = if open == b'{' { b'}' } else { b']' };
                    if bytes.get(i + 1) == Some(&close) {
                        out.push(open as char);
                        out.push(close as char);
                        i += 2;
                        continue;
                    }
                    out.push(open as char);
                    indent += 1;
                    out.push('\n');
                    for _ in 0..indent {
                        out.push_str("  ");
                    }
                    i += 1;
                }
                b'}' | b']' => {
                    if indent > 0 {
                        indent = indent.saturating_sub(1);
                    }
                    out.push('\n');
                    for _ in 0..indent {
                        out.push_str("  ");
                    }
                    out.push(bytes[i] as char);
                    i += 1;
                }
                b',' => {
                    out.push(',');
                    out.push('\n');
                    for _ in 0..indent {
                        out.push_str("  ");
                    }
                    i += 1;
                }
                b':' => {
                    out.push(':');
                    out.push(' ');
                    i += 1;
                }
                other => {
                    out.push(other as char);
                    i += 1;
                }
            }
        }
        out
    }
    mod string_decode;
    pub use string_decode::unescape_json_string;
    /// A minimal JSON parser over `&str`.
    #[derive(Clone, Copy)]
    pub struct Parser<'a> {
        s: &'a [u8],
        i: usize,
    }
    impl<'a> Parser<'a> {
        const LEADING_ZERO_MSG: &'static str = "leading zeros are not allowed in JSON numbers";
        /// Apply the original complete-document depth preflight before a typed field walk.
        ///
        /// This shares the allocation-free depth helper used by [`from_json`]. It
        /// neither parses fields nor changes the cursor or inherited decode context.
        ///
        /// # Errors
        /// Returns the original document nesting refusal before invoking a field decoder.
        pub fn preflight_document(&self) -> Result<(), Error> {
            ensure_json_value_depth(document_json_value_depth(self.input()))
        }
        /// Finish the original document with the exact ordinary trailing-position error.
        ///
        /// Whitespace is consumed. No trailing token is parsed or discarded, and no
        /// cursor, source or decoder budget is replaced. Callers retire their typed
        /// result on failure using its existing owner/drop contract.
        ///
        /// # Errors
        /// Returns the same trailing-character byte/line/column as [`from_json`].
        pub fn finish_document(&mut self) -> Result<(), Error> {
            self.skip_ws();
            if !self.eof() {
                let (byte, line, col) = pos_from_offset(self.input(), self.position());
                return Err(Error::TrailingCharacters { byte, line, col });
            }
            Ok(())
        }

        #[inline]
        fn pos_meta(&self, pos: usize) -> (usize, usize, usize) {
            pos_from_offset(self.input(), pos)
        }
        #[cold]
        #[inline(never)]
        fn err_at(&self, pos: usize, msg: &'static str) -> Error {
            let (byte, line, col) = self.pos_meta(pos);
            Error::WithPos {
                msg,
                byte,
                line,
                col,
            }
        }
        #[cold]
        #[inline(never)]
        fn err_unexpected_char(&self) -> Error {
            let (byte, line, col) = self.pos_meta(self.i.min(self.s.len()));
            let found = if self.i < self.s.len() {
                UnexpectedToken::Char(self.s[self.i] as char)
            } else {
                UnexpectedToken::Eof
            };
            Error::UnexpectedCharacter {
                found,
                byte,
                line,
                col,
            }
        }
        #[inline]
        fn err_expected_digits(&self) -> Error {
            let (byte, line, col) = self.pos_meta(self.i.min(self.s.len()));
            Error::ExpectedDigits { byte, line, col }
        }
        #[inline]
        fn err_here(&self, msg: &'static str) -> Error {
            self.err_at(self.i.min(self.s.len()), msg)
        }
        /// Create a new parser over string slice `s`.
        pub fn new(s: &'a str) -> Self {
            Self {
                s: s.as_bytes(),
                i: 0,
            }
        }
        /// Create a new parser starting at byte position `pos`.
        ///
        /// # Panics
        ///
        /// Panics when `pos` is outside the input or is not a UTF-8 character boundary.
        pub fn new_at(s: &'a str, pos: usize) -> Self {
            assert!(
                pos <= s.len() && s.is_char_boundary(pos),
                "JSON parser start must be a UTF-8 character boundary"
            );
            Self {
                s: s.as_bytes(),
                i: pos,
            }
        }
        /// Current byte position in the input stream.
        pub fn position(&self) -> usize {
            self.i
        }
        /// Borrow the remaining input as a `&str` from the current position to the end.
        ///
        /// # Panics
        ///
        /// Panics if a caller used the byte-level [`Self::bump`] API to stop
        /// inside a raw multi-byte UTF-8 scalar.
        pub fn input_from_pos(&self) -> &'a str {
            self.input()
                .get(self.i..)
                .expect("JSON parser position must remain a UTF-8 character boundary")
        }
        /// Borrow the full original input as a `&str`.
        pub fn input(&self) -> &'a str {
            // SAFETY: `self.s` is borrowed immutably from the `&str` supplied
            // to `new` or `new_at`; only the cursor changes.
            unsafe { std::str::from_utf8_unchecked(self.s) }
        }
        /// Return true if no more input remains.
        pub fn eof(&self) -> bool {
            self.i >= self.s.len()
        }
        /// Peek at the next byte without consuming it.
        pub fn peek(&self) -> Option<u8> {
            self.s.get(self.i).copied()
        }
        /// Consume and return the next byte.
        pub fn bump(&mut self) -> Option<u8> {
            let b = self.s.get(self.i).copied();
            if b.is_some() {
                self.i += 1;
            }
            b
        }
        /// Skip any ASCII whitespace.
        pub fn skip_ws(&mut self) {
            while let Some(b) = self.peek() {
                if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                    self.i += 1;
                } else {
                    break;
                }
            }
        }
        /// Expect the next non-whitespace byte to equal `b`.
        pub fn expect(&mut self, b: u8) -> Result<(), Error> {
            self.skip_ws();
            match self.peek() {
                Some(x) if x == b => {
                    // Consume only on success to keep error position stable
                    self.bump();
                    Ok(())
                }
                _ => Err(self.err_unexpected_char()),
            }
        }
        /// Compatibility: consume an expected byte (alias of expect).
        pub fn consume_char(&mut self, b: u8) -> Result<(), Error> {
            self.expect(b)
        }
        /// Compatibility: try to consume an expected byte, returning true if consumed.
        pub fn try_consume_char(&mut self, b: u8) -> Result<bool, Error> {
            self.skip_ws();
            if self.peek() == Some(b) {
                self.bump();
                Ok(true)
            } else {
                Ok(false)
            }
        }
        /// Compatibility: consume a comma if present after optional whitespace.
        pub fn consume_comma_if_present(&mut self) -> Result<bool, Error> {
            self.skip_ws();
            if self.peek() == Some(b',') {
                self.bump();
                Ok(true)
            } else {
                Ok(false)
            }
        }
        /// Parse a JSON `null` token.
        pub fn parse_null(&mut self) -> Result<(), Error> {
            self.skip_ws();
            let rest = &self.s.get(self.i..).ok_or_else(|| self.err_here("eof"))?;
            if rest.starts_with(b"null") {
                self.i += 4;
                Ok(())
            } else {
                let (byte, line, col) = self.pos_meta(self.i);
                Err(Error::ExpectedNull { byte, line, col })
            }
        }
        /// Check the complete payload of a derived unit variant.
        ///
        /// # Errors
        /// Reports the payload's own parse position or trailing content.
        #[doc(hidden)]
        pub fn parse_unit_variant(content: &'a str, variant: &str) -> Result<(), Error> {
            let mut parser = Self::new(content);
            parser.parse_null()?;
            parser.skip_ws();
            if !parser.eof() {
                return Err(Error::Message(format!(
                    "unexpected content for unit variant `{variant}`"
                )));
            }
            Ok(())
        }
        /// Parse a boolean.
        pub fn parse_bool(&mut self) -> Result<bool, Error> {
            self.skip_ws();
            let rest = &self.s[self.i..];
            if rest.starts_with(b"true") {
                self.i += 4;
                Ok(true)
            } else if rest.starts_with(b"false") {
                self.i += 5;
                Ok(false)
            } else {
                let (byte, line, col) = self.pos_meta(self.i);
                Err(Error::ExpectedBool { byte, line, col })
            }
        }
        /// Parse a non-negative integer into `u64`.
        pub fn parse_u64(&mut self) -> Result<u64, Error> {
            number::unsigned(self, number::Source::Parser)
        }
        /// Parse a JSON array into `Vec<T>` using `JsonDeserialize` for elements.
        pub fn parse_array<T: JsonDeserialize>(&mut self) -> Result<Vec<T>, Error> {
            self.parse_array_with(try_decode_vec_with_capacity, T::json_deserialize, Vec::push)
        }
        /// Parse one array into the caller's original allocation destination.
        ///
        /// The sole array preflight, delimiters, cursor and error positions are
        /// shared with ordinary decoding. `reserve` receives the exact admitted
        /// element count before any element is parsed. The caller funds its
        /// backing and each nested field; `push` must not allocate or exceed it.
        /// The inherited decoder context and observer are unchanged.
        ///
        /// # Errors
        /// Preserves native JSON errors and the original destination/field refusal.
        pub fn parse_array_with<T, E, B>(
            &mut self,
            mut reserve: impl FnMut(usize) -> Result<B, E>,
            mut parse: impl FnMut(&mut Self) -> Result<T, E>,
            mut push: impl FnMut(&mut B, T),
        ) -> Result<B, E>
        where
            E: From<Error>,
        {
            let entries = self.preflight_container_entries(b'[')?;
            let mut out = reserve(entries)?;
            self.skip_ws();
            self.expect(b'[')?;
            self.skip_ws();
            if matches!(self.peek(), Some(b']')) {
                self.bump();
                return Ok(out);
            }
            loop {
                let value = parse(self)?;
                push(&mut out, value);
                self.skip_ws();
                match self.bump() {
                    Some(b',') => continue,
                    Some(b']') => break,
                    _ => {
                        let (byte, line, col) = self.pos_meta(self.i);
                        return Err(Error::ExpectedCommaOrArrayEnd { byte, line, col }.into());
                    }
                }
            }
            Ok(out)
        }
        /// Parse a JSON `f64` number using the generic implementation.
        #[inline]
        pub fn parse_f64(&mut self) -> Result<f64, Error> {
            <f64 as JsonDeserialize>::json_deserialize(self)
        }
        /// Try to consume a JSON `null` token without erroring when absent.
        #[inline]
        pub fn try_consume_null(&mut self) -> Result<bool, Error> {
            self.skip_ws();
            if let Some(rest) = self.s.get(self.i..)
                && rest.starts_with(b"null")
            {
                self.i += 4;
                return Ok(true);
            }
            Ok(false)
        }
        /// Parse and skip a JSON string without allocating; validates structure.
        pub fn skip_string(&mut self) -> Result<(), Error> {
            self.skip_string_bounded(usize::MAX).map(|_| ())
        }
        /// Parse and skip a JSON string while enforcing its exact decoded
        /// UTF-8 byte length before any owned string allocation.
        ///
        /// Returns the decoded byte length. JSON escapes and surrogate pairs count as the bytes of
        /// their decoded Unicode scalar value rather than their source spelling.
        pub fn skip_string_bounded(
            &mut self,
            maximum_decoded_bytes: usize,
        ) -> Result<usize, Error> {
            self.expect(b'"')?;
            let mut decoded = 0;
            loop {
                // Stop at the first byte over budget. A refusal must still
                // leave the parser at the end of that complete UTF-8 scalar.
                let remaining = &self.s[self.i..];
                let probe = remaining
                    .len()
                    .min((maximum_decoded_bytes - decoded).saturating_add(1));
                let plain = preflight::plain_string_prefix(&remaining[..probe]);
                self.i += plain;
                decoded += plain;
                if decoded > maximum_decoded_bytes {
                    while !self.input().is_char_boundary(self.i) {
                        self.i += 1;
                    }
                    break;
                }
                match self.bump() {
                    Some(b'"') => return Ok(decoded),
                    Some(b'\\') => {
                        decoded += self.read_escape(None)?.len_utf8();
                        if decoded > maximum_decoded_bytes {
                            break;
                        }
                    }
                    Some(_) => {
                        let (byte, line, col) = self.pos_meta(self.i - 1);
                        return Err(Error::ControlInString { byte, line, col });
                    }
                    None => {
                        let (byte, line, col) = self.pos_meta(self.i);
                        return Err(Error::UnterminatedString { byte, line, col });
                    }
                }
            }
            Err(Error::Message(format!(
                "decoded JSON string exceeds the {maximum_decoded_bytes}-byte limit"
            )))
        }
        // The backslash has already been consumed. Streamed parsing can
        // diagnose each missing byte. A known closing quote also bounds
        // lookahead for the complete low-surrogate escape.
        fn read_escape(&mut self, end: Option<usize>) -> Result<char, Error> {
            let escape = self.bump().ok_or_else(|| {
                let (byte, line, col) = self.pos_meta(self.i);
                Error::EofEscape { byte, line, col }
            })?;
            match escape {
                b'"' | b'\\' | b'/' => Ok(char::from(escape)),
                b'b' => Ok('\u{8}'),
                b'f' => Ok('\u{c}'),
                b'n' => Ok('\n'),
                b'r' => Ok('\r'),
                b't' => Ok('\t'),
                b'u' => self.read_unicode_escape(end),
                _ => Err(self.err_at(self.i - 1, "bad escape")),
            }
        }
        #[inline(never)]
        fn read_unicode_escape(&mut self, end: Option<usize>) -> Result<char, Error> {
            let first = self.read_hex_quad()?;
            let value = match first {
                0xD800..=0xDBFF => {
                    if self.peek() != Some(b'\\')
                        || end.is_some_and(|end| {
                            end.saturating_sub(self.i) < 6 || self.s[self.i + 1] != b'u'
                        })
                    {
                        return Err(self.err_at(self.i, "expected low surrogate"));
                    }
                    self.bump();
                    if self.bump() != Some(b'u') {
                        return Err(self.err_at(self.i, "expected \\u for low surrogate"));
                    }
                    let low = self.read_hex_quad()?;
                    if !(0xDC00..=0xDFFF).contains(&low) {
                        return Err(self.err_at(self.i - 1, "invalid low surrogate"));
                    }
                    0x1_0000 + ((first - 0xD800) << 10) + (low - 0xDC00)
                }
                0xDC00..=0xDFFF => {
                    return Err(self.err_at(self.i - 1, "unexpected low surrogate"));
                }
                _ => first,
            };
            char::from_u32(value).ok_or_else(|| self.err_at(self.i - 1, "invalid codepoint"))
        }
        fn read_hex_quad(&mut self) -> Result<u32, Error> {
            let mut value = 0u32;
            for _ in 0..4 {
                let hex = self.bump().ok_or_else(|| {
                    let (byte, line, col) = self.pos_meta(self.i);
                    Error::EofHex { byte, line, col }
                })?;
                value = (value << 4)
                    | match hex {
                        b'0'..=b'9' => u32::from(hex - b'0'),
                        b'a'..=b'f' => u32::from(hex - b'a' + 10),
                        b'A'..=b'F' => u32::from(hex - b'A' + 10),
                        _ => {
                            let (byte, line, col) = self.pos_meta(self.i.saturating_sub(1));
                            return Err(Error::InvalidHex { byte, line, col });
                        }
                    };
            }
            Ok(value)
        }
        fn parse_object_key(&mut self) -> Result<String, Error> {
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() == Some(b':') {
                self.bump();
                Ok(key)
            } else {
                let (byte, line, col) = self.pos_meta(self.i);
                Err(Error::ExpectedColon { byte, line, col })
            }
        }
        fn preflight_container_entries(&mut self, opening: u8) -> Result<usize, Error> {
            self.skip_ws();
            if self.peek() != Some(opening) {
                let (byte, line, col) = self.pos_meta(self.i);
                return Err(if opening == b'[' {
                    Error::ExpectedArrayStart { byte, line, col }
                } else {
                    Error::ExpectedObjectStart { byte, line, col }
                });
            }
            let (profile, _) = preflight::container_profile_at_depth(self.input(), self.i, 1)
                .map_err(|error| self.lexical_preflight_error(error))?;
            ensure_json_value_depth(profile.max_nesting_depth())?;
            let entries = profile.root_container_entries();
            crate::core::enforce_decode_sequence_length(
                u64::try_from(entries).map_err(|_| Error::DecodeResourceLimit)?,
            )
            .map_err(Error::from_decode_resource)?;
            Ok(entries)
        }
        /// Count and charge the entries in the next object without allocating.
        #[doc(hidden)]
        pub fn preflight_object_entries(&mut self) -> Result<usize, Error> {
            self.preflight_container_entries(b'{')
        }
        /// Decode a derived struct field, retaining the presence of explicit nulls.
        ///
        /// # Errors
        /// Returns the field's decoding error, or a duplicate-field error before
        /// reading the value when the field was already present.
        #[doc(hidden)]
        #[inline(never)]
        pub fn parse_named_field<T: JsonDeserialize>(
            &mut self,
            slot: &mut Option<T>,
            key: &str,
        ) -> Result<(), Error> {
            if slot.is_some() {
                return Err(Error::duplicate_field(key));
            }
            self.parse_field_value(slot)
        }

        /// Decode a field into its slot after its wire name was accepted.
        ///
        /// # Errors
        /// Propagates the value decoder's error without updating the slot.
        #[doc(hidden)]
        #[inline(never)]
        pub fn parse_field_value<T: JsonDeserialize>(
            &mut self,
            slot: &mut Option<T>,
        ) -> Result<(), Error> {
            *slot = Some(T::json_deserialize(self)?);
            Ok(())
        }
        /// Count and charge the entries in the next array without allocating.
        #[doc(hidden)]
        pub fn preflight_array_entries(&mut self) -> Result<usize, Error> {
            self.preflight_container_entries(b'[')
        }
        /// Visit a derived object's fields in input order after checking its resource limits.
        ///
        /// The callback starts at the value following each key and consumes that value.
        ///
        /// # Errors
        /// Propagates the first preflight, key, value, or delimiter error.
        #[doc(hidden)]
        pub fn visit_object_fields(
            &mut self,
            field: &mut dyn FnMut(&mut Self, KeyRef<'a>) -> Result<(), Error>,
        ) -> Result<(), Error> {
            self.preflight_object_entries()?;
            self.expect(b'{')?;
            if self.try_consume_char(b'}')? {
                return Ok(());
            }
            loop {
                let key = self.parse_key()?;
                field(self, key)?;
                if !self.try_consume_char(b',')? {
                    return self.expect(b'}');
                }
            }
        }
        /// Dispatch known fields to their declaration indices after object preflight.
        ///
        /// Entry `i` holds the end of name `i` in `names` and the declaration
        /// index of the `i`th name in lexical order. The derive supplies distinct
        /// names, valid UTF-8 boundaries, and one zeroed bit per distinct name.
        ///
        /// # Errors
        /// Propagates the original preflight, field, unknown-key or delimiter error.
        #[doc(hidden)]
        pub fn visit_indexed_object_fields(
            &mut self,
            names: &str,
            entries: &[(u16, u16)],
            deny_unknown_fields: bool,
            seen: &mut [u64],
            read: &mut dyn FnMut(&mut Self, u16) -> Result<(), Error>,
        ) -> Result<(), Error> {
            let name_at = |index: usize| {
                let start = if index == 0 { 0 } else { entries[index - 1].0 };
                &names.as_bytes()[usize::from(start)..usize::from(entries[index].0)]
            };
            let mut next = 0;
            self.visit_object_fields(&mut |parser, key| {
                let key = key.as_str();
                let index = if next < entries.len() && name_at(next) == key.as_bytes() {
                    next as u16
                } else {
                    match entries.binary_search_by(|&(_, index)| {
                        name_at(usize::from(index)).cmp(key.as_bytes())
                    }) {
                        Ok(position) => entries[position].1,
                        Err(_) if deny_unknown_fields => return Err(Error::unknown_field(key)),
                        Err(_) => return parser.skip_value_lexical(),
                    }
                };
                let word = &mut seen[usize::from(index) / 64];
                let mask = 1u64 << (index % 64);
                if *word & mask != 0 {
                    return Err(Error::duplicate_field(key));
                }
                *word |= mask;
                next = usize::from(index) + 1;
                read(parser, index)
            })
        }

        /// Borrow the exact source spelling of the next JSON value.
        ///
        /// The value boundary is found with the allocation-free bounded lexical scanner. This is
        /// intended for typed dispatch (notably tagged enums) that immediately parses the borrowed
        /// fragment and therefore must not copy an attacker-sized `content` subtree first.
        pub fn raw_value_slice(&mut self) -> Result<&'a str, Error> {
            self.skip_ws();
            let start = self.i;
            let (profile, end) = preflight::value_profile_at_depth(self.input(), start, 1)
                .map_err(|error| self.lexical_preflight_error(error))?;
            ensure_json_value_depth(profile.max_nesting_depth())?;
            self.i = end;
            Ok(&self.input()[start..end])
        }
        /// Read the tag and borrow the payload of a derived adjacently tagged enum.
        ///
        /// # Errors
        /// Preserves lexical and resource errors, duplicate fields, missing fields
        /// and the enum's unknown-field policy before decoding the payload.
        #[doc(hidden)]
        pub fn parse_tagged_fields(
            &mut self,
            tag_key: &str,
            content_key: &str,
            deny_unknown_fields: bool,
        ) -> Result<(String, &'a str), Error> {
            self.skip_ws();
            self.preflight_object_entries()?;
            self.expect(b'{')?;
            let mut tag = None;
            let mut content = None;
            if !self.try_consume_char(b'}')? {
                loop {
                    let key = self.parse_key()?;
                    if key.as_str() == tag_key {
                        if tag.is_some() {
                            return Err(Error::duplicate_field(tag_key));
                        }
                        tag = Some(self.parse_string()?);
                    } else if key.as_str() == content_key {
                        if content.is_some() {
                            return Err(Error::duplicate_field(content_key));
                        }
                        content = Some(self.raw_value_slice()?);
                    } else if deny_unknown_fields {
                        return Err(Error::unknown_field(key.as_str()));
                    } else {
                        self.skip_value_lexical()?;
                    }
                    if !self.try_consume_char(b',')? {
                        self.expect(b'}')?;
                        break;
                    }
                }
            }
            let tag = tag.ok_or_else(|| Error::Message(format!("missing `{tag_key}` field")))?;
            let content = content.ok_or_else(|| Error::missing_field(content_key))?;
            Ok((tag, content))
        }
        /// Skip the next JSON value with bounded stack and no owned value tree.
        ///
        /// Duplicate object names remain the responsibility of a typed object
        /// decoder. The lexical walk validates the complete value grammar,
        /// including strings, numbers, delimiters, and nesting depth.
        pub fn skip_value_lexical(&mut self) -> Result<(), Error> {
            self.skip_ws();
            let start = self.i;
            let (profile, end) = preflight::value_profile_at_depth(self.input(), start, 1)
                .map_err(|error| self.lexical_preflight_error(error))?;
            ensure_json_value_depth(profile.max_nesting_depth())?;
            self.i = end;
            Ok(())
        }
        fn lexical_preflight_error(&self, error: preflight::JsonPreflightError) -> Error {
            if error.resource_kind() == Some(preflight::JsonPreflightResource::NestingDepth) {
                return Error::NestingDepthExceeded {
                    depth: error.attempted(),
                    limit: error.limit(),
                    context: "JSON value",
                };
            }
            let (byte, line, col) = self.pos_meta(error.offset());
            if error.syntax_kind() == Some(preflight::JsonPreflightSyntax::UnexpectedToken) {
                let found = self
                    .s
                    .get(error.offset())
                    .map_or(UnexpectedToken::Eof, |byte| {
                        UnexpectedToken::Char(char::from(*byte))
                    });
                return Error::UnexpectedCharacter {
                    found,
                    byte,
                    line,
                    col,
                };
            }
            Error::WithPos {
                msg: error.syntax_kind().map_or(
                    "JSON lexical counter overflow",
                    preflight::JsonPreflightSyntax::message,
                ),
                byte,
                line,
                col,
            }
        }
        /// Skip over the next exact JSON value without constructing an owned
        /// recursive [`Value`] tree.
        ///
        /// The walk is iterative and enforces the same structural depth, number, string, surrogate,
        /// and duplicate-key rules as [`parse_value`].
        pub fn skip_value(&mut self) -> Result<(), Error> {
            self.skip_value_at_depth(1)
        }
        /// Skip an exact JSON value that will appear at `root_depth` in its enclosing document.
        #[doc(hidden)]
        pub fn skip_value_at_depth(&mut self, root_depth: usize) -> Result<(), Error> {
            if root_depth == 0 {
                return Err(Error::Message(
                    "JSON root depth must be at least 1".to_owned(),
                ));
            }
            enum Frame {
                Array {
                    child_depth: usize,
                },
                Object {
                    keys: std::collections::BTreeSet<String>,
                    pending_key: Option<String>,
                    child_depth: usize,
                },
            }
            enum Action {
                ParseNext(usize),
                Close,
            }
            self.skip_ws();
            let (profile, _) =
                preflight::value_profile_at_depth(self.input(), self.position(), root_depth)
                    .map_err(|error| self.lexical_preflight_error(error))?;
            ensure_json_value_depth(profile.max_nesting_depth())?;
            let mut frames = Vec::<Frame>::new();
            let mut next_depth = root_depth;
            'parse: loop {
                ensure_json_value_depth(next_depth)?;
                self.skip_ws();
                match self.peek() {
                    Some(b'{') => {
                        self.bump();
                        self.skip_ws();
                        if self.peek() == Some(b'}') {
                            self.bump();
                        } else {
                            let pending_key = Some(self.parse_object_key()?);
                            let child_depth = next_depth.saturating_add(1);
                            frames.push(Frame::Object {
                                keys: std::collections::BTreeSet::new(),
                                pending_key,
                                child_depth,
                            });
                            next_depth = child_depth;
                            continue 'parse;
                        }
                    }
                    Some(b'[') => {
                        self.bump();
                        self.skip_ws();
                        if self.peek() == Some(b']') {
                            self.bump();
                        } else {
                            let child_depth = next_depth.saturating_add(1);
                            frames.push(Frame::Array { child_depth });
                            next_depth = child_depth;
                            continue 'parse;
                        }
                    }
                    Some(b'"') => self.skip_string()?,
                    Some(b't') | Some(b'f') => {
                        self.parse_bool()?;
                    }
                    Some(b'n') => self.parse_null()?,
                    Some(b'-') | Some(b'0'..=b'9') => {
                        number::parse(self, number::Target::Value)?;
                    }
                    Some(_) => return Err(self.err_unexpected_char()),
                    None => {
                        let (byte, line, col) = self.pos_meta(self.i);
                        return Err(Error::UnexpectedEof { byte, line, col });
                    }
                }
                loop {
                    let Some(frame) = frames.last_mut() else {
                        return Ok(());
                    };
                    self.skip_ws();
                    let action = match frame {
                        Frame::Array { child_depth } => match self.peek() {
                            Some(b',') => {
                                self.bump();
                                self.skip_ws();
                                Action::ParseNext(*child_depth)
                            }
                            Some(b']') => {
                                self.bump();
                                Action::Close
                            }
                            _ => {
                                let (byte, line, col) = self.pos_meta(self.i);
                                return Err(Error::ExpectedCommaOrArrayEnd { byte, line, col });
                            }
                        },
                        Frame::Object {
                            keys,
                            pending_key,
                            child_depth,
                        } => {
                            let key = pending_key
                                .take()
                                .expect("iterative JSON object frame has no pending key");
                            if !keys.insert(key.clone()) {
                                return Err(Error::duplicate_field(key));
                            }
                            match self.peek() {
                                Some(b',') => {
                                    self.bump();
                                    self.skip_ws();
                                    *pending_key = Some(self.parse_object_key()?);
                                    Action::ParseNext(*child_depth)
                                }
                                Some(b'}') => {
                                    self.bump();
                                    Action::Close
                                }
                                _ => {
                                    let (byte, line, col) = self.pos_meta(self.i);
                                    return Err(Error::ExpectedCommaOrObjectEnd {
                                        byte,
                                        line,
                                        col,
                                    });
                                }
                            }
                        }
                    };
                    match action {
                        Action::ParseNext(depth) => {
                            next_depth = depth;
                            continue 'parse;
                        }
                        Action::Close => {
                            frames.pop();
                        }
                    }
                }
            }
        }
        /// Parse a JSON object key and return a borrowed `&str` when no escapes are present,
        /// or an owned `String` otherwise. This avoids allocating in the common fast path.
        ///
        /// After reading the key string, this function also consumes the mandatory colon `:`
        /// delimiter (with optional surrounding whitespace), positioning the parser at the start of
        /// the value. This matches the typical caller contract used across tests and benches.
        pub fn parse_key(&mut self) -> Result<KeyRef<'a>, Error> {
            self.parse_key_with_owned(|parser| parser.parse_string())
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
            self.parse_key_with_owned(|parser| parser.parse_string_with_buffer(allocate))
        }
        fn parse_key_with_owned<B, E: From<Error>>(
            &mut self,
            parse_owned: impl FnOnce(&mut Parser<'a>) -> Result<B, E>,
        ) -> Result<KeyRef<'a, B>, E> {
            self.expect(b'"')?;
            let start = self.i;
            let end = start + preflight::plain_string_prefix(&self.s[start..]);
            if self.s.get(end) == Some(&b'"') {
                self.i = end + 1;
                self.consume_key_colon()?;
                // Both endpoints adjoin ASCII quotes in the original UTF-8 input.
                let key = &self.input()[start..end];
                check_json_string_length(key.len())?;
                return Ok(KeyRef::Borrowed(key));
            }
            // Slow path: re-parse from the opening quote using the general string parser
            let mut tmp = Parser::new_at(self.input(), start - 1);
            let s = parse_owned(&mut tmp)?;
            self.i = tmp.i;
            self.consume_key_colon()?;
            Ok(KeyRef::Owned(s))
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
    }
    /// Trait for types that can be deserialized from JSON using the simple parser.
    pub trait JsonDeserialize: Sized {
        /// Parse `Self` from the parser.
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error>;
        /// Drop a value constructed before a top-level parse error is known.
        ///
        /// Most deserialized types use ordinary drop. Recursive native JSON
        /// values override this hook so malformed trailing input cannot turn
        /// otherwise bounded parsing into recursive error cleanup.
        #[doc(hidden)]
        fn json_drop_after_error(self) {}
        /// Convert a pre-parsed [`Value`] into `Self`.
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            json_from_value_via_string::<Self>(value)
        }
    }
    /// Marker trait mirroring `serde::de::DeserializeOwned` for Norito JSON.
    pub trait JsonDeserializeOwned: JsonDeserialize {}
    impl<T: JsonDeserialize> JsonDeserializeOwned for T {}
    pub use JsonDeserializeOwned as DeserializeOwned;
    fn json_from_value_via_string<T: JsonDeserialize>(value: &Value) -> Result<T, Error> {
        value_depth::ensure(value)?;
        let json = to_json_bounded(value, usize::MAX)
            .map_err(|error| Error::from_decode_resource(error.into_core_error()))?;
        let mut parser = Parser::new(&json);
        let result = T::json_deserialize(&mut parser)?;
        parser.skip_ws();
        if !parser.eof() {
            let (byte, line, col) = parser.pos_meta(parser.position());
            result.json_drop_after_error();
            return Err(Error::TrailingCharacters { byte, line, col });
        }
        Ok(result)
    }
    impl JsonDeserialize for bool {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            p.parse_bool()
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            value
                .as_bool()
                .ok_or_else(|| Error::Message("expected bool".into()))
        }
    }
    impl JsonObjectKeyOwned for bool {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            match key {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err(Error::Message("expected bool".into())),
            }
        }
    }
    impl JsonDeserialize for u128 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            number::unsigned_wide(p, number::Source::Parser)
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if let Value::Number(number) = value
                && let Some(u) = number.as_u128()
            {
                return Ok(u);
            }
            json_from_value_via_string(value)
        }
    }
    impl JsonObjectKeyOwned for u128 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<u128>()
                .map_err(|_| Error::Message("expected u128".into()))
        }
    }
    impl JsonDeserialize for core::num::NonZeroU128 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let value = u128::json_deserialize(p)?;
            core::num::NonZeroU128::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u128".into()))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            let value = u128::json_from_value(value)?;
            core::num::NonZeroU128::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u128".into()))
        }
    }
    impl JsonObjectKeyOwned for core::num::NonZeroU128 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            let value = <u128 as JsonObjectKeyOwned>::from_json_key_text(key)?;
            core::num::NonZeroU128::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u128".into()))
        }
    }
    impl JsonDeserialize for u64 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            p.parse_u64()
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if let Some(n) = value.as_u64() {
                return Ok(n);
            }
            json_from_value_via_string(value)
        }
    }
    impl JsonObjectKeyOwned for u64 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<u64>()
                .map_err(|_| Error::Message("expected u64".into()))
        }
    }
    impl JsonDeserialize for core::num::NonZeroU64 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let value = p.parse_u64()?;
            core::num::NonZeroU64::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u64".into()))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            let value = u64::json_from_value(value)?;
            core::num::NonZeroU64::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u64".into()))
        }
    }
    impl JsonObjectKeyOwned for core::num::NonZeroU64 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            let value = <u64 as JsonObjectKeyOwned>::from_json_key_text(key)?;
            core::num::NonZeroU64::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u64".into()))
        }
    }
    impl JsonDeserialize for core::num::NonZeroU32 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let value = p.parse_u64()?;
            let value = u32::try_from(value).map_err(|_| Error::Message("u32 overflow".into()))?;
            core::num::NonZeroU32::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u32".into()))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            let value = u32::json_from_value(value)?;
            core::num::NonZeroU32::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u32".into()))
        }
    }
    impl JsonObjectKeyOwned for core::num::NonZeroU32 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            let value = <u32 as JsonObjectKeyOwned>::from_json_key_text(key)?;
            core::num::NonZeroU32::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u32".into()))
        }
    }
    impl JsonDeserialize for u32 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let n = p.parse_u64()?;
            u32::try_from(n).map_err(|_| Error::Message("u32 overflow".into()))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if let Some(n) = value.as_u64() {
                return u32::try_from(n).map_err(|_| Error::Message("u32 overflow".into()));
            }
            json_from_value_via_string(value)
        }
    }
    impl JsonObjectKeyOwned for u32 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<u32>()
                .map_err(|_| Error::Message("u32 overflow".into()))
        }
    }
    impl JsonDeserialize for u16 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let n = p.parse_u64()?;
            u16::try_from(n).map_err(|_| Error::Message("u16 overflow".into()))
        }
    }
    impl JsonObjectKeyOwned for u16 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<u16>()
                .map_err(|_| Error::Message("u16 overflow".into()))
        }
    }
    impl JsonDeserialize for core::num::NonZeroU16 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let n = p.parse_u64()?;
            let value = u16::try_from(n).map_err(|_| Error::Message("u16 overflow".into()))?;
            core::num::NonZeroU16::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u16".into()))
        }
    }
    impl JsonObjectKeyOwned for core::num::NonZeroU16 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            let value = <u16 as JsonObjectKeyOwned>::from_json_key_text(key)?;
            core::num::NonZeroU16::new(value)
                .ok_or_else(|| Error::Message("expected non-zero u16".into()))
        }
    }
    impl JsonDeserialize for core::num::NonZeroUsize {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let n = p.parse_u64()?;
            let value = usize::try_from(n).map_err(|_| Error::Message("usize overflow".into()))?;
            core::num::NonZeroUsize::new(value)
                .ok_or_else(|| Error::Message("expected non-zero usize".into()))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            let value = usize::json_from_value(value)?;
            core::num::NonZeroUsize::new(value)
                .ok_or_else(|| Error::Message("expected non-zero usize".into()))
        }
    }
    impl JsonObjectKeyOwned for core::num::NonZeroUsize {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            let value = <usize as JsonObjectKeyOwned>::from_json_key_text(key)?;
            core::num::NonZeroUsize::new(value)
                .ok_or_else(|| Error::Message("expected non-zero usize".into()))
        }
    }
    impl JsonDeserialize for u8 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let n = p.parse_u64()?;
            u8::try_from(n).map_err(|_| Error::Message("u8 overflow".into()))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if let Some(n) = value.as_u64() {
                return u8::try_from(n).map_err(|_| Error::Message("u8 overflow".into()));
            }
            json_from_value_via_string(value)
        }
    }
    impl JsonObjectKeyOwned for u8 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<u8>()
                .map_err(|_| Error::Message("u8 overflow".into()))
        }
    }
    impl JsonDeserialize for usize {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let n = p.parse_u64()?;
            usize::try_from(n).map_err(|_| Error::Message("usize overflow".into()))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if let Some(n) = value.as_u64() {
                return usize::try_from(n).map_err(|_| Error::Message("usize overflow".into()));
            }
            json_from_value_via_string(value)
        }
    }
    impl JsonObjectKeyOwned for usize {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<usize>()
                .map_err(|_| Error::Message("usize overflow".into()))
        }
    }
    impl JsonDeserialize for i64 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            number::signed(p, number::Source::Parser)
        }
    }
    impl JsonObjectKeyOwned for i64 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<i64>()
                .map_err(|_| Error::Message("i64 overflow".into()))
        }
    }
    impl JsonDeserialize for i32 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let v = i64::json_deserialize(p)?;
            i32::try_from(v).map_err(|_| Error::Message("i32 overflow".into()))
        }
    }
    impl JsonObjectKeyOwned for i32 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<i32>()
                .map_err(|_| Error::Message("i32 overflow".into()))
        }
    }
    impl JsonDeserialize for i16 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let v = i64::json_deserialize(p)?;
            i16::try_from(v).map_err(|_| Error::Message("i16 overflow".into()))
        }
    }
    impl JsonObjectKeyOwned for i16 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<i16>()
                .map_err(|_| Error::Message("i16 overflow".into()))
        }
    }
    impl JsonDeserialize for i8 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let v = i64::json_deserialize(p)?;
            i8::try_from(v).map_err(|_| Error::Message("i8 overflow".into()))
        }
    }
    impl JsonObjectKeyOwned for i8 {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<i8>()
                .map_err(|_| Error::Message("i8 overflow".into()))
        }
    }
    impl JsonDeserialize for isize {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let v = i64::json_deserialize(p)?;
            isize::try_from(v).map_err(|_| Error::Message("isize overflow".into()))
        }
    }
    impl JsonObjectKeyOwned for isize {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse::<isize>()
                .map_err(|_| Error::Message("isize overflow".into()))
        }
    }
    impl JsonDeserialize for f64 {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            number::float(p, number::Source::Parser)
        }
    }
    impl JsonDeserialize for String {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            p.parse_string()
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if let Some(s) = value.as_str() {
                return try_decode_string_copy(s);
            }
            json_from_value_via_string(value)
        }
    }
    impl JsonObjectKeyOwned for String {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            try_decode_string_copy(key)
        }
    }
    impl JsonDeserialize for Url {
        fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, Error> {
            let raw = String::json_deserialize(parser)?;
            raw.parse()
                .map_err(|e| Error::Message(format!("invalid url: {e}")))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if let Some(s) = value.as_str() {
                return s
                    .parse()
                    .map_err(|e| Error::Message(format!("invalid url: {e}")));
            }
            json_from_value_via_string(value)
        }
    }
    impl JsonObjectKeyOwned for Url {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            key.parse()
                .map_err(|e| Error::Message(format!("invalid url: {e}")))
        }
    }
    impl JsonDeserialize for std::time::Duration {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let mut map = MapVisitor::new(p)?;
            let mut secs: Option<u64> = None;
            let mut nanos: Option<u32> = None;
            while let Some(key) = map.next_key()? {
                match key.as_str() {
                    "secs" => {
                        if secs.is_some() {
                            return Err(Error::duplicate_field("secs"));
                        }
                        secs = Some(map.parse_value::<u64>()?);
                    }
                    "nanos" => {
                        if nanos.is_some() {
                            return Err(Error::duplicate_field("nanos"));
                        }
                        nanos = Some(map.parse_value::<u32>()?);
                    }
                    _ => map.skip_value()?,
                }
            }
            map.finish()?;
            let secs = secs.ok_or_else(|| Error::missing_field("secs"))?;
            let nanos = nanos.ok_or_else(|| Error::missing_field("nanos"))?;
            Ok(std::time::Duration::from_secs(secs)
                + std::time::Duration::from_nanos(u64::from(nanos)))
        }
    }
    impl JsonSerialize for std::path::PathBuf {
        fn json_serialize(&self, out: &mut String) {
            write_json_string(&self.to_string_lossy(), out);
        }
    }
    impl JsonDeserialize for std::path::PathBuf {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let raw = p.parse_string()?;
            Ok(std::path::PathBuf::from(raw))
        }
    }
    // NOTE: arena-backed string parsing API can be added here in a follow-up using a
    // dedicated reference type to handle lifetimes of input vs arena correctly.
    impl<T: JsonDeserialize> JsonDeserialize for Option<T> {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            p.skip_ws();
            if let Some(rest) = p.s.get(p.i..)
                && rest.starts_with(b"null")
            {
                p.i += 4;
                return Ok(None);
            }
            let v = T::json_deserialize(p)?;
            Ok(Some(v))
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if value.is_null() {
                Ok(None)
            } else {
                T::json_from_value(value).map(Some)
            }
        }
    }
    impl JsonDeserialize for () {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            p.skip_ws();
            if p.try_consume_null()? {
                Ok(())
            } else {
                Err(Error::Message("expected null".into()))
            }
        }
    }
    impl<T: JsonDeserialize> JsonDeserialize for Vec<T> {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            p.parse_array::<T>()
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            value_depth::ensure(value)?;
            if let Value::Array(items) = value {
                if !cfg!(all(test, sumeragi_norito_mutation = "NC9")) {
                    crate::core::enforce_decode_sequence_length(
                        u64::try_from(items.len()).map_err(|_| Error::DecodeResourceLimit)?,
                    )
                    .map_err(Error::from_decode_resource)?;
                }
                let mut out = try_decode_vec_with_capacity(items.len())?;
                for item in items {
                    out.push(T::json_from_value(item)?);
                }
                Ok(out)
            } else {
                json_from_value_via_string(value)
            }
        }
    }
    impl<T> JsonDeserialize for std::collections::BTreeSet<T>
    where
        T: JsonDeserialize + Ord,
    {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            let entries = p.preflight_container_entries(b'[')?;
            crate::core::reserve_decode_btree_allocation::<T, ()>(entries)
                .map_err(Error::from_decode_resource)?;
            let mut set = std::collections::BTreeSet::new();
            p.skip_ws();
            p.expect(b'[')?;
            p.skip_ws();
            if p.try_consume_char(b']')? {
                return Ok(set);
            }
            loop {
                let value = T::json_deserialize(p)?;
                if !set.insert(value) {
                    return Err(Error::Message("duplicate element in set".into()));
                }
                p.skip_ws();
                if p.try_consume_char(b',')? {
                    continue;
                }
                p.expect(b']')?;
                break;
            }
            Ok(set)
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            value_depth::ensure(value)?;
            if let Value::Array(items) = value {
                if !cfg!(all(test, sumeragi_norito_mutation = "NC10")) {
                    crate::core::enforce_decode_sequence_length(
                        u64::try_from(items.len()).map_err(|_| Error::DecodeResourceLimit)?,
                    )
                    .map_err(Error::from_decode_resource)?;
                }
                crate::core::reserve_decode_btree_allocation::<T, ()>(items.len())
                    .map_err(Error::from_decode_resource)?;
                let mut set = std::collections::BTreeSet::new();
                for item in items {
                    let v = T::json_from_value(item)?;
                    if !set.insert(v) {
                        return Err(Error::Message("duplicate element in set".into()));
                    }
                }
                Ok(set)
            } else {
                json_from_value_via_string(value)
            }
        }
    }
    impl JsonDeserialize for Value {
        fn json_deserialize(p: &mut Parser<'_>) -> Result<Self, Error> {
            parse_value_internal(p, 1)
        }
        fn json_drop_after_error(self) {
            drop_json_value_iteratively(self);
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            value_depth::ensure(value)?;
            if cfg!(all(test, sumeragi_norito_mutation = "NC8")) {
                return Ok(value.clone());
            }
            match value {
                Value::Null => Ok(Value::Null),
                Value::Bool(value) => Ok(Value::Bool(*value)),
                Value::Number(value) => Ok(Value::Number(*value)),
                Value::String(value) => try_decode_string_copy(value).map(Value::String),
                Value::Array(_) => Vec::<Value>::json_from_value(value).map(Value::Array),
                Value::Object(_) => Map::json_from_value(value).map(Value::Object),
            }
        }
    }
    mod stage1;
    #[cfg(feature = "bench-internal")]
    pub use stage1::build_struct_index_scalar_bench;
    pub use stage1::{
        StructIndex, build_struct_index, build_struct_index_scalar_test, reset_stage1_backends,
    };
    #[cfg(all(feature = "parallel-stage1", feature = "bench-internal"))]
    pub use stage1::{build_struct_index_parallel_bench, build_struct_index_parallel_with_chunks};

    fn document_json_value_depth(input: &str) -> usize {
        let bytes = input.as_bytes();
        let mut container_depth = 0_usize;
        let mut maximum_depth = usize::from(
            bytes
                .iter()
                .any(|byte| !matches!(byte, b' ' | b'\n' | b'\r' | b'\t')),
        );
        let first_forbidden_depth = MAX_JSON_VALUE_NESTING_DEPTH.saturating_add(1);
        let mut in_string = false;
        let mut escaped = false;
        for (offset, &byte) in bytes.iter().enumerate() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    in_string = false;
                }
                continue;
            }
            if byte == b'"' {
                in_string = true;
                continue;
            }
            let matching_close = match byte {
                b'{' => Some(b'}'),
                b'[' => Some(b']'),
                b'}' | b']' => {
                    container_depth = container_depth.saturating_sub(1);
                    None
                }
                _ => None,
            };
            let Some(matching_close) = matching_close else {
                continue;
            };
            container_depth = container_depth.saturating_add(1);
            maximum_depth = maximum_depth.max(container_depth);
            if maximum_depth >= first_forbidden_depth {
                return first_forbidden_depth;
            }
            let mut next = offset.saturating_add(1);
            while matches!(bytes.get(next), Some(b' ' | b'\n' | b'\r' | b'\t')) {
                next = next.saturating_add(1);
            }
            if bytes.get(next).copied() != Some(matching_close) {
                maximum_depth = maximum_depth.max(container_depth.saturating_add(1));
                if maximum_depth >= first_forbidden_depth {
                    return first_forbidden_depth;
                }
            }
        }
        maximum_depth
    }
    /// A light walker over the structural index.
    pub struct TapeWalker<'a> {
        input: &'a str,
        pub idx: usize,
        pub tape: StructIndex,
        raw: usize,
        last_key_lo: usize,
        last_key_hi: usize,
        document_value_depth: usize,
    }
    impl<'a> TapeWalker<'a> {
        /// Index the input once and retain its hardware-independent depth.
        pub fn new(input: &'a str) -> Self {
            Self::with_document_depth(input, document_json_value_depth(input))
        }
        fn with_document_depth(input: &'a str, document_value_depth: usize) -> Self {
            let tape = build_struct_index(input);
            Self {
                input,
                idx: 0,
                tape,
                raw: 0,
                last_key_lo: 0,
                last_key_hi: 0,
                document_value_depth,
            }
        }
        /// Reject a structurally over-deep enclosing document before a fast
        /// typed parser enters generated or custom recursive code.
        #[doc(hidden)]
        pub fn ensure_document_depth(&self) -> Result<(), Error> {
            ensure_json_value_depth(self.document_value_depth)
        }
        // Custom fast decoders can move the raw cursor independently of the
        // tape. Check the byte position before handing it to a typed parser.
        fn parser_at_raw(&self) -> Result<Parser<'a>, Error> {
            if !self.input.is_char_boundary(self.raw) {
                let (byte, line, col) = pos_from_offset(self.input, self.raw.min(self.input.len()));
                return Err(Error::UnexpectedValue { byte, line, col });
            }
            Ok(Parser::new_at(self.input, self.raw))
        }
        /// Read one derived JSON value, advancing the tape only after a successful parse.
        #[doc(hidden)]
        pub fn deserialize_value<T: JsonDeserialize>(&mut self) -> Result<T, FastPathError> {
            self.ensure_document_depth()?;
            let mut parser = self.parser_at_raw()?;
            let value = T::json_deserialize(&mut parser)?;
            self.sync_to_raw(parser.position());
            Ok(value)
        }
        pub fn input(&self) -> &'a str {
            self.input
        }
        pub fn raw_pos(&self) -> usize {
            self.raw
        }
        pub fn sync_to_raw(&mut self, pos: usize) {
            self.raw = pos;
            while self.idx < self.tape.offsets.len()
                && (self.tape.offsets[self.idx] as usize) < self.raw
            {
                self.idx += 1;
            }
        }
        /// Skip JSON whitespace and advance the tape past consumed bytes.
        pub fn skip_ws(&mut self) {
            self.skip_ws_raw();
            self.sync_to_raw(self.raw);
        }
        /// Consume the next structural offset without changing the raw cursor.
        pub fn next_struct(&mut self) -> Option<(usize, u8)> {
            let next = self.peek_struct()?;
            self.idx += 1;
            Some(next)
        }
        /// Inspect the next structural offset without advancing.
        pub fn peek_struct(&self) -> Option<(usize, u8)> {
            let off = *self.tape.offsets.get(self.idx)? as usize;
            Some((off, *self.input.as_bytes().get(off)?))
        }

        // A tape entry is only a candidate. Bytes before it must be JSON
        // whitespace, never an unparsed suffix of the preceding value.
        fn expect_delimiter(&mut self, delimiter: u8) -> Result<(), Error> {
            self.skip_ws();
            if self.peek_struct() == Some((self.raw, delimiter)) {
                self.idx += 1;
                self.raw += 1;
                return Ok(());
            }
            let (byte, line, col) = pos_from_offset(self.input, self.raw);
            if self.raw >= self.input.len() {
                return Err(Error::UnexpectedEof { byte, line, col });
            }
            Err(match delimiter {
                b'{' => Error::ExpectedObjectStart { byte, line, col },
                b'}' => Error::ExpectedObjectEnd { byte, line, col },
                b'[' => Error::ExpectedArrayStart { byte, line, col },
                b']' => Error::ExpectedArrayEnd { byte, line, col },
                _ => unreachable!("only container delimiters"),
            })
        }
        /// Enter an object after checking the document depth.
        pub fn expect_object_start(&mut self) -> Result<(), Error> {
            self.ensure_document_depth()?;
            self.expect_delimiter(b'{')
        }
        /// Check whether the next non-whitespace byte ends an object.
        pub fn peek_object_end(&self) -> Result<bool, Error> {
            let Some((off, b'}')) = self.peek_struct() else {
                return Ok(false);
            };
            Ok(self.input.as_bytes().get(self.raw..off).is_some_and(|gap| {
                gap.iter()
                    .all(|b| matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
            }))
        }
        /// Consume an object end.
        pub fn expect_object_end(&mut self) -> Result<(), Error> {
            self.expect_delimiter(b'}')
        }
        /// Enter an array after checking the document depth.
        pub fn expect_array_start(&mut self) -> Result<(), Error> {
            self.ensure_document_depth()?;
            self.expect_delimiter(b'[')
        }
        /// Consume an array end.
        pub fn expect_array_end(&mut self) -> Result<(), Error> {
            self.expect_delimiter(b']')
        }

        fn check_colon(&self, missing: usize) -> Result<usize, Error> {
            let mut off = self.raw;
            let bytes = self.input.as_bytes();
            while matches!(bytes.get(off), Some(b' ' | b'\n' | b'\r' | b'\t')) {
                off += 1;
            }
            match self.peek_struct() {
                Some((idx, b':')) if idx == off => return Ok(off),
                Some((idx, b'"')) if idx == off => {
                    let (byte, line, col) = pos_from_offset(self.input, off);
                    return Err(Error::WithPos {
                        msg: "unexpected quote",
                        byte,
                        line,
                        col,
                    });
                }
                None => off = missing,
                _ => {}
            }
            let (byte, line, col) = pos_from_offset(self.input, off);
            Err(Error::ExpectedColon { byte, line, col })
        }
        /// Consume the colon immediately following a key and optional whitespace.
        pub fn expect_colon(&mut self) -> Result<(), Error> {
            self.raw = self.check_colon(self.raw)? + 1;
            self.idx += 1;
            Ok(())
        }
        /// Align a displaced tape cursor with the raw key end before consuming the colon.
        pub fn expect_colon_resync(&mut self) -> Result<(), Error> {
            self.idx = self
                .tape
                .offsets
                .partition_point(|&off| (off as usize) < self.raw);
            self.expect_colon()
        }
        /// Consume an optional comma at the next non-whitespace byte.
        pub fn consume_comma_if_present(&mut self) -> Result<bool, Error> {
            self.skip_ws();
            if self.peek_struct() == Some((self.raw, b',')) {
                self.idx += 1;
                self.raw += 1;
                return Ok(true);
            }
            Ok(false)
        }

        fn finish_item(&mut self, end: u8) -> Result<(), Error> {
            if self.consume_comma_if_present()? {
                let comma = self.raw - 1;
                self.skip_ws();
                if self.input.as_bytes().get(self.raw) == Some(&end) {
                    let (byte, line, col) = pos_from_offset(self.input, comma);
                    return Err(Error::UnexpectedComma { byte, line, col });
                }
                return Ok(());
            }
            if self.peek_struct() == Some((self.raw, end)) {
                return Ok(());
            }
            let (byte, line, col) = pos_from_offset(self.input, self.raw);
            Err(if end == b']' {
                Error::ExpectedCommaOrArrayEnd { byte, line, col }
            } else {
                Error::ExpectedCommaOrObjectEnd { byte, line, col }
            })
        }

        /// Require a comma before another field or leave the object end unread.
        pub fn finish_object_field(&mut self) -> Result<(), Error> {
            self.finish_item(b'}')
        }

        /// Require a comma before another element or leave the array end unread.
        pub fn finish_array_item(&mut self) -> Result<(), Error> {
            self.finish_item(b']')
        }
        fn skip_ws_raw(&mut self) {
            let bytes = self.input.as_bytes();
            while self.raw < bytes.len() {
                match bytes[self.raw] {
                    b' ' | b'\n' | b'\r' | b'\t' => self.raw += 1,
                    _ => break,
                }
            }
        }
        /// Skip over the next JSON value using the structural index when possible.
        pub fn skip_value(&mut self) -> Result<(), Error> {
            self.ensure_document_depth()?;
            self.skip_ws_raw();
            let bytes = self.input.as_bytes();
            if self.raw >= bytes.len() {
                let (byte, line, col) = pos_from_offset(self.input, self.raw.min(bytes.len()));
                return Err(Error::UnexpectedEof { byte, line, col });
            }
            // Reuse the iterative parser walk so an unknown value cannot use
            // mismatched delimiters, malformed container syntax, duplicate
            // keys, or an unbounded skipped subtree. The complete document's
            // global depth was checked above, so the local walk only needs to
            // validate the exact subtree grammar while advancing `raw`.
            let mut parser = self.parser_at_raw()?;
            parser.skip_value()?;
            self.sync_to_raw(parser.position());
            Ok(())
        }
        /// Return the last read key slice (without quotes), borrowed from input.
        pub fn last_key(&self) -> &'a str {
            &self.input[self.last_key_lo..self.last_key_hi]
        }
        /// Consume a JSON `null` if present, leaving any other value unread.
        pub fn try_consume_null(&mut self) -> Result<bool, Error> {
            let mut parser = self.parser_at_raw()?;
            let consumed = parser.try_consume_null()?;
            self.sync_to_raw(parser.position());
            Ok(consumed)
        }
        /// Fast inline parse of a boolean at the current raw position.
        /// Advances `raw` past the token.
        pub fn parse_bool_inline(&mut self) -> Result<bool, Error> {
            let mut parser = self.parser_at_raw()?;
            let value = parser.parse_bool()?;
            self.sync_to_raw(parser.position());
            Ok(value)
        }
        /// Fast inline parse of a non-negative u64 at the current raw position.
        /// Advances `raw` past the number.
        pub fn parse_u64_inline(&mut self) -> Result<u64, Error> {
            number::on_tape(self, number::unsigned)
        }
        /// Fast inline parse of a signed i64 at the current raw position.
        /// Advances `raw` past the number.
        pub fn parse_i64_inline(&mut self) -> Result<i64, Error> {
            number::on_tape(self, number::signed)
        }
        /// Fast inline parse of a non-negative u128 at the current raw position.
        /// Advances `raw` past the number.
        pub fn parse_u128_inline(&mut self) -> Result<u128, Error> {
            number::on_tape(self, number::unsigned_wide)
        }
        /// Fast inline parse of an f64 at the current raw position. Advances `raw` past the number.
        pub fn parse_f64_inline(&mut self) -> Result<f64, Error> {
            number::on_tape(self, number::float)
        }
    }
    mod reader;
    pub use reader::{Reader, Token, Tokens};

    /// Deserialize `T` from JSON using the generic `JsonDeserialize` path.
    pub fn from_json<T: JsonDeserialize>(s: &str) -> Result<T, Error> {
        // Preflight the complete document once, before a generated typed
        // decoder can recurse or skip a subtree with a locally rooted Parser.
        // Internal Parser::new_at calls deliberately do not repeat this scan.
        let mut p = Parser::new(s);
        p.preflight_document()?;
        p.skip_ws();
        let v = T::json_deserialize(&mut p)?;
        if let Err(error) = p.finish_document() {
            v.json_drop_after_error();
            return Err(error);
        }
        Ok(v)
    }
    /// Deserialize `T` using a `FastFromJson` implementation plus the structural tape.
    pub fn from_json_fast<'a, T>(s: &'a str) -> Result<T, Error>
    where
        T: FastFromJson<'a> + JsonDeserialize,
    {
        // Depth is derived by a canonical scalar scan, independently of
        // Stage-1. Reject over-deep documents before allocating the tape.
        let depth = document_json_value_depth(s);
        if !cfg!(all(test, sumeragi_norito_mutation = "NC7")) {
            ensure_json_value_depth(depth)?;
        }
        let mut w = TapeWalker::with_document_depth(s, depth);
        w.ensure_document_depth()?;
        let mut arena = Arena::new();
        let value = T::parse(&mut w, &mut arena).map_err(|e| Error::Message(e.to_string()))?;
        if let Err(error) = w.parser_at_raw().and_then(|mut p| p.finish_document()) {
            value.json_drop_after_error();
            return Err(error);
        }
        Ok(value)
    }
    /// Smart fast path: skip the tape for tiny inputs using the generic typed parser.
    /// Falls back to the tape-based path for larger inputs.
    pub fn from_json_fast_smart<'a, T>(s: &'a str) -> Result<T, Error>
    where
        T: FastFromJson<'a> + JsonDeserialize,
    {
        from_json_auto(s)
    }
    /// Auto-select JSON decode path for typed values.
    ///
    /// - For small inputs (<= 256 bytes), prefers the lightweight generic typed parser to
    ///   avoid structural-tape overhead.
    /// - For larger inputs, uses the `FastFromJson` structural-tape path.
    ///
    pub fn from_json_auto<'a, T>(s: &'a str) -> Result<T, Error>
    where
        T: FastFromJson<'a> + JsonDeserialize,
    {
        const SMALL_BYTES: usize = 256;
        if s.len() <= SMALL_BYTES {
            // Small inputs: avoid tape build and use the generic typed parser
            return from_json::<T>(s);
        }
        from_json_fast::<T>(s)
    }
    /// String reference that can borrow from input or from an arena.
    pub enum StrRef<'s, 'a> {
        Borrowed(&'s str),
        Owned(&'a str),
    }
    impl AsRef<str> for StrRef<'_, '_> {
        fn as_ref(&self) -> &str {
            match self {
                Self::Borrowed(s) => s,
                Self::Owned(s) => s,
            }
        }
    }
    impl core::fmt::Display for StrRef<'_, '_> {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str(self.as_ref())
        }
    }
    /// Typed, tape-first decode (prototype): parse using the structural tape directly.
    /// Error type used by FastFromJson derives.
    pub type FastPathError = super::Error;
    pub trait FastFromJson<'a>: Sized {
        fn parse<'b>(w: &mut TapeWalker<'a>, arena: &'b mut Arena) -> Result<Self, FastPathError>;
    }
    impl<const N: usize> JsonDeserialize for [u8; N] {
        fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, Error> {
            let raw = parser.parse_string()?;
            decode_hex::<N>(&raw)
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            if let Some(s) = value.as_str() {
                check_json_string_length(s.len())?;
                decode_hex::<N>(s)
            } else {
                json_from_value_via_string(value)
            }
        }
    }
    impl<const N: usize> JsonObjectKeyOwned for [u8; N] {
        fn from_json_key_text(key: &str) -> Result<Self, Error> {
            decode_hex::<N>(key)
        }
    }
    impl<const N: usize> FastJsonWrite for [u8; N] {
        fn write_json(&self, out: &mut String) {
            encode_hex(self, out);
        }
        fn write_json_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
            bounded::write_hex_to(self, out)
        }
    }
    impl<const N: usize> JsonObjectKey for [u8; N] {
        fn visit_json_key_text<E>(
            &self,
            mut visitor: impl FnMut(&str) -> Result<(), E>,
        ) -> Result<(), E> {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            for byte in self {
                let chunk = [HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 0x0f)]];
                // SAFETY: both bytes come from the ASCII hexadecimal alphabet.
                visitor(unsafe { std::str::from_utf8_unchecked(&chunk) })?;
            }
            Ok(())
        }
    }
    impl<K, V> JsonDeserialize for std::collections::HashMap<K, V>
    where
        K: JsonObjectKeyOwned + Eq + core::hash::Hash,
        V: JsonDeserialize,
    {
        fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, Error> {
            let mut visitor = MapVisitor::new(parser)?;
            let entries = visitor.total_entries();
            crate::core::reserve_decode_hash_table_allocation::<(K, V)>(entries)
                .map_err(Error::from_decode_resource)?;
            let mut map = std::collections::HashMap::new();
            map.try_reserve(entries)
                .map_err(|_| Error::AllocationFailed)?;
            while let Some(key) = visitor.next_key()? {
                let key_ref = match &key {
                    KeyRef::Borrowed(s) => *s,
                    KeyRef::Owned(s) => s.as_str(),
                };
                let parsed_key = K::from_json_key_text(key_ref)?;
                let value = visitor.parse_value::<V>()?;
                if map.insert(parsed_key, value).is_some() {
                    return Err(MapVisitor::duplicate_field(key_ref));
                }
            }
            visitor.finish()?;
            Ok(map)
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            value_depth::ensure(value)?;
            if let Value::Object(obj) = value {
                if !cfg!(all(test, sumeragi_norito_mutation = "NC13")) {
                    crate::core::enforce_decode_sequence_length(
                        u64::try_from(obj.len()).map_err(|_| Error::DecodeResourceLimit)?,
                    )
                    .map_err(Error::from_decode_resource)?;
                }
                crate::core::reserve_decode_hash_table_allocation::<(K, V)>(obj.len())
                    .map_err(Error::from_decode_resource)?;
                let mut map = std::collections::HashMap::new();
                map.try_reserve(obj.len())
                    .map_err(|_| Error::AllocationFailed)?;
                for (k, v) in obj.iter() {
                    check_json_string_length(k.len())?;
                    let parsed_key = K::from_json_key_text(k)?;
                    if map.insert(parsed_key, V::json_from_value(v)?).is_some() {
                        return Err(Error::duplicate_field(k));
                    }
                }
                Ok(map)
            } else {
                json_from_value_via_string(value)
            }
        }
    }
    impl<K, V> JsonDeserialize for std::collections::BTreeMap<K, V>
    where
        K: JsonObjectKeyOwned + Ord,
        V: JsonDeserialize,
    {
        fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, Error> {
            let mut visitor = MapVisitor::new(parser)?;
            let entries = visitor.total_entries();
            crate::core::reserve_decode_btree_allocation::<K, V>(entries)
                .map_err(Error::from_decode_resource)?;
            let mut map = std::collections::BTreeMap::new();
            while let Some(key) = visitor.next_key()? {
                let key_ref = match &key {
                    KeyRef::Borrowed(s) => *s,
                    KeyRef::Owned(s) => s.as_str(),
                };
                let parsed_key = K::from_json_key_text(key_ref)?;
                let value = visitor.parse_value::<V>()?;
                if map.insert(parsed_key, value).is_some() {
                    return Err(MapVisitor::duplicate_field(key_ref));
                }
            }
            visitor.finish()?;
            Ok(map)
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            value_depth::ensure(value)?;
            if let Value::Object(obj) = value {
                if !cfg!(all(test, sumeragi_norito_mutation = "NC12")) {
                    crate::core::enforce_decode_sequence_length(
                        u64::try_from(obj.len()).map_err(|_| Error::DecodeResourceLimit)?,
                    )
                    .map_err(Error::from_decode_resource)?;
                }
                crate::core::reserve_decode_btree_allocation::<K, V>(obj.len())
                    .map_err(Error::from_decode_resource)?;
                let mut map = std::collections::BTreeMap::new();
                for (k, v) in obj.iter() {
                    check_json_string_length(k.len())?;
                    let parsed_key = K::from_json_key_text(k)?;
                    if map.insert(parsed_key, V::json_from_value(v)?).is_some() {
                        return Err(Error::duplicate_field(k));
                    }
                }
                Ok(map)
            } else {
                json_from_value_via_string(value)
            }
        }
    }
    impl<T> JsonDeserialize for std::collections::HashSet<T>
    where
        T: JsonDeserialize + Eq + core::hash::Hash,
    {
        fn json_deserialize(parser: &mut Parser<'_>) -> Result<Self, Error> {
            let entries = parser.preflight_array_entries()?;
            crate::core::reserve_decode_hash_table_allocation::<T>(entries)
                .map_err(Error::from_decode_resource)?;
            parser.skip_ws();
            parser.expect(b'[')?;
            let mut set = std::collections::HashSet::new();
            set.try_reserve(entries)
                .map_err(|_| Error::AllocationFailed)?;
            parser.skip_ws();
            if parser.try_consume_char(b']')? {
                return Ok(set);
            }
            loop {
                let value = T::json_deserialize(parser)?;
                if !set.insert(value) {
                    return Err(Error::Message("duplicate element in set".into()));
                }
                parser.skip_ws();
                if parser.try_consume_char(b',')? {
                    continue;
                }
                parser.expect(b']')?;
                break;
            }
            Ok(set)
        }
        fn json_from_value(value: &Value) -> Result<Self, Error> {
            value_depth::ensure(value)?;
            if let Value::Array(items) = value {
                if !cfg!(all(test, sumeragi_norito_mutation = "NC11")) {
                    crate::core::enforce_decode_sequence_length(
                        u64::try_from(items.len()).map_err(|_| Error::DecodeResourceLimit)?,
                    )
                    .map_err(Error::from_decode_resource)?;
                }
                crate::core::reserve_decode_hash_table_allocation::<T>(items.len())
                    .map_err(Error::from_decode_resource)?;
                let mut set = std::collections::HashSet::new();
                set.try_reserve(items.len())
                    .map_err(|_| Error::AllocationFailed)?;
                for item in items {
                    let v = T::json_from_value(item)?;
                    if !set.insert(v) {
                        return Err(Error::Message("duplicate element in set".into()));
                    }
                }
                Ok(set)
            } else {
                json_from_value_via_string(value)
            }
        }
    }
    impl<T> FastJsonWrite for std::collections::HashSet<T>
    where
        T: JsonSerialize + Eq + core::hash::Hash + Ord,
    {
        fn write_json(&self, out: &mut String) {
            let mut values: Vec<&T> = self.iter().collect();
            values.sort();
            out.push('[');
            let mut iter = values.into_iter();
            if let Some(first) = iter.next() {
                first.json_serialize(out);
                for value in iter {
                    out.push(',');
                    value.json_serialize(out);
                }
            }
            out.push(']');
        }
        fn write_json_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
            out.begin_container()?;
            let result = (|| {
                out.push('[')?;
                let mut previous: Option<&T> = None;
                for index in 0..self.len() {
                    let mut next: Option<&T> = None;
                    for candidate in self {
                        if previous.is_some_and(|value| candidate <= value) {
                            continue;
                        }
                        if next.is_none_or(|value| candidate < value) {
                            next = Some(candidate);
                        }
                    }
                    let Some(value) = next else {
                        return Err(BoundedJsonError::LengthMismatch);
                    };
                    if index != 0 {
                        out.push(',')?;
                    }
                    value.json_serialize_to(out)?;
                    previous = Some(value);
                }
                out.push(']')?;
                Ok(())
            })();
            out.end_container();
            result
        }
    }
    impl FastJsonWrite for Url {
        fn write_json(&self, out: &mut String) {
            write_json_string(self.as_str(), out);
        }
        fn write_json_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
            write_json_string_to(self.as_str(), out)
        }
    }
    impl JsonObjectKey for Url {
        fn visit_json_key_text<E>(
            &self,
            mut visitor: impl FnMut(&str) -> Result<(), E>,
        ) -> Result<(), E> {
            visitor(self.as_str())
        }
    }
    /// Original borrowed key text or the caller's exact decoded key destination.
    ///
    /// Ordinary parsing retains a String. Seeded parsing may retain move-only
    /// admitted backing instead; this is lexical storage, not authenticated authority.
    pub enum KeyRef<'a, B = String> {
        /// Unescaped UTF-8 key text borrowed directly from the original input.
        Borrowed(&'a str),
        /// Escaped key text decoded into the caller's original destination.
        Owned(B),
    }
    impl<'a> KeyRef<'a> {
        #[inline]
        pub fn as_str(&self) -> &str {
            match self {
                KeyRef::Borrowed(s) => s,
                KeyRef::Owned(s) => s.as_str(),
            }
        }
        // Note: prefer `as_str()` or the `AsRef<str>` impl over an inherent
        // `as_ref` method to avoid clippy's confusion with the trait method.
    }
    impl<'a> AsRef<str> for KeyRef<'a> {
        #[inline]
        fn as_ref(&self) -> &str {
            self.as_str()
        }
    }
    /// Wrapper around a parsed JSON object key that offers typed conversions.
    pub struct CoerceKey<'a> {
        inner: KeyRef<'a>,
    }
    impl<'a> From<KeyRef<'a>> for CoerceKey<'a> {
        fn from(inner: KeyRef<'a>) -> Self {
            Self { inner }
        }
    }
    impl<'a> CoerceKey<'a> {
        #[inline]
        pub fn as_str(&self) -> &str {
            self.inner.as_str()
        }
        #[inline]
        pub fn into_owned(self) -> String {
            match self.inner {
                KeyRef::Borrowed(s) => s.to_owned(),
                KeyRef::Owned(s) => s,
            }
        }
        pub fn parse<T>(&self) -> Result<T, Error>
        where
            T: core::str::FromStr,
            T::Err: core::fmt::Display,
        {
            let key = self.inner.as_str();
            key.parse::<T>()
                .map_err(|e| Error::Message(format!("failed to parse map key `{key}`: {e}")))
        }
    }
    mod raw_value;
    /// Shared ordinary/original-pool temporary JSON text destinations.
    pub mod scratch;
    pub use raw_value::RawValue;
    mod preflight;
    pub use preflight::{
        JsonPreflightError, JsonPreflightLimits, JsonPreflightProfile, JsonPreflightResource,
        JsonPreflightSyntax, preflight_slice,
    };
    mod visitors;
    pub use visitors::{MapVisitor, SeqVisitor};
    pub trait Visitor<'a> {
        type Value;
        fn visit_null(self) -> Result<Self::Value, Error>;
        fn visit_bool(self, v: bool) -> Result<Self::Value, Error>;
        fn visit_i64(self, v: i64) -> Result<Self::Value, Error>;
        fn visit_u64(self, v: u64) -> Result<Self::Value, Error>;
        fn visit_u128(self, v: u128) -> Result<Self::Value, Error>
        where
            Self: Sized,
        {
            let value = u64::try_from(v)
                .map_err(|_| Error::Message("visitor does not accept u128 values".to_owned()))?;
            self.visit_u64(value)
        }
        fn visit_f64(self, v: f64) -> Result<Self::Value, Error>;
        fn visit_string(self, v: String) -> Result<Self::Value, Error>;
        fn visit_map(self, visitor: MapVisitor<'a, '_>) -> Result<Self::Value, Error>;
        fn visit_seq(self, visitor: SeqVisitor<'a, '_>) -> Result<Self::Value, Error>;
    }
    pub fn visit_value<'a, V>(parser: &mut Parser<'a>, visitor: V) -> Result<V::Value, Error>
    where
        V: Visitor<'a>,
    {
        parser.skip_ws();
        match parser.peek() {
            Some(b'n') => {
                parser.parse_null()?;
                visitor.visit_null()
            }
            Some(b't') | Some(b'f') => {
                let v = parser.parse_bool()?;
                visitor.visit_bool(v)
            }
            Some(b'"') => {
                let s = parser.parse_string()?;
                visitor.visit_string(s)
            }
            Some(b'{') => {
                let map = MapVisitor::new(parser)?;
                visitor.visit_map(map)
            }
            Some(b'[') => {
                let seq = SeqVisitor::new(parser)?;
                visitor.visit_seq(seq)
            }
            Some(b'-') | Some(b'0'..=b'9') => {
                let number = number::parse(parser, number::Target::Visitor)?;
                match number {
                    Number::I64(v) => visitor.visit_i64(v),
                    Number::U64(v) => visitor.visit_u64(v),
                    Number::U128(v) => visitor.visit_u128(v),
                    Number::F64(v) => visitor.visit_f64(v),
                }
            }
            Some(other) => {
                let (byte, line, col) =
                    crate::json::pos_from_offset(parser.input(), parser.position());
                Err(Error::UnexpectedCharacter {
                    found: UnexpectedToken::Char(other as char),
                    byte,
                    line,
                    col,
                })
            }
            None => {
                let (byte, line, col) =
                    crate::json::pos_from_offset(parser.input(), parser.position());
                Err(Error::UnexpectedEof { byte, line, col })
            }
        }
    }
}
/// Serialize an object into the given writer.
pub fn serialize_into<W: Write, T: NoritoSerialize>(
    mut writer: W,
    value: &T,
    compression: Compression,
) -> Result<(), Error> {
    match compression {
        Compression::None => core::write_frame_to_writer(value, &mut writer)?,
        Compression::Zstd => {
            let bytes = to_compressed_bytes(value, Some(CompressionConfig::default()))?;
            writer.write_all(&bytes)?;
        }
    }
    Ok(())
}
/// Deserialize an object from the provided reader.
pub fn deserialize_from<R: Read, T>(reader: R) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    deserialize_stream(reader)
}
/// Deserialize an object from a stream, validating header and checksum without
/// buffering the entire input.
pub fn deserialize_stream<R: Read, T>(reader: R) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    deserialize_stream_with_window(reader, None)
}

fn deserialize_stream_with_window<R: Read, T>(
    mut reader: R,
    window_log_max: Option<u32>,
) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    use core::Header;
    let header = Header::read(&mut reader)?;
    core::prepare_header_decode(header.layout_code(), false)?;
    if header.schema != norito::schema::identity::frame_hash::<T>() {
        return Err(Error::SchemaMismatch);
    }
    let payload_len = core::payload_len_to_usize(header.length)?;
    // Set decode flags for this stream
    let _guard = core::DecodeFlagsGuard::enter(header.layout_code());
    core::reserve_decode_allocation(payload_len)?;
    let mut payload = Vec::new();
    payload
        .try_reserve_exact(payload_len)
        .map_err(|_| Error::AllocationFailed {
            bytes: u64::try_from(payload_len).unwrap_or(u64::MAX),
        })?;
    match header.compression {
        Compression::None => {
            let mut buf = [0u8; 64 * 1024];
            let padding = core::payload_padding_for::<T>(header.layout_code());
            if padding != 0 {
                core::stream::skip_padding(&mut reader, padding)?;
            }
            let mut remaining = payload_len;
            while remaining > 0 {
                let chunk = remaining.min(buf.len());
                let read = reader.read(&mut buf[..chunk])?;
                if read == 0 {
                    return Err(Error::LengthMismatch);
                }
                payload.extend_from_slice(&buf[..read]);
                remaining -= read;
            }
            if reader.read(&mut [0u8; 1])? != 0 {
                return Err(Error::LengthMismatch);
            }
        }
        Compression::Zstd => {
            #[cfg(feature = "compression")]
            {
                let mut decoder = zstd::Decoder::new(reader)?.single_frame();
                if let Some(log) = window_log_max {
                    decoder.window_log_max(log)?;
                }
                let mut buf = [0u8; 64 * 1024];
                let mut remaining = payload_len;
                while remaining > 0 {
                    let chunk = remaining.min(buf.len());
                    let read = decoder.read(&mut buf[..chunk])?;
                    if read == 0 {
                        return Err(Error::LengthMismatch);
                    }
                    payload.extend_from_slice(&buf[..read]);
                    remaining -= read;
                }
                if decoder.read(&mut [0u8; 1])? != 0 {
                    return Err(Error::LengthMismatch);
                }
                let mut compressed = decoder.finish();
                if compressed.read(&mut [0u8; 1])? != 0 {
                    return Err(Error::LengthMismatch);
                }
            }
            #[cfg(not(feature = "compression"))]
            {
                let _ = (reader, window_log_max);
                return Err(std::io::Error::other("compression support disabled").into());
            }
        }
    }
    let crc = core::hardware_crc64(&payload);
    if crc != header.checksum {
        return Err(Error::ChecksumMismatch);
    }
    decode_payload_exact(&payload)
}
fn decode_from_uncompressed_bytes<T>(bytes: &[u8], header: core::Header) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let payload = checked_uncompressed_payload::<T>(bytes, &header)?;
    let _flags = core::DecodeFlagsGuard::enter(header.layout_code());
    decode_payload_exact(payload)
}
fn checked_uncompressed_payload<'a, T: NoritoSerialize>(
    bytes: &'a [u8],
    header: &core::Header,
) -> Result<&'a [u8], Error> {
    core::prepare_header_decode(header.layout_code(), false)?;
    checked_frame_payload::<T>(bytes, header)
}

fn checked_frame_payload<'a, T: NoritoSerialize>(
    bytes: &'a [u8],
    header: &core::Header,
) -> Result<&'a [u8], Error> {
    checked_frame_payload_with_archive_limit::<T>(bytes, header, core::max_archive_len())
}

fn checked_frame_payload_with_archive_limit<'a, T: NoritoSerialize>(
    bytes: &'a [u8],
    header: &core::Header,
    archive_limit: u64,
) -> Result<&'a [u8], Error> {
    if header.compression != Compression::None {
        return Err(Error::unsupported_compression_with(
            header.compression as u8,
            &[Compression::None],
        ));
    }
    if header.schema != norito::schema::identity::frame_hash::<T>() {
        return Err(Error::SchemaMismatch);
    }
    let limit = archive_limit.min(usize::MAX as u64);
    if header.length > limit {
        return Err(Error::ArchiveLengthExceeded {
            length: header.length,
            limit,
        });
    }
    let payload_len = usize::try_from(header.length).map_err(|_| Error::ArchiveLengthExceeded {
        length: header.length,
        limit,
    })?;
    let padding = core::payload_padding_for::<T>(header.layout_code());
    let slice = bytes
        .get(core::Header::SIZE..)
        .ok_or_else(|| Error::LengthMismatch)?;
    let payload = core::payload_without_leading_padding_exact(slice, payload_len, padding)?;
    if core::hardware_crc64(payload) != header.checksum {
        return Err(Error::ChecksumMismatch);
    }
    Ok(payload)
}

/// Decode one complete bare payload under the already-selected layout flags.
///
/// Instrumented decoders report complete consumption without another encode.
/// Custom decoders that do not report complete byte access fall back to an
/// allocation-free canonical byte comparison inside `decode_field_canonical`.
fn decode_payload_exact<T>(payload: &[u8]) -> Result<T, Error>
where
    T: SerializePayload,
    for<'de> T: DeserializePayload<'de>,
{
    let (value, used) = core::decode_field_canonical::<T>(payload)?;
    if used != payload.len() {
        return Err(Error::LengthMismatch);
    }
    Ok(value)
}
/// Prelude with commonly used items.
pub mod prelude {
    pub use super::{
        Compression, DeserializePayload, Error, NoritoDeserialize, NoritoSerialize,
        derive::{Decode, Encode},
        deserialize_from, serialize_into,
    };
}
/// Encode a value with the canonical V1 layout and no compression.
///
/// The result is independent of ambient layout guards.
pub fn encode_canonical<T>(value: &T) -> Result<Vec<u8>, Error>
where
    T: NoritoSerialize,
{
    encode_canonical_with_prefix(value, &[])
}
/// Encode a fixed prefix and a canonical frame into the same allocation.
/// The prefix is outside the frame's checksum, length, and alignment.
///
/// # Errors
/// Returns the serialization error or a length overflow.
pub fn encode_canonical_with_prefix<T: NoritoSerialize>(
    value: &T,
    prefix: &[u8],
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let _canonical_flags = core::DecodeFlagsGuard::enter(core::default_encode_flags());
    core::to_bytes_in_with_prefix(value, &mut out, prefix)?;
    Ok(out)
}
/// Count the exact uncompressed V1 frame produced by [`encode_canonical`].
///
/// A real serialization pass counts bytes without allocating an output frame or trusting
/// serializer length hints. Ambient layout guards are restored before returning.
///
/// # Errors
///
/// Returns the serialization error or [`Error::LengthMismatch`] on length overflow.
pub fn canonical_frame_len<T: NoritoSerialize>(value: &T) -> Result<usize, Error> {
    let _canonical_flags = core::DecodeFlagsGuard::enter(core::default_encode_flags());
    core::encoded_frame_len(value)
}
/// Encode a value as one uncompressed canonical frame in an explicit layout.
///
/// [`core::WireLayout::Compact`] produces exactly [`encode_canonical`]'s bytes;
/// [`core::WireLayout::Dense`] produces the dense frame (`norito.md`, "Dense
/// layout"). The result is independent of ambient layout guards.
///
/// # Errors
/// Returns the serialization error.
pub fn encode_canonical_with_layout<T>(
    value: &T,
    layout: core::WireLayout,
) -> Result<Vec<u8>, Error>
where
    T: NoritoSerialize,
{
    let _layout = core::DecodeFlagsGuard::enter(layout.code());
    core::to_bytes(value)
}
/// Count the exact frame produced by [`encode_canonical_with_layout`].
///
/// # Errors
/// Returns the serialization error or [`Error::LengthMismatch`] on length overflow.
pub fn canonical_frame_len_with_layout<T: NoritoSerialize>(
    value: &T,
    layout: core::WireLayout,
) -> Result<usize, Error> {
    let _layout = core::DecodeFlagsGuard::enter(layout.code());
    core::encoded_frame_len(value)
}
const CANONICAL_DECODE_ALLOCATION_EXTRA_MULTIPLIER: usize = 63;
const CANONICAL_DECODE_MAX_EXTRA_ALLOCATION_BYTES: usize = 256 * 1024 * 1024;
const CANONICAL_DECODE_FIXED_ALLOCATION_BYTES: usize = 64 * 1024;
/// Return conservative decode limits derived from one complete encoded value.
///
/// Packed boolean sequences may carry eight logical elements per encoded byte, so sequence and
/// cumulative element budgets use an eightfold allowance. Allocation includes the encoded length,
/// up to 63 further encoded lengths for heterogeneous owned object graphs and nested canonical
/// values, and a fixed 64 KiB floor for small structural values. The amplified extra is capped at
/// 256 MiB, so small reviewed frames retain the `64 * length + 64 KiB` envelope while large
/// configured archives cannot multiply their complete size by 64. Independent field, element, and
/// nesting limits remain in force.
///
/// Saturating arithmetic prevents integer wrap; safety also relies on the
/// archive maximum and protocol frame-size limits rejecting excessive encoded
/// inputs before this decoder policy is applied.
#[must_use]
pub const fn canonical_decode_limits(payload_len: usize) -> DecodeLimits {
    let amplified_extra = payload_len.saturating_mul(CANONICAL_DECODE_ALLOCATION_EXTRA_MULTIPLIER);
    let amplified_extra = if amplified_extra < CANONICAL_DECODE_MAX_EXTRA_ALLOCATION_BYTES {
        amplified_extra
    } else {
        CANONICAL_DECODE_MAX_EXTRA_ALLOCATION_BYTES
    };
    let allocation_limit = payload_len
        .saturating_add(amplified_extra)
        .saturating_add(CANONICAL_DECODE_FIXED_ALLOCATION_BYTES);
    DecodeLimits::new(
        payload_len.saturating_mul(8),
        payload_len,
        payload_len.saturating_mul(8),
        allocation_limit,
        core::MAX_VALUE_NESTING_DEPTH,
    )
}

include!("framed_decode.rs");
fn decode_from_bytes_inner<T>(bytes: &[u8]) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    use std::io::Cursor;
    let mut cursor = Cursor::new(bytes);
    let header = core::Header::read(&mut cursor)?;
    if header.compression == Compression::None {
        return decode_from_uncompressed_bytes::<T>(bytes, header);
    }
    let mut cursor = Cursor::new(bytes);
    let value = deserialize_stream(&mut cursor)?;
    if cursor.position() != bytes.len() as u64 {
        return Err(Error::LengthMismatch);
    }
    Ok(value)
}
/// Decode a Norito archive with explicit per-value and cumulative resource limits.
///
/// This enters the private decoder directly rather than recursively invoking [`decode_from_bytes`],
/// so a caller can provide a larger, still-finite budget for trusted high-compression data. Nested
/// bounded decodes continue to inherit the stricter of the inner and outer limits.
///
/// # Errors
/// Returns an archive-validation, deserialization, or resource-budget error.
pub fn decode_from_bytes_with_limits<T>(bytes: &[u8], limits: DecodeLimits) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    with_decode_limits(limits, || decode_from_bytes_inner(bytes))
}
/// Decode one exact canonical V1 frame under payload-derived resource limits.
///
/// In addition to ordinary validation, this rejects compression, alternate layout flags, and any
/// byte representation that does not exactly match [`encode_canonical`].
pub fn decode_canonical<T>(bytes: &[u8]) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    decode_canonical_with_limits(bytes, canonical_decode_limits(bytes.len()))
}
/// Decode one exact canonical frame of an explicit layout under payload-derived limits.
///
/// The frame must equal [`encode_canonical_with_layout`]'s bytes for the decoded
/// value. A frame of any other layout, compression, padding or byte
/// representation is rejected with [`Error::NonCanonicalEncoding`] or the
/// decoder's own error; no alternate layout is attempted.
///
/// # Errors
/// Returns an archive, decode or canonicality error.
pub fn decode_canonical_with_layout<T>(bytes: &[u8], layout: core::WireLayout) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let header = checked_canonical_header(bytes)?;
    let defaults = canonical_decode_limits(bytes.len());
    let mut slot = core::TypedFieldSlot::<T>::new();
    decode_canonical_with_scopes_into_slot(
        bytes,
        header,
        &mut slot,
        CanonicalDecodeScope::Ordinary(defaults),
        CanonicalDecodeScope::Ordinary(defaults),
        layout.code(),
    )?;
    slot.into_value()
}
/// Verify that `value` encodes to exactly `expected` under the active layout.
///
/// The comparison streams the complete header, alignment padding, and payload directly over
/// `expected`; it does not allocate a second frame-sized buffer. This preserves the ambient layout
/// behavior of [`core::to_bytes`]. Callers that require the fixed canonical V1 layout should use
/// [`verify_exact_canonical_frame`] instead.
///
/// # Errors
///
/// Returns [`Error::NonCanonicalEncoding`] when bytes differ, the stream overruns `expected`, or a suffix remains.
/// Serializer and framing errors are returned unchanged when no mismatch was observed.
#[doc(hidden)]
pub fn verify_exact_frame<T>(value: &T, expected: &[u8]) -> Result<(), Error>
where
    T: NoritoSerialize,
{
    let base_flags = core::effective_decode_flags().unwrap_or_else(core::default_encode_flags);
    let (encode_result, exact) = core::compare_typed_frame::<T, T>(value, expected, base_flags);
    if exact.mismatched() {
        return Err(Error::NonCanonicalEncoding);
    }
    encode_result?;
    if !exact.is_complete() {
        return Err(Error::NonCanonicalEncoding);
    }
    Ok(())
}
/// Verify that `value` encodes to the supplied exact canonical V1 frame.
///
/// This streams the canonical header, padding and payload over `expected` without allocating a
/// second frame and ignores ambient layout flags. It is useful when a caller already owns exact
/// canonical bytes and must bind a borrowed value to those bytes before a side effect.
///
/// # Errors
/// Returns [`Error::NonCanonicalEncoding`] on byte drift, overrun or a trailing suffix; returns
/// the underlying serializer error when no mismatch was observed.
pub fn verify_exact_canonical_frame<T>(value: &T, expected: &[u8]) -> Result<(), Error>
where
    T: NoritoSerialize,
{
    verify_exact_frame_with_layout_code(value, expected, core::default_encode_flags())
}
/// Verify that `value` encodes to exactly `expected` as a canonical frame of `layout`.
///
/// # Errors
/// As [`verify_exact_canonical_frame`].
pub fn verify_exact_canonical_frame_with_layout<T>(
    value: &T,
    expected: &[u8],
    layout: core::WireLayout,
) -> Result<(), Error>
where
    T: NoritoSerialize,
{
    verify_exact_frame_with_layout_code(value, expected, layout.code())
}
fn verify_exact_frame_with_layout_code<T>(
    value: &T,
    expected: &[u8],
    layout_code: u8,
) -> Result<(), Error>
where
    T: NoritoSerialize,
{
    let (encode_result, exact) = core::compare_typed_frame::<T, T>(value, expected, layout_code);
    if exact.mismatched() {
        return Err(Error::NonCanonicalEncoding);
    }
    encode_result?;
    if !exact.is_complete() {
        return Err(Error::NonCanonicalEncoding);
    }
    Ok(())
}

/// Decode one exact canonical V1 frame while retaining the original admission refusal.
///
/// The complete synchronous decode and canonical byte comparison use the same implementation as
/// [`decode_canonical_with_limits`]. Default and schema ceilings remain protocol errors. An actual
/// refusal from an enclosing decode budget is identified by its original scope, including cumulative
/// limits; matching numeric ceilings alone cannot establish that origin. This does not alter the
/// wire encoding or provide an allocation-pool release owner.
///
/// # Errors
/// Returns the original decoder error with an opaque classification established before its scopes
/// unwind. Reconstructed resource errors without current-attempt provenance are invalid input.
pub fn decode_canonical_for_admission<T>(
    bytes: &[u8],
    limits: DecodeLimits,
) -> Result<T, core::DecodeAttemptError>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    core::classify_decode_attempt(|| decode_canonical_with_limits(bytes, limits))
}

/// Decode and validate one canonical frame, then transfer the decoded value to its consumer.
///
/// The exact implementation, limits and original error provenance are shared with
/// [`decode_canonical_for_admission`]. The consumer runs once after all canonical checks and
/// after the decoder's own resource/layout scopes retire. It never runs for a refused frame.
/// Returning a small output avoids carrying a large decoded value through every framing and
/// resource-scope return slot. This does not allocate a destination or grant source authority.
/// A consumer's own result is returned unchanged, separately from the decoder's classification.
///
/// # Errors
/// Returns the same original decoder failure as [`decode_canonical_for_admission`].
pub fn decode_canonical_for_admission_into<T, Output>(
    bytes: &[u8],
    limits: DecodeLimits,
    finish: impl FnOnce(T) -> Output,
) -> Result<Output, core::DecodeAttemptError>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let mut slot = core::TypedFieldSlot::<T>::new();
    let decoded = core::classify_decode_attempt(|| {
        decode_canonical_with_limits_into_slot(bytes, limits, &mut slot)?;
        // Validate initialization under the original observer without returning the
        // complete value through each of its framing and classification stack slots.
        slot.value().map(|_| ())
    });
    match decoded {
        Ok(()) => Ok(finish_canonical_admission(&mut slot, finish)),
        Err(error) => {
            // Release an uncalled consumer's captured owners before decoded-value cleanup,
            // preserving the failure boundary of the original Result::map consumer.
            drop(finish);
            Err(error)
        }
    }
}

// Only the original initialized slot survives the decoder phase. The consumer and
// the value's extraction temporaries exist after all decoder/observer scopes retire.
#[inline(never)]
fn finish_canonical_admission<T, Output>(
    slot: &mut core::TypedFieldSlot<T>,
    finish: impl FnOnce(T) -> Output,
) -> Output {
    // Initialization was checked by slot.value() in the original observer. No callback
    // or mutable access to this exclusive slot can intervene before this sole take.
    let value = slot
        .take_value()
        .expect("successful canonical decode retained its initialized value");
    finish(value)
}

fn checked_canonical_header(bytes: &[u8]) -> Result<core::Header, Error> {
    let header = core::Header::read(std::io::Cursor::new(bytes))?;
    if header.compression != Compression::None || core::validate_header_flags(header.flags).is_err()
    {
        return Err(Error::NonCanonicalEncoding);
    }
    Ok(header)
}

/// Validate only the canonical header policy before admitting caller-owned source storage.
///
/// This uses the same header kernel and error precedence as canonical decoding,
/// without allocating decoder controls or inspecting payload fields. It checks
/// header syntax, compression and flags only. Schema, padding, payload extent,
/// checksum and field canonicality remain unauthenticated until the actual
/// canonical decoder completes; success grants no authority to interpret a payload.
///
/// # Errors
/// Preserves the original typed canonical header failure without formatting it.
pub fn validate_canonical_header(bytes: &[u8]) -> Result<(), core::DecodeAttemptError> {
    core::classify_decode_attempt(|| checked_canonical_header(bytes).map(|_| ()))
}

#[cfg(test)]
mod canonical_header_policy_tests {
    use super::*;

    #[test]
    fn header_policy_matches_canonical_header_precedence_before_pool_admission() {
        let bytes = encode_canonical(&19_u32).unwrap();
        validate_canonical_header(&bytes).unwrap();
        assert_eq!(decode_canonical::<u32>(&bytes).unwrap(), 19);
        let exhausted = iroha_allocation::AllocationBudget::new(0);
        let mut invalid = bytes.clone();
        invalid[0] ^= 0x80;
        for malformed in [&invalid[..], &bytes[..4]] {
            let expected = validate_canonical_header(malformed)
                .unwrap_err()
                .into_error();
            let CanonicalDecodeControlError::Decode(actual) =
                decode_canonical_with_owned_controls::<u32>(
                    malformed,
                    canonical_decode_limits(malformed.len()),
                    &exhausted,
                )
                .unwrap_err()
            else {
                panic!("malformed header must precede original pool admission");
            };
            assert_eq!(
                format!("{:?}", actual.into_error()),
                format!("{expected:?}")
            );
        }
        assert_eq!(exhausted.reserved_bytes(), 0);
    }

    #[test]
    fn header_policy_never_authenticates_the_payload_or_complete_frame() {
        let mut bytes = encode_canonical(&19_u32).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        validate_canonical_header(&bytes).unwrap();
        assert!(decode_canonical::<u32>(&bytes).is_err());
        validate_canonical_header(&bytes[..core::Header::SIZE]).unwrap();
        assert!(decode_canonical::<u32>(&bytes[..core::Header::SIZE]).is_err());
    }
}

/// Borrow the payload of one uncompressed canonical-layout frame without decoding its graph.
///
/// This authenticates only the version, flags, schema, exact padding, length and checksum.
/// The caller must validate every payload field and canonical encoding before interpreting it.
/// No decoder budget controls or payload storage are allocated.
///
/// # Errors
/// Rejects an invalid envelope or flags different from the caller's closed payload layout.
pub fn canonical_frame_payload<T: NoritoSerialize>(
    bytes: &[u8],
    expected_flags: u8,
) -> Result<&[u8], Error> {
    let header = checked_canonical_header(bytes)?;
    if header.layout_code() != expected_flags {
        return Err(Error::NonCanonicalEncoding);
    }
    checked_frame_payload::<T>(bytes, &header)
}

/// Borrow one exact canonical frame using an explicit per-call archive bound.
///
/// This is the same envelope validation as [`canonical_frame_payload`], but
/// replaces the process-default archive ceiling for this call only. The bound
/// covers the uncompressed payload and cannot exceed the platform pointer width.
/// It neither changes the global ceiling nor installs or relaxes decode budgets.
/// Callers must decode the returned payload under their own [`DecodeLimits`],
/// preserving any stricter enclosing limits, and validate its canonical encoding.
/// No payload allocation or graph decoding occurs here.
///
/// # Errors
/// Rejects a payload above `archive_limit`, or any invalid version, flags,
/// compression, schema, exact padding, length or checksum.
pub fn canonical_frame_payload_with_archive_limit<T: NoritoSerialize>(
    bytes: &[u8],
    expected_flags: u8,
    archive_limit: u64,
) -> Result<&[u8], Error> {
    let header = checked_canonical_header(bytes)?;
    if header.flags != expected_flags {
        return Err(Error::NonCanonicalEncoding);
    }
    checked_frame_payload_with_archive_limit::<T>(bytes, &header, archive_limit)
}

#[cfg(test)]
mod canonical_frame_payload_tests {
    use super::*;

    #[test]
    fn explicit_archive_bound_is_local_and_preserves_exact_envelope_checks() {
        let before = core::max_archive_len();
        let value = 0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10_u128;
        let bytes = encode_canonical(&value).unwrap();
        let flags = core::V1_LAYOUT_FLAGS;
        let bounded = |bytes: &[u8], limit| {
            canonical_frame_payload_with_archive_limit::<u128>(bytes, flags, limit)
                .map(|payload| payload.to_vec())
        };
        assert_eq!(bounded(&bytes, 16).unwrap(), value.to_le_bytes());
        assert!(matches!(
            bounded(&bytes, 15),
            Err(Error::ArchiveLengthExceeded { .. })
        ));
        assert_eq!(core::max_archive_len(), before);
        assert_eq!(
            canonical_frame_payload::<u128>(&bytes, flags).unwrap(),
            value.to_le_bytes()
        );
        assert!(canonical_frame_payload_with_archive_limit::<u64>(&bytes, flags, 16).is_err());
        assert!(canonical_frame_payload_with_archive_limit::<u128>(&bytes, flags ^ 1, 16).is_err());
        for index in 0..bytes.len() {
            let mut changed = bytes.clone();
            changed[index] ^= 0x80;
            assert!(bounded(&changed, 16).is_err(), "changed byte {index}");
        }
        let mut suffix = bytes.clone();
        suffix.push(0);
        assert!(bounded(&suffix, 16).is_err());
        for end in 0..bytes.len() {
            assert!(bounded(&bytes[..end], 16).is_err());
        }
    }

    #[test]
    fn borrowed_envelope_preserves_source_and_checks_exact_schema_padding_and_flags() {
        let value = 0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10_u128;
        let bytes = encode_canonical(&value).unwrap();
        let payload = canonical_frame_payload::<u128>(&bytes, 0).unwrap();
        let offset = bytes.len() - payload.len();
        assert_eq!(payload, value.to_le_bytes());
        assert_eq!(payload.as_ptr(), bytes[offset..].as_ptr());
        assert!(canonical_frame_payload::<u64>(&bytes, 0).is_err());
        for index in core::Header::SIZE..offset {
            let mut changed = bytes.clone();
            changed[index] = 1;
            assert!(canonical_frame_payload::<u128>(&changed, 0).is_err());
        }
        for index in 0..core::Header::SIZE {
            let mut changed = bytes.clone();
            changed[index] ^= 0x80;
            assert!(canonical_frame_payload::<u128>(&changed, 0).is_err());
        }
        let mut suffix = bytes.clone();
        suffix.push(0);
        assert!(canonical_frame_payload::<u128>(&suffix, 0).is_err());
        for end in 0..bytes.len() {
            assert!(canonical_frame_payload::<u128>(&bytes[..end], 0).is_err());
        }
    }
}

/// Decode one exact canonical V1 frame under default and schema-specific limits.
///
/// Nested Norito limit scopes compose by taking the stricter value in every dimension, so the
/// payload-derived default remains active when `limits` is looser.
pub fn decode_canonical_with_limits<T>(bytes: &[u8], limits: DecodeLimits) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let mut slot = core::TypedFieldSlot::<T>::new();
    decode_canonical_with_limits_into_slot(bytes, limits, &mut slot)?;
    slot.into_value()
}

// One retained output slot prevents every header, limit and classification wrapper from owning
// another T-sized Result temporary. The consumer runs only after canonical validation and after
// the decoder's own scopes retire, just like consumption after the ordinary returning API.
fn decode_canonical_with_limits_into_slot<T>(
    bytes: &[u8],
    limits: DecodeLimits,
    slot: &mut core::TypedFieldSlot<T>,
) -> Result<(), Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let header = checked_canonical_header(bytes)?;
    let defaults = canonical_decode_limits(bytes.len());
    decode_canonical_with_scopes_into_slot(
        bytes,
        header,
        slot,
        CanonicalDecodeScope::Ordinary(defaults),
        CanonicalDecodeScope::Ordinary(limits),
        core::default_encode_flags(),
    )
}

mod prepared_canonical;
pub use prepared_canonical::{
    CanonicalDecodeControlError, PreparedCanonicalDecode, decode_canonical_with_owned_controls,
};

enum CanonicalDecodeScope<'a> {
    Ordinary(DecodeLimits),
    Prepared(&'a core::DecodeBudgetContext),
}
impl CanonicalDecodeScope<'_> {
    fn with<T>(self, body: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
        match self {
            Self::Ordinary(limits) => with_decode_limits(limits, body),
            Self::Prepared(context) => context.with(body),
        }
    }
}

fn decode_canonical_with_scopes_into_slot<T>(
    bytes: &[u8],
    header: core::Header,
    slot: &mut core::TypedFieldSlot<T>,
    defaults: CanonicalDecodeScope<'_>,
    schema: CanonicalDecodeScope<'_>,
    layout_code: u8,
) -> Result<(), Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    defaults.with(|| {
        let _canonical_flags = core::DecodeFlagsGuard::enter(layout_code);
        let _payload_context = core::PayloadCtxGuard::enter(bytes);
        let decoded = schema.with(|| {
            let payload = checked_uncompressed_payload::<T>(bytes, &header)?;
            let _flags = core::DecodeFlagsGuard::enter(header.layout_code());
            core::decode_field_canonical_into_slot(payload, slot)
        });
        match decoded {
            Ok(()) => {}
            Err(Error::DecodeFlagsMismatch { .. }) => {
                return Err(Error::NonCanonicalEncoding);
            }
            Err(Error::UnsupportedCompression { found, .. })
                if found == Compression::Zstd as u8 =>
            {
                return Err(Error::NonCanonicalEncoding);
            }
            Err(error) => return Err(error),
        }
        // The decoded value must re-encode to exactly these bytes in the
        // requested layout; a frame of another layout never matches.
        verify_exact_frame_with_layout_code(slot.value()?, bytes, layout_code)
    })
}

include!("canonical_codec_tests.rs");
/// Convenience helper identical to `decode_from_bytes`.
/// Accepts either compressed or uncompressed Norito payloads and returns `T`.
pub fn decode_from_compressed_bytes<T>(bytes: &[u8]) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    decode_from_bytes(bytes)
}
/// Decode from any `Read` implementor, validating header and checksum.
/// This is a thin wrapper over `deserialize_stream` for convenience.
pub fn decode_from_reader<R: Read, T>(reader: R) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    deserialize_stream(reader)
}
/// Decode from a reader with explicit per-value and cumulative resource limits.
///
/// # Errors
///
/// Returns an I/O, archive-validation, deserialization, or resource-budget error.
pub fn decode_from_reader_with_limits<R: Read, T>(
    reader: R,
    limits: DecodeLimits,
) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    with_decode_limits(limits, || deserialize_stream(reader))
}
/// Streaming fold over a top-level `Vec<T>` payload without materializing the full payload.
///
/// Validates header and CRC64 incrementally and feeds each element `T` to the folder `f`,
/// returning the final accumulator. Works for both compressed and uncompressed payloads.
#[inline]
pub(crate) fn guarded_try_deserialize<T, F>(f: F) -> Result<T, Error>
where
    F: FnOnce() -> Result<T, Error>,
{
    catch_decode_panic(std::any::type_name::<T>(), f)
}
use crate::core::DECODE_PANIC_DEPTH;
struct DecodePanicGuard;
impl DecodePanicGuard {
    fn enter() -> Self {
        DECODE_PANIC_DEPTH.with(|depth| depth.set(depth.get().saturating_add(1)));
        Self
    }
}
impl Drop for DecodePanicGuard {
    fn drop(&mut self) {
        DECODE_PANIC_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}
fn catch_decode_panic<T>(
    type_name: &'static str,
    decode: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    install_decode_panic_hook();
    let _guard = DecodePanicGuard::enter();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode)) {
        Ok(result) => result,
        Err(payload) => Err(suppressed_decode_panic(type_name, &*payload)),
    }
}
/// Convert a panic suppressed while decoding `type_name` into a decode error.
///
/// Out of line and non-generic, so every decode instantiation shares this
/// cold path instead of carrying its own copy.
#[cold]
#[inline(never)]
fn suppressed_decode_panic(type_name: &'static str, payload: &(dyn std::any::Any + Send)) -> Error {
    if crate::debug_trace_enabled() {
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic>");
        eprintln!("norito.decode suppressed panic while decoding {type_name}: {message}");
    }
    Error::decode_panic(type_name)
}
/// Returns true when a Norito decode is running under panic suppression.
#[must_use]
pub fn decode_panic_suppressed() -> bool {
    DECODE_PANIC_DEPTH.with(|depth| depth.get() > 0)
}
#[cfg(test)]
thread_local! {
    static SUPPRESSED_DECODE_PANICS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
fn install_decode_panic_hook() {
    static HOOK: OnceLock<()> = OnceLock::new();
    HOOK.get_or_init(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let suppressed = DECODE_PANIC_DEPTH.with(|depth| depth.get() > 0);
            if suppressed {
                #[cfg(test)]
                SUPPRESSED_DECODE_PANICS.with(|counter| {
                    counter.set(counter.get().saturating_add(1));
                });
                return;
            }
            default(info);
        }));
    });
}
#[cfg(test)]
mod guarded_tests {
    use super::{
        Error, SUPPRESSED_DECODE_PANICS, decode_panic_suppressed, guarded_try_deserialize,
    };
    #[test]
    fn guarded_try_deserialize_catches_panics() {
        SUPPRESSED_DECODE_PANICS.with(|counter| counter.set(0));
        let result = guarded_try_deserialize::<(), _>(|| -> Result<(), Error> {
            panic!("trigger panic");
        });
        assert!(matches!(result, Err(Error::DecodePanic { .. })));
        assert_eq!(
            SUPPRESSED_DECODE_PANICS.with(|counter| counter.get()),
            1,
            "panic hook suppression counter should increment"
        );
    }
    #[test]
    fn decode_panic_suppressed_tracks_scope() {
        assert!(!decode_panic_suppressed());
        let result = guarded_try_deserialize::<(), _>(|| -> Result<(), Error> {
            assert!(decode_panic_suppressed());
            Ok(())
        });
        assert!(result.is_ok());
        assert!(!decode_panic_suppressed());
    }
}
#[allow(dead_code)]
fn stream_seq_fold_core<R, T, Acc, Init, F>(
    reader: R,
    init: Init,
    f: F,
    expected_schema: [u8; 16],
    padding: usize,
) -> Result<Acc, Error>
where
    R: Read,
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
    Init: FnOnce(usize) -> Result<Acc, Error>,
    F: FnMut(Acc, T) -> Acc,
{
    core::stream::fold_sequence_from_reader(reader, init, f, expected_schema, padding)
}
/// Streaming fold over a top-level `Vec<T>` payload without materializing the full payload.
pub fn stream_vec_fold_from_reader<R, T, Acc, F>(reader: R, acc: Acc, f: F) -> Result<Acc, Error>
where
    R: Read,
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
    F: FnMut(Acc, T) -> Acc,
{
    type Top<U> = Vec<U>;
    stream_seq_fold_core(
        reader,
        move |_| Ok(acc),
        f,
        norito::schema::identity::frame_hash::<Top<T>>(),
        core::payload_alignment_padding_for::<Top<T>>(),
    )
}
/// Inspect the element count of a top-level `Vec<T>` under an exact semantic cap.
///
/// This uses the same header, compression, layout-flag, and sequence-length decoder as
/// [`stream_vec_collect_from_reader`]. It stops after the sequence plan, so it is suitable only for
/// resource-admission preflight: callers must still perform a complete decode to validate element
/// bytes, the payload checksum, and trailing data.
///
/// # Errors
///
/// Returns a header, schema, layout, length, decompression, or resource-limit error. A count above
/// `max_elements` is rejected before element prefixes are read or output storage is allocated.
pub fn inspect_stream_vec_len_bounded_from_reader<R, T>(
    reader: R,
    max_elements: usize,
) -> Result<usize, Error>
where
    R: Read,
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    type Top<U> = Vec<U>;
    core::stream::inspect_sequence_len_from_reader(
        reader,
        norito::schema::identity::frame_hash::<Top<T>>(),
        core::payload_alignment_padding_for::<Top<T>>(),
        max_elements,
    )
}
/// Collect a top-level `Vec<T>` by streaming, without buffering the entire payload.
pub fn stream_vec_collect_from_reader<R, T>(reader: R) -> Result<Vec<T>, Error>
where
    R: Read,
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    stream_seq_fold_core(
        reader,
        |len| {
            let bytes = len
                .checked_mul(std::mem::size_of::<T>())
                .ok_or_else(|| Error::LengthMismatch)?;
            core::reserve_decode_allocation(bytes)?;
            let mut values = Vec::new();
            values
                .try_reserve(len)
                .map_err(|_| Error::AllocationFailed {
                    bytes: u64::try_from(bytes).unwrap_or(u64::MAX),
                })?;
            Ok(values)
        },
        |mut acc: Vec<T>, item| {
            acc.push(item);
            acc
        },
        crate::schema::identity::frame_hash::<Vec<T>>(),
        core::payload_alignment_padding_for::<Vec<T>>(),
    )
}
/// Collect a top-level `VecDeque<T>` by streaming.
pub fn stream_vecdeque_collect_from_reader<R, T>(
    reader: R,
) -> Result<std::collections::VecDeque<T>, Error>
where
    R: Read,
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    use std::collections::VecDeque;
    stream_seq_fold_core(
        reader,
        |len| {
            let bytes = len
                .checked_mul(std::mem::size_of::<T>())
                .ok_or_else(|| Error::LengthMismatch)?;
            core::reserve_decode_allocation(bytes)?;
            let mut values = VecDeque::new();
            values
                .try_reserve(len)
                .map_err(|_| Error::AllocationFailed {
                    bytes: u64::try_from(bytes).unwrap_or(u64::MAX),
                })?;
            Ok(values)
        },
        |mut acc: VecDeque<T>, item| {
            acc.push_back(item);
            acc
        },
        crate::schema::identity::frame_hash::<VecDeque<T>>(),
        core::payload_alignment_padding_for::<VecDeque<T>>(),
    )
}
/// Collect a top-level `LinkedList<T>` by streaming.
pub fn stream_linkedlist_collect_from_reader<R, T>(
    reader: R,
) -> Result<std::collections::LinkedList<T>, Error>
where
    R: Read,
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    use std::collections::LinkedList;
    stream_seq_fold_core(
        reader,
        |_| Ok(LinkedList::new()),
        |mut acc: LinkedList<T>, item| {
            acc.push_back(item);
            acc
        },
        crate::schema::identity::frame_hash::<LinkedList<T>>(),
        core::payload_alignment_padding_for::<LinkedList<T>>(),
    )
}
/// Collect a top-level `HashSet<T>` by streaming.
pub fn stream_hashset_collect_from_reader<R, T>(
    reader: R,
) -> Result<std::collections::HashSet<T>, Error>
where
    R: Read,
    T: for<'de> NoritoDeserialize<'de> + std::hash::Hash + Eq + Ord + core::NoritoSerialize,
{
    use std::collections::HashSet;
    stream_seq_fold_core(
        reader,
        |len| {
            let bytes = len
                .checked_mul(std::mem::size_of::<T>())
                .ok_or_else(|| Error::LengthMismatch)?;
            core::reserve_decode_allocation(bytes)?;
            let mut values = HashSet::new();
            values
                .try_reserve(len)
                .map_err(|_| Error::AllocationFailed {
                    bytes: u64::try_from(bytes).unwrap_or(u64::MAX),
                })?;
            Ok(values)
        },
        |mut acc: HashSet<T>, item| {
            acc.insert(item);
            acc
        },
        crate::schema::identity::frame_hash::<HashSet<T>>(),
        core::payload_alignment_padding_for::<HashSet<T>>(),
    )
}
/// Collect a top-level `BTreeSet<T>` by streaming.
pub fn stream_btreeset_collect_from_reader<R, T>(
    reader: R,
) -> Result<std::collections::BTreeSet<T>, Error>
where
    R: Read,
    T: for<'de> NoritoDeserialize<'de> + Ord + core::NoritoSerialize,
{
    use std::collections::BTreeSet;
    stream_seq_fold_core(
        reader,
        |_| Ok(BTreeSet::new()),
        |mut acc: BTreeSet<T>, item| {
            acc.insert(item);
            acc
        },
        crate::schema::identity::frame_hash::<BTreeSet<T>>(),
        core::payload_alignment_padding_for::<BTreeSet<T>>(),
    )
}
fn stream_map_collect_core<R, K, V, M, Init, Insert>(
    reader: R,
    expected_schema: [u8; 16],
    padding: usize,
    init: Init,
    mut insert: Insert,
) -> Result<M, Error>
where
    R: Read,
    K: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
    V: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
    Init: FnOnce(usize) -> Result<M, Error>,
    Insert: FnMut(&mut M, K, V) -> Result<(), Error>,
{
    use core::{Header, header_flags};
    let mut reader = reader;
    let header = Header::read(&mut reader)?;
    core::prepare_header_decode(header.layout_code(), false)?;
    if header.schema != expected_schema {
        return Err(Error::SchemaMismatch);
    }
    let flags = header.layout_code();
    let payload_len = core::payload_len_to_usize(header.length)?;
    let padding = match (header.compression, header.layout()) {
        (Compression::None, core::WireLayout::Fixed | core::WireLayout::Compact) => padding,
        (Compression::None, core::WireLayout::Dense) | (Compression::Zstd, _) => 0,
    };
    if padding != 0 {
        core::stream::skip_padding(&mut reader, padding)?;
    }
    let _fg = core::DecodeFlagsGuard::enter(flags);
    let boxed: Box<dyn Read> = match header.compression {
        Compression::None => Box::new(reader),
        Compression::Zstd => {
            #[cfg(feature = "compression")]
            {
                Box::new(zstd::Decoder::new(reader)?)
            }
            #[cfg(not(feature = "compression"))]
            {
                return Err(std::io::Error::other("compression support disabled").into());
            }
        }
    };
    let mut digesting = core::stream::DigestingReader::new(boxed);
    let mut remaining = payload_len;
    #[inline]
    fn read_exact_update<Rd: Read>(
        reader: &mut core::stream::DigestingReader<Rd>,
        remaining: &mut usize,
        buf: &mut [u8],
    ) -> Result<(), Error> {
        let new_remaining = remaining
            .checked_sub(buf.len())
            .ok_or_else(|| Error::LengthMismatch)?;
        reader.read_exact(buf)?;
        *remaining = new_remaining;
        Ok(())
    }
    #[inline]
    fn read_u64_update<Rd: Read>(
        reader: &mut core::stream::DigestingReader<Rd>,
        remaining: &mut usize,
    ) -> Result<u64, Error> {
        let mut b = [0u8; 8];
        read_exact_update(reader, remaining, &mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    #[inline]
    fn read_varint_update<Rd: Read>(
        reader: &mut core::stream::DigestingReader<Rd>,
        remaining: &mut usize,
    ) -> Result<u64, Error> {
        let mut result = 0u64;
        let mut shift = 0u32;
        let mut used = 0usize;
        let mut buf = [0u8; 1];
        for _ in 0..STREAM_MAX_VARINT_BYTES {
            read_exact_update(reader, remaining, &mut buf)?;
            used += 1;
            let byte = buf[0];
            let payload = (byte & 0x7f) as u64;
            if shift == 63 && payload > 1 {
                return Err(Error::LengthMismatch);
            }
            result |= payload << shift;
            if byte & 0x80 == 0 {
                if used != core::varint_encoded_len_u64(result) {
                    return Err(Error::LengthMismatch);
                }
                return Ok(result);
            }
            shift += 7;
            if shift >= 64 {
                break;
            }
        }
        Err(Error::LengthMismatch)
    }
    let entries = {
        let v = if core::is_dense_layout_code(flags) {
            read_varint_update(&mut digesting, &mut remaining)?
        } else {
            read_u64_update(&mut digesting, &mut remaining)?
        };
        core::enforce_decode_sequence_length(v)?;
        core::stream::u64_to_usize(v)?
    };
    let len_bytes = if (flags & header_flags::COMPACT_LEN) != 0 {
        1usize
    } else {
        8usize
    };
    let per_entry = len_bytes
        .checked_mul(2)
        .ok_or_else(|| Error::LengthMismatch)?;
    let min_headers = entries
        .checked_mul(per_entry)
        .ok_or_else(|| Error::LengthMismatch)?;
    if min_headers > remaining {
        return Err(Error::LengthMismatch);
    }
    let mut map = init(entries)?;
    let mut key_buf = Vec::new();
    let mut val_buf = Vec::new();
    for _ in 0..entries {
        let key_len = if (flags & header_flags::COMPACT_LEN) != 0 {
            let v = read_varint_update(&mut digesting, &mut remaining)?;
            core::enforce_decode_field_length(v)?;
            core::stream::u64_to_usize(v)?
        } else {
            let v = read_u64_update(&mut digesting, &mut remaining)?;
            core::enforce_decode_field_length(v)?;
            core::stream::u64_to_usize(v)?
        };
        if key_len > remaining {
            return Err(Error::LengthMismatch);
        }
        try_resize_decode_buffer(&mut key_buf, key_len)?;
        read_exact_update(&mut digesting, &mut remaining, &mut key_buf)?;
        let _gk = core::PayloadCtxGuard::enter(&key_buf);
        let _key_depth = core::DecodeDepthGuard::enter()?;
        let ak = core::borrowed_archived_marker::<K>(&key_buf);
        let key = guarded_try_deserialize(|| K::try_deserialize(ak))?;
        drop(_key_depth);
        drop(_gk);
        let val_len = if (flags & header_flags::COMPACT_LEN) != 0 {
            let v = read_varint_update(&mut digesting, &mut remaining)?;
            core::enforce_decode_field_length(v)?;
            core::stream::u64_to_usize(v)?
        } else {
            let v = read_u64_update(&mut digesting, &mut remaining)?;
            core::enforce_decode_field_length(v)?;
            core::stream::u64_to_usize(v)?
        };
        if val_len > remaining {
            return Err(Error::LengthMismatch);
        }
        try_resize_decode_buffer(&mut val_buf, val_len)?;
        read_exact_update(&mut digesting, &mut remaining, &mut val_buf)?;
        let _gv = core::PayloadCtxGuard::enter(&val_buf);
        let _value_depth = core::DecodeDepthGuard::enter()?;
        let av = core::borrowed_archived_marker::<V>(&val_buf);
        let value = guarded_try_deserialize(|| V::try_deserialize(av))?;
        insert(&mut map, key, value)?;
    }
    if remaining != 0 {
        return Err(Error::LengthMismatch);
    }
    let _ = digesting.finalize(payload_len, header.checksum)?;
    Ok(map)
}
/// Collect a top-level `HashMap<K,V>` by streaming with minimal buffering.
///
/// Entries stream one by one (len+key, len+value) without buffering the payload.
pub fn stream_hashmap_collect_from_reader<R, K, V>(reader: R) -> Result<HashMap<K, V>, Error>
where
    R: Read,
    K: for<'de> NoritoDeserialize<'de> + NoritoSerialize + Eq + std::hash::Hash + Ord,
    V: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
{
    stream_map_collect_core(
        reader,
        crate::schema::identity::frame_hash::<HashMap<K, V>>(),
        core::payload_alignment_padding_for::<HashMap<K, V>>(),
        |entries| {
            let bytes = entries
                .checked_mul(std::mem::size_of::<(K, V)>())
                .ok_or_else(|| Error::LengthMismatch)?;
            core::reserve_decode_allocation(bytes)?;
            let mut map = HashMap::new();
            map.try_reserve(entries)
                .map_err(|_| Error::AllocationFailed {
                    bytes: u64::try_from(bytes).unwrap_or(u64::MAX),
                })?;
            Ok(map)
        },
        |map, key, value| {
            if map.insert(key, value).is_some() {
                Err(Error::LengthMismatch)
            } else {
                Ok(())
            }
        },
    )
}
/// Collect a top-level `BTreeMap<K,V>` by streaming with minimal buffering.
pub fn stream_btreemap_collect_from_reader<R, K, V>(reader: R) -> Result<BTreeMap<K, V>, Error>
where
    R: Read,
    K: for<'de> NoritoDeserialize<'de> + NoritoSerialize + Ord,
    V: for<'de> NoritoDeserialize<'de> + NoritoSerialize,
{
    stream_map_collect_core(
        reader,
        crate::schema::identity::frame_hash::<BTreeMap<K, V>>(),
        core::payload_alignment_padding_for::<BTreeMap<K, V>>(),
        |_| Ok(BTreeMap::new()),
        |map, key, value| {
            if map.insert(key, value).is_some() {
                Err(Error::LengthMismatch)
            } else {
                Ok(())
            }
        },
    )
}
/// Types that can be finalized via `finish()` to verify integrity
/// (e.g., CRC) when a stream is not fully consumed.
pub trait Finishable {
    fn finish(self) -> Result<(), Error>;
}
impl<T> Finishable for StreamSeqIter<T>
where
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    fn finish(self) -> Result<(), Error> {
        StreamSeqIter::finish(self)
    }
}
impl<K, V> Finishable for StreamMapIter<K, V>
where
    K: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
    V: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    fn finish(self) -> Result<(), Error> {
        StreamMapIter::finish(self)
    }
}
/// RAII guard that calls `finish()` on drop and logs errors.
pub struct StreamFinishGuard<T: Finishable> {
    inner: Option<T>,
    name: &'static str,
}
impl<T: Finishable> StreamFinishGuard<T> {
    pub fn new(iter: T, name: &'static str) -> Self {
        Self {
            inner: Some(iter),
            name,
        }
    }
    pub fn into_inner(mut self) -> T {
        self.inner.take().unwrap()
    }
    /// Leak the inner iterator without calling `finish()` on drop.
    /// Useful for debugging when you deliberately skip integrity checks.
    pub fn leak(self) -> T {
        self.into_inner()
    }
}
impl<T: Finishable> Drop for StreamFinishGuard<T> {
    fn drop(&mut self) {
        if let Some(iter) = self.inner.take()
            && let Err(e) = iter.finish()
        {
            eprintln!("StreamFinishGuard({}): finish() error: {:?}", self.name, e);
        }
    }
}
#[cfg(test)]
mod json_stage1_reset_tests {
    #[test]
    fn reset_stage1_backends_is_callable() {
        crate::json::reset_stage1_backends();
    }

    #[test]
    fn reset_stage1_backends_preserves_structural_offsets() {
        let entry = r#"{"values":[1,"a\\\"b",null],"nested":{"ok":true}}"#;
        let input = format!("[{}]", vec![entry; 8_192].join(","));
        let expected = crate::json::build_struct_index_scalar_test(&input).offsets;
        assert_eq!(crate::json::build_struct_index(&input).offsets, expected);
        crate::json::reset_stage1_backends();
        assert_eq!(crate::json::build_struct_index(&input).offsets, expected);
    }
}
/// Canonical JSON literal helpers used by higher-level codecs.
pub mod literal;
/// Convenience to wrap a stream iterator and ensure `finish()` is called on drop.
pub fn finish_on_drop<T: Finishable>(iter: T, name: &'static str) -> StreamFinishGuard<T> {
    StreamFinishGuard::new(iter, name)
}
/// Convenience constructor for a streaming iterator over a top-level `Vec<T>` payload.
pub fn stream_seq_iter<R, T>(reader: R) -> Result<StreamSeqIter<T>, Error>
where
    R: Read + 'static,
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    StreamSeqIter::<T>::new(reader)
}
/// Construct a streaming sequence iterator with an owned decode-resource
/// budget that remains active for every iteration and for [`StreamSeqIter::finish`].
///
/// # Errors
///
/// Returns an error when the archive header is invalid or the top-level
/// sequence already exceeds `limits`.
pub fn stream_seq_iter_with_limits<R, T>(
    reader: R,
    limits: DecodeLimits,
) -> Result<StreamSeqIter<T>, Error>
where
    R: Read + 'static,
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    StreamSeqIter::<T>::new_with_limits(reader, limits)
}
/// Streaming iterator over a top-level `Vec<T>` payload.
pub struct StreamSeqIter<T> {
    reader: Option<core::stream::DigestingReader<Box<dyn Read>>>,
    len_decoder: core::stream::SeqLenDecoder,
    remaining: usize,
    payload_len: usize,
    checksum: u64,
    flags_guard: core::DecodeFlagsGuard,
    scratch: core::stream::AlignedScratch,
    archived_align: usize,
    decode_budget: Option<core::DecodeBudgetContext>,
    _marker: std::marker::PhantomData<T>,
}
impl<T> StreamSeqIter<T>
where
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    /// Construct an unbounded iterator for trusted input.
    ///
    /// # Errors
    ///
    /// Returns an error when the archive header or sequence metadata is invalid.
    pub fn new<R: Read + 'static>(mut reader: R) -> Result<Self, Error> {
        use core::Header;
        let header = Header::read(&mut reader)?;
        core::prepare_header_decode(header.layout_code(), true)?;
        type Top<U> = Vec<U>;
        if header.schema != norito::schema::identity::frame_hash::<Top<T>>() {
            return Err(Error::SchemaMismatch);
        }
        let payload_len = core::payload_len_to_usize(header.length)?;
        let flags = header.layout_code();
        let padding = match header.compression {
            Compression::None => core::payload_padding_for::<Top<T>>(header.layout_code()),
            Compression::Zstd => 0,
        };
        if padding != 0 {
            core::stream::skip_padding(&mut reader, padding)?;
        }
        let flags_guard = core::DecodeFlagsGuard::enter(flags);
        let boxed: Box<dyn Read> = match header.compression {
            Compression::None => Box::new(reader),
            Compression::Zstd => {
                #[cfg(feature = "compression")]
                {
                    Box::new(zstd::Decoder::new(reader)?)
                }
                #[cfg(not(feature = "compression"))]
                {
                    return Err(std::io::Error::other("compression support disabled").into());
                }
            }
        };
        let mut digesting = core::stream::DigestingReader::new(boxed);
        let len_decoder = core::stream::SeqLenDecoder::new(&mut digesting, flags, payload_len)?;
        let remaining = len_decoder.total_len();
        Ok(Self {
            reader: Some(digesting),
            len_decoder,
            remaining,
            payload_len,
            checksum: header.checksum,
            flags_guard,
            scratch: core::stream::AlignedScratch::new(),
            archived_align: core::archived_payload_align::<T>(),
            decode_budget: None,
            _marker: std::marker::PhantomData,
        })
    }
    /// Construct an iterator that owns and reapplies `limits` for its complete lazy lifetime.
    ///
    /// # Errors
    ///
    /// Returns an error when the archive header or sequence metadata is invalid,
    /// or when the top-level sequence exceeds `limits`.
    pub fn new_with_limits<R: Read + 'static>(
        reader: R,
        limits: DecodeLimits,
    ) -> Result<Self, Error> {
        let context = core::DecodeBudgetContext::new(limits);
        let mut iterator = context.with(|| Self::new(reader))?;
        iterator.decode_budget = Some(context);
        Ok(iterator)
    }
    fn finalize(
        reader: core::stream::DigestingReader<Box<dyn Read>>,
        payload_len: usize,
        checksum: u64,
    ) -> Result<(), Error> {
        let _ = reader.finalize(payload_len, checksum)?;
        Ok(())
    }
}
impl<T> Iterator for StreamSeqIter<T>
where
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    type Item = Result<T, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        let decode_budget = self.decode_budget.clone();
        core::with_optional_decode_budget(decode_budget.as_ref(), || {
            let _ = &self.flags_guard;
            let reader = self.reader.as_mut()?;
            if self.remaining == 0 {
                let mut reader = self.reader.take().unwrap();
                let tail = match self
                    .payload_len
                    .checked_sub(reader.consumed())
                    .ok_or_else(|| Error::LengthMismatch)
                    .and_then(|remaining| self.len_decoder.finish(&mut reader, remaining))
                {
                    Ok(()) => reader,
                    Err(err) => return Some(Err(err)),
                };
                if let Err(e) = Self::finalize(tail, self.payload_len, self.checksum) {
                    return Some(Err(e));
                }
                return None;
            }
            match self.len_decoder.next_len(reader) {
                Ok(Some(len)) => {
                    match self.payload_len.checked_sub(reader.consumed()) {
                        Some(available) if len <= available => {}
                        _ => return Some(Err(Error::LengthMismatch)),
                    }
                    let _depth = match core::DecodeDepthGuard::enter() {
                        Ok(guard) => guard,
                        Err(error) => return Some(Err(error)),
                    };
                    let value = if len == 0 {
                        if core::archived_payload_size::<T>() != 0 {
                            Err(Error::LengthMismatch)
                        } else {
                            let _pg = core::PayloadCtxGuard::enter(&[]);
                            let archived = core::empty_archived_marker::<T>();
                            guarded_try_deserialize(|| T::try_deserialize(archived))
                        }
                    } else {
                        unsafe {
                            let ptr = match self.scratch.ensure(len, self.archived_align) {
                                Ok(ptr) => ptr,
                                Err(e) => return Some(Err(e)),
                            };
                            let tmp_slice_mut = std::slice::from_raw_parts_mut(ptr, len);
                            if let Err(e) = reader.read_exact_into(tmp_slice_mut) {
                                return Some(Err(e.into()));
                            }
                            let tmp_slice = std::slice::from_raw_parts(ptr as *const u8, len);
                            let _pg = core::PayloadCtxGuard::enter(tmp_slice);
                            let archived = core::borrowed_archived_marker::<T>(tmp_slice);
                            guarded_try_deserialize(|| T::try_deserialize(archived))
                        }
                    };
                    self.remaining -= 1;
                    if self.remaining == 0 {
                        let mut reader = self.reader.take().unwrap();
                        match self
                            .payload_len
                            .checked_sub(reader.consumed())
                            .ok_or_else(|| Error::LengthMismatch)
                            .and_then(|remaining| self.len_decoder.finish(&mut reader, remaining))
                        {
                            Ok(()) => {
                                if let Err(e) =
                                    Self::finalize(reader, self.payload_len, self.checksum)
                                {
                                    return Some(Err(e));
                                }
                            }
                            Err(err) => return Some(Err(err)),
                        }
                    }
                    Some(value)
                }
                Ok(None) => {
                    let reader = self.reader.take().unwrap();
                    if let Err(e) = Self::finalize(reader, self.payload_len, self.checksum) {
                        return Some(Err(e));
                    }
                    Some(Err(Error::LengthMismatch))
                }
                Err(e) => Some(Err(e)),
            }
        })
    }
}
impl<T> StreamSeqIter<T>
where
    T: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    /// Consume every unread element body and verify the payload checksum.
    ///
    /// # Errors
    ///
    /// Returns an error when unread sequence metadata or bodies are malformed,
    /// checksum verification fails, or the iterator's decode budget is exceeded.
    pub fn finish(mut self) -> Result<(), Error> {
        let decode_budget = self.decode_budget.clone();
        core::with_optional_decode_budget(decode_budget.as_ref(), || {
            let _ = &self.flags_guard;
            if let Some(mut reader) = self.reader.take() {
                while self.remaining > 0 {
                    let len = match self.len_decoder.next_len(&mut reader)? {
                        Some(len) => len,
                        None => return Err(Error::LengthMismatch),
                    };
                    if len > 0 {
                        let available = self
                            .payload_len
                            .checked_sub(reader.consumed())
                            .ok_or_else(|| Error::LengthMismatch)?;
                        if len > available {
                            return Err(Error::LengthMismatch);
                        }
                        unsafe {
                            let ptr = self.scratch.ensure(len, self.archived_align)?;
                            let tmp = std::slice::from_raw_parts_mut(ptr, len);
                            reader.read_exact_into(tmp)?;
                        }
                    }
                    self.remaining -= 1;
                }
                let remaining = self
                    .payload_len
                    .checked_sub(reader.consumed())
                    .ok_or_else(|| Error::LengthMismatch)?;
                self.len_decoder.finish(&mut reader, remaining)?;
                Self::finalize(reader, self.payload_len, self.checksum)?;
            }
            Ok(())
        })
    }
}
/// Streaming iterator over a top-level `HashMap<K,V>`/`BTreeMap<K,V>` payload.
pub struct StreamMapIter<K, V> {
    reader: Box<dyn Read>,
    flags: u8,
    entries: usize,
    idx: usize,
    // Entry prefixes are read in tiny pieces; batch them for the digest.
    digest: core::PayloadChecksum,
    payload_remaining: usize,
    checksum: u64,
    flags_guard: core::DecodeFlagsGuard,
    decode_budget: Option<core::DecodeBudgetContext>,
    _marker: std::marker::PhantomData<(K, V)>,
    // Reusable buffers for key/value bodies
    kbuf: Vec<u8>,
    vbuf: Vec<u8>,
}
const STREAM_MAX_VARINT_BYTES: usize = 10;
fn try_resize_decode_buffer(buffer: &mut Vec<u8>, length: usize) -> Result<(), Error> {
    if length > buffer.capacity() {
        let additional = length
            .checked_sub(buffer.len())
            .ok_or_else(|| Error::LengthMismatch)?;
        core::reserve_decode_allocation(additional)?;
        buffer
            .try_reserve(additional)
            .map_err(|_| Error::AllocationFailed {
                bytes: u64::try_from(length).unwrap_or(u64::MAX),
            })?;
    }
    buffer.resize(length, 0);
    Ok(())
}
impl<K, V> StreamMapIter<K, V>
where
    K: for<'de> NoritoDeserialize<'de>,
    V: for<'de> NoritoDeserialize<'de>,
{
    #[inline]
    fn read_exact_update_buf(
        reader: &mut dyn Read,
        digest: &mut core::PayloadChecksum,
        remaining: &mut usize,
        buf: &mut [u8],
    ) -> Result<(), Error> {
        let new_remaining = remaining
            .checked_sub(buf.len())
            .ok_or_else(|| Error::LengthMismatch)?;
        reader.read_exact(buf)?;
        digest.update(buf);
        *remaining = new_remaining;
        Ok(())
    }
    #[inline]
    fn read_exact_update_kbuf(&mut self) -> Result<(), Error> {
        let buf = &mut self.kbuf;
        Self::read_exact_update_buf(
            &mut *self.reader,
            &mut self.digest,
            &mut self.payload_remaining,
            buf,
        )
    }
    #[inline]
    fn read_exact_update_vbuf(&mut self) -> Result<(), Error> {
        let buf = &mut self.vbuf;
        Self::read_exact_update_buf(
            &mut *self.reader,
            &mut self.digest,
            &mut self.payload_remaining,
            buf,
        )
    }
    #[inline]
    fn read_u64_update(&mut self) -> Result<u64, Error> {
        let mut b = [0u8; 8];
        Self::read_exact_update_buf(
            &mut *self.reader,
            &mut self.digest,
            &mut self.payload_remaining,
            &mut b,
        )?;
        Ok(u64::from_le_bytes(b))
    }
    #[inline]
    fn read_len(&mut self) -> Result<usize, Error> {
        let raw = if (self.flags & core::header_flags::COMPACT_LEN) != 0 {
            self.read_varint_update()?
        } else {
            self.read_u64_update()?
        };
        core::enforce_decode_field_length(raw)?;
        core::stream::u64_to_usize(raw)
    }
    #[inline]
    fn read_varint_update(&mut self) -> Result<u64, Error> {
        let mut result = 0u64;
        let mut shift = 0u32;
        let mut used = 0usize;
        let mut buf = [0u8; 1];
        for _ in 0..STREAM_MAX_VARINT_BYTES {
            Self::read_exact_update_buf(
                &mut *self.reader,
                &mut self.digest,
                &mut self.payload_remaining,
                &mut buf,
            )?;
            used += 1;
            let byte = buf[0];
            let payload = (byte & 0x7f) as u64;
            if shift == 63 && payload > 1 {
                return Err(Error::LengthMismatch);
            }
            result |= payload << shift;
            if byte & 0x80 == 0 {
                if used != core::varint_encoded_len_u64(result) {
                    return Err(Error::LengthMismatch);
                }
                return Ok(result);
            }
            shift += 7;
            if shift >= 64 {
                break;
            }
        }
        Err(Error::LengthMismatch)
    }
}
impl<K, V> StreamMapIter<K, V>
where
    K: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
    V: for<'de> NoritoDeserialize<'de> + core::NoritoSerialize,
{
    fn new_with_schema<R: Read + 'static>(
        mut reader: R,
        expected_schema: [u8; 16],
        uncompressed_padding: usize,
    ) -> Result<Self, Error> {
        use core::{Header, header_flags};
        let header = Header::read(&mut reader)?;
        core::prepare_header_decode(header.layout_code(), false)?;
        if header.schema != expected_schema {
            return Err(Error::SchemaMismatch);
        }
        let payload_len = core::payload_len_to_usize(header.length)?;
        let flags = header.layout_code();
        let padding = match (header.compression, header.layout()) {
            (Compression::None, core::WireLayout::Fixed | core::WireLayout::Compact) => {
                uncompressed_padding
            }
            (Compression::None, core::WireLayout::Dense) | (Compression::Zstd, _) => 0,
        };
        if padding != 0 {
            core::stream::skip_padding(&mut reader, padding)?;
        }
        let flags_guard = core::DecodeFlagsGuard::enter(flags);
        let mut r: Box<dyn Read> = match header.compression {
            Compression::None => Box::new(reader),
            Compression::Zstd => {
                #[cfg(feature = "compression")]
                {
                    Box::new(zstd::Decoder::new(reader)?)
                }
                #[cfg(not(feature = "compression"))]
                {
                    return Err(std::io::Error::other("compression support disabled").into());
                }
            }
        };
        let mut digest = core::PayloadChecksum::new();
        let mut remaining = payload_len;
        #[inline]
        fn read_exact_update<Rd: Read>(
            src: &mut Rd,
            dst: &mut [u8],
            d: &mut core::PayloadChecksum,
            remaining: &mut usize,
        ) -> Result<(), Error> {
            let new_remaining = remaining
                .checked_sub(dst.len())
                .ok_or_else(|| Error::LengthMismatch)?;
            src.read_exact(dst)?;
            d.update(dst);
            *remaining = new_remaining;
            Ok(())
        }
        #[inline]
        fn read_u64_update<Rd: Read>(
            src: &mut Rd,
            d: &mut core::PayloadChecksum,
            remaining: &mut usize,
        ) -> Result<u64, Error> {
            let mut b = [0u8; 8];
            read_exact_update(src, &mut b, d, remaining)?;
            Ok(u64::from_le_bytes(b))
        }
        #[inline]
        fn read_varint_update<Rd: Read>(
            src: &mut Rd,
            d: &mut core::PayloadChecksum,
            remaining: &mut usize,
        ) -> Result<u64, Error> {
            let mut result = 0u64;
            let mut shift = 0u32;
            let mut buf = [0u8; 1];
            for used in 1..=STREAM_MAX_VARINT_BYTES {
                read_exact_update(src, &mut buf, d, remaining)?;
                let byte = buf[0];
                let payload = u64::from(byte & 0x7f);
                if shift == 63 && payload > 1 {
                    return Err(Error::LengthMismatch);
                }
                result |= payload << shift;
                if byte & 0x80 == 0 {
                    if used != core::varint_encoded_len_u64(result) {
                        return Err(Error::LengthMismatch);
                    }
                    return Ok(result);
                }
                shift += 7;
                if shift >= 64 {
                    break;
                }
            }
            Err(Error::LengthMismatch)
        }
        let entries = {
            let v = if core::is_dense_layout_code(flags) {
                read_varint_update(&mut r, &mut digest, &mut remaining)?
            } else {
                read_u64_update(&mut r, &mut digest, &mut remaining)?
            };
            core::enforce_decode_sequence_length(v)?;
            core::stream::u64_to_usize(v)?
        };
        let len_bytes = if (flags & header_flags::COMPACT_LEN) != 0 {
            1usize
        } else {
            8usize
        };
        let per_entry = len_bytes
            .checked_mul(2)
            .ok_or_else(|| Error::LengthMismatch)?;
        let min_headers = entries
            .checked_mul(per_entry)
            .ok_or_else(|| Error::LengthMismatch)?;
        if min_headers > remaining {
            return Err(Error::LengthMismatch);
        }
        Ok(StreamMapIter {
            reader: r,
            flags,
            entries,
            idx: 0,
            digest,
            payload_remaining: remaining,
            checksum: header.checksum,
            flags_guard,
            decode_budget: None,
            _marker: std::marker::PhantomData,
            kbuf: Vec::new(),
            vbuf: Vec::new(),
        })
    }
    pub fn new_hash<R: Read + 'static>(reader: R) -> Result<Self, Error>
    where
        K: Eq + std::hash::Hash + Ord,
    {
        type Top<KK, VV> = HashMap<KK, VV>;
        Self::new_with_schema(
            reader,
            norito::schema::identity::frame_hash::<Top<K, V>>(),
            core::payload_alignment_padding_for::<Top<K, V>>(),
        )
    }
    /// Construct a bounded lazy iterator over a `HashMap` archive.
    ///
    /// # Errors
    ///
    /// Returns an error when the archive metadata is invalid or exceeds `limits`.
    pub fn new_hash_with_limits<R: Read + 'static>(
        reader: R,
        limits: DecodeLimits,
    ) -> Result<Self, Error>
    where
        K: Eq + std::hash::Hash + Ord,
    {
        let context = core::DecodeBudgetContext::new(limits);
        let mut iterator = context.with(|| Self::new_hash(reader))?;
        iterator.decode_budget = Some(context);
        Ok(iterator)
    }
    pub fn new_btree<R: Read + 'static>(reader: R) -> Result<Self, Error>
    where
        K: Ord,
    {
        type Top<KK, VV> = BTreeMap<KK, VV>;
        Self::new_with_schema(
            reader,
            norito::schema::identity::frame_hash::<Top<K, V>>(),
            core::payload_alignment_padding_for::<Top<K, V>>(),
        )
    }
    /// Construct a bounded lazy iterator over a `BTreeMap` archive.
    ///
    /// # Errors
    ///
    /// Returns an error when the archive metadata is invalid or exceeds `limits`.
    pub fn new_btree_with_limits<R: Read + 'static>(
        reader: R,
        limits: DecodeLimits,
    ) -> Result<Self, Error>
    where
        K: Ord,
    {
        let context = core::DecodeBudgetContext::new(limits);
        let mut iterator = context.with(|| Self::new_btree(reader))?;
        iterator.decode_budget = Some(context);
        Ok(iterator)
    }
    /// Finish the map stream by consuming remaining bytes and verifying CRC.
    ///
    /// # Errors
    ///
    /// Returns an error when unread map metadata or bodies are malformed,
    /// checksum verification fails, or the iterator's decode budget is exceeded.
    pub fn finish(mut self) -> Result<(), Error> {
        let decode_budget = self.decode_budget.clone();
        core::with_optional_decode_budget(decode_budget.as_ref(), || {
            let _ = &self.flags_guard;
            while self.idx < self.entries {
                // read and skip key
                let klen = self.read_len()?;
                if klen > self.payload_remaining {
                    return Err(Error::LengthMismatch);
                }
                try_resize_decode_buffer(&mut self.kbuf, klen)?;
                self.read_exact_update_kbuf()?;
                // read and skip value
                let vlen = self.read_len()?;
                if vlen > self.payload_remaining {
                    return Err(Error::LengthMismatch);
                }
                try_resize_decode_buffer(&mut self.vbuf, vlen)?;
                self.read_exact_update_vbuf()?;
                self.idx += 1;
            }
            if self.payload_remaining != 0 {
                return Err(Error::LengthMismatch);
            }
            if self.digest.sum64() != self.checksum {
                return Err(Error::ChecksumMismatch);
            }
            Ok(())
        })
    }
}
include!("stream_map_iterator.rs");
#[cfg(test)]
include!("lib_tail_tests.rs");
