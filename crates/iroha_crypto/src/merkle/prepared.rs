//! Original-pool decode of canonical Merkle leaves directly into the retained cache.

use super::{HashOf, MerkleHashScheme, MerkleTree, batch};
use iroha_allocation::{AllocationBudget, AllocationCharge, ChargedBuffer, ChargedBufferError};
use norito::core::{ChargedElementSequence, DecodeIntoError, Error, SequenceAdmissionError};

/// A complete immutable Merkle cache and its exact original storage credit.
/// The temporary wire spans are released when the decode returns.
pub struct ChargedMerkleTree<T> {
    scheme: MerkleHashScheme,
    nodes: ChargedBuffer<Option<HashOf<T>>>,
}

impl<T> ChargedMerkleTree<T> {
    /// Decode one entire bare field using the enclosing Norito flags and logical allowance.
    /// The wire leaves are already hash nodes. Rebuild parents once, without rehashing
    /// the leaves or materializing a second array.
    ///
    /// # Errors
    /// Preserves the codec error or the original pool or allocator refusal.
    pub fn decode_payload(
        bytes: &[u8],
        budget: &AllocationBudget,
    ) -> Result<Self, DecodeIntoError<ChargedBufferError>> {
        let (scheme, field, used) = MerkleTree::<T>::serialized_fields(bytes)?;
        if used != bytes.len() {
            return Err(Error::LengthMismatch.into());
        }
        let spans =
            ChargedElementSequence::try_from_payload(field, budget).map_err(|e| match e {
                SequenceAdmissionError::Codec(e) => DecodeIntoError::Codec(e),
                SequenceAdmissionError::Allocation(e) => DecodeIntoError::Destination(e),
            })?;
        let leaves = spans.as_prepared();
        if leaves.used() != field.len() {
            return Err(Error::LengthMismatch.into());
        }
        let count = MerkleTree::<T>::application_node_count(leaves.len())
            .map_err(|_| Error::LengthMismatch)?;
        let parents = count - leaves.len();
        let mut nodes = None;
        leaves.decode_elements::<HashOf<T>, ChargedBufferError>(|_, leaf| {
            // Logical sequence admission precedes the first visit. Allocate
            // before decoding its first leaf. Padding is only needed among parents.
            let cache = match &mut nodes {
                Some(cache) => cache,
                None => {
                    let mut cache =
                        ChargedBuffer::new(count, budget).map_err(DecodeIntoError::Destination)?;
                    for _ in 0..parents {
                        cache.push_reserved(None);
                    }
                    nodes.insert(cache)
                }
            };
            cache.push_reserved(Some(leaf.decode_owned()?));
            Ok(())
        })?;
        let scheme = MerkleHashScheme::from_wire_id(scheme)
            .map_err(|error| Error::Message(error.to_string()))?;
        let mut nodes = match nodes {
            Some(cache) => cache,
            None => ChargedBuffer::new(0, budget).map_err(DecodeIntoError::Destination)?,
        };
        let cache = nodes.as_mut_slice();
        match scheme {
            MerkleHashScheme::ApplicationV1 => {
                batch::serial(cache, leaves.len(), batch::kernel(leaves.len()));
            }
            MerkleHashScheme::Sha256V1 => {
                for parent in (0..parents).rev() {
                    let left = cache.get(parent * 2 + 1).and_then(Option::as_ref);
                    let right = cache.get(parent * 2 + 2).and_then(Option::as_ref);
                    cache[parent] = MerkleTree::<T>::pair_hash_sha256(left, right);
                }
            }
        }
        Ok(Self { scheme, nodes })
    }

