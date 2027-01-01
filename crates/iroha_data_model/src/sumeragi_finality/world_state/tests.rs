//! Portable complete-snapshot checks over genuine certificates and synthetic World data.
use super::*;
use crate::sumeragi_finality::test_fixtures::NativeFinalityFixture;
use crate::{asset::AssetDefinitionId, nexus::AxtAssetIncarnationV1};

fn snapshot() -> (
    WorldStateSnapshotV1,
    AssetDefinitionId,
    AxtAssetIncarnationV1,
    u64,
) {
    let asset: AssetDefinitionId = "839FV3NJC8NfgWQvghXU2hEFQm9a".parse().unwrap();
    let incarnation =
        AxtAssetIncarnationV1::try_from_bytes(*Hash::new(b"synthetic asset registration").as_ref())
            .unwrap();
    let watermark = 7_u64;
    let snapshot = WorldStateSnapshotV1 {
        schema_hash: Hash::new(b"synthetic complete registry schema"),
        entries: vec![
            WorldStateSnapshotEntryV1 {
                field_id: "world.axt_asset_incarnations".into(),
                kind: WorldStateElementKindV1::Table,
                key_hash: Some(world_state_value_hash_v1(&asset).unwrap()),
                value_hash: world_state_value_hash_v1(&incarnation).unwrap(),
            },
            WorldStateSnapshotEntryV1 {
                field_id: "world.soracloud_sequence_watermark".into(),
                kind: WorldStateElementKindV1::Cell,
                key_hash: None,
                value_hash: world_state_value_hash_v1(&watermark).unwrap(),
            },
        ],
    };
    (snapshot, asset, incarnation, watermark)
}

fn certify(snapshot: &WorldStateSnapshotV1) -> VerifiedSumeragiBlock {
    let mut native = NativeFinalityFixture::new();
    let block = native.block_with_submitted_work(native.next_header());
    let proof = native.certify_with_world_root(block, snapshot.root().unwrap());
    native.verifier().verify_retained_decision(&proof).unwrap()
}

// These data-only fixtures exercise the production canonical decoder and its two
// independent bounds. They do not confer ledger finality or release qualification.
fn boundary_cells(count: usize, field_width: usize) -> WorldStateSnapshotV1 {
    assert!(count < 1_000_000);
    assert!((21..=192).contains(&field_width));
    let (template, _, _, _) = snapshot();
    let value_hash = template.entries[0].value_hash;
    WorldStateSnapshotV1 {
        schema_hash: template.schema_hash,
        entries: (0..count)
            .map(|index| {
                // Equal-width numeric identities retain strict ordering even when
                // later byte-boundary controls append legal underscore bytes.
                let mut field_id = format!("world.boundary_{index:06}");
                field_id.extend(std::iter::repeat_n('_', field_width - field_id.len()));
                WorldStateSnapshotEntryV1 {
                    field_id,
                    kind: WorldStateElementKindV1::Cell,
                    key_hash: None,
                    value_hash,
                }
            })
            .collect(),
    }
}

#[test]
fn world_original_accepts_262144_entries_and_refuses_262145_below_the_byte_limit() {
    assert_eq!(MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1, 262_144);
    let mut original = boundary_cells(262_144, 21);
    let wire = norito::encode_canonical(&original).unwrap();
    assert!(wire.len() < MAX_WORLD_STATE_SNAPSHOT_BYTES_V1);
    let decoded = WorldStateSnapshotV1::decode_bounded_canonical(&wire).unwrap();
    assert_eq!(decoded, original);
    drop(decoded);
    drop(wire);

    let mut extra = original.entries.last().unwrap().clone();
    extra.field_id = "world.boundary_262144".into();
    original.entries.push(extra);
    let wire = norito::encode_canonical(&original).unwrap();
    // Prove that neither malformed framing nor the byte cap caused this refusal.
    assert!(wire.len() < MAX_WORLD_STATE_SNAPSHOT_BYTES_V1);
    let structural: WorldStateSnapshotV1 = norito::decode_canonical(&wire).unwrap();
    assert_eq!(structural, original);
    drop(structural);
    let error = WorldStateSnapshotV1::decode_bounded_canonical(&wire).unwrap_err();
    let FinalityReadError::Invalid(error) = error else {
        panic!("a completed over-count read must be an invalid snapshot");
    };
    assert_eq!(
        error.to_string(),
        "current finality: World snapshot entries or schema exceed their bound"
    );
}

#[test]
fn world_original_accepts_exactly_32_mib_and_refuses_one_extra_canonical_byte() {
    assert_eq!(MAX_WORLD_STATE_SNAPSHOT_BYTES_V1, 32 * 1024 * 1024);
    let maximum = MAX_WORLD_STATE_SNAPSHOT_BYTES_V1;
    // Measure with the real native encoder. Do not duplicate the frame layout or
    // append junk: both the boundary and over-boundary inputs must be canonical.
    // At this width, legal underscore growth stays within the same compact-length
    // ranges; the final emitted frame length is asserted independently below.
    let one = norito::canonical_frame_len(&boundary_cells(1, 128)).unwrap();
    let two = norito::canonical_frame_len(&boundary_cells(2, 128)).unwrap();
    let per_entry = two.checked_sub(one).unwrap();
    assert!(per_entry > 0);
    let count = (maximum - one) / per_entry + 1;
    assert!(count < MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1);
    let mut original = boundary_cells(count, 128);
    // Outer native length prefixes can grow with the sequence. Keep their size
    // under the native encoder's ownership instead of predicting those bytes.
    let mut length = norito::canonical_frame_len(&original).unwrap();
    while length > maximum {
        assert!(original.entries.pop().is_some());
        length = norito::canonical_frame_len(&original).unwrap();
    }
    let mut remaining = maximum - length;
    for entry in original.entries.iter_mut().rev() {
        let added = remaining.min(192 - entry.field_id.len());
        entry.field_id.extend(std::iter::repeat_n('_', added));
        remaining -= added;
        if remaining == 0 {
            break;
        }
    }
    assert_eq!(
        remaining, 0,
        "legal field identities must span the byte boundary"
    );
    let wire = norito::encode_canonical(&original).unwrap();
    assert_eq!(wire.len(), maximum, "native canonical layout changed");
    let decoded = WorldStateSnapshotV1::decode_bounded_canonical(&wire).unwrap();
    assert_eq!(decoded, original);
    drop(decoded);
    drop(wire);

    // Add one legal byte to an unfilled identity; its fixed numeric prefix keeps
    // the entries unique and ordered. Entry count stays strictly below its cap.
    original
        .entries
        .iter_mut()
        .find(|entry| entry.field_id.len() < 192)
        .expect("an unfilled legal identity")
        .field_id
        .push('_');
    let wire = norito::encode_canonical(&original).unwrap();
    assert_eq!(wire.len(), maximum + 1);
    let structural: WorldStateSnapshotV1 = norito::decode_canonical(&wire).unwrap();
    assert_eq!(structural, original);
    structural.root().unwrap();
    drop(structural);
    let error = WorldStateSnapshotV1::decode_bounded_canonical(&wire).unwrap_err();
    let FinalityReadError::Invalid(error) = error else {
        panic!("an over-byte-bound original must be refused before decoding");
    };
    assert_eq!(
        error.to_string(),
        "current finality: World snapshot original exceeds its byte bound"
    );
}

