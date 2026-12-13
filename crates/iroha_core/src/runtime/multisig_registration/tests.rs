use super::*;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    runtime::definition::{BindingV1, RestrictionEntryV1, RestrictionV1},
};

use crate::runtime::catalog::additions::{
    CHILD_ADMIN, DEFERRED_CONSENT, IVM_C10, KAGEMUSHA_SPARTAN, NATIVE_ESCROW_CAPTURE,
    RESTRICTED_DATASPACE_READ, RUNTIME_LIFECYCLE,
};

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([7; 32])))
}

fn activate(
    catalog: &ReleaseCatalog,
    module: &str,
    before: &RootSelectionV1,
) -> Result<RootSelectionV1, CatalogError> {
    Ok(catalog
        .activation(module, before, &catalog.definitions, network(), 50, [9; 32])?
        .apply(before, &catalog.definitions)
        .expect("a drafted activation applies")
        .selection)
}

fn bound(selection: &RootSelectionV1) -> &BindingV1 {
    selection
        .bindings
        .iter()
        .find(|binding| binding.wire_id == CustomInstruction::WIRE_ID)
        .expect("every root binds the multisig instructions")
}

/// Every native family of the release, and the selection the Taira activation installed: Ironwood
/// with Time under the repair kernel.
fn families(catalog: &ReleaseCatalog) -> Vec<RootSelectionV1> {
    let ironwood = catalog
        .ironwood
        .as_ref()
        .expect("compiled Ironwood")
        .selection
        .clone();
    let combined = catalog
        .clone()
        .lifecycle_successor(&ironwood)
        .expect("Ironwood with Time");
    let mut taira = combined.clone();
    taira.kernel = crate::runtime::ironwood::taira_repaired_chain(network())
        .expect("repaired predecessor")
        .0
        .kernel;
    vec![
        catalog.baseline.clone(),
        catalog.lifecycle.clone(),
        ironwood,
        combined,
        taira,
    ]
}

#[test]
fn the_successor_rebinds_only_the_multisig_envelope_of_every_family() {
    let catalog = crate::runtime::release_catalog().expect("release catalog");
    for before in families(catalog) {
        assert!(!selected(&before));
        let after = activate(catalog, MULTISIG_REGISTRATION.module, &before).expect("activation");
        assert!(selected(&after));
        assert_eq!(catalog.unsupported(&after), None);
        assert_eq!(after.installed_storage, before.installed_storage);
        assert_eq!(after.services_profile, before.services_profile);
        assert_eq!(after.kernel, before.kernel);
        assert_eq!(after.commitment_profile, before.commitment_profile);
        for (old, new) in before.bindings.iter().zip(&after.bindings) {
            if old.wire_id == CustomInstruction::WIRE_ID {
                assert_eq!(old.interface, new.interface);
                assert_ne!(old.implementation, new.implementation);
            } else {
                assert_eq!(old, new);
            }
        }
        let DefinitionDescriptorV1::Implementation(predecessor) =
            &catalog.definitions[&bound(&before).implementation]
        else {
            panic!("native bundle")
        };
        let DefinitionDescriptorV1::Implementation(successor) =
            &catalog.definitions[&bound(&after).implementation]
        else {
            panic!("native successor")
        };
        let mut restored = successor.clone();
        restored.code = predecessor.code.clone();
        restored.entrypoint = predecessor.entrypoint.clone();
        assert_eq!(&restored, predecessor);
        assert!(activate(catalog, MULTISIG_REGISTRATION.module, &after).is_err());
    }
}

#[test]
fn the_successor_composes_with_the_other_additions_in_both_orders() {
    let catalog = crate::runtime::release_catalog().expect("release catalog");
    for family in families(catalog) {
        for module in [
            RESTRICTED_DATASPACE_READ.module,
            RUNTIME_LIFECYCLE.module,
            DEFERRED_CONSENT.module,
            NATIVE_ESCROW_CAPTURE.module,
            IVM_C10.module,
            CHILD_ADMIN.module,
            KAGEMUSHA_SPARTAN.module,
        ] {
            let Ok(other) = activate(catalog, module, &family) else {
                // Some services additions require an earlier one; the order below covers them.
                continue;
            };
            let after = activate(catalog, MULTISIG_REGISTRATION.module, &other)
                .unwrap_or_else(|error| panic!("{module} first: {error}"));
            let first =
                activate(catalog, MULTISIG_REGISTRATION.module, &family).expect("activation");
            let before = activate(catalog, module, &first)
                .unwrap_or_else(|error| panic!("{module} second: {error}"));
            assert!(selected(&after) && selected(&before), "{module}");
            assert_eq!(after, before, "{module}");
        }
    }
}

#[test]
fn the_successor_composes_after_every_native_service() {
    let catalog = crate::runtime::release_catalog().expect("release catalog");
    for family in families(catalog) {
        let mut selection = family;
        for module in [
            DEFERRED_CONSENT.module,
            NATIVE_ESCROW_CAPTURE.module,
            IVM_C10.module,
        ] {
            selection = activate(catalog, module, &selection)
                .unwrap_or_else(|error| panic!("{module}: {error}"));
        }
        let after =
            activate(catalog, MULTISIG_REGISTRATION.module, &selection).expect("activation");
        assert!(selected(&after));
        assert_eq!(catalog.unsupported(&after), None);
    }
}

