//! Canonical detached signatures and ordered non-aggregating ML-DSA quorum bundles.
//!
//! A fixed 96-byte value is a BLS signature. ML-DSA has a disjoint wire length,
//! with the exact member count bound by the authenticated QC bitmap or TC entries.
//! Only compact BLS values are inline. Clones of larger values share their backing.

use crate::bytes::{ByteAdmissionError, ByteDomain, ByteSequence, SharedBytes, SharedDomain};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use norito::core as codec;
use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    ops::{Deref, Index, IndexMut},
};

/// BLS signature and simulator signature width in bytes.
pub const SIGNATURE_LEN: usize = 96;
/// Detached ML-DSA-65 signature width in bytes.
pub const ML_DSA_SIGNATURE_LEN: usize = iroha_crypto::ML_DSA_65_SIGNATURE_BYTES;
/// Maximum number of members in one native Global roster.
pub const MAX_ML_DSA_SIGNATURES: usize = 31;
/// Upper bound before allocating a variable-length certificate.
pub const MAX_SIGNATURE_BUNDLE_BYTES: usize = ML_DSA_SIGNATURE_LEN * MAX_ML_DSA_SIGNATURES;

struct Domain;
impl ByteDomain for Domain {
    const NAME: &'static str = "ConsensusSignatureBytes";
    const FRAME: &'static str = "iroha_sumeragi::ConsensusSignatureBytes";
}
impl SharedDomain for Domain {
    const MIN: usize = ML_DSA_SIGNATURE_LEN;
    const MAX: usize = MAX_SIGNATURE_BUNDLE_BYTES;
}

#[derive(Clone)]
enum Storage {
    Bls([u8; SIGNATURE_LEN]),
    Pq(ByteSequence<SharedBytes<Domain>>),
}

/// Exact signature bytes. Their backing is immutable across independent clones.
#[derive(Clone)]
pub struct SignatureBytes<const MAX: usize>(Storage);

impl<const MAX: usize> SignatureBytes<MAX> {
    pub(crate) fn admitted_to(&self, budget: &AllocationBudget) -> bool {
        match &self.0 {
            Storage::Bls(_) => true,
            Storage::Pq(bytes) => bytes.admitted_to(budget),
        }
    }

    pub(crate) fn admit(&mut self, budget: &AllocationBudget) -> Result<(), ByteAdmissionError> {
        match &mut self.0 {
            Storage::Bls(_) => Ok(()),
            Storage::Pq(bytes) => bytes.admit(budget),
        }
    }
}

impl<const MAX: usize> Deref for SignatureBytes<MAX> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match &self.0 {
            Storage::Bls(bytes) => bytes,
            Storage::Pq(bytes) => bytes.as_slice(),
        }
    }
}
impl<const MAX: usize> AsRef<[u8]> for SignatureBytes<MAX> {
    fn as_ref(&self) -> &[u8] {
        self
    }
}
impl<const MAX: usize> Index<usize> for SignatureBytes<MAX> {
    type Output = u8;
    fn index(&self, index: usize) -> &u8 {
        &self.as_ref()[index]
    }
}
impl<const MAX: usize> IndexMut<usize> for SignatureBytes<MAX> {
    fn index_mut(&mut self, index: usize) -> &mut u8 {
        match &mut self.0 {
            Storage::Bls(bytes) => &mut bytes[index],
            Storage::Pq(bytes) => &mut bytes.make_untrusted_mut()[index],
        }
    }
}
impl<const MAX: usize> PartialEq for SignatureBytes<MAX> {
    fn eq(&self, other: &Self) -> bool {
        self.as_ref() == other.as_ref()
    }
}
impl<const MAX: usize> Eq for SignatureBytes<MAX> {}
impl<const MAX: usize> Ord for SignatureBytes<MAX> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_ref().cmp(other.as_ref())
    }
}
impl<const MAX: usize> PartialOrd for SignatureBytes<MAX> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl<const MAX: usize> Hash for SignatureBytes<MAX> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_ref().hash(state);
    }
}

