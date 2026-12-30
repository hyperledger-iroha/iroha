//! What one catalog build has already computed.
//!
//! Services additions compose every native implementation of every family, and several of them
//! run twice so that each activation order reaches the same definitions. Most of what they
//! publish is therefore published already, and most lists they write are lists another
//! implementation has. The memo recognizes both by value, so it changes no definition, identity
//! or error: a descriptor it does not hold is validated and hashed as before.

use std::{
    hash::{Hash as StdHash, Hasher},
    sync::Arc,
};

use indexmap::IndexSet;
use rayon::prelude::*;

use super::*;

mod compiled;

/// Bound transient projections and amortize pool wakeups across several profiles.
pub(super) const PROJECTION_BATCH: usize = 2048;

/// A bucket key for the private pool of compiled access lists. Full equality
/// decides every hit. This hash is never used to derive a definition ID.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ListKey(DefinitionIds);

impl StdHash for ListKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let ids = &self.0;
        // Long storage lists often share a prefix and differ at a single
        // namespace. Bound the cost of choosing a bucket even on a miss.
        const SAMPLES: usize = 16;
        if ids.len() <= SAMPLES {
            ids.hash(state);
        } else {
            ids.len().hash(state);
            let sample: [u8; SAMPLES] =
                std::array::from_fn(|i| ids[i * (ids.len() - 1) / (SAMPLES - 1)].0[0]);
            state.write(&sample);
        }
    }
}

/// Identity lists and identities of the descriptors published so far in one build.
#[derive(Clone, Debug, Default)]
pub(super) struct BuildMemo {
    // Membership only. Many lists have a long identical prefix, so compare
    // values within one hash bucket. Never publish in the order of this set.
    lists: IndexSet<ListKey>,
    // A projection usually inherits all its lists. Retain the canonical allocations
    // in `lists` for the entire build so their addresses cannot be recycled.
    shared: BTreeSet<usize>,
    // Precomputed native implementations stay factored by shape and profile.
    compiled: compiled::Index,
    // Service profiles differ near the end of the descriptor, after the large
    // access lists. Narrow the search first, then compare the whole descriptor.
    identities: BTreeMap<Option<DefinitionId>, BTreeMap<DefinitionDescriptorV1, DefinitionId>>,
    // A private pool must not initialize the node's global scheduler before it is configured.
    workers: OnceLock<Option<Arc<rayon::ThreadPool>>>,
}

// The Vec itself lives in an Arc, including for an empty list. Both indexes
// using this key retain a clone, so mutation detaches and addresses stay unique.
fn allocation(ids: &DefinitionIds) -> usize {
    std::ptr::from_ref(&**ids).addr()
}

/// Compute one service's storage additions or one table cutover once per
/// shared, sorted access list. Intern equal outputs across distinct inputs.
pub(super) struct AccessProjection {
    storage: Vec<DefinitionId>,
    removed: Option<DefinitionId>,
    projected: BTreeMap<usize, (DefinitionIds, DefinitionIds)>,
}

impl AccessProjection {
    pub(super) fn new(storage: impl Iterator<Item = DefinitionId>) -> Self {
        Self {
            storage: storage.collect(),
            removed: None,
            projected: BTreeMap::new(),
        }
    }

    /// Always include the target, even when the input did not contain the source.
    pub(super) fn cutover(source: DefinitionId, target: DefinitionId) -> Self {
        Self {
            storage: vec![target],
            removed: Some(source),
            projected: BTreeMap::new(),
        }
    }

    pub(super) fn project(
        &mut self,
        source: &DefinitionIds,
        memo: &mut Option<BuildMemo>,
    ) -> DefinitionIds {
        let (_, result) = self.projected.entry(allocation(source)).or_insert_with(|| {
            let mut result = source.clone();
            if let Some(old) = self.removed
                && let Ok(index) = result.binary_search(&old)
            {
                // Every predecessor was already validated as sorted and unique.
                result.remove(index);
            }
            declare(&mut result, self.storage.iter().copied());
            if let Some(memo) = memo {
                memo.share(&mut result);
            }
            (source.clone(), result)
        });
        result.clone()
    }
}

