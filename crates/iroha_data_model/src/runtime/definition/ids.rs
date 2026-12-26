//! Lists of definition identities whose copies share storage.

use core::{
    cmp::Ordering,
    fmt,
    ops::{Deref, DerefMut},
};
use std::sync::Arc;

use iroha_schema::{Ident, IntoSchema, MetaMap, TypeId};
use norito::{
    DeserializePayload, NoritoSchema, SerializePayload,
    core::{self as ncore, DecodeFromSlice},
    json::{self, JsonDeserialize, JsonSerialize},
};

use super::DefinitionId;

/// The definition identities one descriptor list references.
///
/// Its Norito bytes, JSON and schema are those of `Vec<DefinitionId>`, so a descriptor's
/// [`DefinitionId`] does not depend on how its lists are stored. Clones share one allocation:
/// a release compiles thousands of implementations that reference the same few lists. Changing
/// a list first detaches it from its clones, so no change is visible through another descriptor.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct DefinitionIds(Arc<Vec<DefinitionId>>);

impl DefinitionIds {
    /// The vector decoder accounts for its elements. Charge the shared allocation separately,
    /// even for an empty list.
    fn from_decoded(ids: Vec<DefinitionId>) -> Result<Self, ncore::Error> {
        ncore::reserve_decode_arc_allocation::<Vec<DefinitionId>>()?;
        Ok(ids.into())
    }

    /// Whether both lists are stored in the same allocation. Equal lists need not share one.
    #[must_use]
    pub fn shares_storage_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// The identities as an owned vector, copied only while another list shares them.
    #[must_use]
    pub fn into_vec(self) -> Vec<DefinitionId> {
        Arc::unwrap_or_clone(self.0)
    }
}

impl fmt::Debug for DefinitionIds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl PartialOrd for DefinitionIds {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DefinitionIds {
    fn cmp(&self, other: &Self) -> Ordering {
        if self.shares_storage_with(other) {
            Ordering::Equal
        } else {
            self.0.cmp(&other.0)
        }
    }
}

impl PartialEq<Vec<DefinitionId>> for DefinitionIds {
    fn eq(&self, other: &Vec<DefinitionId>) -> bool {
        **self == *other
    }
}

impl Deref for DefinitionIds {
    type Target = Vec<DefinitionId>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for DefinitionIds {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

impl From<Vec<DefinitionId>> for DefinitionIds {
    fn from(ids: Vec<DefinitionId>) -> Self {
        Self(Arc::new(ids))
    }
}

impl FromIterator<DefinitionId> for DefinitionIds {
    fn from_iter<I: IntoIterator<Item = DefinitionId>>(ids: I) -> Self {
        Vec::from_iter(ids).into()
    }
}

impl IntoIterator for DefinitionIds {
    type Item = DefinitionId;
    type IntoIter = std::vec::IntoIter<DefinitionId>;

    fn into_iter(self) -> Self::IntoIter {
        self.into_vec().into_iter()
    }
}

impl<'a> IntoIterator for &'a DefinitionIds {
    type Item = &'a DefinitionId;
    type IntoIter = core::slice::Iter<'a, DefinitionId>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl NoritoSchema for DefinitionIds {
    fn nominal_name() -> String {
        Vec::<DefinitionId>::nominal_name()
    }
}

impl SerializePayload for DefinitionIds {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        Vec::serialize(self, writer)
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        Vec::encoded_len_hint(self)
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        Vec::encoded_len_exact(self)
    }
}

impl<'a> DecodeFromSlice<'a> for DefinitionIds {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), ncore::Error> {
        let (ids, used) = Vec::<DefinitionId>::decode_from_slice(bytes)?;
        Ok((Self::from_decoded(ids)?, used))
    }
}

impl<'a> DeserializePayload<'a> for DefinitionIds {
    fn deserialize(archived: &'a ncore::Archived<Self>) -> Self {
        Self::try_deserialize(archived).expect("DefinitionIds decode")
    }