#[test]
fn world_original_decoder_refusal_keeps_its_origin_after_scope_retirement() {
    let (snapshot, _, _, _) = snapshot();
    let original = norito::encode_canonical(&snapshot).unwrap();
    let limits =
        |allocation| norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, allocation, 64);
    let (decoded, usage) = norito::core::with_decode_limits_measured(limits(usize::MAX), || {
        WorldStateSnapshotV1::decode_bounded_canonical(&original)
    });
    assert_eq!(decoded.unwrap(), snapshot);
    assert!(usage.total_allocated_bytes() > 0);
    for allocation in [0, usage.total_allocated_bytes() - 1] {
        let error = norito::with_decode_limits_scope(limits(allocation), || {
            WorldStateSnapshotV1::decode_bounded_canonical(&original).unwrap_err()
        });
        let FinalityReadError::DecodeResource(cause) = error else {
            panic!("unfinished original read must remain a resource refusal");
        };
        assert_eq!(
            cause.kind(),
            norito::core::DecodeAttemptErrorKind::EnclosingLimit
        );
        let fields = cause.error().decode_resource_error().unwrap();
        norito::with_decode_limits_scope(limits(allocation), || {
            assert_eq!(
                cause.kind(),
                norito::core::DecodeAttemptErrorKind::EnclosingLimit
            );
            assert_eq!(cause.error().decode_resource_error(), Some(fields));
        });
        assert_eq!(
            WorldStateSnapshotV1::decode_bounded_canonical(&original).unwrap(),
            snapshot
        );
    }
    let mut invalid = snapshot.clone();
    invalid.entries.push(invalid.entries[0].clone());
    assert!(matches!(
        WorldStateSnapshotV1::decode_bounded_canonical(
            &norito::encode_canonical(&invalid).unwrap()
        ),
        Err(FinalityReadError::Invalid(_))
    ));
    let mut trailing = original;
    trailing.push(0);
    assert!(matches!(
        WorldStateSnapshotV1::decode_bounded_canonical(&trailing),
        Err(FinalityReadError::Invalid(_))
    ));
}

#[test]
fn canonical_trigger_owner_identities_roundtrip_and_bind_exact_hash_preimages() {
    let (mut snapshot, _, _, _) = snapshot();
    let trigger: crate::trigger::TriggerId = "snapshot_trigger".parse().unwrap();
    let value = vec![1_u8, 2, 3];
    let fields = [
        "triggers.by_call",
        "triggers.contracts",
        "triggers.data",
        "triggers.pipeline",
        "triggers.time",
    ];
    for (index, field) in fields.into_iter().enumerate() {
        let kind = WorldStateElementKindV1::Table;
        let path = world_state_path_hash_v1(field, kind).unwrap();
        assert_eq!(
            path,
            Hash::new_from_chunks(&[
                PATH,
                &[kind.tag()],
                &(field.len() as u64).to_le_bytes(),
                field.as_bytes(),
            ]),
            "the trigger registry identity is hashed exactly as declared"
        );
        snapshot.entries.insert(
            index,
            WorldStateSnapshotEntryV1 {
                field_id: field.into(),
                kind,
                key_hash: Some(world_state_value_hash_v1(&trigger).unwrap()),
                value_hash: world_state_value_hash_v1(&value).unwrap(),
            },
        );
    }
    let wire = norito::encode_canonical(&snapshot).unwrap();
    let decoded = WorldStateSnapshotV1::decode_bounded_canonical(&wire).unwrap();
    assert_eq!(decoded, snapshot);
    assert_eq!(
        norito::json::from_json::<WorldStateSnapshotV1>(&norito::json::to_json(&snapshot).unwrap())
            .unwrap(),
        snapshot
    );
    let verified = snapshot.authenticate(&certify(&snapshot)).unwrap();
    for field in fields {
        verified
            .verify_table_value(field, &trigger, &value)
            .unwrap();
    }
    let mut changed = snapshot;
    changed.entries.remove(0);
    assert!(changed.authenticate(&certify(&decoded)).is_err());
}

#[test]
fn world_path_hash_rejects_foreign_namespaces_and_empty_identity_components() {
    for field in [
        "state.world",
        "runtime.lanes",
        "data",
        "world.",
        "triggers.",
        "world..accounts",
        "triggers..data",
        "world.accounts.",
        "triggers.data.",
        "triggers.data/row",
    ] {
        assert!(
            world_state_path_hash_v1(field, WorldStateElementKindV1::Table).is_err(),
            "invalid registry identity {field}"
        );
    }
    for namespace in ["world", "triggers"] {
        let excessive = format!("{namespace}.{}", "a".repeat(192));
        assert!(world_state_path_hash_v1(&excessive, WorldStateElementKindV1::Table).is_err());
    }
}

