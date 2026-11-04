//! Separate institutional service definitions. No production account selector is implicit.
use super::*;
use iroha_data_model::institutional_fee::{
    InstitutionalFeeWindowPolicyV1, institutional_fee_service_reference_v1, protocol_descriptor_v1,
    selector_descriptor_v1,
};

/// Native protocol implementation module.
pub const MODULE: &str = "iroha.institutional_fee.payment.v1";
/// Separate instruction interfaces; none is in the frozen baseline.
pub const WIRE_IDS: &[&str] = &[
    "iroha.institutional_fee.propose_payment.v1",
    "iroha.institutional_fee.approve_payment.v1",
    "iroha.institutional_fee.cancel_payment.v1",
];
/// Canonical tables installed only by a governed protocol activation.
pub const TABLES: &[&str] = &[
    "world.institutional_fee_proposals_v1",
    "world.institutional_fee_receipts_v1",
    "world.institutional_fee_heads_v1",
];
/// Published fixed definitions; publication alone grants no execution authority.
#[derive(Clone, Debug, Default)]
pub struct InstitutionalProtocolInventory {
    /// Fixed native interfaces, by exact wire ID.
    pub interfaces: BTreeMap<&'static str, DefinitionId>,
    /// Fixed native storage, by canonical field identity.
    pub storage: BTreeMap<&'static str, DefinitionId>,
}
/// Exact source-qualified candidate. The known transfer checker must use this complete map.
#[derive(Clone, Debug)]
pub struct InstitutionalProtocolDefinitions {
    /// Original selected execution service profile.
    pub old_services: DefinitionId,
    /// New profile: only its fees entry differs.
    pub new_services: DefinitionId,
    /// Immutable source-qualified selector parameter definition.
    pub selector_definition_id: DefinitionId,
    /// Fixed immutable protocol declaration parameter.
    pub protocol_definition_id: DefinitionId,
    /// Exact complete source-qualified selector.
    pub selector: InstitutionalFeeWindowPolicyV1,
    /// New protocol implementation, under the new service profile only.
    pub implementation: DefinitionId,
    /// Exact old implementation to new implementation mapping, never module-name matching.
    pub implementation_rebindings: BTreeMap<DefinitionId, DefinitionId>,
    /// Original native module identities for the exact mapped implementations.
    pub frozen_module_mapping: BTreeMap<DefinitionId, String>,
}
fn fail(reason: impl Into<String>) -> CatalogError {
    CatalogError::Addition {
        module: MODULE.into(),
        reason: reason.into(),
    }
}

pub(super) fn publish_fixed(
    catalog: &mut ReleaseCatalog,
    shared: &Shared,
    fields: &BTreeMap<&'static str, (&'static Field, StorageDescriptorV1)>,
    payloads: &BTreeMap<&'static str, std::borrow::Cow<'static, str>>,
) -> Result<(), CatalogError> {
    let mut inventory = InstitutionalProtocolInventory::default();
    for field in TABLES {
        let (_, descriptor) = fields
            .get(field)
            .ok_or_else(|| fail(format!("missing compiled table {field}")))?;
        if !matches!(descriptor.shape, StorageShapeV1::Table { .. })
            || !WORLD_FIELDS.iter().any(|top| top.id == *field)
        {
            return Err(fail(format!(
                "institutional storage {field} must be a top-level table"
            )));
        }
        let mut descriptor = descriptor.clone();
        descriptor.invariants = addition_digest(MODULE, &[b"storage", field.as_bytes()]);
        let id = catalog.publish(DefinitionDescriptorV1::Storage(descriptor))?;
        catalog.world_storage.insert(field, id);
        inventory.storage.insert(field, id);
    }
    for wire in WIRE_IDS {
        let payload = payloads
            .get(wire)
            .ok_or_else(|| fail(format!("missing compiled instruction {wire}")))?;
        let id = catalog.publish(DefinitionDescriptorV1::Interface(InterfaceDescriptorV1 {
            wire_id: (*wire).into(),
            payload: SchemaV1::Codec(format!("norito:{payload}@{}", shared.layout)),
            rejection_codes: Vec::new(),
            events: vec![shared.event],
            metering_class: BASELINE_METERING.into(),
            contract_statement: addition_digest(MODULE, &[b"interface", wire.as_bytes()]),
        }))?;
        inventory.interfaces.insert(wire, id);
    }
    catalog.publish(protocol_descriptor_v1().map_err(|e| fail(e.to_string()))?)?;
    catalog.institutional_payment = inventory;
    Ok(())
}