macro_rules! wire {
    ($name:ident, $wire:ident, $max:expr, $prefix:literal) => {
        /// Canonical bounded signature storage.
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $wire(pub SignatureBytes<{ $max }>);
        /// Consensus signature or certificate, with suite determined by its authenticated keys.
        pub type $name = $wire;
        /// Construct a fixed-width BLS or simulator signature.
        #[allow(non_snake_case)]
        pub const fn $name(bytes: [u8; SIGNATURE_LEN]) -> $wire {
            $wire(SignatureBytes(Storage::Bls(bytes)))
        }
        impl $wire {
            /// Borrow the complete signature or bundle.
            pub fn as_bytes(&self) -> &[u8] {
                self.0.as_ref()
            }
            /// Obtain BLS bytes only when the original wire had the BLS width.
            pub fn bls(&self) -> Option<&[u8; SIGNATURE_LEN]> {
                match &self.0.0 {
                    Storage::Bls(bytes) => Some(bytes),
                    Storage::Pq(_) => None,
                }
            }
            fn pq_length(length: usize) -> bool {
                length != 0 && length <= $max && length.is_multiple_of(ML_DSA_SIGNATURE_LEN)
            }
            /// Wrap a correctly sized ML-DSA value. Authentication is a separate step.
            pub fn from_mldsa(bytes: &[u8]) -> Option<Self> {
                Self::pq_length(bytes.len()).then(|| Self::from_vec(bytes.to_vec()))
            }
            fn from_vec(bytes: Vec<u8>) -> Self {
                Self(SignatureBytes(Storage::Pq(
                    ByteSequence::from_untrusted(bytes).expect("prechecked signature width"),
                )))
            }
            /// Wrap an exact detached signature or certificate of either supported suite.
            pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
                if let Ok(fixed) = bytes.try_into() {
                    Some($name(fixed))
                } else {
                    Self::from_mldsa(bytes)
                }
            }
            pub(crate) fn read_wire(bytes: &[u8]) -> Result<(&[u8], usize), codec::Error> {
                let (raw, used) = <&[u8] as codec::DecodeFromSlice>::decode_from_slice(bytes)?;
                if raw.len() != SIGNATURE_LEN && !Self::pq_length(raw.len()) {
                    return Err(codec::Error::LengthMismatch);
                }
                if raw.len() != SIGNATURE_LEN {
                    codec::reserve_decode_allocation(raw.len())?;
                }
                Ok((raw, used))
            }
        }
        impl fmt::Debug for $wire {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str($prefix)?;
                super::write_hex(f, &self.as_bytes()[..4])
            }
        }
        impl codec::SerializePayload for $wire {
            fn serialize(&self, encoder: &mut codec::Encoder<'_>) -> Result<(), codec::Error> {
                codec::write_seq_len(encoder, self.as_bytes().len() as u64)?;
                encoder.write_all(self.as_bytes())?;
                Ok(())
            }
            fn encoded_len_hint(&self) -> Option<usize> {
                let len = self.as_bytes().len();
                Some(codec::seq_len_prefix_len(len) + len)
            }
            fn encoded_len_exact(&self) -> Option<usize> {
                self.encoded_len_hint()
            }
        }
        impl<'de> codec::DecodeFromSlice<'de> for $wire {
            fn decode_from_slice(bytes: &'de [u8]) -> Result<(Self, usize), codec::Error> {
                let (raw, used) = Self::read_wire(bytes)?;
                Ok((
                    Self::from_bytes(raw).ok_or(codec::Error::LengthMismatch)?,
                    used,
                ))
            }
        }
        impl<'de> codec::DeserializePayload<'de> for $wire {
            fn deserialize(archived: &'de codec::Archived<Self>) -> Self {
                Self::try_deserialize(archived).expect("canonical signature bytes")
            }
            fn try_deserialize(archived: &'de codec::Archived<Self>) -> Result<Self, codec::Error> {
                let bytes = codec::payload_slice(archived)?;
                <Self as codec::DecodeFromSlice>::decode_from_slice(bytes).map(|(value, _)| value)
            }
        }
        impl norito::NoritoSchema for $wire {
            fn nominal_name() -> String {
                concat!("iroha_sumeragi::", stringify!($name), "V2").into()
            }
            fn static_frame_name() -> Option<&'static str> {
                Some(concat!("iroha_sumeragi::", stringify!($name), "V2"))
            }
        }
        impl iroha_schema::TypeId for $wire {
            fn id() -> String {
                <Self as norito::NoritoSchema>::nominal_name()
            }
        }
        impl iroha_schema::IntoSchema for $wire {
            fn type_name() -> String {
                format!(
                    "{}<96|{}..={} by {}>",
                    stringify!($name),
                    ML_DSA_SIGNATURE_LEN,
                    $max,
                    ML_DSA_SIGNATURE_LEN
                )
            }
            fn update_schema_map(map: &mut iroha_schema::MetaMap) {
                let ty = core::any::TypeId::of::<u8>();
                if map.insert::<Self>(iroha_schema::Metadata::Vec(iroha_schema::VecMeta { ty })) {
                    <u8 as iroha_schema::IntoSchema>::update_schema_map(map);
                }
            }
        }
    };
}

