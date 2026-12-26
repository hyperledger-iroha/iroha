//! Streamed canonical digests, and zeroizing staging for confidential private-settlement records.

use iroha_crypto::{Hash, zeroize_value_for_confidential_discard};

pub(super) struct ConfidentialBytes {
    bytes: Vec<u8>,
    expected_len: usize,
}

impl ConfidentialBytes {
    /// Reserve one bounded record.
    ///
    /// Validators reduce an encoder error to a closed verdict on the value. This node's
    /// shortage of memory must not become one, so it is not an encoder error.
    fn with_capacity(expected_len: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(expected_len),
            expected_len,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.bytes.len()
    }

    pub(super) fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    fn extend_from_slice(&mut self, bytes: &[u8]) -> Result<(), norito::Error> {
        std::io::Write::write_all(self, bytes).map_err(norito::Error::Io)
    }

    fn into_vec(mut self) -> Vec<u8> {
        debug_assert_eq!(self.bytes.len(), self.expected_len);
        std::mem::take(&mut self.bytes)
    }

    fn zeroize_for_confidential_discard(&mut self) {
        zeroize_value_for_confidential_discard(&mut self.bytes);
        self.expected_len = 0;
    }
}

impl std::io::Write for ConfidentialBytes {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let next_len = self
            .bytes
            .len()
            .checked_add(bytes.len())
            .ok_or_else(|| std::io::Error::other("confidential byte buffer is too large"))?;
        if next_len > self.expected_len {
            return Err(std::io::Error::other(
                "confidential byte buffer length changed during encoding",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for ConfidentialBytes {
    fn drop(&mut self) {
        #[cfg(test)]
        let had_nonzero_bytes = self.bytes.iter().any(|byte| *byte != 0);
        self.zeroize_for_confidential_discard();
        #[cfg(test)]
        if had_nonzero_bytes && self.bytes.is_empty() {
            CONFIDENTIAL_NONZERO_BUFFER_ZEROIZED_DROPS
                .with(|drops| drops.set(drops.get().saturating_add(1)));
        }
    }
}

#[cfg(test)]
std::thread_local! {
    pub(super) static CONFIDENTIAL_NONZERO_BUFFER_ZEROIZED_DROPS: std::cell::Cell<usize> = const {
        std::cell::Cell::new(0)
    };
}

pub(super) fn zeroize_confidential_vec_spare_capacity<T>(values: &mut Vec<T>) {
    zeroize_value_for_confidential_discard(values.spare_capacity_mut());
}

pub(super) fn encode_confidential_canonical<T: norito::NoritoSerialize>(
    value: &T,
) -> Result<ConfidentialBytes, norito::Error> {
    // Consensus-facing `Encode` implementations must be deterministic. The
    // sizing pass exists only to reserve one hard-capped allocation; Norito's
    // canonical streaming pass then rejects length, checksum, or layout drift
    // between its own validation and output passes.
    let _canonical_flags =
        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    let encoded_len = norito::core::encoded_frame_len(value)?;
    let mut encoded = ConfidentialBytes::with_capacity(encoded_len);
    norito::core::write_canonical_to_writer(value, &mut encoded)?;
    if encoded.len() != encoded_len {
        return Err(norito::Error::LengthMismatch);
    }
    Ok(encoded)
}

pub(super) fn private_settlement_signature_preimage<T: norito::NoritoSerialize>(
    domain: &[u8],
    body: &T,
    too_large_error: &'static str,
) -> Result<Vec<u8>, norito::Error> {
    let body = encode_confidential_canonical(body)?;
    let body_len = u64::try_from(body.len())
        .map_err(|_| norito::Error::Io(std::io::Error::other(too_large_error)))?;
    let preimage_len = domain
        .len()
        .checked_add(std::mem::size_of::<u64>())
        .and_then(|prefix_len| prefix_len.checked_add(body.len()))
        .ok_or_else(|| norito::Error::Io(std::io::Error::other(too_large_error)))?;
    let mut preimage = ConfidentialBytes::with_capacity(preimage_len);
    preimage.extend_from_slice(domain)?;
    preimage.extend_from_slice(&body_len.to_le_bytes())?;
    preimage.extend_from_slice(body.as_slice())?;
    Ok(preimage.into_vec())
}

/// Forwards one frame of an already committed length.
struct ExactFrame<'a> {
    writer: &'a mut dyn std::io::Write,
    remaining: usize,
}

impl std::io::Write for ExactFrame<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| std::io::Error::other("canonical frame grew during encoding"))?;
        self.writer.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Hash `domain || u64_le(n) || canonical(value)`, where `n` is the frame length.
///
/// The frame streams into the hasher. No copy of it is allocated or left to scrub.
pub(super) fn canonical_hash<T: norito::NoritoSerialize>(
    domain: &[u8],
    value: &T,
) -> Result<Hash, norito::Error> {
    let frame_len = norito::canonical_frame_len(value)?;
    let encoded_len = u64::try_from(frame_len).map_err(|_| norito::Error::LengthMismatch)?;
    let mut refusal = None;
    let digest = Hash::new_from_writer(|writer| {
        writer.write_all(domain)?;
        writer.write_all(&encoded_len.to_le_bytes())?;
        let mut frame = ExactFrame {
            writer,
            remaining: frame_len,
        };
        norito::core::write_canonical_to_writer(value, &mut frame)
            .and_then(|()| {
                (frame.remaining == 0)
                    .then_some(())
                    .ok_or(norito::Error::LengthMismatch)
            })
            .map_err(|error| {
                refusal = Some(error);
                std::io::Error::other("canonical digest encoding failed")
            })
    });
    refusal.map_or_else(|| digest.map_err(norito::Error::Io), Err)
}