#[test]
fn the_successor_keeps_the_containment_of_its_predecessor() {
    let catalog = crate::runtime::release_catalog().expect("release catalog");
    let mut before = catalog.baseline.clone();
    before.restrictions.push(RestrictionEntryV1 {
        definition: bound(&before).implementation,
        restriction: RestrictionV1::AdmissionClosed(20),
    });
    let after = activate(catalog, MULTISIG_REGISTRATION.module, &before).expect("activation");
    assert!(after.restrictions.contains(&RestrictionEntryV1 {
        definition: bound(&after).implementation,
        restriction: RestrictionV1::AdmissionClosed(50),
    }));
    before.restrictions[0].restriction = RestrictionV1::AdmissionClosed(60);
    assert!(activate(catalog, MULTISIG_REGISTRATION.module, &before).is_err());
}

#[test]
fn an_unknown_predecessor_has_no_successor() {
    let mut catalog = crate::runtime::release_catalog()
        .expect("release catalog")
        .clone();
    let mut before = catalog.baseline.clone();
    let DefinitionDescriptorV1::Implementation(mut foreign) =
        catalog.definitions[&bound(&before).implementation].clone()
    else {
        panic!("native bundle")
    };
    foreign.code = ImplementationCodeV1::Native {
        module: "iroha.unqualified.multisig_bundle".into(),
        reference_closure: [77; 32],
    };
    let descriptor = DefinitionDescriptorV1::Implementation(foreign);
    let foreign = descriptor.id().expect("identity");
    catalog.definitions.insert(foreign, descriptor);
    for binding in &mut before.bindings {
        binding.implementation = foreign;
    }
    assert!(for_selection(&catalog, &before).is_err());
    before
        .bindings
        .retain(|binding| binding.wire_id != CustomInstruction::WIRE_ID);
    assert!(for_selection(&catalog, &before).is_err());
    assert!(!selected(&before));
}