impl ReleaseCatalog {
    /// Consume the immutable, reviewed selector source compiled into this release.
    /// `null` deliberately qualifies no institutional accounts. This is not a runtime
    /// configuration switch: changing the file changes the source/release identity and
    /// publication still requires a separately governed activation.
    pub(super) fn with_institutional_source_input(
        &self,
        bytes: &[u8],
    ) -> Result<Self, CatalogError> {
        if bytes.len() > 64 * 1024 {
            return Err(fail("compiled institutional selector exceeds 64 KiB"));
        }
        let selector: Option<InstitutionalFeeWindowPolicyV1> = norito::json::from_slice(bytes)
            .map_err(|error| {
                fail(format!(
                    "compiled institutional selector is invalid: {error}"
                ))
            })?;
        match selector {
            Some(selector) => self.with_institutional_selector(selector),
            None => Ok(self.clone()),
        }
    }

    /// Build an explicit source-qualified candidate without changing the baseline or any root.
    ///
    /// Production `release_catalog()` consumes the reviewed `institutional_selector.json` source
    /// through this builder. Its default `null` qualifies no accounts; a release must compile an
    /// explicit nonempty selector before it can attest or execute that governed activation.
    /// Published arbitrary descriptors are never accepted as code.
    /// # Errors
    /// Invalid selector, duplicate qualification, unknown/non-native old implementation or invalid definition.
    pub fn with_institutional_selector(
        &self,
        selector: InstitutionalFeeWindowPolicyV1,
    ) -> Result<Self, CatalogError> {
        selector.validate().map_err(fail)?;
        if self.institutional_protocol.is_some() {
            return Err(fail("candidate already has an institutional selector"));
        }
        let mut catalog = self.clone();
        let old_services = self.baseline.services_profile;
        let Some(DefinitionDescriptorV1::ServicesProfile(mut service)) =
            self.definitions.get(&old_services).cloned()
        else {
            return Err(fail("baseline services descriptor is missing"));
        };
        let fee = service
            .services
            .iter_mut()
            .find(|entry| entry.name == "fees")
            .ok_or_else(|| fail("fee service absent"))?;
        fee.reference_closure = institutional_fee_service_reference_v1();
        let new_services = catalog.publish(DefinitionDescriptorV1::ServicesProfile(service))?;
        let selector_definition_id =
            catalog.publish(selector_descriptor_v1(&selector).map_err(|e| fail(e.to_string()))?)?;
        let protocol_definition_id =
            catalog.publish(protocol_descriptor_v1().map_err(|e| fail(e.to_string()))?)?;
        let mut implementation_rebindings = BTreeMap::new();
        let mut frozen_module_mapping = BTreeMap::new();
        let tables: Vec<_> = catalog
            .institutional_payment
            .storage
            .values()
            .copied()
            .collect();
        let interfaces: Vec<_> = catalog
            .institutional_payment
            .interfaces
            .values()
            .copied()
            .collect();
        for (old_id, descriptor) in &self.definitions {
            let DefinitionDescriptorV1::Implementation(original) = descriptor else {
                continue;
            };
            if original.services_profile != old_services {
                return Err(fail(
                    "unmapped implementation uses another services profile",
                ));
            }
            let ImplementationCodeV1::Native { module, .. } = &original.code else {
                return Err(fail(
                    "unmapped IVM implementation requires separate qualification",
                ));
            };
            let mut implementation = original.clone();
            implementation.code = ImplementationCodeV1::Native {
                module: format!("{module}.institutional_fee_services.v1"),
                reference_closure: addition_digest(MODULE, &[b"mapped-implementation", &old_id.0]),
            };
            implementation.services_profile = new_services;
            implementation.reads = sorted(
                implementation
                    .reads
                    .into_iter()
                    .chain(tables.iter().copied())
                    .collect(),
            );
            implementation.writes = sorted(
                implementation
                    .writes
                    .into_iter()
                    .chain(tables.iter().copied())
                    .collect(),
            );
            implementation.scans = sorted(
                implementation
                    .scans
                    .into_iter()
                    .chain(tables.iter().copied())
                    .collect(),
            );
            implementation.parameters = sorted(
                implementation
                    .parameters
                    .into_iter()
                    .chain([selector_definition_id, protocol_definition_id])
                    .collect(),
            );
            // Only the generic native bundle can dispatch arbitrary selected instructions
            // through multisig/trigger execution. Specific unchanged addition handlers do not
            // gain fictitious calls to the new institutional family.
            if module == BASELINE_MODULE {
                implementation.invokes = sorted(
                    implementation
                        .invokes
                        .into_iter()
                        .chain(interfaces.iter().copied())
                        .collect(),
                );
            }
            let new_id = catalog.publish(DefinitionDescriptorV1::Implementation(implementation))?;
            implementation_rebindings.insert(*old_id, new_id);
            frozen_module_mapping.insert(new_id, module.clone());
        }
        let baseline_impl = self
            .baseline
            .bindings
            .first()
            .ok_or_else(|| fail("baseline has no instruction binding"))?
            .implementation;
        let DefinitionDescriptorV1::Implementation(mut implementation) = self
            .definitions
            .get(&baseline_impl)
            .cloned()
            .ok_or_else(|| fail("baseline implementation missing"))?
        else {
            return Err(fail("baseline implementation kind differs"));
        };
        implementation.entrypoint = EntrypointV1::Instructions(sorted(interfaces.clone()));
        implementation.code = ImplementationCodeV1::Native {
            module: MODULE.into(),
            reference_closure: addition_digest(MODULE, &[b"implementation"]),
        };
        implementation.services_profile = new_services;
        implementation.reads = sorted(
            self.baseline
                .installed_storage
                .iter()
                .copied()
                .chain(tables.iter().copied())
                .collect(),
        );
        implementation.writes = implementation.reads.clone();
        implementation.scans = implementation.reads.clone();
        implementation.parameters = sorted(
            implementation
                .parameters
                .into_iter()
                .chain([selector_definition_id, protocol_definition_id])
                .collect(),
        );
        // Approval calls the selected native Transfer exactly once. Proposal and cancellation
        // invoke no other instruction; none invokes its own admission interface.
        let transfer = self
            .baseline
            .bindings
            .iter()
            .find(|binding| binding.wire_id == "iroha.transfer")
            .ok_or_else(|| fail("baseline native Transfer interface is absent"))?
            .interface;
        implementation.invokes = vec![transfer];
        let implementation =
            catalog.publish(DefinitionDescriptorV1::Implementation(implementation))?;
        catalog.institutional_protocol = Some(InstitutionalProtocolDefinitions {
            old_services,
            new_services,
            selector_definition_id,
            protocol_definition_id,
            selector,
            implementation,
            implementation_rebindings,
            frozen_module_mapping,
        });
        Ok(catalog)
    }
}