wire!(Signature, IndividualWire, ML_DSA_SIGNATURE_LEN, "sig:");
wire!(
    AggregateSignature,
    AggregateWire,
    MAX_SIGNATURE_BUNDLE_BYTES,
    "agg:"
);

impl AggregateWire {
    pub(crate) fn bundle(bytes: Vec<u8>) -> Self {
        assert!(Self::pq_length(bytes.len()));
        Self::from_vec(bytes)
    }
    /// Retain a validated wire extent in the original reader's allocation pool.
    ///
    /// # Errors
    /// Invalid bundle width or refusal of the exact bytes and shared control.
    pub fn funded(raw: &[u8], budget: &AllocationBudget) -> Result<Self, ByteAdmissionError> {
        if let Ok(fixed) = raw.try_into() {
            return Ok(AggregateSignature(fixed));
        }
        if !Self::pq_length(raw.len()) {
            return Err(ByteAdmissionError::Length { length: raw.len() });
        }
        let mut bytes =
            ChargedBuffer::new(raw.len(), budget).map_err(ByteAdmissionError::Buffer)?;
        bytes.append(raw).expect("exact signature allocation");
        let owned = ByteSequence::from_charged(bytes, budget).map_err(|(_, error)| error)?;
        Ok(Self(SignatureBytes(Storage::Pq(owned))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use norito::core::DecodeFromSlice as _;

    #[test]
    fn malformed_signature_lengths_cannot_allocate_or_change_suite() {
        for bad in [
            0,
            1,
            95,
            97,
            ML_DSA_SIGNATURE_LEN - 1,
            ML_DSA_SIGNATURE_LEN + 1,
            MAX_SIGNATURE_BUNDLE_BYTES + 1,
        ] {
            let mut bytes = (bad as u64).to_le_bytes().to_vec();
            bytes.resize(8 + bad, 0x11);
            assert!(Signature::decode_from_slice(&bytes).is_err());
            assert!(AggregateSignature::decode_from_slice(&bytes).is_err());
        }
        let full = vec![1; MAX_SIGNATURE_BUNDLE_BYTES];
        let aggregate = AggregateSignature::from_mldsa(&full).unwrap();
        assert!(Signature::from_bytes(&full).is_none());
        assert!(aggregate.bls().is_none());
        let mut changed = aggregate.clone();
        changed.0[12] ^= 1;
        assert_eq!(aggregate.as_bytes(), full);
        assert_ne!(aggregate, changed);
        assert!(std::mem::size_of::<AggregateSignature>() <= 128);
        assert!(std::mem::size_of::<Signature>() <= 128);
    }
}