    /// Move the original cache directly into a larger immutable allocation owner.
    ///
    /// # Safety
    /// The owner must retain the charge until the tree's backing is destroyed,
    /// including on partial construction or failure. It must never resize,
    /// replace or expose mutable access to the charged cache.
    #[allow(unsafe_code)]
    pub unsafe fn into_allocation_parts(self) -> (MerkleTree<T>, AllocationCharge) {
        // SAFETY: the caller inherits the original buffer contract above.
        let (nodes, charge) = unsafe { self.nodes.into_allocation_parts() };
        (
            MerkleTree {
                hash_scheme: self.scheme,
                nodes,
            },
            charge,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Hash;
    use norito::core::{
        DecodeFromSlice, DecodeLimits, SequenceSpan, WireLayout, WireLayoutGuard,
        serialize_to_buffer, with_decode_limits_scope,
    };

    #[test]
    fn amx_merkle_cache_matches_owned_trees_and_retries_at_the_exact_peak() {
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            for scheme in [MerkleHashScheme::ApplicationV1, MerkleHashScheme::Sha256V1] {
                for len in [0_u8, 1, 2, 3, 7, 16, 17, 127] {
                    let leaves = (0..len)
                        .map(|b| HashOf::from_untyped_unchecked(Hash::prehashed([b; Hash::LENGTH])))
                        .collect();
                    let expected =
                        MerkleTree::<()>::from_serialized_parts(scheme.wire_id(), leaves).unwrap();
                    let mut bytes = Vec::new();
                    serialize_to_buffer(&expected, &mut bytes).unwrap();
                    let budget = AllocationBudget::new(usize::MAX);
                    let read = || ChargedMerkleTree::<()>::decode_payload(&bytes, &budget);
                    let limits = |storage| {
                        DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, storage, 32)
                    };
                    let owned = || MerkleTree::<()>::decode_from_slice(&bytes);
                    // The owned decoder defines the smallest sufficient limit in each layout.
                    let (mut refused, mut logical) = (0, 1 << 16);
                    while refused + 1 < logical {
                        let middle = refused + (logical - refused) / 2;
                        if with_decode_limits_scope(limits(middle), owned).is_ok() {
                            logical = middle;
                        } else {
                            refused = middle;
                        }
                    }
                    assert!(
                        logical
                            > usize::from(len)
                                * (size_of::<SequenceSpan>() + size_of::<HashOf<()>>())
                    );
                    assert!(with_decode_limits_scope(limits(logical - 1), owned).is_err());
                    assert!(matches!(
                        with_decode_limits_scope(limits(logical - 1), read),
                        Err(DecodeIntoError::Codec(_))
                    ));
                    assert_eq!(budget.reserved_bytes(), 0);
                    let (ordinary, used) =
                        with_decode_limits_scope(limits(logical), owned).unwrap();
                    assert_eq!(used, bytes.len());
                    assert_eq!(ordinary, expected);
                    let tree = with_decode_limits_scope(limits(logical), read).unwrap();
                    assert_eq!(tree.scheme, scheme);
                    assert_eq!(tree.nodes.as_slice(), expected.nodes.as_slice());
                    assert_eq!(
                        budget.reserved_bytes(),
                        std::mem::size_of_val(expected.nodes.as_slice())
                    );
                    drop(tree);
                    assert_eq!(budget.reserved_bytes(), 0);
                    let peak = budget.peak_reserved_bytes();
                    if peak != 0 {
                        budget.set_limit_bytes(peak - 1);
                        assert!(matches!(
                            read(),
                            Err(DecodeIntoError::Destination(ChargedBufferError::Admission(
                                _
                            )))
                        ));
                        assert_eq!(budget.reserved_bytes(), 0);
                        budget.set_limit_bytes(peak);
                        assert_eq!(read().unwrap().nodes.as_slice(), expected.nodes.as_slice());
                        assert_eq!(budget.reserved_bytes(), 0);
                    }
                }
            }
        }
    }

    #[test]
    fn amx_merkle_cache_rejects_bad_scheme_truncation_and_tail_without_retaining_storage() {
        let budget = AllocationBudget::new(usize::MAX);
        let leaf = HashOf::<()>::from_untyped_unchecked(Hash::prehashed([7; Hash::LENGTH]));
        let mut invalid = Vec::new();
        serialize_to_buffer(&(u8::MAX, vec![leaf]), &mut invalid).unwrap();
        let mut valid = Vec::new();
        serialize_to_buffer(
            &(MerkleHashScheme::ApplicationV1.wire_id(), vec![leaf]),
            &mut valid,
        )
        .unwrap();
        let mut tail = valid.clone();
        tail.push(0);
        for bad in [
            invalid.as_slice(),
            &valid[..valid.len() - 1],
            tail.as_slice(),
        ] {
            assert!(matches!(
                ChargedMerkleTree::<()>::decode_payload(bad, &budget),
                Err(DecodeIntoError::Codec(_))
            ));
            assert_eq!(budget.reserved_bytes(), 0);
        }
    }
}