    fn try_deserialize(archived: &'a ncore::Archived<Self>) -> Result<Self, ncore::Error> {
        Self::from_decoded(Vec::try_deserialize(archived.cast::<Vec<DefinitionId>>())?)
    }
}

impl json::FastJsonWrite for DefinitionIds {
    fn write_json(&self, out: &mut String) {
        self.as_slice().json_serialize(out);
    }

    fn write_json_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        self.as_slice().json_serialize_to(out)
    }
}

impl JsonDeserialize for DefinitionIds {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        Self::from_decoded(Vec::json_deserialize(parser)?)
            .map_err(json::Error::from_decode_resource)
    }

    fn json_from_value(value: &json::Value) -> Result<Self, json::Error> {
        Self::from_decoded(Vec::json_from_value(value)?).map_err(json::Error::from_decode_resource)
    }
}

impl TypeId for DefinitionIds {
    fn id() -> Ident {
        Vec::<DefinitionId>::id()
    }
}

impl IntoSchema for DefinitionIds {
    fn type_name() -> Ident {
        Vec::<DefinitionId>::type_name()
    }

    fn update_schema_map(map: &mut MetaMap) {
        map.register_transparent::<Self, Vec<DefinitionId>>();
    }
}

#[cfg(test)]
mod tests {
    use norito::codec::{Decode, Encode};

    use super::*;

    fn ids(tags: &[u8]) -> Vec<DefinitionId> {
        tags.iter().map(|tag| DefinitionId([*tag; 32])).collect()
    }

    #[test]
    fn encoding_is_that_of_a_vector_in_every_layout() {
        for flags in [
            0,
            ncore::header_flags::COMPACT_LEN,
            ncore::WireLayout::Dense.code(),
        ] {
            let _layout = ncore::DecodeFlagsGuard::enter(flags);
            for plain in [ids(&[]), ids(&[1]), ids(&[1, 2, 3])] {
                let list = DefinitionIds::from(plain.clone());
                let mut expected = Vec::new();
                ncore::serialize_to_buffer(&plain, &mut expected).unwrap();
                let mut bytes = Vec::new();
                ncore::serialize_to_buffer(&list, &mut bytes).unwrap();
                assert_eq!(bytes, expected, "flags {flags:#x}");
                assert_eq!(
                    SerializePayload::encoded_len_exact(&list),
                    SerializePayload::encoded_len_exact(&plain)
                );
                assert_eq!(
                    SerializePayload::encoded_len_hint(&list),
                    SerializePayload::encoded_len_hint(&plain)
                );
                let (decoded, used) =
                    <DefinitionIds as DecodeFromSlice>::decode_from_slice(&expected).unwrap();
                assert_eq!((decoded, used), (list, expected.len()));
            }
        }
    }

    #[test]
    fn decoded_lists_charge_the_shared_allocation_once() {
        let control = ncore::owned_arc_allocation_bytes::<Vec<DefinitionId>>().unwrap();
        let plain = Vec::<DefinitionId>::new();
        let mut payload = Vec::new();
        ncore::serialize_to_buffer(&plain, &mut payload).unwrap();
        let frame = norito::encode_canonical(&plain).unwrap();
        let value = json::to_value(&plain).unwrap();
        for (budget, admitted) in [(control - 1, false), (control, true)] {
            let limits = norito::DecodeLimits::new(1024, 1024, 1024, budget, 32);
            assert_eq!(
                norito::decode_canonical_with_limits::<DefinitionIds>(&frame, limits).is_ok(),
                admitted
            );
            assert_eq!(
                ncore::with_decode_limits(limits, || {
                    <DefinitionIds as DecodeFromSlice>::decode_from_slice(&payload)
                })
                .is_ok(),
                admitted
            );
            assert_eq!(
                ncore::with_decode_limits_scope(limits, || json::from_json::<DefinitionIds>("[]"))
                    .is_ok(),
                admitted
            );
            assert_eq!(
                ncore::with_decode_limits_scope(limits, || DefinitionIds::json_from_value(&value))
                    .is_ok(),
                admitted
            );
        }
    }