impl ReleaseCatalog {
    /// Draft the exact selected institutional transition without changing ledger state.
    ///
    /// Existing retained completion closures and implementation restrictions are refused: their
    /// original identities/timestamps cannot be silently rewritten by this source candidate.
    /// Runtime obligation admission additionally verifies the known fee-history transfer.
    /// # Errors
    /// No explicit selector, mismatched network/services, unknown implementation, restricted or
    /// retained original implementation, invalid successor closure, or noncanonical publication.
    pub fn institutional_activation(
        &self,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        use iroha_data_model::runtime::{definition::RestrictionV1, lifecycle::RestrictionKindV1};
        let candidate = self
            .institutional_protocol
            .as_ref()
            .ok_or_else(|| fail("no source-qualified institutional selector"))?;
        if network != candidate.selector.network_id
            || current.services_profile != candidate.old_services
        {
            return Err(fail(
                "institutional activation requires exact original services and network",
            ));
        }
        if !current.completion_closures.is_empty() {
            return Err(fail(
                "retained completion closures require separate exact transfer qualification",
            ));
        }
        current.check_closure(published)?;
        let mut successor = current.clone();
        let mut transitions = Vec::new();
        let mut replacements = BTreeMap::new();
        for old in &current.active {
            let Some(DefinitionDescriptorV1::Implementation(_)) = published.definition(old) else {
                continue;
            };
            let new = *candidate
                .implementation_rebindings
                .get(old)
                .ok_or_else(|| {
                    fail("selected implementation has no exact compiled services transfer")
                })?;
            if current.restrictions.iter().any(|r| r.definition == *old) {
                return Err(fail(
                    "original implementation restriction timestamp requires separate transfer qualification",
                ));
            }
            if published.definition(old) != self.definitions.get(old) {
                return Err(fail(
                    "original implementation descriptor differs from compiled source",
                ));
            }
            replacements.insert(*old, new);
            transitions.push(SelectionTransitionV1::Restrict {
                definition: *old,
                restriction: RestrictionKindV1::Disabled,
            });
            transitions.push(SelectionTransitionV1::Deactivate(*old));
            transitions.push(SelectionTransitionV1::Activate(new));
        }
        if replacements.is_empty() {
            return Err(fail("selection has no mapped native implementation"));
        }
        successor.active = sorted(
            successor
                .active
                .iter()
                .map(|id| replacements.get(id).copied().unwrap_or(*id))
                .collect(),
        );
        for binding in &mut successor.bindings {
            binding.implementation = *replacements
                .get(&binding.implementation)
                .ok_or_else(|| fail("binding has no exact mapped implementation"))?;
            transitions.push(SelectionTransitionV1::Bind(binding.clone()));
        }
        for id in self.institutional_payment.storage.values() {
            if current.installed_storage.contains(id) {
                return Err(fail(
                    "institutional table already installed before protocol activation",
                ));
            }
            successor.installed_storage.push(*id);
            transitions.push(SelectionTransitionV1::InstallStorage(*id));
        }
        successor.installed_storage = sorted(successor.installed_storage);
        for id in self
            .institutional_payment
            .interfaces
            .values()
            .copied()
            .chain([
                candidate.implementation,
                candidate.selector_definition_id,
                candidate.protocol_definition_id,
            ])
        {
            if current.active.contains(&id) {
                return Err(fail("institutional definition already active"));
            }
            successor.active.push(id);
            transitions.push(SelectionTransitionV1::Activate(id));
        }
        successor.active = sorted(successor.active);
        for (wire, interface) in &self.institutional_payment.interfaces {
            let binding = BindingV1 {
                wire_id: (*wire).into(),
                interface: *interface,
                implementation: candidate.implementation,
            };
            successor.bindings.push(binding.clone());
            transitions.push(SelectionTransitionV1::Bind(binding));
        }
        successor.bindings.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
        successor.services_profile = candidate.new_services;
        transitions.push(SelectionTransitionV1::SetServicesProfile(
            candidate.new_services,
        ));
        // Unchanged interface restrictions retain their original complete native timestamps.
        if successor.restrictions.iter().any(|r| {
            matches!(r.restriction, RestrictionV1::Disabled(_))
                && replacements.contains_key(&r.definition)
        }) {
            return Err(fail(
                "mapped implementation retained an unmapped restriction",
            ));
        }
        successor.check_closure(&self.definitions)?;
        let selected: BTreeSet<_> = successor
            .active
            .iter()
            .chain(&successor.installed_storage)
            .copied()
            .chain([
                successor.kernel,
                successor.commitment_profile,
                successor.services_profile,
            ])
            .collect();
        let publish = selected
            .into_iter()
            .filter(|id| published.definition(id).is_none())
            .map(|id| self.definitions[&id].clone())
            .collect();
        let change = ChangeSetV1 {
            network,
            root: RootScopeV1::Universal,
            predecessor: current.id()?,
            successor: successor.id()?,
            effective_height,
            publish,
            transitions,
            qualification,
        };
        change
            .apply(current, published)
            .map_err(|e| fail(e.to_string()))?;
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::account::{AccountId, MultisigMember, MultisigPolicy};
    fn selector() -> InstitutionalFeeWindowPolicyV1 {
        let members = [21, 22]
            .map(|seed| {
                MultisigMember::new(
                    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                        .unwrap()
                        .public_key()
                        .clone(),
                    1,
                )
                .unwrap()
            })
            .to_vec();
        InstitutionalFeeWindowPolicyV1 {
            schema_version: 1,
            network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"qualified-fixture",
            ))),
            max_approval_window_ms: 86_400_000,
            institutional_multisig_accounts: vec![AccountId::new_multisig(
                MultisigPolicy::new(2, members).unwrap(),
            )],
        }
    }
    #[test]
    fn compiled_selector_uses_exact_bounded_source_and_preserves_native_handlers() {
        let original = ReleaseCatalog::build_from(additions::ADDITIONS).unwrap();
        assert!(
            original
                .with_institutional_source_input(b"null")
                .unwrap()
                .institutional_protocol
                .is_none()
        );
        let input = norito::json::to_vec(&Some(selector())).unwrap();
        let candidate = original.with_institutional_source_input(&input).unwrap();
        let direct = original.with_institutional_selector(selector()).unwrap();
        assert_eq!(candidate.definitions, direct.definitions);
        assert_eq!(candidate.baseline, original.baseline);
        let protocol = candidate.institutional_protocol.as_ref().unwrap();
        for (old, new) in &protocol.implementation_rebindings {
            assert_eq!(candidate.native_module(new), original.native_module(old));
        }
        assert_eq!(
            candidate.native_module(&protocol.implementation),
            Some(MODULE)
        );
        for invalid in [
            b"{}".to_vec(),
            b"null null".to_vec(),
            vec![b' '; 64 * 1024 + 1],
        ] {
            assert!(original.with_institutional_source_input(&invalid).is_err());
        }
        let mut invalid = selector();
        invalid.max_approval_window_ms = 60_000;
        assert!(
            original
                .with_institutional_source_input(&norito::json::to_vec(&Some(invalid)).unwrap())
                .is_err()
        );
    }

    #[test]
    fn explicit_candidate_preserves_every_frozen_baseline_definition() {
        let original = ReleaseCatalog::build().unwrap();
        assert!(original.institutional_protocol.is_none());
        let candidate = original.with_institutional_selector(selector()).unwrap();
        assert_eq!(candidate.baseline, original.baseline);
        assert_eq!(candidate.baseline_id, original.baseline_id);
        for id in &original.baseline_definitions {
            assert_eq!(candidate.definitions[id], original.definitions[id]);
        }
        for id in original
            .institutional_payment
            .storage
            .values()
            .chain(original.institutional_payment.interfaces.values())
        {
            assert!(!original.baseline_definitions.contains(id));
        }
        let protocol = candidate.institutional_protocol.as_ref().unwrap();
        let DefinitionDescriptorV1::ServicesProfile(old) =
            &candidate.definitions[&protocol.old_services]
        else {
            panic!()
        };
        let DefinitionDescriptorV1::ServicesProfile(new) =
            &candidate.definitions[&protocol.new_services]
        else {
            panic!()
        };
        assert_eq!(old.services.len(), new.services.len());
        for (a, b) in old.services.iter().zip(&new.services) {
            assert_eq!(a.name, b.name);
            if a.name == "fees" {
                assert_ne!(a.reference_closure, b.reference_closure);
            } else {
                assert_eq!(a, b);
            }
        }
        for (old, new) in &protocol.implementation_rebindings {
            let DefinitionDescriptorV1::Implementation(a) = &candidate.definitions[old] else {
                panic!()
            };
            let DefinitionDescriptorV1::Implementation(b) = &candidate.definitions[new] else {
                panic!()
            };
            assert_ne!(a.code, b.code);
            assert_eq!(a.entrypoint, b.entrypoint);
            assert_eq!(b.services_profile, protocol.new_services);
        }
    }
    #[test]
    fn candidate_activation_is_closed_and_refuses_unknown_or_restricted_predecessors() {
        let source = ReleaseCatalog::build().unwrap();
        let policy = selector();
        let network = policy.network_id;
        let candidate = source.with_institutional_selector(policy).unwrap();
        let published: BTreeMap<_, _> = source
            .baseline_definitions
            .iter()
            .map(|id| (*id, source.definitions[id].clone()))
            .collect();
        let change = candidate
            .institutional_activation(&source.baseline, &published, network, 10, [8; 32])
            .unwrap();
        let result = change.apply(&source.baseline, &published).unwrap();
        result
            .selection
            .check_closure(&candidate.definitions)
            .unwrap();
        assert_eq!(
            result.selection.services_profile,
            candidate
                .institutional_protocol
                .as_ref()
                .unwrap()
                .new_services
        );
        let mut restricted = source.baseline.clone();
        restricted
            .restrictions
            .push(iroha_data_model::runtime::definition::RestrictionEntryV1 {
                definition: source.baseline.bindings[0].implementation,
                restriction: iroha_data_model::runtime::definition::RestrictionV1::AdmissionClosed(
                    3,
                ),
            });
        assert!(
            candidate
                .institutional_activation(&restricted, &published, network, 10, [8; 32])
                .is_err()
        );
        let mut invalid = selector();
        invalid.institutional_multisig_accounts.clear();
        assert!(source.with_institutional_selector(invalid).is_err());
        assert!(
            source
                .institutional_activation(&source.baseline, &published, network, 10, [8; 32])
                .is_err()
        );
    }
}