fn profile(descriptor: &DefinitionDescriptorV1) -> Option<DefinitionId> {
    match descriptor {
        DefinitionDescriptorV1::Implementation(owner) => Some(owner.services_profile),
        DefinitionDescriptorV1::Migration(migration) => Some(migration.services_profile),
        _ => None,
    }
}

impl BuildMemo {
    /// Only the compiled release starts with known native identities. A missing
    /// or invalid table costs a cold build and never publishes any definitions.
    pub(super) fn for_release() -> Self {
        compiled::load().unwrap_or_default()
    }

    /// The identity of `descriptor`, whose lists now share storage with equal earlier ones.
    ///
    /// # Errors
    /// See [`DefinitionDescriptorV1::id`]. A refused descriptor is not remembered.
    pub(super) fn identify(
        &mut self,
        descriptor: &mut DefinitionDescriptorV1,
    ) -> Result<DefinitionId, DefinitionError> {
        for list in lists(descriptor) {
            self.share(list);
        }
        self.identify_shared(descriptor)
    }

    fn identify_shared(
        &mut self,
        descriptor: &DefinitionDescriptorV1,
    ) -> Result<DefinitionId, DefinitionError> {
        if let Some(id) = self.known(descriptor) {
            return Ok(id);
        }
        let id = descriptor.id()?;
        self.identities
            .entry(profile(descriptor))
            .or_default()
            .insert(descriptor.clone(), id);
        Ok(id)
    }

    fn known(&self, descriptor: &DefinitionDescriptorV1) -> Option<DefinitionId> {
        self.compiled.get(descriptor).or_else(|| {
            self.identities
                .get(&profile(descriptor))?
                .get(descriptor)
                .copied()
        })
    }

    /// Resolve projections of already interned descriptors against one snapshot of the
    /// memo. The caller interns each distinct changed list once, when it computes it.
    /// Workers check and hash each miss with the same canonical encoder. Publication
    /// and the first error always follow input order.
    fn identify_batch(
        &mut self,
        descriptors: &[DefinitionDescriptorV1],
    ) -> Result<Vec<DefinitionId>, DefinitionError> {
        if descriptors.len() < 8 {
            return descriptors
                .iter()
                .map(|item| self.identify_shared(item))
                .collect();
        }
        // Fully known projections need neither a thread pool nor a second
        // publication pass. A miss takes the ordinary ordered validation path.
        if let Some(ids) = descriptors
            .iter()
            .map(|item| self.known(item))
            .collect::<Option<Vec<_>>>()
        {
            return Ok(ids);
        }
        let workers = self.workers.get_or_init(|| {
            // Several validator processes can be cold-starting on the same host.
            let count = std::thread::available_parallelism().ok()?.get().min(8);
            (count > 1).then_some(())?;
            rayon::ThreadPoolBuilder::new()
                .num_threads(count)
                .thread_name(|i| format!("catalog-{i}"))
                .build()
                .ok()
                .map(Arc::new)
        });
        let Some(pool) = workers else {
            return descriptors
                .iter()
                .map(|item| self.identify_shared(item))
                .collect();
        };
        let results: Vec<_> = pool.install(|| {
            descriptors
                .par_iter()
                .map(|descriptor| match self.known(descriptor) {
                    Some(id) => Ok((id, false)),
                    None => descriptor.id().map(|id| (id, true)),
                })
                .collect()
        });
        descriptors
            .iter()
            .zip(results)
            .map(|(descriptor, result)| {
                let (id, fresh) = result?;
                if fresh {
                    self.identities
                        .entry(profile(descriptor))
                        .or_default()
                        .insert(descriptor.clone(), id);
                }
                Ok(id)
            })
            .collect()
    }

