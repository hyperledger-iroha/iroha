//! Lossless dictionary for identities of the compiled native implementations.
//!
//! The compiler still constructs and publishes its own descriptors, in order.
//! The lookup key is the complete native implementation split into a services
//! profile and the remaining fields (its shape). Only misses need fresh IDs.

use super::*;

// One canonical Norito frame. Dense columns use Vec<u8> so the decoder can
// copy each column once. Integer columns are little-endian, with exact widths.
// List entries index elements. Shapes index a stripped template and its lists
// (in lists() order). Each profile indexes shapes in increasing order and
// supplies the corresponding full canonical IDs. No offsets into Norito frames
// or platform-sized integers are stored.
type ShapeRow = (u16, Vec<u8>); // template, u16 list indices
type ProfileRow = (DefinitionId, Vec<u8>, Vec<u8>); // profile, u32 shape indices, 32-byte IDs
type Table = (
    Vec<DefinitionId>,
    Vec<Vec<u8>>, // u16 element indices per list
    Vec<DefinitionDescriptorV1>,
    Vec<ShapeRow>,
    Vec<ProfileRow>,
);

const COMPILED: &[u8] = include_bytes!("native_ids.nrt.zst");
const SHA256: &str = "946de991433cdb3d539b5b732280aadf6d31264ace50302da1a0e14f4191d127";
const EMPTY_PROFILE: DefinitionId = DefinitionId([0; 32]);

/// One validated descriptor per shape, shared across all services profiles.
#[derive(Clone, Debug, Default)]
pub(super) struct Index {
    shapes: Vec<ImplementationDescriptorV1>,
    profiles: BTreeMap<DefinitionId, Vec<(u32, DefinitionId)>>,
}

// Compare cheap discriminators first. Exhaustive destructuring requires any
// new implementation field to be considered here. The profile is the outer key.
fn shape_key(owner: &ImplementationDescriptorV1) -> impl Ord + '_ {
    let ImplementationDescriptorV1 {
        entrypoint,
        code,
        reads,
        writes,
        scans,
        events,
        permissions,
        parameters,
        invokes,
        host_profile,
        services_profile: _,
        limits,
    } = owner;
    (
        code,
        limits,
        host_profile,
        entrypoint,
        reads,
        writes,
        scans,
        events,
        permissions,
        parameters,
        invokes,
    )
}

impl Index {
    pub(super) fn get(&self, descriptor: &DefinitionDescriptorV1) -> Option<DefinitionId> {
        let DefinitionDescriptorV1::Implementation(owner) = descriptor else {
            return None;
        };
        let family = self.profiles.get(&owner.services_profile)?;
        let key = shape_key(owner);
        let index = family
            .binary_search_by(|&(i, _)| shape_key(&self.shapes[i as usize]).cmp(&key))
            .ok()?;
        Some(family[index].1)
    }
}

fn decode(bytes: &[u8]) -> Option<Table> {
    if hex::encode(iroha_crypto::sha256(bytes)) != SHA256 {
        return None;
    }
    let frame = zstd::bulk::decompress(bytes, 32 * 1024 * 1024).ok()?;
    norito::decode_canonical(&frame).ok()
}

pub(super) fn load() -> Option<BuildMemo> {
    unpack(decode(COMPILED)?)
}