#[test]
fn complete_snapshot_binds_real_typed_asset_and_registry_preimages_to_certified_root() {
    let (snapshot, asset, incarnation, watermark) = snapshot();
    let tip = certify(&snapshot);
    let verified = snapshot.authenticate(&tip).unwrap();
    assert_eq!(verified.height(), tip.height());
    assert_eq!(verified.context_id(), tip.context_id());
    assert_eq!(tip.execution().world_state_root, verified.world_root());
    assert_eq!(verified.schema_hash(), snapshot.schema_hash);
    assert_eq!(verified.block_time_ms(), tip.header().creation_time_ms);
    verified
        .verify_table_value("world.axt_asset_incarnations", &asset, &incarnation)
        .unwrap();
    verified
        .verify_cell_value("world.soracloud_sequence_watermark", &watermark)
        .unwrap();
    let other =
        AxtAssetIncarnationV1::try_from_bytes(*Hash::new(b"reregistered asset").as_ref()).unwrap();
    assert!(
        verified
            .verify_table_value("world.axt_asset_incarnations", &asset, &other)
            .is_err()
    );
    assert!(
        verified
            .verify_cell_value("world.axt_asset_incarnations", &incarnation)
            .is_err()
    );
}

#[test]
fn omitted_added_or_changed_complete_elements_cannot_match_a_certified_root() {
    let (snapshot, _, _, _) = snapshot();
    let tip = certify(&snapshot);
    for mutation in 0..4 {
        let mut altered = snapshot.clone();
        match mutation {
            0 => {
                altered.entries.pop();
            }
            1 => altered.entries[0].value_hash = Hash::new(b"changed incarnation"),
            2 => altered.schema_hash = Hash::new(b"other registry schema"),
            _ => altered.entries[0].key_hash = Some(Hash::new(b"other canonical key")),
        }
        assert!(altered.authenticate(&tip).is_err());
    }
}

#[test]
fn duplicate_cell_table_key_and_incompatible_field_kind_are_refused() {
    let (snapshot, _, _, _) = snapshot();
    for index in 0..2 {
        let mut duplicate = snapshot.clone();
        duplicate
            .entries
            .insert(index, duplicate.entries[index].clone());
        assert!(duplicate.root().is_err());
    }
    let mut incompatible = snapshot.clone();
    incompatible.entries[0].kind = WorldStateElementKindV1::Cell;
    assert!(incompatible.root().is_err());
    let mut reordered = snapshot;
    reordered.entries.reverse();
    assert!(reordered.root().is_err());
}

#[test]
fn sorted_table_rows_cannot_hide_a_later_cell_of_the_same_field() {
    let (snapshot, _, _, _) = snapshot();
    let mut table = snapshot.entries[0].clone();
    let mut entries = vec![table.clone()];
    table.key_hash = Some(Hash::new(b"another canonical table key"));
    entries.push(table);
    entries.sort_by_key(|entry| (entry.field_id.clone(), entry.kind, entry.key_hash));
    let mut multiple = WorldStateSnapshotV1 {
        schema_hash: snapshot.schema_hash,
        entries,
    };
    assert!(multiple.root().is_ok());
    let mut cell = snapshot.entries[1].clone();
    cell.field_id = multiple.entries[0].field_id.clone();
    multiple.entries.push(cell);
    assert!(multiple.root().is_err());
}

#[test]
fn exact_native_trigger_children_keep_their_existing_path_hash_namespace() {
    let (mut snapshot, _, _, _) = snapshot();
    for field in [
        "triggers.data",
        "triggers.pipeline",
        "triggers.time",
        "triggers.by_call",
        "triggers.contracts",
    ] {
        let len = field.len() as u64;
        let original_path = Hash::new_from_chunks(&[
            b"iroha:world-state:path:v1\0",
            &[0],
            &len.to_le_bytes(),
            field.as_bytes(),
        ]);
        assert_eq!(
            world_state_path_hash_v1(field, WorldStateElementKindV1::Table).unwrap(),
            original_path
        );
        assert_ne!(
            original_path,
            world_state_path_hash_v1(&format!("world.{field}"), WorldStateElementKindV1::Table)
                .unwrap()
        );
        snapshot.entries.push(WorldStateSnapshotEntryV1 {
            field_id: field.into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(world_state_value_hash_v1(&field).unwrap()),
            value_hash: world_state_value_hash_v1(&vec![1_u8, 2, 3]).unwrap(),
        });
    }
    snapshot
        .entries
        .sort_by_key(|entry| (entry.field_id.clone(), entry.kind, entry.key_hash));
    let verified = snapshot.authenticate(&certify(&snapshot)).unwrap();
    verified
        .verify_table_value("triggers.data", &"triggers.data", &vec![1_u8, 2, 3])
        .unwrap();
    for invalid in [
        "triggers.",
        "triggers.ids",
        "triggers.active",
        "triggers.data.extra",
        "other.data",
    ] {
        assert!(world_state_path_hash_v1(invalid, WorldStateElementKindV1::Table).is_err());
    }
}

#[test]
fn canonical_original_rejects_trailing_bytes_and_unknown_residual_lanes() {
    let (snapshot, _, _, _) = snapshot();
    let original = norito::encode_canonical(&snapshot).unwrap();
    assert_eq!(
        WorldStateSnapshotV1::decode_bounded_canonical(&original).unwrap(),
        snapshot
    );
    let mut trailing = original;
    trailing.push(0);
    assert!(WorldStateSnapshotV1::decode_bounded_canonical(&trailing).is_err());
    let mut json = norito::json::to_json(&snapshot).unwrap();
    json.insert_str(1, "\"residual_lanes\":[],");
    assert!(norito::json::from_json::<WorldStateSnapshotV1>(&json).is_err());
}

#[test]
fn ordinary_write_root_and_uncertified_genesis_do_not_authenticate_current_world() {
    let (snapshot, _, _, _) = snapshot();
    let native = NativeFinalityFixture::new();
    let verifier = native.verifier();
    let genesis = verifier
        .verify_retained_decision(native.genesis_proof())
        .unwrap();
    assert!(snapshot.authenticate(&genesis).is_err());
    let ordinary = verifier.verify_retained_decision(native.latest()).unwrap();
    assert!(snapshot.authenticate(&ordinary).is_err());
}

