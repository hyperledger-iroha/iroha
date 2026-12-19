//! The canonical pin-intent bundle and its immutable admitted allocation owner.
use super::{
    DaPinIntent, pin_intent_internal_hash, pin_intent_merkle_commitment, try_pin_intent_leaf_hash,
};
use crate::{DeriveJsonDeserialize, DeriveJsonSerialize};
use iroha_allocation::{AllocationBudget, AllocationCharge, ChargedBuffer, ChargedShared};
use iroha_crypto::{Hash, HashOf};
use iroha_schema::{Declaration, IntoSchema, MetaMap, Metadata, NamedFieldsMeta, TypeId};
use norito::{
    codec::{Decode, Encode},
    core as ncore, encode_canonical,
};
use std::{cmp::Ordering, fmt};

mod prepared;
pub use prepared::{DaPinIntentCustodyError, PreparedDaPinIntentBundle};

/// Ordered pin intents embedded in a signed block.
pub struct DaPinIntentBundle {
    storage: Storage,
}
enum Storage {
    Untrusted(CanonicalParts),
    Admitted(ChargedShared<Funded>),
}
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields, decode_fields)]
struct CanonicalParts {
    version: u16,
    intents: Vec<DaPinIntent>,
}
// Drop the complete value graph before any of its original allocation charges.
struct Funded {
    parts: CanonicalParts,
    entries_charge: AllocationCharge,
    owners: ChargedBuffer<prepared::IntentCustody>,
}
impl DaPinIntentBundle {
    /// First-release pin intent bundle version.
    pub const VERSION_V1: u16 = 1;
    /// Construct untrusted transport in canonical order.
    #[must_use]
    pub fn new(mut intents: Vec<DaPinIntent>) -> Self {
        intents.sort_by_cached_key(|intent| {
            (
                intent.lane_id.as_u32(),
                intent.epoch,
                intent.sequence,
                *intent.storage_ticket.as_bytes(),
                *intent.manifest_hash.as_bytes(),
                intent.alias.clone(),
                encode_canonical(&intent.authorization)
                    .expect("DA ingest authorization must have a canonical Norito encoding"),
                encode_canonical(&intent.pin_scope_authorization)
                    .expect("DA pin-scope authorization must have a canonical Norito encoding"),
            )
        });
        Self::from_untrusted_parts(Self::VERSION_V1, intents)
    }
    /// Preserve the received version and record order for independent protocol validation.
    #[must_use]
    pub fn from_untrusted_parts(version: u16, intents: Vec<DaPinIntent>) -> Self {
        Self {
            storage: Storage::Untrusted(CanonicalParts { version, intents }),
        }
    }
    fn parts(&self) -> &CanonicalParts {
        match &self.storage {
            Storage::Untrusted(parts) => parts,
            Storage::Admitted(owner) => &owner.parts,
        }
    }
    /// Advertised version.
    pub fn version(&self) -> u16 {
        self.parts().version
    }
    /// Borrow all original intent and authorization records in wire order.
    pub fn intents(&self) -> &[DaPinIntent] {
        &self.parts().intents
    }
    /// Consume transport for a new mutable semantic projection. An admitted graph stays immutable.
    pub fn into_untrusted_intents(self) -> Vec<DaPinIntent> {
        match self.storage {
            Storage::Untrusted(parts) => parts.intents,
            Storage::Admitted(owner) => owner.parts.intents.clone(),
        }
    }
    /// Whether all retained allocations belong to the given original pool.
    pub fn admitted_to(&self, pool: &AllocationBudget) -> bool {
        matches!(&self.storage, Storage::Admitted(owner) if owner.belongs_to(pool) &&
            owner.entries_charge.belongs_to(pool) && owner.owners.belongs_to(pool)
            && owner.owners.as_slice().iter().all(|child| child.belongs_to(pool)))
    }
    /// Whether two readers retain the very same admitted graph.
    pub fn ptr_eq(left: &Self, right: &Self) -> bool {
        matches!((&left.storage, &right.storage), (Storage::Admitted(a), Storage::Admitted(b)) if ChargedShared::ptr_eq(a,b))
    }
    /// Returns `true` if there are no pin intents in the bundle.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.intents().is_empty()
    }
    /// Canonical Merkle root over the bundled pin intents.
    ///
    /// Leaves and internal nodes use distinct, versioned hash domains. Odd leaves are promoted
    /// unchanged to the next layer instead of being duplicated.
    #[must_use]
    pub fn merkle_root(&self) -> Option<Hash> {
        self.try_merkle_root().expect("DA leaves must encode")
    }
    fn try_merkle_root(&self) -> Result<Option<Hash>, norito::Error> {
        crate::da::merkle::try_root(
            self.intents(),
            try_pin_intent_leaf_hash,
            pin_intent_internal_hash,
        )
    }
    /// Header commitment to the V1 tree shape, leaf count, and Merkle root.
    #[must_use]
    pub fn merkle_commitment(&self) -> Option<HashOf<Self>> {
        self.try_merkle_commitment().expect("DA leaves must encode")
    }
    /// Compute the same V1 header commitment as [`Self::merkle_commitment`].
    /// Empty bundles and counts outside the V1 range have no commitment.
    ///
    /// # Errors
    /// Returns the original encoding refusal of the first leaf that could not be hashed.
    pub fn try_merkle_commitment(&self) -> Result<Option<HashOf<Self>>, norito::Error> {
        let Ok(leaf_count) = u32::try_from(self.intents().len()) else {
            return Ok(None);
        };
        Ok(self
            .try_merkle_root()?
            .map(|root| pin_intent_merkle_commitment(self.version(), leaf_count, &root)))
    }
}
impl Clone for DaPinIntentBundle {
    fn clone(&self) -> Self {
        Self {
            storage: match &self.storage {
                Storage::Untrusted(parts) => Storage::Untrusted(parts.clone()),
                Storage::Admitted(parts) => Storage::Admitted(parts.clone()),
            },
        }
    }
}
impl fmt::Debug for DaPinIntentBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaPinIntentBundle")
            .field("version", &self.version())
            .field("intents", &self.intents())
            .finish()
    }
}
impl PartialEq for DaPinIntentBundle {
    fn eq(&self, other: &Self) -> bool {
        self.parts() == other.parts()
    }
}
impl Eq for DaPinIntentBundle {}
impl PartialOrd for DaPinIntentBundle {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for DaPinIntentBundle {
    fn cmp(&self, other: &Self) -> Ordering {
        self.parts().cmp(other.parts())
    }
}
impl ncore::SerializePayload for DaPinIntentBundle {
    fn serialize(&self, encoder: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        ncore::SerializePayload::serialize(self.parts(), encoder)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        ncore::SerializePayload::encoded_len_hint(self.parts())
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        ncore::SerializePayload::encoded_len_exact(self.parts())
    }
}
impl<'de> ncore::DeserializePayload<'de> for DaPinIntentBundle {
    fn deserialize(archived: &'de ncore::Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("canonical DA pin intent archive")
    }
    fn try_deserialize(archived: &'de ncore::Archived<Self>) -> Result<Self, ncore::Error> {
        let parts =
            <CanonicalParts as ncore::DeserializePayload>::try_deserialize(archived.cast())?;
        Ok(Self {
            storage: Storage::Untrusted(parts),
        })
    }
}
impl<D> ncore::DecodeRecordFields<D> for DaPinIntentBundle
where
    D: ncore::FieldDestination
        + ncore::DecodeField<0, u16>
        + ncore::DecodeField<1, Vec<DaPinIntent>>,
{
    type Values = (
        <D as ncore::DecodeField<0, u16>>::Value,
        <D as ncore::DecodeField<1, Vec<DaPinIntent>>>::Value,
    );
    fn decode_fields(
        bytes: &[u8],
        destination: &mut D,
    ) -> Result<(Self::Values, usize), ncore::DecodeIntoError<D::Error>> {
        <CanonicalParts as ncore::DecodeRecordFields<D>>::decode_fields(bytes, destination)
    }
}
impl norito::NoritoSchema for DaPinIntentBundle {
    fn nominal_name() -> String {
        Self::static_frame_name()
            .expect("fixed DA pin intent identity")
            .to_owned()
    }
    fn static_frame_name() -> Option<&'static str> {
        Some("iroha_data_model::da::pin_intent::DaPinIntentBundle")
    }
}
impl TypeId for DaPinIntentBundle {
    fn id() -> String {
        "DaPinIntentBundle".to_owned()
    }
}
impl IntoSchema for DaPinIntentBundle {
    fn type_name() -> String {
        "DaPinIntentBundle".to_owned()
    }
    fn update_schema_map(map: &mut MetaMap) {
        if !map.contains_key::<Self>() {
            map.insert::<Self>(Metadata::Struct(NamedFieldsMeta {
                declarations: vec![
                    Declaration {
                        name: "version".to_owned(),
                        ty: std::any::TypeId::of::<u16>(),
                    },
                    Declaration {
                        name: "intents".to_owned(),
                        ty: std::any::TypeId::of::<Vec<DaPinIntent>>(),
                    },
                ],
            }));
            u16::update_schema_map(map);
            Vec::<DaPinIntent>::update_schema_map(map);
        }
    }
}
impl norito::json::FastJsonWrite for DaPinIntentBundle {
    fn json_object_field_order() -> Option<&'static [&'static str]> {
        Some(&["version", "intents"])
    }
    fn write_json(&self, out: &mut String) {
        norito::json::FastJsonWrite::write_json(self.parts(), out)
    }
    fn write_json_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        norito::json::FastJsonWrite::write_json_to(self.parts(), out)
    }
}
impl norito::json::JsonDeserialize for DaPinIntentBundle {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        Ok(Self {
            storage: Storage::Untrusted(
                <CanonicalParts as norito::json::JsonDeserialize>::json_deserialize(parser)?,
            ),
        })
    }
    fn json_from_value(value: &norito::json::Value) -> Result<Self, norito::json::Error> {
        Ok(Self {
            storage: Storage::Untrusted(
                <CanonicalParts as norito::json::JsonDeserialize>::json_from_value(value)?,
            ),
        })
    }
}

impl<'a> ncore::DecodeFromSlice<'a> for DaPinIntentBundle {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), ncore::Error> {
        let prepared = ncore::prepare_decode_from_slice(
            bytes,
            ncore::archived_payload_size::<CanonicalParts>(),
            ncore::archived_payload_align::<CanonicalParts>(),
        )?;
        let logical_len = prepared.logical_len();
        ncore::with_payload_ctx(prepared.bytes(), || {
            let parts = <CanonicalParts as ncore::DeserializePayload>::try_deserialize(
                prepared.archived::<CanonicalParts>(),
            )?;
            Ok((
                Self {
                    storage: Storage::Untrusted(parts),
                },
                logical_len,
            ))
        })
    }
}
impl Default for DaPinIntentBundle {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}
