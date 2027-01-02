//! Immutable native SCCP accounting, token registration and light-client verifier definitions.
//!
//! An SCCP action selects policy only after an ordinary governed runtime change selected
//! this verifier under the current services. That change requires the usual notice and
//! support attestations of the entire current committee. A release can still replay and
//! reject an unselected proposal without knowing its verifier.

use super::*;
use additions::SCCP_RISK;
use iroha_data_model::{
    bridge::SccpNetworkV1, sccp::light_client::sccp_lc_genesis_profile_version_v1,
};
use iroha_sccp::light_client::profile::{
    SCCP_LC_PROFILE_NETWORKS_V1, SccpLcProfileCatalogV1, SccpLcProfileRefV1,
};

pub(crate) const PREFIX: &str = "iroha.sccp.light_client.";

fn risk_error(reason: &'static str) -> CatalogError {
    CatalogError::Addition {
        module: SCCP_RISK.module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Preserve the predecessor's services, events and access declarations while adding
    /// the module's own storage. Compile before and after services so both activation
    /// orders reach the same owner. Only accounting rebinds existing instructions.
    pub(super) fn compile_sccp_addition(&mut self, rule: Addition) -> Result<(), CatalogError> {
        let fail = |reason: &str| CatalogError::Addition {
            module: rule.module.into(),
            reason: reason.into(),
        };
        let Some(base) = self
            .additions
            .iter()
            .find(|addition| addition.module == rule.module)
            .cloned()
        else {
            return Ok(());
        };
        let Some(DefinitionDescriptorV1::Implementation(declared)) =
            self.definitions.get(&base.implementation)
        else {
            return Err(fail("the SCCP implementation is absent"));
        };
        let mut projection = single_rebind::BundleProjection::new(&base, &declared.code);
        let predecessors: Vec<_> = self
            .native_bundles()
            .filter(|id| !self.sccp_compositions.contains_key(&(rule.module, *id)))
            .collect();
        for id in predecessors {
            let addition = projection.publish(self, id, |catalog, interfaces, events| {
                let mut addition = base.clone();
                if !rule.rebinds.is_empty()
                    && single_rebind::bind_first(&catalog.definitions, interfaces, &mut addition)
                        .is_none()
                {
                    return Ok(None);
                }
                // Ironwood has its own DataEvent descriptor. Keep each new wire's payload
                // and contract while substituting the events of its actual predecessor.
                for interface in addition.interfaces.values_mut() {
                    let Some(DefinitionDescriptorV1::Interface(mut descriptor)) =
                        catalog.definitions.get(interface).cloned()
                    else {
                        return Err(fail("missing SCCP interface"));
                    };
                    if &descriptor.events != events {
                        descriptor.events.clone_from(events);
                        *interface =
                            catalog.publish(DefinitionDescriptorV1::Interface(descriptor))?;
                    }
                }
                Ok(Some(addition))
            })?;
            if let Some(addition) = addition {
                self.sccp_compositions.insert((rule.module, id), addition);
            }
        }
        Ok(())
    }

    /// No partial or mixed-accounting transition. Each monetary entry point must still
    /// belong to the same compiled predecessor under the selected services.
    pub(super) fn sccp_risk_for(
        &self,
        current: &RootSelectionV1,
    ) -> Result<&AdditionDefinitions, CatalogError> {
        let owner = current
            .bindings
            .iter()
            .find(|binding| binding.wire_id == SCCP_RISK.rebinds[0])
            .ok_or_else(|| risk_error("missing SCCP accounting predecessor"))?
            .implementation;
        let addition = self
            .sccp_compositions
            .get(&(SCCP_RISK.module, owner))
            .ok_or_else(|| risk_error("unsupported or already selected SCCP accounting owner"))?;
        if !addition.rebinds.iter().all(|(wire, interface)| {
            current.bindings.iter().any(|binding| {
                binding.wire_id == *wire
                    && binding.interface == *interface
                    && binding.implementation == owner
            })
        }) {
            return Err(risk_error("SCCP monetary bindings have different owners"));
        }
        Ok(addition)
    }
}

/// An immutable reference closure per network and version, binding the exact profile hash.
/// Like other native modules, the name identifies the archived implementation. Changing
/// verifier semantics requires publishing another version even if the bounds are unchanged.
/// The verifier receives borrowed inputs and returns a checked delta. Core owns all storage
/// access, work reservations and publication.
pub(crate) fn descriptor(
    services_profile: DefinitionId,
    network: SccpNetworkV1,
    profile: SccpLcProfileRefV1,
) -> DefinitionDescriptorV1 {
    let module = format!("{PREFIX}{}.v{}", network.profile_key(), profile.version);
    DefinitionDescriptorV1::Implementation(ImplementationDescriptorV1 {
        entrypoint: EntrypointV1::Hook(module.clone()),
        code: ImplementationCodeV1::Native {
            reference_closure: addition_digest(&module, &[b"verifier", &profile.profile_hash]),
            module,
        },
        reads: DefinitionIds::default(),
        writes: DefinitionIds::default(),
        scans: DefinitionIds::default(),
        events: DefinitionIds::default(),
        permissions: DefinitionIds::default(),
        parameters: DefinitionIds::default(),
        invokes: DefinitionIds::default(),
        host_profile: None,
        services_profile,
        limits: ResourceLimitsV1 {
            max_gas: u64::MAX,
            max_effects: 1,
            max_call_depth: 1,
        },
    })
}

/// Derive readiness solely from the committed selection. Local availability is checked only
/// after this decision, exactly like the support check on other activated definitions.
pub(crate) fn selected(
    selection: &RootSelectionV1,
    network: SccpNetworkV1,
    profile: SccpLcProfileRefV1,
) -> bool {
    descriptor(selection.services_profile, network, profile)
        .id()
        .is_ok_and(|id| {
            selection.active.binary_search(&id).is_ok()
                && selection
                    .restrictions
                    .binary_search_by_key(&id, |entry| entry.definition)
                    .is_err()
        })
}

/// A later runtime change may replace services, but must retain a matching verifier for
/// every active post-genesis profile. The newest recorded activation is already owed to
/// users even if it first governs the block that applies this change.
pub(crate) fn retains_profiles(
    world: &impl crate::state::WorldReadOnly,
    successor: &RootSelectionV1,
) -> bool {
    // At block start all activations from the previous block have taken effect.
    retains_profiles_at(world, successor, u64::MAX)
}

/// Containment can run after a governance action scheduled a profile for the
/// next height. Preserve both the promised verifier and the one still executing
/// at this height. Only the committed activation rows determine their identities.
pub(crate) fn retains_profiles_at(
    world: &impl crate::state::WorldReadOnly,
    successor: &RootSelectionV1,
    height: u64,
) -> bool {
    use crate::smartcontracts::isi::sccp::store;
    SCCP_LC_PROFILE_NETWORKS_V1.into_iter().all(|network| {
        let mut records =
            store::light_client_profiles::range(world, (network, 0)..=(network, u32::MAX)).rev();
        let Some(((_, version), newest)) = records.next() else {
            return true;
        };
        let retains = |version, profile_hash| {
            selected(
                successor,
                network,
                SccpLcProfileRefV1 {
                    version,
                    profile_hash,
                },
            )
        };
        retains(*version, newest.profile_hash)
            && (newest.activation_height <= height
                || records
                    .find(|(_, activation)| activation.activation_height <= height)
                    .is_none_or(|((_, version), active)| retains(*version, active.profile_hash)))
    })
}

impl ReleaseCatalog {
    /// The version from genesis belongs to the foundation. Publish each later verifier against
    /// every compiled services profile without changing the baseline or selecting any version.
    pub(super) fn publish_sccp_profiles(
        &mut self,
        profiles: &SccpLcProfileCatalogV1<'_>,
    ) -> Result<(), CatalogError> {
        if SCCP_LC_PROFILE_NETWORKS_V1.into_iter().all(|network| {
            profiles.latest_version(network) <= sccp_lc_genesis_profile_version_v1(network)
        }) {
            return Ok(());
        }
        let services: Vec<_> = self
            .definitions
            .iter()
            .filter_map(|(id, descriptor)| {
                matches!(descriptor, DefinitionDescriptorV1::ServicesProfile(_)).then_some(*id)
            })
            .collect();
        for network in SCCP_LC_PROFILE_NETWORKS_V1 {
            let first = sccp_lc_genesis_profile_version_v1(network) + 1;
            for version in first..=profiles.latest_version(network) {
                let profile_hash = profiles
                    .profile_hash(network, version)
                    .expect("the compiled profile catalog is contiguous");
                let mut ids = BTreeMap::new();
                for &services_profile in &services {
                    let id = self.publish(descriptor(
                        services_profile,
                        network,
                        SccpLcProfileRefV1 {
                            version,
                            profile_hash,
                        },
                    ))?;
                    ids.insert(services_profile, id);
                }
                // The verifier never receives a storage handle. Preserve that contract
                // across services transitions, including services that otherwise widen
                // the read or write set of their instruction implementations.
                self.carry_across_services(&ids);
            }
        }
        Ok(())
    }

    /// Let every compiled services transition replace a definition published once per services
    /// profile with its counterpart under the new services. `ids` holds the definition of each
    /// profile. Without this, a root that selects one could never change its services.
    pub(in crate::runtime) fn carry_across_services(
        &mut self,
        ids: &BTreeMap<DefinitionId, DefinitionId>,
    ) {
        macro_rules! compose {
            ($($family:ident),+ $(,)?) => {
                $(for (before, change) in &mut self.$family {
                    change.replacements.insert(ids[before], ids[&change.services]);
                })+
            };
        }
        compose!(
            deferred_consent_compositions,
            native_escrow_capture_compositions,
            native_amx_capture_compositions,
            axt_receipt_compositions,
            native_game_capture_compositions,
            retirement_compositions,
            c10_compositions,
            child_admin_compositions,
            parliament_anonymous_compositions,
        );
    }

    /// Active verifier hooks, independent of instruction bindings.
    pub(crate) fn selected_sccp_verifiers<'a>(
        &'a self,
        selection: &'a RootSelectionV1,
    ) -> impl Iterator<Item = DefinitionId> + 'a {
        selection.active.iter().copied().filter(move |id| {
            self.native_module(id)
                .is_some_and(|name| name.starts_with(PREFIX))
        })
    }

    /// One compiled SCCP verifier per services profile, in canonical definition order.
    pub(crate) fn sccp_verifiers(
        &self,
    ) -> impl Iterator<Item = (&str, DefinitionId, DefinitionId)> {
        self.definitions.iter().filter_map(|(id, descriptor)| {
            let DefinitionDescriptorV1::Implementation(ImplementationDescriptorV1 {
                code: ImplementationCodeV1::Native { module, .. },
                entrypoint: EntrypointV1::Hook(name),
                services_profile,
                ..
            }) = descriptor
            else {
                return None;
            };
            (module == name && module.starts_with(PREFIX)).then_some((
                module.as_str(),
                *services_profile,
                *id,
            ))
        })
    }

    /// Draft a verifier selection through the ordinary runtime change-set pipeline.
    /// The selected verifier is dormant until the SCCP activation passes independently.
    pub(crate) fn sccp_activation(
        &self,
        module: &str,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        let fail = |reason: String| CatalogError::Addition {
            module: module.into(),
            reason,
        };
        let (_, _, id) = self
            .sccp_verifiers()
            .find(|(name, services, _)| *name == module && *services == current.services_profile)
            .ok_or_else(|| fail("no verifier compiled for the selected services".into()))?;
        let mut successor = current.clone();
        let index = successor
            .active
            .binary_search(&id)
            .err()
            .ok_or_else(|| fail("the SCCP verifier is already selected".into()))?;
        successor.active.insert(index, id);
        let change = ChangeSetV1 {
            network,
            root: RootScopeV1::Universal,
            predecessor: current.id()?,
            successor: successor.id()?,
            effective_height,
            publish: if published.definition(&id).is_none() {
                vec![self.definitions[&id].clone()]
            } else {
                Vec::new()
            },
            transitions: vec![SelectionTransitionV1::Activate(id)],
            qualification,
        };
        change
            .apply(current, published)
            .map_err(|err| fail(err.to_string()))?;
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::runtime::definition::RestrictionV1;
    use iroha_data_model::runtime::lifecycle::{
        ChangeSetRecordV1, ChangeSetStatusV1, RuntimeNoticeV1, SupportAttestationV1,
    };
    use iroha_sccp::light_client::profile::ETHEREUM_MAINNET;

    #[test]
    fn accounting_preserves_exact_wires_and_storage_in_either_services_order() {
        use crate::smartcontracts::isi::sccp::risk;
        let catalog = release_catalog().unwrap();
        let root = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
            [0x29; 32],
        )));
        let select = |before: &RootSelectionV1, module: &str| {
            catalog
                .activation(module, before, &catalog.definitions, root, 50, [1; 32])
                .unwrap()
                .apply(before, &catalog.definitions)
                .unwrap()
                .selection
        };
        let mut families = vec![&catalog.baseline, &catalog.lifecycle];
        if let Some(ironwood) = &catalog.ironwood {
            families.push(&ironwood.selection);
        }
        for before in families {
            assert!(!risk::selected(before));
            let accounting = select(before, SCCP_RISK.module);
            assert!(risk::selected(&accounting));
            assert!(catalog.sccp_risk_for(&accounting).is_err());
            let recovery = catalog.sccp_risk_for(before).unwrap();
            let DefinitionDescriptorV1::Implementation(owner) =
                &catalog.definitions[&recovery.implementation]
            else {
                panic!("SCCP must select a native implementation");
            };
            let predecessor = before
                .bindings
                .iter()
                .find(|binding| binding.wire_id == SCCP_RISK.rebinds[0])
                .unwrap();
            let DefinitionDescriptorV1::Implementation(original) =
                &catalog.definitions[&predecessor.implementation]
            else {
                panic!("SCCP predecessor must be a native bundle");
            };
            assert_eq!(owner.services_profile, original.services_profile);
            assert_eq!(owner.events, original.events);
            for (source, projected) in [
                (&original.reads, &owner.reads),
                (&original.writes, &owner.writes),
                (&original.scans, &owner.scans),
            ] {
                let mut expected = source.clone();
                declare(&mut expected, recovery.storage.values().copied());
                assert_eq!(projected, &expected);
            }
            let mut invokes = original.invokes.clone();
            declare(&mut invokes, recovery.interfaces.values().copied());
            assert_eq!(owner.invokes, invokes);
            for interface in recovery.interfaces.values() {
                let DefinitionDescriptorV1::Interface(value) = &catalog.definitions[interface]
                else {
                    panic!("missing SCCP recovery interface");
                };
                assert_eq!(value.events, owner.events);
                assert!(value.events.iter().all(|id| before.active.contains(id)));
            }
            let mut swapped = accounting.clone();
            swapped
                .bindings
                .iter_mut()
                .find(|binding| binding.wire_id == SCCP_RISK.instructions[0])
                .unwrap()
                .interface = recovery.interfaces[SCCP_RISK.instructions[1]];
            // Both interfaces are active entry points of the same owner.
            assert_eq!(risk::selection_status(&swapped), None);
            let mut mixed = before.clone();
            let index = mixed
                .bindings
                .iter()
                .position(|binding| binding.wire_id == SCCP_RISK.rebinds[1])
                .unwrap();
            mixed.bindings[index] = accounting.bindings[index].clone();
            assert!(catalog.sccp_risk_for(&mixed).is_err());
            assert!(!risk::selected(&mixed));
            let accounting_first = select(&accounting, additions::DEFERRED_CONSENT.module);
            let services_first = select(before, additions::DEFERRED_CONSENT.module);
            let accounting_last = select(&services_first, SCCP_RISK.module);
            assert_eq!(accounting_first, accounting_last);
            assert!(risk::selected(&accounting_last));
            assert_eq!(catalog.unsupported(&accounting_last), None);

            // Registering tokens is independent of accounting. Keep every original
            // binding and use this family's native services in both activation orders.
            let tokens = additions::SCCP_TOKEN_REGISTRATION;
            let registered = select(&accounting, tokens.module);
            assert_eq!(registered.bindings.len(), accounting.bindings.len() + 1);
            assert!(
                accounting
                    .bindings
                    .iter()
                    .all(|b| registered.bindings.contains(b))
            );
            let binding = registered
                .bindings
                .iter()
                .find(|b| b.wire_id == tokens.instructions[0])
                .unwrap();
            assert_eq!(
                catalog.native_module(&binding.implementation),
                Some(tokens.module)
            );
            assert_eq!(
                registered.installed_storage.len(),
                accounting.installed_storage.len() + 1
            );
            assert_eq!(catalog.unsupported(&registered), None);
            let consent_first = select(&accounting_first, tokens.module);
            assert_eq!(
                consent_first,
                select(&registered, additions::DEFERRED_CONSENT.module)
            );
            assert_eq!(catalog.unsupported(&consent_first), None);
            assert_eq!(
                registered,
                select(&select(before, tokens.module), SCCP_RISK.module)
            );
        }
    }

    #[test]
    fn only_a_release_with_the_verifier_can_attest_its_exact_selection() {
        let existing = release_catalog().unwrap();
        let mut next = existing.clone();
        let network = SccpNetworkV1::EthereumMainnet;
        let profiles = [
            ETHEREUM_MAINNET,
            ETHEREUM_MAINNET.with_supported_until_epoch(ETHEREUM_MAINNET.supported_until_epoch + 1),
        ];
        let catalog = SccpLcProfileCatalogV1 {
            ethereum: &profiles,
            ..SccpLcProfileCatalogV1::compiled()
        };
        next.publish_sccp_profiles(&catalog).unwrap();
        let profile = SccpLcProfileRefV1 {
            version: 2,
            profile_hash: profiles[1].profile_hash(),
        };
        let current = &existing.baseline;
        let root = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
            [0x21; 32],
        )));
        let id = descriptor(current.services_profile, network, profile)
            .id()
            .unwrap();
        let (module, _, _) = next
            .sccp_verifiers()
            .find(|(_, _, entry)| *entry == id)
            .unwrap();
        let draft = next
            .sccp_activation(module, current, &existing.definitions, root, 42, [7; 32])
            .unwrap();
        let successor = draft
            .apply(current, &existing.definitions)
            .unwrap()
            .selection;
        assert!(!selected(current, network, profile));
        assert!(selected(&successor, network, profile));
        let mut restricted = successor.clone();
        restricted.restrictions.push(RestrictionEntryV1 {
            definition: id,
            restriction: RestrictionV1::Disabled(42),
        });
        restricted.restrictions.sort_unstable();
        assert!(!selected(&restricted, network, profile));
        assert!(!selected(&successor, SccpNetworkV1::BscMainnet, profile));
        assert!(!selected(
            &successor,
            network,
            SccpLcProfileRefV1 {
                profile_hash: [1; 32],
                ..profile
            }
        ));
        assert_eq!(existing.unsupported(&successor), Some(id));
        assert_eq!(next.unsupported(&successor), None);
        let consent = next
            .activation(
                additions::DEFERRED_CONSENT.module,
                &successor,
                &next.definitions,
                root,
                52,
                [1; 32],
            )
            .unwrap()
            .apply(&successor, &next.definitions)
            .unwrap()
            .selection;
        assert!(selected(&consent, network, profile));
        let lifecycle = crate::runtime::lifecycle_activation::from_selection(
            next.clone(),
            &successor,
            &next.definitions,
            root,
            52,
            [2; 32],
        )
        .unwrap()
        .apply(&successor, &next.definitions)
        .unwrap()
        .selection;
        assert!(selected(&lifecycle, network, profile));
        // The very same draft must wait for every validator at the activation boundary.
        // A quorum is insufficient. Each incoming validator must also attest.
        let id = draft.id().unwrap();
        let mut record = ChangeSetRecordV1 {
            change_set: draft.clone(),
            support_window_blocks: std::num::NonZeroU64::MIN,
            status: ChangeSetStatusV1::Scheduled,
            proposed_ms: 0,
            approved_height: 1,
            approved_ms: 0,
            notice: RuntimeNoticeV1 {
                blocks: 1,
                ms: 1000,
                approval_cushion_ms: 0,
            },
            attestations: Vec::new(),
        };
        assert_eq!(record.support_window_end(), Some(43));
        let validators: Vec<_> = (1..=4)
            .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519))
            .collect();
        let mut committee: Vec<_> = validators
            .iter()
            .map(|pair| pair.public_key().clone())
            .collect();
        for pair in validators {
            assert!(!crate::runtime::change_set::ready(
                &record, id, 42, 1_000, &committee
            ));
            let signed = SupportAttestationV1 {
                network: root,
                root: draft.root,
                change_set: id,
                predecessor: draft.predecessor,
                successor: draft.successor,
                tested_checkpoint: 1,
                valid_from: 1,
                valid_until: 43,
                release: [2; 32],
                validator: pair.public_key().clone(),
            }
            .sign(pair.private_key())
            .unwrap();
            crate::runtime::change_set::check_attestation(&record, id, &signed, &committee)
                .unwrap();
            crate::runtime::change_set::record_attestation(&mut record, signed);
        }
        assert!(!crate::runtime::change_set::ready(
            &record, id, 42, 999, &committee
        ));
        assert!(crate::runtime::change_set::ready(
            &record, id, 42, 1_000, &committee
        ));
        committee[0] = KeyPair::from_seed(vec![5; 32], Algorithm::Ed25519)
            .public_key()
            .clone();
        assert!(!crate::runtime::change_set::ready(
            &record, id, 42, 1_000, &committee
        ));
        assert!(
            next.sccp_activation(module, &successor, &next.definitions, root, 43, [7; 32])
                .is_err()
        );
    }
}