/// A running four-validator chain moves from the frozen baseline to the successor at a block
/// boundary: the takeover that commits before the boundary is refused after it.
///
/// Only the approved change-set record and the leases are fixture setup. The all-validator
/// attestations, the activation hook, signed transactions, execution and finality are the
/// production path.
#[test]
fn a_certified_chain_refuses_the_takeover_on_both_sides_of_the_activation() {
    use crate::{
        runtime::change_set,
        state::{World, WorldReadOnly as _},
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        Registrable as _,
        account::{Account, AccountAddress, MultisigMember, MultisigPolicy, rekey::AccountAlias},
        isi::InstructionBox,
        runtime::lifecycle::{
            ChangeSetRecordV1, ChangeSetStatusV1, RuntimeNoticeV1, SupportAttestationV1,
            committee_digest,
        },
        sns::{NameControllerV1, NameRecordV1, NameSelectorV1},
    };
    use iroha_executor_data_model::isi::multisig::{MultisigRegister, MultisigSpec};
    use iroha_model_base::{metadata::Metadata, topology::DataSpaceId};
    use mv::storage::StorageReadOnly as _;
    use std::{collections::BTreeMap, num::NonZeroU64};

    fn key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("fixture key")
    }
    fn account(seed: u8) -> AccountId {
        AccountId::new(key(seed).public_key().clone())
    }
    fn spec(signatory: u8) -> MultisigSpec {
        let member = MultisigMember::new(key(signatory).public_key().clone(), 1).expect("member");
        MultisigSpec::new(
            MultisigPolicy::new(1, vec![member]).expect("policy"),
            NonZeroU64::new(60_000).expect("TTL"),
        )
    }
    fn selector(label: &str) -> NameSelectorV1 {
        crate::sns::selector_for_account_alias(
            &AccountAlias::new(
                label.parse().expect("alias label"),
                None,
                DataSpaceId::UNIVERSAL,
            ),
            &iroha_data_model::nexus::DataSpaceCatalog::default(),
        )
        .expect("alias selector")
    }
    fn lease_owner(chain: &CertifiedTestChain, label: &str) -> AccountId {
        let view = chain.state().view();
        let bytes = view
            .world()
            .smart_contract_state()
            .get(&crate::sns::record_storage_key(&selector(label)))
            .expect("alias lease")
            .clone();
        <NameRecordV1 as norito::codec::DecodeAll>::decode_all(&mut bytes.as_slice())
            .expect("canonical alias lease")
            .owner
    }
    const MALLORY: u8 = 0xA1;
    const FIRST_VICTIM: u8 = 0xB1;
    const SECOND_VICTIM: u8 = 0xB2;

    let mut world = World::with(
        [],
        [Account::new(account(MALLORY)).build(&account(MALLORY))],
        [],
    );
    for (label, victim) in [("first", FIRST_VICTIM), ("second", SECOND_VICTIM)] {
        let owner = account(victim);
        let selector = selector(label);
        let address = AccountAddress::from_account_id(&owner).expect("owner address");
        let record = NameRecordV1::new(
            selector.clone(),
            owner,
            vec![NameControllerV1::account(&address)],
            0,
            0,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            Metadata::default(),
        );
        world.smart_contract_state_mut_for_testing().insert(
            crate::sns::record_storage_key(&selector),
            norito::codec::Encode::encode(&record),
        );
    }
    let mut chain =
        CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).expect("signed genesis");
    let submit = |chain: &mut CertifiedTestChain, register: MultisigRegister| {
        let at = 1_000 + chain.height() * 1_000;
        let signed = chain.sign(&key(MALLORY), vec![InstructionBox::from(register)], at - 1);
        chain.commit_at(at, vec![signed]) == vec![true]
    };
    let takeover =
        |victim: u8, signatory: u8| MultisigRegister::new(account(victim), None, spec(signatory));

    // The frozen baseline refuses the foreign anchor too: no selection rekeys a
    // registration's anchor (`specs/account_id_commitment.md` section 7.3).
    assert!(!submit(&mut chain, takeover(FIRST_VICTIM, MALLORY)));
    assert_eq!(lease_owner(&chain, "first"), account(FIRST_VICTIM));
    for absent in [account(FIRST_VICTIM), spec(MALLORY).account_id()] {
        assert!(
            chain
                .state()
                .view()
                .world()
                .accounts()
                .get(&absent)
                .is_none()
        );
    }

    let effective_height = chain.height() + 2;
    let change = {
        let view = chain.state().view();
        crate::runtime::release_catalog()
            .expect("release catalog")
            .activation(
                MULTISIG_REGISTRATION.module,
                view.world().runtime_selection(),
                &change_set::PublishedDefinitions(view.world().runtime_definitions()),
                chain.network_id(),
                effective_height,
                [0x84; 32],
            )
            .expect("drafted activation")
    };
    let notice = RuntimeNoticeV1 {
        blocks: 1,
        ms: 0,
        approval_cushion_ms: 0,
    };
    let committee: Vec<_> = chain
        .validators()
        .iter()
        .map(|(peer, _)| peer.public_key().clone())
        .collect();
    let id = {
        let view = chain.state().view();
        change_set::admit(
            &change,
            &chain.network_id(),
            chain.height(),
            notice,
            view.world().runtime_selection(),
            &BTreeMap::new(),
            &change_set::PublishedDefinitions(view.world().runtime_definitions()),
        )
        .expect("admitted change set")
    };
    let mut record = ChangeSetRecordV1 {
        change_set: change.clone(),
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: 0,
        approved_height: chain.height(),
        approved_ms: 0,
        notice,
        attestations: Vec::new(),
    };
    for validator in fixture_keys() {
        let signed = SupportAttestationV1 {
            network: change.network,
            root: change.root,
            change_set: id,
            predecessor: change.predecessor,
            successor: change.successor,
            committee: committee_digest(&committee).expect("committee digest"),
            tested_checkpoint: chain.height(),
            valid_from: chain.height(),
            valid_until: effective_height + 1,
            release: [0x85; 32],
            validator: validator.public_key().clone(),
        }
        .sign(validator.private_key())
        .expect("attestation");
        change_set::record_attestation(&mut record, signed);
    }
    let setup_ms = 1_000 + chain.height() * 1_000;
    chain.setup_world_at(setup_ms, |tx| {
        tx.world.runtime_change_sets.insert(id, record);
    });

    // The block before the boundary still executes the baseline.
    assert!(submit(
        &mut chain,
        MultisigRegister::from_spec(None, spec(MALLORY + 1)),
    ));
    assert_eq!(chain.height(), effective_height - 1);
    assert!(!selected(chain.state().view().world().runtime_selection()));

    // The boundary block activates the successor before it executes the takeover, which
    // stays refused.
    assert!(!submit(&mut chain, takeover(SECOND_VICTIM, MALLORY + 2)));
    assert_eq!(chain.height(), effective_height);
    let status = chain
        .state()
        .view()
        .world()
        .runtime_change_sets()
        .get(&id)
        .expect("recorded change set")
        .status
        .clone();
    assert_eq!(status, ChangeSetStatusV1::Activated(effective_height));
    assert!(selected(chain.state().view().world().runtime_selection()));
    assert_eq!(lease_owner(&chain, "second"), account(SECOND_VICTIM));
    assert!(
        chain
            .state()
            .view()
            .world()
            .accounts()
            .get(&account(SECOND_VICTIM))
            .is_none()
    );

    // Ordinary registration continues under the successor.
    let register = MultisigRegister::from_spec(None, spec(MALLORY + 2));
    let registered = register.account.clone();
    assert!(submit(&mut chain, register));
    assert!(
        chain
            .state()
            .view()
            .world()
            .accounts()
            .get(&registered)
            .is_some()
    );
}
