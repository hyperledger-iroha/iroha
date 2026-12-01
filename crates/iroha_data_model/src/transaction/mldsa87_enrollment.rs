//! Original-controller enrollment for the governed ML-DSA-87 transaction authorization.

use std::num::NonZeroU64;

use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

/// Committed enrollment of a single member. Revocation retains its generation.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::transaction::mldsa87_enrollment::MlDsa87TransactionKeyRecordV1"
)]
pub struct MlDsa87TransactionKeyRecordV1 {
    /// Increases on every installation, rotation and revocation.
    pub generation: NonZeroU64,
    /// Domain-separated digest of the enrolled public key. Absent after revocation.
    #[norito(required)]
    pub key_digest: Option<Hash>,
}

impl MlDsa87TransactionKeyRecordV1 {
    /// The first generation installs a key. The final generation is reserved for revocation.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        match self.key_digest {
            Some(_) => self.generation != NonZeroU64::MAX,
            None => self.generation != NonZeroU64::MIN,
        }
    }

    /// Apply an owner's compare-and-set operation. Absent and revoked have distinct generations.
    #[must_use]
    pub fn successor(
        previous: Option<Self>,
        expected_generation: u64,
        key_digest: Option<Hash>,
    ) -> Option<Self> {
        let current = previous.map_or(0, |record| record.generation.get());
        if current != expected_generation
            || previous.is_some_and(|record| !record.is_valid())
            || previous.and_then(|record| record.key_digest) == key_digest
        {
            return None;
        }
        let next = Self {
            generation: NonZeroU64::new(current.checked_add(1)?)?,
            key_digest,
        };
        next.is_valid().then_some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrollment_generations_do_not_replay_across_revocation_or_reinstallation() {
        type Record = MlDsa87TransactionKeyRecordV1;
        let key = Some(Hash::new(b"enrolled"));
        assert!(Record::successor(None, 0, None).is_none());
        let first = Record::successor(None, 0, key).unwrap();
        assert!(Record::successor(Some(first), 0, None).is_none());
        assert!(Record::successor(Some(first), 1, key).is_none());
        let revoked = Record::successor(Some(first), 1, None).unwrap();
        assert!(Record::successor(Some(revoked), 2, None).is_none());
        let fresh = Record::successor(Some(revoked), 2, key).unwrap();
        assert_eq!(fresh.generation.get(), 3);
        for record in [first, revoked, fresh] {
            let bytes = norito::encode_canonical(&record).unwrap();
            assert_eq!(norito::decode_canonical::<Record>(&bytes).unwrap(), record);
        }
    }

    #[test]
    fn the_last_generation_is_reserved_for_revoking_the_previous_active_key() {
        type Record = MlDsa87TransactionKeyRecordV1;
        let key = Some(Hash::new(b"enrolled"));
        let different_key = Some(Hash::new(b"replacement"));
        let unavailable = Record {
            generation: NonZeroU64::MIN,
            key_digest: None,
        };
        assert!(!unavailable.is_valid());
        assert!(Record::successor(Some(unavailable), 1, key).is_none());

        let before = Record {
            generation: NonZeroU64::new(u64::MAX - 2).unwrap(),
            key_digest: None,
        };
        let active = Record::successor(Some(before), u64::MAX - 2, key).unwrap();
        assert_eq!(active.generation.get(), u64::MAX - 1);
        assert!(active.is_valid());
        assert!(Record::successor(Some(active), u64::MAX - 1, different_key).is_none());
        let inactive = Record {
            key_digest: None,
            ..active
        };
        assert!(inactive.is_valid());
        assert!(Record::successor(Some(inactive), u64::MAX - 1, key).is_none());

        let terminal = Record::successor(Some(active), u64::MAX - 1, None).unwrap();
        assert_eq!(
            terminal,
            Record {
                generation: NonZeroU64::MAX,
                key_digest: None
            }
        );
        assert!(terminal.is_valid());
        assert!(Record::successor(Some(terminal), u64::MAX, key).is_none());
        assert!(Record::successor(Some(terminal), u64::MAX, None).is_none());
        assert!(
            !Record {
                key_digest: key,
                ..terminal
            }
            .is_valid()
        );
    }
}
