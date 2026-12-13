//! Alias resolution data structures.
//!
//! This module currently provides data model primitives for alias records,
//! attestation tracking, and Merkle snapshot bookkeeping. Iroha v1 does not
//! define or expose an OPRF/VOPRF protocol for alias lookup.
pub use self::model::*;
use crate::account::SignerKeyError;
use iroha_crypto::{Hash, HashOf, PublicKey, Signature};
use iroha_data_model_derive::model;
use iroha_schema::IntoSchema;
use norito::{Decode, codec::Encode};
use std::vec::Vec;
#[model]
mod model {
    use super::*;
    use crate::{account::AccountId, asset::AssetId};
    use iroha_model_base::peer::PeerId;
    /// Unique identifier assigned to an alias record in the Merkle store.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
    pub struct AliasIndex(pub u64);
    /// Alias to entity mapping recorded on-chain.
    #[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema)]
    pub struct AliasRecord {
        /// Human-readable alias maintained by governance.
        pub alias: iroha_model_base::name::Name,
        /// Owner responsible for the alias lifecycle.
        pub owner: AccountId,
        /// Entity targeted by the alias.
        pub target: AliasTarget,
        /// Stable Merkle index.
        pub index: AliasIndex,
        /// Hashes of attestations that ratify this alias.
        pub attestation_hashes: Vec<HashOf<AliasAttestation>>,
    }
    /// Types of entities an alias may resolve to.
    #[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema)]
    pub enum AliasTarget {
        /// Account level alias (e.g., DID-like mapping).
        Account(AccountId),
        /// Asset level alias (e.g., ticker).
        Asset(AssetId),
        /// Peer level alias (e.g., RPC endpoint mapping).
        Peer(PeerId),
        /// Arbitrary opaque payload (reserved for future integrations).
        Custom(Vec<u8>),
    }
    /// Attestation emitted by an authorised attester.
    #[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema)]
    pub struct AliasAttestation {
        /// Alias covered by the attestation.
        pub alias: iroha_model_base::name::Name,
        /// Authority that produced the attestation.
        pub attester: AccountId,
        /// Signature over the attestation payload.
        pub signature: Signature,
        /// Optional context for the signature domain separation (future use).
        pub context: Vec<u8>,
        /// The attester's key, carried last and outside the signature preimage
        /// over the record and attester (`specs/account_id_commitment.md`
        /// section 6.2). Private to the alias module, whatever the API feature:
        /// it is read only through [`AliasAttestation::attester_key`], which
        /// binds it to `attester`.
        pub(super) attester_key: PublicKey,
    }
    /// Merkle bookkeeping snapshot for alias storage.
    #[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema)]
    pub struct AliasMerkleSnapshot {
        /// Root hash covering all alias records.
        pub root: HashOf<AliasRecord>,
        /// Leaf hashes required for incremental verification.
        pub frontier: Vec<HashOf<AliasRecord>>,
    }
    /// Audit/event stream entries produced by alias attesters.
    /// Payload describing an alias record alongside the attestation that produced it.
    #[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema)]
    pub struct AliasRecordedEvent {
        /// Alias record materialised in storage.
        pub record: AliasRecord,
        /// Attestation responsible for the update.
        pub attestation: AliasAttestation,
    }
    /// Payload describing alias revocation details.
    #[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema)]
    pub struct AliasRevokedEvent {
        /// Alias name.
        pub alias: iroha_model_base::name::Name,
        /// Authority performing the revoke operation.
        pub attester: AccountId,
    }
    #[derive(Debug, Clone, PartialEq, Eq, Decode, Encode, IntoSchema)]
    pub enum AliasEvent {
        /// Alias recorded or updated with attestation.
        Recorded(AliasRecordedEvent),
        /// Alias attestation revoked (attester action).
        Revoked(AliasRevokedEvent),
        /// Merkle frontier snapshot persisted for auditability.
        FrontierCheckpoint(AliasMerkleSnapshot),
    }
}
impl AliasRecord {
    /// Construct a new alias record.
    #[must_use]
    pub fn new(
        alias: iroha_model_base::name::Name,
        owner: crate::account::AccountId,
        target: AliasTarget,
        index: AliasIndex,
    ) -> Self {
        Self {
            alias,
            owner,
            target,
            index,
            attestation_hashes: Vec::new(),
        }
    }
    /// Register an attestation hash if it is not already tracked.
    pub fn push_attestation(&mut self, hash: HashOf<AliasAttestation>) {
        if !self.attestation_hashes.contains(&hash) {
            self.attestation_hashes.push(hash);
        }
    }
}
impl AliasAttestation {
    /// Construct a new attestation payload carrying the attester's key.
    /// Nothing is checked here: [`Self::attester_key`] binds the key and a
    /// verifier checks the signature, as for a decoded attestation.
    #[must_use]
    pub fn new(
        alias: iroha_model_base::name::Name,
        attester: crate::account::AccountId,
        signature: Signature,
        context: Vec<u8>,
        attester_key: PublicKey,
    ) -> Self {
        Self {
            alias,
            attester,
            signature,
            context,
            attester_key,
        }
    }
    /// The carried attester key, once it binds [`Self::attester`] as
    /// `AccountId::new(attester_key) == attester`
    /// (`specs/account_id_commitment.md` section 6.2). The class is checked
    /// first.
    ///
    /// After the alias and context checks a verifier maps the error to
    /// `AliasError::InvalidAttestation("attester key does not match the
    /// attester")` before it verifies the signature.
    ///
    /// # Errors
    ///
    /// [`SignerKeyError::NotSingleKey`] for a multisig or protocol attester,
    /// and [`SignerKeyError::KeyMismatch`] for a key that is not the
    /// attester's.
    pub fn attester_key(&self) -> Result<&PublicKey, SignerKeyError> {
        self.attester.bind_signer_key(&self.attester_key)
    }
}
/// Domain separation tag for alias frontier hashing.
pub const ALIAS_FRONTIER_HASH_DOMAIN: &[u8] = b"iroha:alias:frontier:v1|";
/// Deterministic digest for alias frontier checkpoints.
///
/// Combines the domain tag, exact genesis-derived network id, block height, root hash, and a
/// lexicographically sorted frontier list to keep the digest stable across
/// hardware and ordering differences.
#[must_use]
pub fn alias_frontier_digest(
    network_id: &crate::NetworkId,
    height: u64,
    snapshot: &AliasMerkleSnapshot,
) -> Hash {
    let mut frontier = snapshot
        .frontier
        .iter()
        .map(|h| {
            let mut arr = [0u8; Hash::LENGTH];
            arr.copy_from_slice(h.as_ref());
            arr
        })
        .collect::<Vec<_>>();
    frontier.sort_unstable();
    let mut buf = Vec::with_capacity(
        ALIAS_FRONTIER_HASH_DOMAIN.len()
            + Hash::LENGTH
            + std::mem::size_of::<u64>()
            + Hash::LENGTH
            + frontier.len() * Hash::LENGTH,
    );
    buf.extend_from_slice(ALIAS_FRONTIER_HASH_DOMAIN);
    buf.extend_from_slice(network_id.as_bytes());
    buf.extend_from_slice(&height.to_be_bytes());
    buf.extend_from_slice(snapshot.root.as_ref());
    for node in frontier {
        buf.extend_from_slice(&node);
    }
    Hash::new(buf)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountId;
    use iroha_crypto::KeyPair;
    use iroha_model_base::domain::DomainId;
    use iroha_model_base::name::Name;
    use std::str::FromStr;
    fn checked_random_keypair() -> KeyPair {
        KeyPair::try_random().expect("generate checked alias fixture keypair")
    }
    fn sample_account_id() -> AccountId {
        let key_pair = checked_random_keypair();
        let _domain = DomainId::try_new("wonderland", "universal").expect("valid domain");
        AccountId::new(key_pair.public_key().clone())
    }
    #[test]
    fn alias_record_attestation_tracking() {
        let alias = Name::from_str("demo").expect("valid alias");
        let owner = sample_account_id();
        let mut record = AliasRecord::new(
            alias.clone(),
            owner.clone(),
            AliasTarget::Account(owner.clone()),
            AliasIndex(0),
        );
        let attestation = AliasAttestation::new(
            alias.clone(),
            owner,
            {
                let sig_bytes = [0xAA_u8; 64];
                Signature::try_from_bytes(&sig_bytes)
                    .expect("alias attestation tracking fixture signature passes admission")
            },
            Vec::new(),
            checked_random_keypair().public_key().clone(),
        );
        let hash = HashOf::from_untyped_unchecked(iroha_crypto::Hash::new([0u8; 32]));
        record.push_attestation(hash);
        assert_eq!(record.attestation_hashes.len(), 1);
        // second insert should be ignored
        record.push_attestation(hash);
        assert_eq!(record.attestation_hashes.len(), 1);
        let event = AliasEvent::Recorded(AliasRecordedEvent {
            record: record.clone(),
            attestation,
        });
        match event {
            AliasEvent::Recorded(payload) => {
                assert_eq!(payload.record.index, AliasIndex(0));
            }
            _ => panic!("unexpected variant"),
        }
    }
    fn fixture_signature() -> Signature {
        Signature::try_from_bytes(&[0xAA_u8; 64])
            .expect("alias attestation fixture signature passes admission")
    }
    fn attestation_by(attester: AccountId, key: &KeyPair) -> AliasAttestation {
        AliasAttestation::new(
            Name::from_str("demo").expect("valid alias"),
            attester,
            fixture_signature(),
            b"context".to_vec(),
            key.public_key().clone(),
        )
    }
    #[test]
    fn alias_attestation_carries_the_attester_key_last() {
        #[derive(Encode)]
        struct ExpectedLayout {
            alias: Name,
            attester: AccountId,
            signature: Signature,
            context: Vec<u8>,
            attester_key: PublicKey,
        }
        let key_pair = checked_random_keypair();
        let attestation = attestation_by(AccountId::new(key_pair.public_key().clone()), &key_pair);
        let expected = ExpectedLayout {
            alias: attestation.alias.clone(),
            attester: attestation.attester.clone(),
            signature: attestation.signature.clone(),
            context: attestation.context.clone(),
            attester_key: key_pair.public_key().clone(),
        };
        assert_eq!(attestation.encode(), expected.encode());
    }
    #[test]
    fn alias_attestation_attester_key_binds_the_carried_key_to_the_attester() {
        let key_pair = checked_random_keypair();
        let mut attestation =
            attestation_by(AccountId::new(key_pair.public_key().clone()), &key_pair);
        assert_eq!(attestation.attester_key(), Ok(key_pair.public_key()));

        // The forgery: the attestation names one attester and carries another
        // key, which would verify a signature its holder made.
        let forger = checked_random_keypair();
        let forged = attestation_by(AccountId::new(key_pair.public_key().clone()), &forger);
        assert_eq!(forged.attester_key(), Err(SignerKeyError::KeyMismatch));

        let policy = crate::account::MultisigPolicy::new(
            2,
            vec![
                crate::account::MultisigMember::new(key_pair.public_key().clone(), 1)
                    .expect("member"),
                crate::account::MultisigMember::new(forger.public_key().clone(), 1)
                    .expect("member"),
            ],
        )
        .expect("policy");
        attestation.attester = AccountId::new_multisig(policy);
        assert_eq!(
            attestation.attester_key(),
            Err(SignerKeyError::NotSingleKey(
                crate::account::AccountClass::Multisig
            ))
        );
    }
    #[test]
    fn alias_attestation_decodes_what_it_encodes_and_requires_the_attester_key() {
        let key_pair = checked_random_keypair();
        let attestation = attestation_by(AccountId::new(key_pair.public_key().clone()), &key_pair);
        let bytes = attestation.encode();
        assert_eq!(
            <AliasAttestation as norito::codec::Decode>::decode(&mut bytes.as_slice())
                .expect("decode attestation"),
            attestation
        );
        // The key is the last field, so one prefix is exactly the attestation
        // without it.
        for cut in 0..bytes.len() {
            assert!(
                <AliasAttestation as norito::codec::Decode>::decode(&mut &bytes[..cut]).is_err(),
                "an attestation cut at byte {cut} decodes"
            );
        }
        // The attestation hash recorded in `AliasRecord` covers the key.
        let other = attestation_by(attestation.attester.clone(), &checked_random_keypair());
        assert_ne!(
            HashOf::new(&attestation),
            HashOf::new(&other),
            "attestations differing only in the carried key hash apart"
        );
    }
    #[test]
    fn frontier_digest_is_order_independent_and_height_scoped() {
        let alias = Name::from_str("demo").expect("valid alias");
        let owner = sample_account_id();
        let record = AliasRecord::new(
            alias.clone(),
            owner.clone(),
            AliasTarget::Account(owner),
            AliasIndex(7),
        );
        let root = HashOf::<AliasRecord>::new(&record);
        let f1 = HashOf::<AliasRecord>::from_untyped_unchecked(Hash::new(b"frontier-1"));
        let f2 = HashOf::<AliasRecord>::from_untyped_unchecked(Hash::new(b"frontier-2"));
        let network_id = crate::NetworkId::from_genesis_hash(
            HashOf::<crate::block::BlockHeader>::from_untyped_unchecked(Hash::new(
                b"alias-frontier-network",
            )),
        );
        let snap_ab = AliasMerkleSnapshot {
            root,
            frontier: vec![f1, f2],
        };
        let snap_ba = AliasMerkleSnapshot {
            root,
            frontier: vec![f2, f1],
        };
        let digest_ab = alias_frontier_digest(&network_id, 42, &snap_ab);
        let digest_ba = alias_frontier_digest(&network_id, 42, &snap_ba);
        assert_eq!(digest_ab, digest_ba);
        let digest_height_variation = alias_frontier_digest(&network_id, 43, &snap_ab);
        assert_ne!(digest_ab, digest_height_variation);
        let foreign_network = crate::NetworkId::from_genesis_hash(HashOf::<
            crate::block::BlockHeader,
        >::from_untyped_unchecked(
            Hash::new(b"foreign-alias-frontier-network"),
        ));
        let digest_network_variation = alias_frontier_digest(&foreign_network, 42, &snap_ab);
        assert_ne!(digest_ab, digest_network_variation);
    }
}