    /// Replace `list` by the equal list an earlier descriptor holds, if there is one.
    pub(super) fn share(&mut self, list: &mut DefinitionIds) {
        // This index only avoids interning a second time. Addresses never
        // determine an identity, descriptor order or the result of validation.
        if self.shared.contains(&allocation(list)) {
            return;
        }
        let key = ListKey(list.clone());
        if let Some(held) = self.lists.get(&key) {
            list.clone_from(&held.0);
        } else {
            self.shared.insert(allocation(list));
            self.lists.insert(key);
        }
    }
}

impl ReleaseCatalog {
    /// Publish a frozen set of independent projections. Their callers still choose the
    /// original owner order, including when several owners project to the same identity.
    pub(super) fn publish_projections(
        &mut self,
        descriptors: Vec<DefinitionDescriptorV1>,
    ) -> Result<Vec<DefinitionId>, CatalogError> {
        let Some(memo) = &mut self.memo else {
            return descriptors
                .into_iter()
                .map(|item| self.publish(item))
                .collect();
        };
        let ids = memo.identify_batch(&descriptors)?;
        self.definitions
            .extend(ids.iter().copied().zip(descriptors));
        Ok(ids)
    }
}

/// Every list of identities `descriptor` holds.
fn lists(descriptor: &mut DefinitionDescriptorV1) -> Vec<&mut DefinitionIds> {
    match descriptor {
        DefinitionDescriptorV1::Interface(interface) => vec![&mut interface.events],
        DefinitionDescriptorV1::Implementation(implementation) => {
            let mut lists = vec![
                &mut implementation.reads,
                &mut implementation.writes,
                &mut implementation.scans,
                &mut implementation.events,
                &mut implementation.permissions,
                &mut implementation.parameters,
                &mut implementation.invokes,
            ];
            if let EntrypointV1::Instructions(interfaces) = &mut implementation.entrypoint {
                lists.push(interfaces);
            }
            lists
        }
        DefinitionDescriptorV1::Migration(migration) => {
            vec![&mut migration.from, &mut migration.to]
        }
        DefinitionDescriptorV1::Storage(_)
        | DefinitionDescriptorV1::Event(_)
        | DefinitionDescriptorV1::Permission(_)
        | DefinitionDescriptorV1::Parameter(_)
        | DefinitionDescriptorV1::HostProfile(_)
        | DefinitionDescriptorV1::ServicesProfile(_)
        | DefinitionDescriptorV1::CommitmentProfile(_)
        | DefinitionDescriptorV1::Kernel(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(tag: u8) -> DefinitionId {
        DefinitionId([tag; 32])
    }

    pub(super) fn implementation(module: &str, reads: &[u8]) -> DefinitionDescriptorV1 {
        let reads: DefinitionIds = reads.iter().copied().map(id).collect();
        DefinitionDescriptorV1::Implementation(ImplementationDescriptorV1 {
            entrypoint: EntrypointV1::Instructions(vec![id(9)].into()),
            code: ImplementationCodeV1::Native {
                module: module.into(),
                reference_closure: [1; 32],
            },
            writes: reads.to_vec().into(),
            scans: reads.to_vec().into(),
            reads,
            events: vec![id(1)].into(),
            permissions: DefinitionIds::default(),
            parameters: DefinitionIds::default(),
            invokes: vec![id(9)].into(),
            host_profile: None,
            services_profile: id(8),
            limits: ResourceLimitsV1 {
                max_gas: 1,
                max_effects: 1,
                max_call_depth: 1,
            },
        })
    }

    #[test]
    fn equal_lists_share_storage_and_identities_are_the_descriptors_own() {
        let mut memo = BuildMemo::default();
        let mut published = Vec::new();
        for (module, reads) in [
            ("iroha.test.a", &[1, 2][..]),
            ("iroha.test.b", &[1, 2]),
            ("iroha.test.b", &[1, 2, 3]),
            ("iroha.test.a", &[1, 2]),
        ] {
            let mut descriptor = implementation(module, reads);
            let original = descriptor.clone();
            let id = memo.identify(&mut descriptor).unwrap();
            assert_eq!(descriptor, original);
            assert_eq!(id, original.id().unwrap());
            published.push((id, descriptor));
        }
        assert_eq!(published[0].0, published[3].0);
        assert_eq!(memo.identities[&Some(id(8))].len(), 3);
        // Distinct values: the interface, the event, the empty list and two storage lists.
        assert_eq!(memo.lists.len(), 5);
        for (_, descriptor) in &mut published {
            for list in lists(descriptor) {
                let held = memo.lists.get(&ListKey(list.clone())).unwrap();
                assert!(list.shares_storage_with(&held.0));
            }
        }
    }

    #[test]
    fn colliding_access_list_samples_still_require_every_id_to_match() {
        use std::hash::{BuildHasher, RandomState};

        let mut memo = BuildMemo::default();
        let mut original: DefinitionIds = (0..=60).map(id).collect();
        let mut different = original.clone();
        different[1].0[31] = 17;
        let state = RandomState::new();
        assert_eq!(
            state.hash_one(ListKey(original.clone())),
            state.hash_one(ListKey(different.clone()))
        );
        memo.share(&mut original);
        memo.share(&mut different);
        assert_eq!(memo.lists.len(), 2);
        assert_eq!(original[1], id(1));
        assert_eq!(different[1].0[31], 17);
        for held in [&original, &different] {
            let mut detached = DefinitionIds::from(held.to_vec());
            memo.share(&mut detached);
            assert!(held.shares_storage_with(&detached));
        }
    }

    #[test]
    fn interning_distinguishes_long_common_prefixes_after_copy_on_write() {
        let mut memo = BuildMemo::default();
        let mut original: DefinitionIds = (0..=240).map(id).collect();
        memo.share(&mut original);
        let mut changed = original.clone();
        changed[240] = id(241);
        memo.share(&mut changed);
        assert!(!original.shares_storage_with(&changed));
        assert_eq!(original[240], id(240));
        assert_eq!(changed[240], id(241));
        for held in [&original, &changed] {
            let mut copy = DefinitionIds::from(held.to_vec());
            memo.share(&mut copy);
            assert!(copy.shares_storage_with(held));
        }
        assert_eq!(memo.lists.len(), 2);
    }

    #[test]
    fn batch_matches_serial_ids_and_preserves_the_first_error() {
        let mut batch: Vec<_> = (0..36)
            .map(|i| implementation(&format!("iroha.test.m{}", i % 12), &[1, 4, 8]))
            .collect();
        let mut serial = BuildMemo::default();
        let expected: Vec<_> = batch
            .iter_mut()
            .map(|d| serial.identify(d).unwrap())
            .collect();
        let mut memo = BuildMemo::default();
        for _ in 0..2 {
            assert_eq!(memo.identify_batch(&batch).unwrap(), expected);
            assert_eq!(memo.identities, serial.identities);
        }
        assert_eq!(memo.identify_batch(&batch[..1]).unwrap(), expected[..1]);
        batch[5] = implementation("iroha.test.unsorted", &[3, 1]);
        batch[17] = implementation("", &[1, 3]);
        let first = batch[5].id().unwrap_err();
        assert_ne!(first, batch[17].id().unwrap_err());
        assert_eq!(memo.identify_batch(&batch), Err(first.clone()));
        assert_eq!(memo.identities, serial.identities);
        // Force both paths to start cold. No valid miss after the first refusal
        // may be published, even if a worker finished that check earlier.
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        for workers in [None, Some(Arc::new(pool))] {
            let mut cold = BuildMemo::default();
            cold.workers.set(workers).unwrap();
            assert_eq!(cold.identify_batch(&batch), Err(first.clone()));
            assert_eq!(cold.identities.len(), 1);
            let family = &cold.identities[&Some(id(8))];
            assert_eq!(family.len(), 5);
            for (item, id) in batch[..5].iter().zip(&expected) {
                assert_eq!(family.get(item), Some(id));
            }
        }
    }

    #[test]
    fn service_access_reuses_exact_unions_and_detaches_on_mutation() {
        let mut memo = Some(BuildMemo::default());
        let mut access = AccessProjection::new([id(3), id(1)].into_iter());
        let mut source = DefinitionIds::default();
        let empty = source.clone();
        let first = access.project(&empty, &mut memo);
        assert_eq!(first, vec![id(1), id(3)]);
        assert!(first.shares_storage_with(&access.project(&source, &mut memo)));
        assert_eq!(access.projected.len(), 1);
        source.push(id(1));
        assert!(first.shares_storage_with(&access.project(&source, &mut memo)));
        source.push(id(2));
        let other = access.project(&source, &mut memo);
        assert_eq!(other, vec![id(1), id(2), id(3)]);
        assert_eq!(access.projected.len(), 3);
        assert!(empty.is_empty());
        assert_eq!(source, vec![id(1), id(2)]);
        let mut separate = AccessProjection::new([id(7)].into_iter());
        assert_eq!(separate.project(&empty, &mut None), vec![id(7)]);
    }

    #[test]
    fn cutover_matches_the_sorted_set_for_present_and_missing_tables() {
        let mut memo = Some(BuildMemo::default());
        for removed in 0..5 {
            for added in 0..5 {
                let mut projection = AccessProjection::cutover(id(removed), id(added));
                for mask in 0..32 {
                    let input: DefinitionIds =
                        (0..5).filter(|i| mask & (1 << i) != 0).map(id).collect();
                    let mut expected: BTreeSet<_> = input.iter().copied().collect();
                    expected.remove(&id(removed));
                    expected.insert(id(added));
                    let actual = projection.project(&input, &mut memo);
                    assert_eq!(actual, expected.into_iter().collect::<Vec<_>>());
                    assert!(actual.shares_storage_with(&projection.project(&input, &mut memo)));
                }
            }
        }
    }

    #[test]
    fn mixed_services_share_lists_but_keep_their_exact_descriptor_ids() {
        let mut memo = BuildMemo::default();
        let mut template = implementation("iroha.test.shared", &[1, 2, 5]);
        for list in lists(&mut template) {
            memo.share(list);
        }
        let mut batch = Vec::new();
        for i in 0..40 {
            let mut item = template.clone();
            let DefinitionDescriptorV1::Implementation(owner) = &mut item else {
                unreachable!()
            };
            owner.services_profile = id(i % 4);
            // A profile is only an index. Different descriptors under the
            // same service still have to be checked and identified separately.
            owner.limits.max_effects = 1 + u32::from(i % 3);
            batch.push(item);
        }
        let expected: Vec<_> = batch.iter().map(|item| item.id().unwrap()).collect();
        assert_eq!(memo.identify_batch(&batch).unwrap(), expected);
        assert_eq!(memo.identities.len(), 4);
        assert!(memo.identities.values().all(|family| family.len() == 3));
        let mut copy = batch.clone();
        assert_eq!(memo.identify_batch(&copy).unwrap(), expected);
        let DefinitionDescriptorV1::Implementation(owner) = &mut copy[0] else {
            unreachable!()
        };
        assert!(owner.reads.shares_storage_with(&owner.writes));
        owner.reads.push(id(7));
        assert!(!owner.reads.shares_storage_with(&owner.writes));
        assert_ne!(memo.identify(&mut copy[0]).unwrap(), expected[0]);
        assert_eq!(memo.identify(&mut batch[0]).unwrap(), expected[0]);
        assert_eq!(memo.identities[&Some(id(0))].len(), 4);
    }

    #[test]
    fn service_projection_batches_keep_each_owners_exact_replacement() {
        let catalog = release_catalog().unwrap();
        let mut count = 0;
        for (profile, projection) in &catalog.axt_receipt_compositions {
            for (before, after) in &projection.replacements {
                let DefinitionDescriptorV1::Implementation(mut expected) =
                    catalog.definitions[before].clone()
                else {
                    panic!("a native service must replace an implementation")
                };
                assert_eq!(expected.services_profile, *profile);
                expected.services_profile = projection.services;
                assert_eq!(
                    catalog.definitions[after],
                    DefinitionDescriptorV1::Implementation(expected)
                );
                count += 1;
            }
        }
        assert!(
            count > PROJECTION_BATCH,
            "exercise more than one publication batch"
        );
    }

    #[test]
    fn a_refused_descriptor_is_refused_every_time() {
        let mut memo = BuildMemo::default();
        for _ in 0..2 {
            let mut unsorted = implementation("iroha.test.a", &[2, 1]);
            assert_eq!(memo.identify(&mut unsorted), unsorted.id());
            assert_eq!(
                memo.identify(&mut unsorted),
                Err(DefinitionError::NonCanonicalList { field: "reads" })
            );
        }
        assert!(memo.identities.is_empty());
    }

    #[test]
    fn every_identity_list_of_a_descriptor_is_shared() {
        let catalog = release_catalog().unwrap();
        for descriptor in catalog.definitions.values() {
            let mut descriptor = descriptor.clone();
            let mut held: BTreeSet<DefinitionId> = lists(&mut descriptor)
                .into_iter()
                .flat_map(|list| list.iter().copied())
                .collect();
            match &descriptor {
                DefinitionDescriptorV1::Implementation(implementation) => {
                    held.insert(implementation.services_profile);
                    held.extend(implementation.host_profile);
                }
                DefinitionDescriptorV1::Migration(migration) => {
                    held.insert(migration.services_profile);
                    held.extend(migration.host_profile);
                }
                _ => {}
            }
            let referenced: BTreeSet<_> = descriptor
                .typed_dependencies()
                .into_iter()
                .map(|(_, id)| id)
                .collect();
            assert_eq!(held, referenced);
        }
    }

    #[test]
    fn drafting_a_successor_does_not_restart_the_build_memo() {
        let catalog = release_catalog().unwrap();
        let mut draft = catalog.clone();
        let successor = draft.lifecycle_successor(&catalog.baseline).unwrap();
        assert_eq!(successor, catalog.lifecycle);
        assert!(draft.memo.is_none());
    }

    #[test]
    fn the_release_catalog_holds_one_copy_of_each_list() {
        let catalog = release_catalog().unwrap();
        assert!(catalog.memo.is_none());
        let mut distinct = BTreeSet::<DefinitionIds>::new();
        for descriptor in catalog.definitions.values() {
            for list in lists(&mut descriptor.clone()) {
                if let Some(held) = distinct.get(list) {
                    assert!(list.shares_storage_with(held));
                } else {
                    distinct.insert(list.clone());
                }
            }
        }
    }

    #[test]
    fn declaring_a_held_identity_keeps_the_list_shared() {
        let original: DefinitionIds = [1, 3, 5].map(id).into_iter().collect();
        let mut held = original.clone();
        declare(&mut held, [id(3), id(1)]);
        assert!(held.shares_storage_with(&original));
        declare(&mut held, [id(4), id(9), id(0), id(4)]);
        assert_eq!(held, [0, 1, 3, 4, 5, 9].map(id).to_vec());
        assert_eq!(original, [1, 3, 5].map(id).to_vec());
        let resorted: DefinitionIds = sorted([5, 0, 1, 9, 3, 4, 4].map(id).to_vec());
        assert_eq!(held, resorted);
    }
}