#[test]
fn typed_asset_absence_requires_complete_certified_snapshot_and_exact_native_key() {
    let (mut snapshot, asset, _, _) = snapshot();
    snapshot.entries.insert(
        0,
        WorldStateSnapshotEntryV1 {
            field_id: "world.asset_definitions".into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(world_state_value_hash_v1(&asset).unwrap()),
            value_hash: Hash::new(b"synthetic definition semantic value"),
        },
    );
    let tip = certify(&snapshot);
    let verified = snapshot.authenticate(&tip).unwrap();
    verified
        .verify_asset_definition_key_present(&asset)
        .unwrap();
    assert_eq!(
        verified.verify_asset_definition_absent(&asset),
        Err(fail(
            "Certified World snapshot contains the asset definition"
        ))
    );
    let other = crate::asset::AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::parse_fully_qualified("synthetic.is2").unwrap(),
        "OTHER".parse().unwrap(),
    );
    assert_ne!(asset, other);
    verified.verify_asset_definition_absent(&other).unwrap();
    assert_eq!(
        verified.verify_asset_definition_key_present(&other),
        Err(fail("Certified canonical native table omits the exact key"))
    );
    let mut omitted = snapshot.clone();
    omitted.entries.remove(0);
    // Omitting the selected row must fail certification before absence is available.
    assert!(omitted.authenticate(&tip).is_err());
    // A separately certified complete native cut may have no definitions.
    let empty_tip = certify(&omitted);
    omitted
        .authenticate(&empty_tip)
        .unwrap()
        .verify_asset_definition_absent(&asset)
        .unwrap();
}

#[test]
fn asset_absence_rejects_incompatible_field_kind_even_in_certified_synthetic_data() {
    let (mut snapshot, asset, _, _) = snapshot();
    snapshot.entries.insert(
        0,
        WorldStateSnapshotEntryV1 {
            field_id: "world.asset_definitions".into(),
            kind: WorldStateElementKindV1::Cell,
            key_hash: None,
            value_hash: Hash::new(b"synthetic incompatible field"),
        },
    );
    let tip = certify(&snapshot);
    let verified = snapshot.authenticate(&tip).unwrap();
    let field = "world.asset_definitions";
    let wrong_kind = Err(fail("Selected canonical native field is not a table"));
    assert_eq!(
        verified.verify_asset_definition_absent(&asset),
        Err(fail("Asset definition field is not a native table"))
    );
    assert_eq!(
        verified.verify_asset_definition_key_present(&asset),
        wrong_kind
    );
    assert_eq!(
        verified.verify_native_table_key_absent(field, &asset),
        wrong_kind
    );
    assert_eq!(
        verified.verify_native_table_keys_complete::<u32>(field, &[]),
        wrong_kind
    );
    assert_eq!(
        verified.verify_table_keys_within::<u32>(field, &[]),
        wrong_kind
    );
    // Caller input errors still take priority over the certified field kind.
    assert_eq!(
        verified.verify_native_table_keys_complete(field, &[1_u32, 1]),
        Err(fail("Native table key originals repeat a canonical key"))
    );
    assert_eq!(
        verified.verify_table_keys_within(field, &[1_u32, 1]),
        Err(fail("Native table candidate domain repeats a key"))
    );
}

#[test]
fn verified_table_lookups_respect_field_boundaries_and_hash_order() {
    let fields: [(&str, &[u32]); 3] = [
        ("world.a", &[4]),
        ("world.aa", &[3, 1, 2]),
        ("world.b", &[2, 4]),
    ];
    let mut snapshot = WorldStateSnapshotV1 {
        schema_hash: Hash::new(b"synthetic ordered tables"),
        entries: Vec::new(),
    };
    for (field, keys) in fields {
        for key in keys {
            snapshot.entries.push(WorldStateSnapshotEntryV1 {
                field_id: field.into(),
                kind: WorldStateElementKindV1::Table,
                key_hash: Some(world_state_value_hash_v1(key).unwrap()),
                value_hash: Hash::new(b"synthetic value"),
            });
        }
    }
    snapshot
        .entries
        .sort_by(|a, b| (&a.field_id, a.key_hash).cmp(&(&b.field_id, b.key_hash)));
    let verified = snapshot.authenticate(&certify(&snapshot)).unwrap();
    for (field, keys) in fields {
        for key in 1..=4 {
            assert_eq!(
                verified
                    .verify_native_table_key_present(field, &key)
                    .is_ok(),
                keys.contains(&key)
            );
            assert_eq!(
                verified.verify_native_table_key_absent(field, &key).is_ok(),
                !keys.contains(&key)
            );
        }
        verified
            .verify_native_table_keys_complete(field, keys)
            .unwrap();
        verified
            .verify_table_keys_within(field, &[4_u32, 3, 2, 1])
            .unwrap();
    }
    for field in ["world.A", "world.ab", "world.z"] {
        verified
            .verify_native_table_key_absent(field, &2_u32)
            .unwrap();
        assert!(
            verified
                .verify_native_table_key_present(field, &2_u32)
                .is_err()
        );
        verified
            .verify_native_table_keys_complete::<u32>(field, &[])
            .unwrap();
        verified
            .verify_table_keys_within::<u32>(field, &[])
            .unwrap();
    }
    // A different key with the same cardinality must fail both checks.
    assert!(
        verified
            .verify_native_table_keys_complete("world.aa", &[1_u32, 2, 4])
            .is_err()
    );
    assert!(
        verified
            .verify_table_keys_within("world.aa", &[1_u32, 2, 4])
            .is_err()
    );
}

