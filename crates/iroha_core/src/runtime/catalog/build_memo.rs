//! What one catalog build has already computed.
//!
//! Services additions compose every native implementation of every family, and several of them
//! run twice so that each activation order reaches the same definitions. Most of what they
//! publish is therefore published already, and most lists they write are lists another
//! implementation has. The memo recognizes both by value, so it changes no definition, identity
//! or error: a descriptor it does not hold is validated and hashed as before.

use super::*;

/// Identity lists and identities of the descriptors published so far in one build.
#[derive(Clone, Debug, Default)]
pub(super) struct BuildMemo {
    lists: BTreeSet<DefinitionIds>,
    identities: BTreeMap<DefinitionDescriptorV1, DefinitionId>,
}

impl BuildMemo {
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
        if let Some(id) = self.identities.get(descriptor) {
            return Ok(*id);
        }
        let id = descriptor.id()?;
        self.identities.insert(descriptor.clone(), id);
        Ok(id)
    }

    /// Replace `list` by the equal list an earlier descriptor holds, if there is one.
    fn share(&mut self, list: &mut DefinitionIds) {
        if let Some(held) = self.lists.get(list) {
            list.clone_from(held);
        } else {
            self.lists.insert(list.clone());
        }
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

    fn implementation(module: &str, reads: &[u8]) -> DefinitionDescriptorV1 {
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
        assert_eq!(memo.identities.len(), 3);
        // Distinct values: the interface, the event, the empty list and two storage lists.
        assert_eq!(memo.lists.len(), 5);
        for (_, descriptor) in &mut published {
            for list in lists(descriptor) {
                assert!(list.shares_storage_with(memo.lists.get(list).unwrap()));
            }
        }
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
