//! Codec refusals that describe this process and not the value it was given.
//!
//! Every honest node reaches one verdict on malformed bytes. A refused allocation, or a ceiling
//! the caller installed on its thread, is no such verdict: another node, or this node later,
//! completes the same work. A caller that commits its verdict must be able to tell them apart.
use thiserror::Error;

/// Why decoding or encoding did not finish in this process.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum LocalCodecRefusal {
    /// The allocator refused memory.
    #[error("a local allocation failed")]
    Allocation,
    /// A ceiling the caller installed on this thread refused the work.
    #[error("the caller's codec allowance ran out")]
    CallerLimit,
}
impl LocalCodecRefusal {
    /// Classify a decoder error after the decoder's own scopes ended and while the caller's are
    /// still live. `None` is a verdict on the bytes.
    #[must_use]
    pub fn of_decode(error: &norito::Error) -> Option<Self> {
        match error {
            norito::Error::AllocationFailed { .. } => Some(Self::Allocation),
            error if norito::core::decode_error_matches_active_limits(error) => {
                Some(Self::CallerLimit)
            }
            norito::Error::NonCanonicalEncoding => None,
            // A canonical decoder encodes what it read and compares. An exhausted encode-work
            // allowance stops that comparison before it judges the bytes.
            _ if norito::core::encode_work_refusal()
                .is_some_and(|refusal| refusal != norito::core::EncodeWorkRefusal::Source) =>
            {
                Some(Self::CallerLimit)
            }
            _ => None,
        }
    }
    /// Classify an encoder error while the caller's encode-work scope is still live. `None` means
    /// the value has no canonical encoding.
    #[must_use]
    pub fn of_encode(error: &norito::Error) -> Option<Self> {
        match error {
            norito::Error::AllocationFailed { .. } => Some(Self::Allocation),
            norito::Error::NonCanonicalEncoding => None,
            _ if norito::core::encode_work_accounting_active() => Some(Self::CallerLimit),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LocalCodecRefusal;

    const NO_WORK: norito::core::EncodeWorkLimits = norito::core::EncodeWorkLimits {
        max_frame_bytes: usize::MAX,
        max_byte_visits: usize::MAX,
        max_operations: 0,
        max_depth: 64,
    };

    #[test]
    fn decoder_refusals_are_local_only_by_origin() {
        let bytes = norito::encode_canonical(&vec![7_u64; 4]).unwrap();
        let refused = norito::core::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
            || {
                norito::decode_canonical::<Vec<u64>>(&bytes)
                    .map_err(|error| LocalCodecRefusal::of_decode(&error))
            },
        );
        assert_eq!(refused, Err(Some(LocalCodecRefusal::CallerLimit)));
        let mut uncompared = None;
        let _ = norito::core::with_bounded_encode_work(NO_WORK, || {
            uncompared = norito::decode_canonical::<Vec<u64>>(&bytes)
                .err()
                .and_then(|error| LocalCodecRefusal::of_decode(&error));
            Ok(())
        });
        assert_eq!(uncompared, Some(LocalCodecRefusal::CallerLimit));
        assert_eq!(
            LocalCodecRefusal::of_decode(&norito::Error::NonCanonicalEncoding),
            None
        );
        let malformed = norito::decode_canonical::<Vec<u64>>(&bytes[..bytes.len() - 1])
            .map_err(|error| LocalCodecRefusal::of_decode(&error));
        assert_eq!(malformed, Err(None));
        assert_eq!(
            LocalCodecRefusal::of_decode(&norito::Error::AllocationFailed { bytes: 8 }),
            Some(LocalCodecRefusal::Allocation)
        );
    }

    #[test]
    fn encoder_refusals_are_local_only_by_origin() {
        assert_eq!(
            LocalCodecRefusal::of_encode(&norito::Error::AllocationFailed { bytes: 8 }),
            Some(LocalCodecRefusal::Allocation)
        );
        assert_eq!(
            LocalCodecRefusal::of_encode(&norito::Error::NonCanonicalEncoding),
            None
        );
        assert_eq!(
            LocalCodecRefusal::of_encode(&norito::Error::LengthMismatch),
            None
        );
        let mut refused = None;
        let _ = norito::core::with_bounded_encode_work(NO_WORK, || {
            refused = norito::encode_canonical(&vec![7_u64; 4])
                .err()
                .and_then(|error| LocalCodecRefusal::of_encode(&error));
            Ok(())
        });
        assert_eq!(refused, Some(LocalCodecRefusal::CallerLimit));
    }
}