#[test]
fn fixed_native_asset_alias_and_state_path_key_sets_authenticate_completeness() {
    use crate::{
        account::{AccountId, rekey::AccountAlias},
        asset::AssetId,
    };
    use iroha_model_base::state_path::StatePath;
    let key = iroha_crypto::KeyPair::from_seed(vec![17; 32], iroha_crypto::Algorithm::Ed25519);
    let account = AccountId::new(key.public_key().clone());
    let (mut snapshot, definition, ..) = snapshot();
    let asset = AssetId::new(definition.clone(), account);
    let path: StatePath = "sns/records/2/synthetic".parse().unwrap();
    let account_alias = AccountAlias {
        label: "synthetic".parse().unwrap(),
        domain: None,
        dataspace: iroha_model_base::topology::DataSpaceId::new(77),
    };
    for (field, key) in [
        (
            "world.account_aliases",
            world_state_value_hash_v1(&account_alias).unwrap(),
        ),
        ("world.assets", world_state_value_hash_v1(&asset).unwrap()),
        (
            "world.asset_definition_alias_bindings",
            world_state_value_hash_v1(&definition).unwrap(),
        ),
        (
            "world.smart_contract_state",
            world_state_value_hash_v1(&path).unwrap(),
        ),
    ] {
        snapshot.entries.push(WorldStateSnapshotEntryV1 {
            field_id: field.into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(key),
            value_hash: world_state_value_hash_v1(&vec![1_u8, 2, 3]).unwrap(),
        });
    }
    snapshot
        .entries
        .sort_by_key(|entry| (entry.field_id.clone(), entry.kind, entry.key_hash));
    let verified = snapshot.authenticate(&certify(&snapshot)).unwrap();
    verified
        .verify_asset_keys_complete(std::slice::from_ref(&asset))
        .unwrap();
    verified
        .verify_asset_definition_alias_binding_keys_complete(std::slice::from_ref(&definition))
        .unwrap();
    verified
        .verify_smart_contract_state_keys_complete(std::slice::from_ref(&path))
        .unwrap();
    verified
        .verify_account_alias_keys_complete(std::slice::from_ref(&account_alias))
        .unwrap();
    assert!(verified.verify_account_alias_keys_complete(&[]).is_err());
    assert!(
        verified
            .verify_account_alias_keys_complete(&[account_alias.clone(), account_alias])
            .is_err()
    );
    assert!(verified.verify_asset_keys_complete(&[]).is_err());
    assert!(
        verified
            .verify_asset_keys_complete(&[asset.clone(), asset.clone()])
            .is_err()
    );
    assert!(verified.verify_asset_absent(&asset).is_err());
    assert!(
        verified
            .verify_asset_definition_alias_binding_keys_complete(&[])
            .is_err()
    );
    assert!(
        verified
            .verify_smart_contract_state_keys_complete(&[])
            .is_err()
    );
    let extra: StatePath = "sns/records/2/extra".parse().unwrap();
    assert!(
        verified
            .verify_smart_contract_state_keys_complete(&[path, extra])
            .is_err()
    );
    let mut empty = snapshot.clone();
    empty
        .entries
        .retain(|entry| entry.field_id != "world.assets");
    let empty_verified = empty.authenticate(&certify(&empty)).unwrap();
    empty_verified.verify_asset_keys_complete(&[]).unwrap();
    empty_verified.verify_asset_absent(&asset).unwrap();
    assert!(
        empty.authenticate(&certify(&snapshot)).is_err(),
        "deleting a row cannot retain the original root"
    );
}

#[test]
fn every_fixed_fee_table_absence_and_complete_keys_bind_exact_native_key_types() {
    use crate::{account::AccountId, nexus::*};
    let key = iroha_crypto::KeyPair::from_seed(vec![18; 32], iroha_crypto::Algorithm::Ed25519);
    let account = AccountId::new(key.public_key().clone());
    let (mut snapshot, asset, ..) = snapshot();
    let program = FeeSponsorProgramId::new(account.clone(), "synthetic".parse().unwrap());
    let revision = FeeSponsorProgramRevisionKey::new(program.clone(), 1);
    let enrollment = FeeSponsorEnrollmentKey {
        program_id: program.clone(),
        beneficiary: account,
    };
    let vault = FeeSponsorVaultKey {
        program_id: program.clone(),
        asset_definition_id: asset.clone(),
    };
    let counter = FeeSponsorBudgetCounterKey {
        program_id: program.clone(),
        asset_definition_id: asset,
        window: FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow { height: 3 }),
    };
    for (field, key) in [
        (
            "world.fee_sponsor_programs",
            world_state_value_hash_v1(&program).unwrap(),
        ),
        (
            "world.fee_sponsor_program_revisions",
            world_state_value_hash_v1(&revision).unwrap(),
        ),
        (
            "world.fee_sponsor_enrollments",
            world_state_value_hash_v1(&enrollment).unwrap(),
        ),
        (
            "world.fee_sponsor_vaults",
            world_state_value_hash_v1(&vault).unwrap(),
        ),
        (
            "world.fee_sponsor_budget_counters",
            world_state_value_hash_v1(&counter).unwrap(),
        ),
    ] {
        snapshot.entries.push(WorldStateSnapshotEntryV1 {
            field_id: field.into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(key),
            value_hash: Hash::new(b"synthetic typed-key test value"),
        });
    }
    snapshot
        .entries
        .sort_by_key(|entry| (entry.field_id.clone(), entry.kind, entry.key_hash));
    let verified = snapshot.authenticate(&certify(&snapshot)).unwrap();
    verified
        .verify_fee_sponsor_program_keys_complete(std::slice::from_ref(&program))
        .unwrap();
    verified
        .verify_fee_sponsor_program_revision_keys_complete(std::slice::from_ref(&revision))
        .unwrap();
    verified
        .verify_fee_sponsor_enrollment_keys_complete(std::slice::from_ref(&enrollment))
        .unwrap();
    verified
        .verify_fee_sponsor_vault_keys_complete(std::slice::from_ref(&vault))
        .unwrap();
    verified
        .verify_fee_sponsor_budget_counter_keys_complete(std::slice::from_ref(&counter))
        .unwrap();
    assert!(
        verified
            .verify_fee_sponsor_program_absent(&program)
            .is_err()
    );
    assert!(
        verified
            .verify_fee_sponsor_program_revision_absent(&revision)
            .is_err()
    );
    assert!(
        verified
            .verify_fee_sponsor_enrollment_absent(&enrollment)
            .is_err()
    );
    assert!(verified.verify_fee_sponsor_vault_absent(&vault).is_err());
    assert!(
        verified
            .verify_fee_sponsor_budget_counter_absent(&counter)
            .is_err()
    );
    assert!(
        verified
            .verify_fee_sponsor_budget_counter_keys_complete(&[])
            .is_err()
    );
    let mut empty = snapshot;
    empty
        .entries
        .retain(|entry| !entry.field_id.starts_with("world.fee_sponsor_"));
    let verified = empty.authenticate(&certify(&empty)).unwrap();
    verified
        .verify_fee_sponsor_program_absent(&program)
        .unwrap();
    verified
        .verify_fee_sponsor_program_revision_absent(&revision)
        .unwrap();
    verified
        .verify_fee_sponsor_enrollment_absent(&enrollment)
        .unwrap();
    verified.verify_fee_sponsor_vault_absent(&vault).unwrap();
    verified
        .verify_fee_sponsor_budget_counter_absent(&counter)
        .unwrap();
    verified
        .verify_fee_sponsor_program_keys_complete(&[])
        .unwrap();
    verified
        .verify_fee_sponsor_program_revision_keys_complete(&[])
        .unwrap();
    verified
        .verify_fee_sponsor_enrollment_keys_complete(&[])
        .unwrap();
    verified
        .verify_fee_sponsor_vault_keys_complete(&[])
        .unwrap();
    verified
        .verify_fee_sponsor_budget_counter_keys_complete(&[])
        .unwrap();
}

