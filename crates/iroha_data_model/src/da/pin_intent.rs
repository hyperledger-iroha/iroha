//! Canonical DA pin intents, their authorization and membership proofs.
use crate::{DeriveJsonDeserialize, DeriveJsonSerialize};
use crate::{
    da::{
        commitment::{DaCommitmentLocation, MerklePathItem},
        ingest::{DaIngestAuthorizationV1, DaPinScopeAuthorizationV1},
        types::StorageTicketId,
    },
    sorafs::pin_registry::ManifestDigest,
};
use iroha_crypto::{Hash, HashOf};
use iroha_model_base::topology::LaneId;
use iroha_schema::IntoSchema;
use norito::{
    codec::{Decode, Encode},
    encode_canonical,
};
/// Maximum UTF-8 byte length admitted for a DA pin-intent alias.
pub const MAX_DA_PIN_INTENT_ALIAS_BYTES: usize = 256;

/// Pin intent emitted by the DA ingest pipeline to seed the `SoraFS` registry.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    Hash,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields, decode_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::da::pin_intent::DaPinIntent")]
pub struct DaPinIntent {
    /// Lane associated with the blob.
    pub lane_id: LaneId,
    /// Epoch the blob belongs to.
    pub epoch: u64,
    /// Monotonic sequence within the lane/epoch scope.
    pub sequence: u64,
    /// Storage ticket issued for this blob.
    pub storage_ticket: StorageTicketId,
    /// Canonical manifest digest (BLAKE3 over encoded `DaManifestV1`).
    pub manifest_hash: ManifestDigest,
    /// Optional alias to register in the `SoraFS` registry.
    #[norito(required)]
    pub alias: Option<String>,
    /// Consensus-verifiable account authorization and quota charge identity.
    ///
    /// This is a required V1 wire field. Pre-release owner-only pin intents do not
    /// decode and there is no unsigned sidecar representation.
    pub authorization: DaIngestAuthorizationV1,
    /// Producer signatures over the exact durable ticket, manifest, and alias scope.
    pub pin_scope_authorization: DaPinScopeAuthorizationV1,
}
impl DaPinIntent {
    /// Construct a fully authorised pin intent.
    #[must_use]
    pub fn new(
        authorization: DaIngestAuthorizationV1,
        pin_scope_authorization: DaPinScopeAuthorizationV1,
    ) -> Self {
        let scope = &pin_scope_authorization.scope;
        Self {
            lane_id: scope.lane_id,
            epoch: scope.epoch,
            sequence: scope.sequence,
            storage_ticket: scope.storage_ticket,
            manifest_hash: scope.manifest_hash,
            alias: scope.alias.clone(),
            authorization,
            pin_scope_authorization,
        }
    }
}
mod bundle;
pub use bundle::{DaPinIntentBundle, DaPinIntentCustodyError, PreparedDaPinIntentBundle};
/// Pin intent annotated with its position inside a block payload.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::da::pin_intent::DaPinIntentWithLocation")]
pub struct DaPinIntentWithLocation {
    /// Pin intent contents.
    pub intent: DaPinIntent,
    /// Block height and index of the intent within the bundled payload.
    pub location: DaCommitmentLocation,
}
/// Merkle membership proof for a DA pin intent inside a committed block bundle.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    Hash,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::da::pin_intent::DaPinIntentProof")]
pub struct DaPinIntentProof {
    /// Pin intent covered by the proof.
    pub intent: DaPinIntent,
    /// Position of the intent inside the block bundle.
    pub location: DaCommitmentLocation,
    /// Header commitment to the tree version, leaf count, and Merkle root.
    pub bundle_hash: HashOf<DaPinIntentBundle>,
    /// Total number of intents in the bundle.
    pub bundle_len: u32,
    /// Merkle root derived from the ordered intent list.
    pub root: Hash,
    /// Merkle path connecting the intent leaf to `root`.
    pub path: Vec<MerklePathItem>,
}
const DA_PIN_INTENT_MERKLE_LEAF_DOMAIN_V1: &[u8] = b"iroha:da:pin-intent-merkle:leaf:v1\0";
const DA_PIN_INTENT_MERKLE_INTERNAL_DOMAIN_V1: &[u8] = b"iroha:da:pin-intent-merkle:internal:v1\0";
const DA_PIN_INTENT_MERKLE_COMMITMENT_DOMAIN_V1: &[u8] =
    b"iroha:da:pin-intent-merkle:commitment:v1\0";