// Reject the entire dictionary on a malformed column, duplicate key or invalid
// descriptor. No partially admitted entry escapes the local memo.
fn unpack(table: Table) -> Option<BuildMemo> {
    let (elements, indices, templates, shapes, profiles) = table;
    let mut memo = BuildMemo::default();
    let mut dictionary = Vec::with_capacity(indices.len());
    for row in indices {
        let (indices, []) = row.as_chunks::<2>() else {
            return None;
        };
        let mut list = Vec::with_capacity(indices.len());
        for &i in indices {
            list.push(*elements.get(usize::from(u16::from_le_bytes(i)))?);
        }
        let mut list = DefinitionIds::from(list);
        memo.share(&mut list);
        dictionary.push(list);
    }
    memo.compiled.shapes.reserve(shapes.len());
    for (template, slots) in shapes {
        let mut shape = templates.get(usize::from(template))?.clone();
        let fields = lists(&mut shape);
        let (slots, []) = slots.as_chunks::<2>() else {
            return None;
        };
        if fields.len() != slots.len() {
            return None;
        }
        for (field, &slot) in fields.into_iter().zip(slots) {
            if !field.is_empty() {
                return None;
            }
            field.clone_from(dictionary.get(usize::from(u16::from_le_bytes(slot)))?);
        }
        // Implementation validation checks the entrypoint, code, host,
        // dependency lists and limits. All are identical across the profile
        // variants. The profile ID is opaque and is matched exactly at lookup.
        shape.validate().ok()?;
        let DefinitionDescriptorV1::Implementation(owner) = shape else {
            return None;
        };
        if owner.services_profile != EMPTY_PROFILE
            || !matches!(owner.code, ImplementationCodeV1::Native { .. })
            || memo
                .compiled
                .shapes
                .last()
                .is_some_and(|last| shape_key(last) >= shape_key(&owner))
        {
            return None;
        }
        memo.compiled.shapes.push(owner);
    }
    for (profile, indices, ids) in profiles {
        let (indices, []) = indices.as_chunks::<4>() else {
            return None;
        };
        let (ids, []) = ids.as_chunks::<32>() else {
            return None;
        };
        if indices.len() != ids.len() || indices.is_empty() {
            return None;
        }
        let mut family = Vec::with_capacity(indices.len());
        for (&index, &id) in indices.iter().zip(ids) {
            let index = u32::from_le_bytes(index);
            if index as usize >= memo.compiled.shapes.len()
                || family.last().is_some_and(|&(last, _)| last >= index)
            {
                return None;
            }
            family.push((index, DefinitionId(id)));
        }
        if memo.compiled.profiles.insert(profile, family).is_some() {
            return None;
        }
    }
    Some(memo)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(definitions: &BTreeMap<DefinitionId, DefinitionDescriptorV1>) -> Table {
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for (id, item) in definitions {
            let DefinitionDescriptorV1::Implementation(implementation) = item else {
                continue;
            };
            if !matches!(implementation.code, ImplementationCodeV1::Native { .. }) {
                continue;
            }
            let mut shape = implementation.clone();
            shape.services_profile = EMPTY_PROFILE;
            groups
                .entry(shape)
                .or_default()
                .push((implementation.services_profile, *id));
        }
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_unstable_by(|(a, _), (b, _)| shape_key(a).cmp(&shape_key(b)));

        let mut slots = BTreeMap::<DefinitionIds, u16>::new();
        let mut dictionary = Vec::new();
        let mut template_indices = BTreeMap::new();
        let mut templates = Vec::new();
        let mut rows = Vec::new();
        let mut profiles = BTreeMap::<DefinitionId, (Vec<u8>, Vec<u8>)>::new();
        for (owner, ids) in groups {
            let mut shape = DefinitionDescriptorV1::Implementation(owner);
            let mut indices = Vec::new();
            for list in lists(&mut shape) {
                let slot = slots.entry(std::mem::take(list)).or_insert_with_key(|key| {
                    let slot = u16::try_from(dictionary.len()).unwrap();
                    dictionary.push(key.clone());
                    slot
                });
                indices.extend(slot.to_le_bytes());
            }
            let template =
                template_indices
                    .entry(shape)
                    .or_insert_with_key(|key: &DefinitionDescriptorV1| {
                        let index = u16::try_from(templates.len()).unwrap();
                        templates.push(key.clone());
                        index
                    });
            let index = u32::try_from(rows.len()).unwrap();
            rows.push((*template, indices));
            for (profile, id) in ids {
                let (indices, values) = profiles.entry(profile).or_default();
                indices.extend(index.to_le_bytes());
                values.extend(id.0);
            }
        }
        let elements = dictionary
            .iter()
            .flat_map(|l| l.iter().copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let index = dictionary
            .iter()
            .map(|l| {
                l.iter()
                    .flat_map(|id| {
                        u16::try_from(elements.binary_search(id).unwrap())
                            .unwrap()
                            .to_le_bytes()
                    })
                    .collect()
            })
            .collect();
        let profiles = profiles
            .into_iter()
            .map(|(profile, (indices, ids))| (profile, indices, ids))
            .collect();
        (elements, index, templates, rows, profiles)
    }
    #[test]
    #[ignore = "rewrites the compiled native ID dictionary and prints its new SHA256"]
    fn regenerate_native_ids() {
        let catalog =
            ReleaseCatalog::build_with(additions::ADDITIONS, migrations::MIGRATIONS).unwrap();
        let frame = norito::encode_canonical(&table(&catalog.definitions)).unwrap();
        let bytes = zstd::bulk::compress(&frame, 9).unwrap();
        std::fs::write(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/runtime/catalog/build_memo/native_ids.nrt.zst"),
            &bytes,
        )
        .unwrap();
        eprintln!("SHA256 = {}", hex::encode(iroha_crypto::sha256(&bytes)));
    }

    #[test]
    fn native_ids_match_the_unseeded_compiler_and_every_canonical_descriptor() {
        let unseeded =
            ReleaseCatalog::build_with(additions::ADDITIONS, migrations::MIGRATIONS).unwrap();
        let memo = load().unwrap();
        // Check even rows no longer requested by this release. They cannot
        // publish themselves. New owners may legitimately miss the dictionary.
        let mut verified = BTreeMap::new();
        for (&profile, family) in &memo.compiled.profiles {
            for &(index, id) in family {
                let mut owner = memo.compiled.shapes[index as usize].clone();
                owner.services_profile = profile;
                let descriptor = DefinitionDescriptorV1::Implementation(owner);
                assert_eq!(descriptor.id().unwrap(), id);
                assert_eq!(memo.known(&descriptor), Some(id));
                assert!(verified.insert(id, descriptor).is_none());
            }
        }
        assert!(!verified.is_empty());
        assert!(table(&verified) == decode(COMPILED).unwrap());
        drop(verified);
        drop(memo);
        let actual = release_catalog().unwrap();
        assert!(actual.definitions == unseeded.definitions);
        assert_eq!(actual.baseline_definitions, unseeded.baseline_definitions);
        assert_eq!(actual.baseline_id, unseeded.baseline_id);
        assert_eq!(actual.lifecycle_id, unseeded.lifecycle_id);
    }

    #[test]
    fn exact_matches_need_no_workers_and_changes_still_require_canonical_ids() {
        assert!(decode(&COMPILED[..COMPILED.len() - 1]).is_none());
        let mut memo = BuildMemo::for_release();
        let (&profile, family) = memo.compiled.profiles.first_key_value().unwrap();
        let (index, expected) = family[0];
        let mut original = memo.compiled.shapes[index as usize].clone();
        original.services_profile = profile;
        let mut batch = vec![DefinitionDescriptorV1::Implementation(original); 8];
        assert_eq!(memo.identify_batch(&batch).unwrap(), vec![expected; 8]);
        assert!(memo.workers.get().is_none());
        assert!(memo.identities.is_empty());
        let DefinitionDescriptorV1::Implementation(item) = &mut batch[0] else {
            unreachable!()
        };
        item.limits.max_gas = if item.limits.max_gas == 1 { 2 } else { 1 };
        let changed = batch[0].id().unwrap();
        assert_ne!(expected, changed);
        assert_eq!(memo.identify_batch(&batch).unwrap()[0], changed);
        let DefinitionDescriptorV1::Implementation(item) = &mut batch[1] else {
            unreachable!()
        };
        item.entrypoint = EntrypointV1::Instructions(DefinitionIds::default());
        assert_eq!(
            memo.identify_batch(&batch).unwrap_err(),
            batch[1].id().unwrap_err()
        );
    }

    fn small_inventory() -> BTreeMap<DefinitionId, DefinitionDescriptorV1> {
        let mut definitions = BTreeMap::new();
        for profile in [1, 2] {
            for reads in [&[1, 3][..], &[1, 4]] {
                let mut item = super::super::tests::implementation("iroha.test.native", reads);
                let DefinitionDescriptorV1::Implementation(owner) = &mut item else {
                    unreachable!()
                };
                owner.services_profile = DefinitionId([profile; 32]);
                definitions.insert(item.id().unwrap(), item);
            }
        }
        definitions
    }

    #[test]
    fn shared_shapes_preserve_profile_and_every_list_in_the_key() {
        let owners = small_inventory();
        let frame = norito::encode_canonical(&table(&owners)).unwrap();
        let memo = unpack(norito::decode_canonical(&frame).unwrap()).unwrap();
        assert_eq!(memo.compiled.shapes.len(), 2);
        assert_eq!(memo.compiled.profiles.len(), 2);
        for (id, owner) in owners {
            // Equal lists need not share storage with the embedded dictionary.
            assert_eq!(memo.known(&owner), Some(id));
            for i in 0..8 {
                let mut changed = owner.clone();
                lists(&mut changed)[i].push(DefinitionId([17; 32]));
                assert_eq!(memo.known(&changed), None);
            }
            let mut other = owner;
            let DefinitionDescriptorV1::Implementation(item) = &mut other else {
                unreachable!()
            };
            item.services_profile = EMPTY_PROFILE;
            assert_eq!(memo.known(&other), None);
        }
    }

    #[test]
    fn malformed_columns_or_duplicate_rows_refuse_the_whole_index() {
        fn refuse(change: impl FnOnce(&mut Table)) {
            let mut data = table(&small_inventory());
            change(&mut data);
            assert!(unpack(data).is_none());
        }
        refuse(|table| table.1[0].push(0));
        refuse(|table| table.1[0].extend(u16::MAX.to_le_bytes()));
        refuse(|table| table.3[0].0 = u16::MAX);
        refuse(|table| table.3[0].1.push(0));
        refuse(|table| table.3[0].1.clear());
        refuse(|table| table.3[0].1[..2].copy_from_slice(&u16::MAX.to_le_bytes()));
        refuse(|table| table.3.swap(0, 1));
        refuse(|table| table.4[0].1.push(0));
        refuse(|table| table.4[0].2.push(0));
        refuse(|table| table.4[0].2.clear());
        refuse(|table| table.4[0].1.fill(0));
        refuse(|table| table.4[0].1.fill(255));
        refuse(|table| table.4.push(table.4[0].clone()));
        refuse(|table| {
            let DefinitionDescriptorV1::Implementation(item) = &mut table.2[0] else {
                unreachable!()
            };
            item.limits.max_gas = 0;
        });
    }
}