#[test]
fn exact_asset_definition_binding_absence_requires_complete_certified_native_cut() {
    let (mut present, definition, ..) = snapshot();
    present.entries.push(WorldStateSnapshotEntryV1 {
        field_id: "world.asset_definition_alias_bindings".into(),
        kind: WorldStateElementKindV1::Table,
        key_hash: Some(world_state_value_hash_v1(&definition).unwrap()),
        // Explicit synthetic value; exact key presence is the predicate under test.
        value_hash: world_state_value_hash_v1(&vec![1_u8, 2, 3]).unwrap(),
    });
    present
        .entries
        .sort_by_key(|entry| (entry.field_id.clone(), entry.kind, entry.key_hash));
    let present_tip = certify(&present);
    let present_wire = norito::encode_canonical(&present).unwrap();
    let decoded = WorldStateSnapshotV1::decode_bounded_canonical(&present_wire).unwrap();
    let verified = decoded.authenticate(&present_tip).unwrap();
    assert!(
        verified
            .verify_asset_definition_alias_binding_absent(&definition)
            .is_err()
    );
    let mut absent = decoded.clone();
    absent
        .entries
        .retain(|entry| entry.field_id != "world.asset_definition_alias_bindings");
    assert!(
        absent.authenticate(&present_tip).is_err(),
        "omission cannot retain the genuine original certificate"
    );
    let verified_absent = absent.authenticate(&certify(&absent)).unwrap();
    verified_absent
        .verify_asset_definition_alias_binding_absent(&definition)
        .unwrap();
    let mut incompatible = absent;
    incompatible.entries.push(WorldStateSnapshotEntryV1 {
        field_id: "world.asset_definition_alias_bindings".into(),
        kind: WorldStateElementKindV1::Cell,
        key_hash: None,
        value_hash: world_state_value_hash_v1(&vec![4_u8, 5, 6]).unwrap(),
    });
    incompatible
        .entries
        .sort_by_key(|entry| (entry.field_id.clone(), entry.kind, entry.key_hash));
    let wrong_kind = incompatible.authenticate(&certify(&incompatible)).unwrap();
    assert!(
        wrong_kind
            .verify_asset_definition_alias_binding_absent(&definition)
            .is_err()
    );
}

#[test]
fn certified_direct_home_requires_exact_row_current_incarnation_and_domainless_definition() {
    use crate::{
        Registrable,
        account::AccountId,
        asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionDirectHomeV1},
    };
    use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
    use iroha_primitives::numeric::NumericSpec;
    let (_, asset, incarnation, _) = snapshot();
    let key = iroha_crypto::KeyPair::from_seed(vec![27; 32], iroha_crypto::Algorithm::Ed25519);
    let owner = AccountId::new(key.public_key().clone());
    let home = DataSpaceId::new(7);
    let row = AssetDefinitionDirectHomeV1 {
        incarnation,
        dataspace_id: home,
    };
    let other =
        AxtAssetIncarnationV1::try_from_bytes(*Hash::new(b"another actual registration").as_ref())
            .unwrap();
    for policy in [
        AssetBalancePolicy::Global,
        AssetBalancePolicy::DataspaceRestricted,
    ] {
        let definition = AssetDefinition::new(
            asset.clone(),
            String::from("Test"),
            NumericSpec::fractional(2),
            policy,
            None,
        )
        .build(&owner);
        let make_world = |definition: &AssetDefinition,
                          stored_row: Option<&AssetDefinitionDirectHomeV1>,
                          registered_incarnation: AxtAssetIncarnationV1| {
            let mut entries = vec![
                WorldStateSnapshotEntryV1 {
                    field_id: "world.asset_definitions".into(),
                    kind: WorldStateElementKindV1::Table,
                    key_hash: Some(world_state_value_hash_v1(&asset).unwrap()),
                    value_hash: world_state_value_hash_v1(definition).unwrap(),
                },
                WorldStateSnapshotEntryV1 {
                    field_id: "world.axt_asset_incarnations".into(),
                    kind: WorldStateElementKindV1::Table,
                    key_hash: Some(world_state_value_hash_v1(&asset).unwrap()),
                    value_hash: world_state_value_hash_v1(&registered_incarnation).unwrap(),
                },
            ];
            if let Some(stored_row) = stored_row {
                entries.push(WorldStateSnapshotEntryV1 {
                    field_id: "world.asset_definition_direct_homes".into(),
                    kind: WorldStateElementKindV1::Table,
                    key_hash: Some(world_state_value_hash_v1(&asset).unwrap()),
                    value_hash: world_state_value_hash_v1(stored_row).unwrap(),
                });
            }
            let mut snapshot = WorldStateSnapshotV1 {
                schema_hash: Hash::new(b"synthetic complete direct home schema"),
                entries,
            };
            snapshot.entries.sort_by(|a, b| {
                (&a.field_id, a.kind, a.key_hash).cmp(&(&b.field_id, b.kind, b.key_hash))
            });
            snapshot.authenticate(&certify(&snapshot)).unwrap()
        };
        let world = make_world(&definition, Some(&row), incarnation);
        world
            .verify_asset_definition_direct_home(&definition, &row, home)
            .unwrap();
        // The native definition query projects aliases from the separate binding table.
        // Direct-home verification authenticates the stored definition, not that alias.
        let mut queried_definition = definition.clone();
        queried_definition.alias = Some("test#issuer".parse().unwrap());
        assert!(
            world
                .verify_table_value("world.asset_definitions", &asset, &queried_definition)
                .is_err()
        );
        world
            .verify_asset_definition_direct_home(&queried_definition, &row, home)
            .unwrap();
        // Canonical asset fields still have to match exactly, even with a projected alias.
        queried_definition.name = String::from("tampered");
        assert!(
            world
                .verify_asset_definition_direct_home(&queried_definition, &row, home)
                .is_err()
        );
        // Inline aliases are not a supported canonical stored layout.
        queried_definition.name = definition.name.clone();
        assert!(
            make_world(&queried_definition, Some(&row), incarnation)
                .verify_asset_definition_direct_home(&queried_definition, &row, home)
                .is_err()
        );
        // Wrong expected dataspace, including the reserved universal dataspace.
        assert!(
            world
                .verify_asset_definition_direct_home(&definition, &row, DataSpaceId::new(8))
                .is_err()
        );
        let universal = AssetDefinitionDirectHomeV1 {
            dataspace_id: DataSpaceId::UNIVERSAL,
            ..row
        };
        assert!(
            world
                .verify_asset_definition_direct_home(
                    &definition,
                    &universal,
                    DataSpaceId::UNIVERSAL
                )
                .is_err()
        );
        // A tampered row (other dataspace) differs from the certified row value.
        let moved = AssetDefinitionDirectHomeV1 {
            dataspace_id: DataSpaceId::new(8),
            ..row
        };
        assert!(
            world
                .verify_asset_definition_direct_home(&definition, &moved, DataSpaceId::new(8))
                .is_err()
        );
        // Foreign incarnation: the row and the live incarnation disagree.
        assert!(
            make_world(&definition, Some(&row), other)
                .verify_asset_definition_direct_home(&definition, &row, home)
                .is_err()
        );
        let foreign = AssetDefinitionDirectHomeV1 {
            incarnation: other,
            ..row
        };
        assert!(
            world
                .verify_asset_definition_direct_home(&definition, &foreign, home)
                .is_err()
        );
        // Missing row.
        assert!(
            make_world(&definition, None, incarnation)
                .verify_asset_definition_direct_home(&definition, &row, home)
                .is_err()
        );
        // A domain-owned definition never has a direct home.
        let mut domain_owned = definition.clone();
        domain_owned.owning_domain = Some(DomainId::try_new("issuer", "public").unwrap());
        assert!(
            make_world(&domain_owned, Some(&row), incarnation)
                .verify_asset_definition_direct_home(&domain_owned, &row, home)
                .is_err()
        );
    }
}