    #[test]
    fn canonical_bytes_are_a_count_and_one_frame_per_identity() {
        // The encoder gathers 60 identities per write.
        for count in [0_u8, 1, 59, 60, 61, 121] {
            let plain = ids(&(0..count).collect::<Vec<_>>());
            let mut expected = u64::from(count).to_le_bytes().to_vec();
            for id in &plain {
                expected.extend([33, 32]);
                expected.extend(id.0);
            }
            let mut bytes = Vec::new();
            ncore::serialize_to_buffer(&DefinitionIds::from(plain), &mut bytes).unwrap();
            assert_eq!(bytes, expected, "{count} identities");
        }
    }

    #[test]
    fn codec_round_trip_rejects_what_a_vector_rejects() {
        let plain = ids(&[4, 5]);
        let bytes = plain.encode();
        assert_eq!(DefinitionIds::from(plain).encode(), bytes);
        assert_eq!(
            DefinitionIds::decode(&mut &bytes[..]).unwrap(),
            ids(&[4, 5])
        );
        for end in 0..bytes.len() {
            assert_eq!(
                DefinitionIds::decode(&mut &bytes[..end]).is_ok(),
                Vec::<DefinitionId>::decode(&mut &bytes[..end]).is_ok(),
                "{end}"
            );
        }
    }

    #[test]
    fn json_is_that_of_a_vector() {
        let plain = ids(&[7, 8]);
        let list = DefinitionIds::from(plain.clone());
        let text = json::to_json(&plain).unwrap();
        assert_eq!(json::to_json(&list).unwrap(), text);
        assert_eq!(json::from_json::<DefinitionIds>(&text).unwrap(), list);
        let value = json::to_value(&list).unwrap();
        assert_eq!(value, json::to_value(&plain).unwrap());
        assert_eq!(DefinitionIds::json_from_value(&value).unwrap(), list);
        assert!(json::from_json::<DefinitionIds>("{}").is_err());
    }

    #[test]
    fn schema_names_a_vector_of_identities() {
        assert_eq!(DefinitionIds::id(), Vec::<DefinitionId>::id());
        assert_eq!(DefinitionIds::type_name(), Vec::<DefinitionId>::type_name());
        assert_eq!(
            <DefinitionIds as NoritoSchema>::nominal_name(),
            <Vec<DefinitionId> as NoritoSchema>::nominal_name()
        );
        let schema = DefinitionIds::schema();
        assert_eq!(
            schema.get::<DefinitionIds>(),
            schema.get::<Vec<DefinitionId>>()
        );
        assert!(schema.get::<DefinitionIds>().is_some());
    }

    #[test]
    fn a_change_detaches_the_list_from_its_clones() {
        let original = DefinitionIds::from(ids(&[1, 2]));
        let mut changed = original.clone();
        assert!(changed.shares_storage_with(&original));
        assert_eq!(changed.cmp(&original), Ordering::Equal);
        changed.push(DefinitionId([3; 32]));
        assert!(!changed.shares_storage_with(&original));
        assert_eq!(original, ids(&[1, 2]));
        assert_eq!(changed, ids(&[1, 2, 3]));
        assert_eq!(changed.partial_cmp(&original), Some(Ordering::Greater));
        assert_eq!(original.cmp(&changed), Ordering::Less);
        // Equal contents compare equal without sharing storage.
        let copy = DefinitionIds::from(ids(&[1, 2]));
        assert!(!copy.shares_storage_with(&original));
        assert_eq!(copy, original);
        assert_eq!(copy.cmp(&original), Ordering::Equal);
    }

    #[test]
    fn conversions_keep_order_and_repetition() {
        let plain = ids(&[2, 1, 1]);
        let list: DefinitionIds = plain.iter().copied().collect();
        assert_eq!((&list).into_iter().copied().collect::<Vec<_>>(), plain);
        assert_eq!(format!("{list:?}"), format!("{plain:?}"));
        let kept = list.clone();
        assert_eq!(list.clone().into_iter().collect::<Vec<_>>(), plain);
        assert_eq!(list.into_vec(), plain);
        assert_eq!(kept.into_vec(), plain);
        assert!(DefinitionIds::default().is_empty());
    }
}
