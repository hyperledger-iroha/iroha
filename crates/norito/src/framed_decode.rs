/// Derive default limits for a validated frame header.
///
/// Structural limits must cover the uncompressed payload, while the cumulative allocation limit
/// stays anchored to the bytes supplied by the caller. The latter keeps a small compressed frame
/// from authorizing arbitrary expansion. The decoder charges the complete declared
/// payload before it allocates or decompresses it.
fn framed_decode_limits(frame_len: usize, uncompressed_payload_len: usize) -> DecodeLimits {
    let frame_limits = canonical_decode_limits(frame_len);
    let structural_len = frame_len.max(uncompressed_payload_len);
    DecodeLimits::new(
        structural_len.saturating_mul(8),
        structural_len,
        structural_len.saturating_mul(8),
        frame_limits.max_total_allocated_bytes(),
        frame_limits.max_nesting_depth(),
    )
}

/// Decode an object from Norito-encoded bytes (compressed or not) under a
/// payload-derived resource budget.
///
/// Structural byte and element limits cover the validated header's declared uncompressed payload
/// length. The cumulative allocation budget remains derived from the complete frame length, so a
/// short input cannot force an allocation proportional only to an attacker-declared uncompressed
/// length. Callers with a narrower schema limit, or trusted compressed data whose legitimate
/// expansion exceeds the default envelope, can use [`decode_from_bytes_with_limits`] with an
/// explicit budget.
pub fn decode_from_bytes<T>(bytes: &[u8]) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let header = core::Header::read(bytes)?;
    header.check_schema::<T>()?;
    let payload_len = core::len_u64_to_usize(header.length)?;
    with_decode_limits(framed_decode_limits(bytes.len(), payload_len), || {
        core::prepare_header_decode();
        decode_frame(bytes, &header, None)
    })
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
    with_decode_limits(limits, || {
        let header = core::Header::read(bytes)?;
        core::prepare_header_decode();
        header.check_schema::<T>()?;
        decode_frame(bytes, &header, None)
    })
}

/// Read exactly one dense storage frame under physical, expanded-frame and zstd window limits.
/// The input-derived allocation budget and enclosing decode scopes also apply. The window ceiling
/// is rounded down to a power of two and never raised above zstd's usual 128 MiB decoder limit.
///
/// # Errors
/// Returns an error for a frame larger than `max_frame_bytes` on disk or when expanded, a
/// window ceiling smaller than 1 KiB, an excessive zstd window, or an invalid frame or value.
pub fn decode_storage_bytes_bounded<T>(
    bytes: &[u8],
    max_frame_bytes: usize,
    max_window_bytes: usize,
) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let limit = u64::try_from(max_frame_bytes).unwrap_or(u64::MAX);
    if bytes.len() > max_frame_bytes {
        return Err(Error::ArchiveLengthExceeded {
            length: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            limit,
        });
    }
    let header = core::Header::read(bytes)?;
    if header.layout() != core::WireLayout::Dense {
        return Err(Error::NonCanonicalEncoding);
    }
    header.check_schema::<T>()?;
    if header.length > limit.saturating_sub(core::Header::SIZE as u64) {
        return Err(Error::ArchiveLengthExceeded {
            length: header.length.saturating_add(core::Header::SIZE as u64),
            limit,
        });
    }
    let payload_len = core::len_u64_to_usize(header.length)?;
    let window_log = max_window_bytes
        .checked_ilog2()
        .filter(|&log| log >= 10)
        .ok_or_else(|| Error::Message("zstd window ceiling is below 1 KiB".into()))?;
    with_decode_limits(framed_decode_limits(bytes.len(), payload_len), || {
        core::prepare_header_decode();
        decode_frame(bytes, &header, Some(window_log.min(27)))
    })
}

/// Decode a frame whose header and schema have passed the caller's admission checks.
fn decode_frame<T>(
    bytes: &[u8],
    header: &core::Header,
    window_log_max: Option<u32>,
) -> Result<T, Error>
where
    T: NoritoSerialize,
    for<'de> T: NoritoDeserialize<'de>,
{
    let flags = header.layout_code();
    let _guard = core::DecodeFlagsGuard::enter(flags);
    let expanded;
    let payload = match header.compression {
        Compression::None => {
            let padding = core::payload_padding_for::<T>(flags);
            header.exact_payload(bytes, padding, core::ArchiveLimit::Configured)?
        }
        Compression::Zstd => {
            core::reserve_decode_allocation(core::len_u64_to_usize(header.length)?)?;
            expanded = header.expand_payload(bytes, window_log_max)?;
            &expanded
        }
    };
    core::decode_canonical_value(payload)
}

#[cfg(all(test, feature = "compression"))]
mod storage_bounds_tests {
    use super::*;

    #[test]
    fn storage_reader_caps_the_zstd_window_separately_from_the_expanded_frame() {
        let small = vec![0_u8; 128];
        let frame = to_storage_bytes(&small).unwrap();
        assert_eq!(
            core::Header::read(frame.as_slice()).unwrap().compression,
            Compression::Zstd
        );
        assert_eq!(
            decode_storage_bytes_bounded::<Vec<u8>>(&frame, 1024, 1024).unwrap(),
            small
        );
        let value: Vec<_> = (0_u32..4096).flat_map(u32::to_le_bytes).collect();
        let frame = to_storage_bytes(&value).unwrap();
        let header = core::Header::read(frame.as_slice()).unwrap();
        assert_eq!(header.compression, Compression::Zstd);
        let expanded = core::Header::SIZE + usize::try_from(header.length).unwrap();
        assert_eq!(
            decode_storage_bytes_bounded::<Vec<u8>>(&frame, expanded, 32768).unwrap(),
            value
        );
        assert!(decode_storage_bytes_bounded::<Vec<u8>>(&frame, expanded, 1024).is_err());
        assert!(matches!(
            decode_storage_bytes_bounded::<Vec<u8>>(&frame, expanded - 1, 32768),
            Err(Error::ArchiveLengthExceeded { .. })
        ));
    }
}