#[test]
fn certified_table_key_domain_refuses_omitted_newer_or_foreign_keys() {
    use crate::bridge::SccpNetworkV1;
    let (mut snapshot, _, _, _) = snapshot();
    let field = "world.sccp_light_client_profiles";
    let eth = SccpNetworkV1::EthereumMainnet;
    let key = (eth, 3_u32);
    snapshot.entries.push(WorldStateSnapshotEntryV1 {
        field_id: field.into(),
        kind: WorldStateElementKindV1::Table,
        key_hash: Some(world_state_value_hash_v1(&key).unwrap()),
        value_hash: world_state_value_hash_v1(&7_u64).unwrap(),
    });
    snapshot.entries.sort_by(|left, right| {
        left.field_id
            .cmp(&right.field_id)
            .then(left.key_hash.cmp(&right.key_hash))
    });
    let tip = certify(&snapshot);
    let verified = snapshot.authenticate(&tip).unwrap();
    verified
        .verify_table_keys_within(field, &[(eth, 2_u32), key])
        .unwrap();
    assert!(
        verified
            .verify_table_keys_within(field, &[(eth, 2_u32)])
            .is_err()
    );
    assert!(
        verified
            .verify_table_keys_within(field, &[(SccpNetworkV1::BscMainnet, 3_u32)])
            .is_err()
    );
    assert!(
        verified
            .verify_table_keys_within(field, &[key, key])
            .is_err()
    );
    assert!(
        verified
            .verify_table_keys_within::<u32>("world.soracloud_sequence_watermark", &[])
            .is_err()
    );
    let mut omitted = snapshot.clone();
    omitted.entries.retain(|entry| entry.field_id != field);
    assert!(omitted.authenticate(&tip).is_err());
    let empty_tip = certify(&omitted);
    omitted
        .authenticate(&empty_tip)
        .unwrap()
        .verify_table_keys_within::<u32>(field, &[])
        .unwrap();
}

#[test]
fn typed_direct_home_absence_requires_exact_native_key_at_complete_certified_cut() {
    use crate::asset::AssetDefinitionDirectHomeV1;
    use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
    let (mut snapshot, asset, incarnation, _) = snapshot();
    let row = AssetDefinitionDirectHomeV1 {
        incarnation,
        dataspace_id: DataSpaceId::new(7),
    };
    snapshot.entries.insert(
        0,
        WorldStateSnapshotEntryV1 {
            field_id: "world.asset_definition_direct_homes".into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(world_state_value_hash_v1(&asset).unwrap()),
            value_hash: world_state_value_hash_v1(&row).unwrap(),
        },
    );
    let tip = certify(&snapshot);
    let world = snapshot.authenticate(&tip).unwrap();
    assert!(
        world
            .verify_asset_definition_direct_home_absent(&asset)
            .is_err()
    );
    let other = AssetDefinitionId::derive_from_components(
        DomainId::parse_fully_qualified("other.universal").unwrap(),
        "other".parse().unwrap(),
    );
    assert_ne!(asset, other);
    world
        .verify_asset_definition_direct_home_absent(&other)
        .unwrap();
    let mut omitted = snapshot.clone();
    omitted.entries.remove(0);
    // Dropping the conflicting row cannot reuse the old certificate.
    assert!(omitted.authenticate(&tip).is_err());
    // A genuinely empty table at a newly certified cut proves absence.
    omitted
        .authenticate(&certify(&omitted))
        .unwrap()
        .verify_asset_definition_direct_home_absent(&asset)
        .unwrap();
}

#[test]
fn sccp_optional_accounting_authenticates_absence_only_for_the_exact_revision() {
    use crate::{bridge::SccpNetworkV1, sccp::risk::risk_key};
    let (mut snapshot, _, _, _) = snapshot();
    let network = SccpNetworkV1::EthereumMainnet;
    let other = SccpNetworkV1::BscMainnet;
    for (field, key) in [
        (
            "world.sccp_pending_refund_amount",
            world_state_value_hash_v1(&(network, 3_u32)).unwrap(),
        ),
        (
            "world.sccp_risk",
            world_state_value_hash_v1(&risk_key(network, 3)).unwrap(),
        ),
    ] {
        snapshot.entries.push(WorldStateSnapshotEntryV1 {
            field_id: field.into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(key),
            value_hash: Hash::new(b"synthetic accounting row"),
        });
    }
    snapshot.entries.sort_by(|x, y| x.field_id.cmp(&y.field_id));
    let tip = certify(&snapshot);
    let world = snapshot.authenticate(&tip).unwrap();
    assert!(world.verify_sccp_risk_absent(network, 3).is_err());
    assert!(
        world
            .verify_sccp_pending_refunds_absent(network, 3)
            .is_err()
    );
    for (chain, revision) in [(network, 4), (other, 3)] {
        world.verify_sccp_risk_absent(chain, revision).unwrap();
        world
            .verify_sccp_pending_refunds_absent(chain, revision)
            .unwrap();
    }
    snapshot
        .entries
        .retain(|e| !e.field_id.starts_with("world.sccp_"));
    assert!(snapshot.authenticate(&tip).is_err());
}