/// Hash a pin intent into its domain-separated Merkle leaf value.
#[must_use]
pub fn pin_intent_leaf_hash(intent: &DaPinIntent) -> Hash {
    try_pin_intent_leaf_hash(intent).expect("DaPinIntent Norito encoding must succeed")
}
fn try_pin_intent_leaf_hash(intent: &DaPinIntent) -> Result<Hash, norito::Error> {
    let encoded = encode_canonical(intent)?;
    Ok(Hash::new_from_chunks(&[
        DA_PIN_INTENT_MERKLE_LEAF_DOMAIN_V1,
        &encoded,
    ]))
}
/// Hash two child nodes into a domain-separated pin-intent Merkle node.
#[must_use]
pub fn pin_intent_internal_hash(left: &Hash, right: &Hash) -> Hash {
    Hash::new_from_chunks(&[
        DA_PIN_INTENT_MERKLE_INTERNAL_DOMAIN_V1,
        left.as_ref(),
        right.as_ref(),
    ])
}
/// Reconstruct the header commitment for a DA pin-intent Merkle tree.
#[must_use]
pub fn pin_intent_merkle_commitment(
    version: u16,
    leaf_count: u32,
    root: &Hash,
) -> HashOf<DaPinIntentBundle> {
    HashOf::from_untyped_unchecked(Hash::new_from_chunks(&[
        DA_PIN_INTENT_MERKLE_COMMITMENT_DOMAIN_V1,
        &version.to_le_bytes(),
        &leaf_count.to_le_bytes(),
        root.as_ref(),
    ]))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        NetworkId,
        account::AccountId,
        block::BlockHeader,
        da::{
            ingest::{
                DaIngestAuthorizationV1, DaIngestSignatureV1, DaPinScopeAuthorizationV1,
                DaPinScopeV1,
            },
            types::{BlobDigest, StorageTicketId},
        },
        sorafs::pin_registry::ManifestDigest,
    };
    use iroha_crypto::{Algorithm, HashOf, KeyPair, Signature};
    use iroha_model_base::topology::LaneId;
    fn test_key_pair() -> KeyPair {
        KeyPair::try_from_seed(vec![0xD9; 32], Algorithm::Ed25519)
            .expect("valid deterministic pin-intent key")
    }
    fn test_authorization(lane: LaneId, epoch: u64, sequence: u64) -> DaIngestAuthorizationV1 {
        let key_pair = test_key_pair();
        let mut authorization = DaIngestAuthorizationV1 {
            network_id: NetworkId::from_genesis_hash(
                HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xDA; 32])),
            ),
            owner: AccountId::new(key_pair.public_key().clone()),
            lane_id: lane,
            epoch,
            sequence,
            payload_hash: BlobDigest::new([0xDB; 32]),
            payload_bytes: 1,
            request_content_hash: Hash::prehashed([0xDC; 32]),
            signatures: Vec::new(),
        };
        authorization.signatures.push(DaIngestSignatureV1 {
            signer: key_pair.public_key().clone(),
            signature: Signature::try_new(key_pair.private_key(), &authorization.signing_digest())
                .expect("sign deterministic pin-intent authorization"),
        });
        authorization
    }
    pub(super) fn test_intent(
        lane: LaneId,
        epoch: u64,
        sequence: u64,
        storage_ticket: StorageTicketId,
        manifest_hash: ManifestDigest,
        alias: Option<String>,
    ) -> DaPinIntent {
        let authorization = test_authorization(lane, epoch, sequence);
        let scope = DaPinScopeV1::new(&authorization, storage_ticket, manifest_hash, alias);
        let scope_authorization =
            DaPinScopeAuthorizationV1::try_sign(scope, &BlobDigest::default(), &test_key_pair())
                .expect("sign deterministic pin scope");
        DaPinIntent::new(authorization, scope_authorization)
    }

    #[test]

    fn pin_intent_json_requires_explicit_alias_and_rejects_unknown_fields() {
        let intent = test_intent(
            LaneId::new(1),
            1,
            1,
            StorageTicketId::new([1; 32]),
            ManifestDigest::new([2; 32]),
            None,
        );
        let mut missing = norito::json::to_value(&intent).expect("serialize DA pin intent");
        missing
            .as_object_mut()
            .expect("DA pin intent JSON object")
            .remove("alias");
        assert!(
            norito::json::from_value::<DaPinIntent>(missing).is_err(),
            "the first-release pin intent must require its nullable alias slot"
        );

        let mut unknown = norito::json::to_value(&intent).expect("serialize DA pin intent");
        unknown
            .as_object_mut()
            .expect("DA pin intent JSON object")
            .insert("pre_release_field".to_owned(), norito::json::Value::Null);
        assert!(
            norito::json::from_value::<DaPinIntent>(unknown).is_err(),
            "the first-release pin intent must reject unknown fields"
        );

        let bundle = DaPinIntentBundle::new(vec![intent]);
        let mut unknown_bundle =
            norito::json::to_value(&bundle).expect("serialize DA pin-intent bundle");
        unknown_bundle
            .as_object_mut()
            .expect("DA pin-intent bundle JSON object")
            .insert("pre_release_field".to_owned(), norito::json::Value::Null);
        assert!(
            norito::json::from_value::<DaPinIntentBundle>(unknown_bundle).is_err(),
            "the first-release pin-intent bundle must reject unknown fields"
        );
    }

    #[test]
    fn bundle_sorts_intents_deterministically() {
        let first = test_intent(
            LaneId::new(2),
            2,
            1,
            StorageTicketId::new([2; 32]),
            ManifestDigest::new([2; 32]),
            Some("z-alias".to_owned()),
        );
        let second = test_intent(
            LaneId::new(1),
            2,
            3,
            StorageTicketId::new([1; 32]),
            ManifestDigest::new([1; 32]),
            Some("a-alias".to_owned()),
        );
        let third = test_intent(
            LaneId::new(1),
            1,
            9,
            StorageTicketId::new([3; 32]),
            ManifestDigest::new([3; 32]),
            None,
        );
        let bundle = DaPinIntentBundle::new(vec![first.clone(), second.clone(), third.clone()]);
        let ordered: Vec<(u32, u64, u64, StorageTicketId)> = bundle
            .intents()
            .iter()
            .map(|intent| {
                (
                    intent.lane_id.as_u32(),
                    intent.epoch,
                    intent.sequence,
                    intent.storage_ticket,
                )
            })
            .collect();
        assert_eq!(
            ordered,
            vec![
                (
                    third.lane_id.as_u32(),
                    third.epoch,
                    third.sequence,
                    third.storage_ticket
                ),
                (
                    second.lane_id.as_u32(),
                    second.epoch,
                    second.sequence,
                    second.storage_ticket
                ),
                (
                    first.lane_id.as_u32(),
                    first.epoch,
                    first.sequence,
                    first.storage_ticket
                )
            ]
        );
    }
    #[test]
    fn pin_intent_merkle_domains_are_disjoint() {
        let intent = test_intent(
            LaneId::new(1),
            1,
            1,
            StorageTicketId::new([1; 32]),
            ManifestDigest::new([2; 32]),
            None,
        );
        let encoded = encode_canonical(&intent).expect("encode pin intent");
        let leaf = pin_intent_leaf_hash(&intent);
        let bundle = DaPinIntentBundle::new(vec![intent.clone()]);
        assert_eq!(bundle.merkle_root(), Some(leaf));
        assert_eq!(
            bundle.try_merkle_commitment().unwrap(),
            Some(pin_intent_merkle_commitment(bundle.version(), 1, &leaf))
        );
        assert_eq!(
            leaf,
            Hash::new([DA_PIN_INTENT_MERKLE_LEAF_DOMAIN_V1, &encoded].concat())
        );
        assert_ne!(leaf, Hash::new(&encoded));
        for flags in [0, norito::core::header_flags::COMPACT_LEN] {
            let _layout = norito::core::DecodeFlagsGuard::enter(flags);
            assert_eq!(leaf, pin_intent_leaf_hash(&intent));
        }
        let left = Hash::new(b"left");
        let right = Hash::new(b"right");
        let mut untagged = Vec::with_capacity(Hash::LENGTH * 2);
        untagged.extend_from_slice(left.as_ref());
        untagged.extend_from_slice(right.as_ref());
        assert_eq!(
            pin_intent_internal_hash(&left, &right),
            Hash::new([DA_PIN_INTENT_MERKLE_INTERNAL_DOMAIN_V1, &untagged].concat())
        );
        assert_ne!(pin_intent_internal_hash(&left, &right), Hash::new(untagged));
    }
    #[test]
    fn pin_intent_merkle_commitment_binds_version_leaf_count_and_root() {
        let root = Hash::new(b"root");
        let baseline = pin_intent_merkle_commitment(DaPinIntentBundle::VERSION_V1, 3, &root);
        assert_eq!(
            baseline,
            HashOf::from_untyped_unchecked(Hash::new(
                [
                    DA_PIN_INTENT_MERKLE_COMMITMENT_DOMAIN_V1,
                    &DaPinIntentBundle::VERSION_V1.to_le_bytes(),
                    &3_u32.to_le_bytes(),
                    root.as_ref()
                ]
                .concat()
            ))
        );
        assert_ne!(
            baseline,
            pin_intent_merkle_commitment(DaPinIntentBundle::VERSION_V1 + 1, 3, &root)
        );
        assert_ne!(
            baseline,
            pin_intent_merkle_commitment(DaPinIntentBundle::VERSION_V1, 4, &root)
        );
        assert_ne!(
            baseline,
            pin_intent_merkle_commitment(
                DaPinIntentBundle::VERSION_V1,
                3,
                &Hash::new(b"other-root"),
            )
        );
        assert!(DaPinIntentBundle::default().merkle_commitment().is_none());
    }
}

#[cfg(test)]
mod captured_pin_intent_schema_tests;
