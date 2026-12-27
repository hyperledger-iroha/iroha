//! Structural schemas for named enum fields, represented as a single payload
//! per variant in the schema model. The codec keeps its original wire types.

use core::any::TypeId;
use iroha_schema::{EnumMeta, EnumVariant, IntoSchema, MetaMap, Metadata};

use super::{BundledToken, EntropyMode, ManifestError, SegmentError};

#[derive(IntoSchema)]
#[allow(dead_code)]
struct CapabilityEntropyFlagMismatchInfo {
    required_bundled: bool,
    found_bundled: bool,
}

#[derive(IntoSchema)]
#[allow(dead_code)]
struct CapabilityAccelerationFlagMismatchInfo {
    entropy_mode: EntropyMode,
    found_mask: u32,
    required_mask: u32,
}

#[derive(IntoSchema)]
#[allow(dead_code)]
struct BundledAcTokenSchema {
    run: u8,
    value: i16,
}

fn variants(entries: &[(&str, Option<TypeId>)]) -> Metadata {
    Metadata::Enum(EnumMeta {
        variants: entries
            .iter()
            .zip(0_u8..)
            .map(|(&(tag, ty), discriminant)| EnumVariant {
                tag: tag.to_owned(),
                discriminant,
                ty,
            })
            .collect(),
    })
}

impl IntoSchema for ManifestError {
    fn type_name() -> String {
        "ManifestError".to_owned()
    }

    fn update_schema_map(map: &mut MetaMap) {
        if map.contains_key::<Self>() {
            return;
        }
        map.insert::<Self>(variants(&[
            ("Segment", Some(TypeId::of::<SegmentError>())),
            ("SegmentNumberMismatch", None),
            ("ProfileMismatch", None),
            ("EntropyModeMismatch", None),
            ("EntropyTablesMismatch", None),
            ("EncryptionSuiteMismatch", None),
            ("ContentKeyIdMismatch", None),
            ("NonceSaltMismatch", None),
            ("ChunkRootMismatch", None),
            ("AudioSummaryMismatch", None),
            ("DescriptorCountMismatch", None),
            ("DescriptorMismatch", Some(TypeId::of::<u32>())),
            (
                "CapabilityEntropyFlagMismatch",
                Some(TypeId::of::<CapabilityEntropyFlagMismatchInfo>()),
            ),
            (
                "CapabilityAccelerationFlagMismatch",
                Some(TypeId::of::<CapabilityAccelerationFlagMismatchInfo>()),
            ),
        ]));
        SegmentError::update_schema_map(map);
        u32::update_schema_map(map);
        CapabilityEntropyFlagMismatchInfo::update_schema_map(map);
        CapabilityAccelerationFlagMismatchInfo::update_schema_map(map);
    }
}

impl IntoSchema for BundledToken {
    fn type_name() -> String {
        "BundledToken".to_owned()
    }

    fn update_schema_map(map: &mut MetaMap) {
        if map.contains_key::<Self>() {
            return;
        }
        map.insert::<Self>(variants(&[
            ("DcDiff", Some(TypeId::of::<i16>())),
            ("Ac", Some(TypeId::of::<BundledAcTokenSchema>())),
            ("EndOfBlock", None),
        ]));
        i16::update_schema_map(map);
        BundledAcTokenSchema::update_schema_map(map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::streaming::codec::{
        BaselineEncoderConfig, BundleAnsTables, BundleContextRemap, BundledTelemetry,
    };

    #[test]
    fn named_variant_payloads_keep_their_tags_and_field_types() {
        let mut map = ManifestError::schema();
        BundledToken::update_schema_map(&mut map);
        // Rebuilding either root in a shared schema must be idempotent.
        let count = map.iter().count();
        ManifestError::update_schema_map(&mut map);
        BundledToken::update_schema_map(&mut map);
        assert_eq!(map.iter().count(), count);

        let Some(Metadata::Enum(errors)) = map.get::<ManifestError>() else {
            panic!("expected a manifest error enum");
        };
        assert_eq!(errors.variants.len(), 14);
        let entropy = &errors.variants[12];
        assert_eq!(entropy.tag, "CapabilityEntropyFlagMismatch");
        assert_eq!(entropy.discriminant, 12);
        assert_eq!(
            entropy.ty,
            Some(TypeId::of::<CapabilityEntropyFlagMismatchInfo>())
        );
        assert_eq!(
            errors.variants[13].ty,
            Some(TypeId::of::<CapabilityAccelerationFlagMismatchInfo>())
        );

        let Some(Metadata::Enum(tokens)) = map.get::<BundledToken>() else {
            panic!("expected a bundled token enum");
        };
        assert_eq!(tokens.variants.len(), 3);
        let ac = &tokens.variants[1];
        assert_eq!(ac.tag, "Ac");
        assert_eq!(ac.discriminant, 1);
        assert_eq!(ac.ty, Some(TypeId::of::<BundledAcTokenSchema>()));
        let Some(Metadata::Struct(payload)) = map.get::<BundledAcTokenSchema>() else {
            panic!("expected the AC token payload");
        };
        assert_eq!(payload.declarations[0].name, "run");
        assert_eq!(payload.declarations[0].ty, TypeId::of::<u8>());
        assert_eq!(payload.declarations[1].name, "value");
        assert_eq!(payload.declarations[1].ty, TypeId::of::<i16>());
    }

    #[test]
    fn floating_point_schema_hashes_match_the_binding_vectors() {
        use crate::core::schema_hash_structural;

        let binary32 = [0x86, 0x7d, 0x77, 0xa6, 0x14, 0x14, 0x33, 0x66];
        let binary64 = [0x72, 0x24, 0xde, 0x01, 0x4c, 0xfd, 0x28, 0x7e];
        assert_eq!(
            schema_hash_structural::<f32>().as_slice(),
            binary32.repeat(2)
        );
        assert_eq!(
            schema_hash_structural::<f64>().as_slice(),
            binary64.repeat(2)
        );
    }

    #[test]
    fn encoder_schema_describes_table_identity_and_telemetry() {
        let mut map = BaselineEncoderConfig::schema();
        assert!(map.contains_key::<BundleContextRemap>());
        let Some(Metadata::Struct(fields)) = map.get::<BundleAnsTables>() else {
            panic!("expected the table identity");
        };
        let names: Vec<_> = fields
            .declarations
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(names, ["precision_bits", "checksum", "max_width"]);
        BundledTelemetry::update_schema_map(&mut map);
        assert_eq!(
            map.get::<f32>(),
            Some(&Metadata::Float(iroha_schema::FloatMode::Binary32))
        );
        crate::json::to_value(&map).expect("all referenced types must be present");
    }
}