#[test]
fn typed_direct_home_absence_rejects_incompatible_certified_field_kind() {
    let (mut snapshot, asset, _, _) = snapshot();
    snapshot.entries.insert(
        0,
        WorldStateSnapshotEntryV1 {
            field_id: "world.asset_definition_direct_homes".into(),
            kind: WorldStateElementKindV1::Cell,
            key_hash: None,
            value_hash: Hash::new(b"synthetic incompatible direct-home field"),
        },
    );
    assert!(
        snapshot
            .authenticate(&certify(&snapshot))
            .unwrap()
            .verify_asset_definition_direct_home_absent(&asset)
            .is_err()
    );
}

#[test]
fn ironwood_schema_policy_selects_only_qualified_candidates_and_does_not_replace_finality() {
    let (old, asset, incarnation, _) = snapshot();
    let mut new = old.clone();
    new.schema_hash = Hash::new(b"synthetic successor registry schema");
    let qualified = [old.schema_hash, new.schema_hash];
    for snapshot in [&old, &new] {
        let chosen = qualified
            .as_slice()
            .select_schema(snapshot.schema_hash)
            .unwrap();
        assert_eq!(chosen, snapshot.schema_hash);
        snapshot
            .authenticate(&certify(snapshot))
            .unwrap()
            .verify_table_value("world.axt_asset_incarnations", &asset, &incarnation)
            .unwrap();
    }
    assert!(old.schema_hash.select_schema(new.schema_hash).is_err());
    let foreign = Hash::new(b"unqualified registry schema");
    assert!(qualified.as_slice().select_schema(foreign).is_err());
    assert!(new.authenticate(&certify(&old)).is_err());
    assert!(old.authenticate(&certify(&new)).is_err());
    let mut tampered = new.clone();
    tampered.schema_hash = old.schema_hash;
    assert!(tampered.authenticate(&certify(&new)).is_err());
}

#[test]
fn native_schema_policy_expands_only_qualified_installation_anchors() {
    let family = super::native_world_schema_family_v1();
    assert_eq!(family.len(), 27);
    assert!(family.windows(2).all(|pair| pair[0] < pair[1]));
    for anchor in &family {
        assert_eq!(super::native_world_schemas_for_anchor_v1(*anchor), family);
    }
    let foreign = iroha_crypto::Hash::new(b"foreign-exact-schema");
    assert_eq!(
        super::native_world_schemas_for_anchor_v1(foreign),
        vec![foreign]
    );
}

#[test]
fn every_qualified_native_schema_still_requires_its_exact_certified_root_and_typed_value() {
    let family = super::native_world_schema_family_v1();
    let (original, asset, incarnation, _) = snapshot();
    for schema in &family {
        let mut proof = original.clone();
        proof.schema_hash = *schema;
        let block = certify(&proof);
        family.as_slice().select_schema(proof.schema_hash).unwrap();
        proof
            .authenticate(&block)
            .unwrap()
            .verify_table_value("world.axt_asset_incarnations", &asset, &incarnation)
            .unwrap();
        for other in family.iter().filter(|other| *other != schema) {
            let mut relabeled = proof.clone();
            relabeled.schema_hash = *other;
            assert!(relabeled.authenticate(&block).is_err());
        }
        let mut foreign = proof.clone();
        foreign.schema_hash = Hash::new(b"foreign-complete-schema");
        assert!(
            family
                .as_slice()
                .select_schema(foreign.schema_hash)
                .is_err()
        );
        assert!(foreign.authenticate(&block).is_err());
    }
}

#[test]
fn prepared_ranges_preserve_exact_roots_across_shifts_changes_and_invalid_boundaries() {
    let original = boundary_cells(ROOT_REFERENCE_RANGE * 3 + 7, 24);
    let prepared = WorldStateRootReferenceV1::new(original.clone()).unwrap();
    let tip = certify(&original);
    assert_eq!(
        prepared.authenticate(&original, &tip).unwrap().world_root(),
        original.root().unwrap()
    );
    for size in [0, 1, ROOT_REFERENCE_RANGE, original.entries.len()] {
        let mut current = original.clone();
        current.entries.truncate(size);
        assert_eq!(
            prepared.root_for(&current).unwrap(),
            current.root().unwrap()
        );
    }
    let mut changed = original.clone();
    changed.entries[ROOT_REFERENCE_RANGE * 2].value_hash = Hash::new([44]);
    changed.entries.remove(0);
    let mut extra = changed.entries[0].clone();
    extra.field_id = "world.aaa".into();
    changed.entries.insert(0, extra);
    assert_eq!(
        prepared.root_for(&changed).unwrap(),
        changed.root().unwrap()
    );
    assert_ne!(
        prepared.root_for(&changed).unwrap(),
        original.root().unwrap()
    );
    assert!(prepared.authenticate(&changed, &tip).is_err());
    changed.schema_hash = Hash::new([45]);
    assert_eq!(
        prepared.root_for(&changed).unwrap(),
        changed.root().unwrap()
    );

    for index in [
        0,
        ROOT_REFERENCE_RANGE - 1,
        ROOT_REFERENCE_RANGE,
        original.entries.len() - 2,
    ] {
        let mut malformed = original.clone();
        malformed.entries.swap(index, index + 1);
        assert!(prepared.root_for(&malformed).is_err());
        assert!(WorldStateRootReferenceV1::new(malformed).is_err());
    }
    let mut duplicate = original.clone();
    duplicate.entries.insert(
        ROOT_REFERENCE_RANGE,
        duplicate.entries[ROOT_REFERENCE_RANGE - 1].clone(),
    );
    assert!(prepared.root_for(&duplicate).is_err());
}
