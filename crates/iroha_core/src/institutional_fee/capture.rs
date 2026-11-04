//! Public synthetic runtime evidence owned only by the separately selected fee service.

use iroha_data_model::{
    NetworkId,
    block::consensus::{ExecKv, ExecWitness},
    execution_witness::ExecutionWitnessKeyTagV1,
    institutional_fee_projection::{
        INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1, InstitutionalAccountEligibilityV1,
        InstitutionalMultisigSpecV1, InstitutionalProtocolStateV1,
        InstitutionalRuntimeSelectionCommitmentV1, InstitutionalSelectedProtocolV1,
        InstitutionalSpecRefusalV1, MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1,
        MAX_INSTITUTIONAL_RUNTIME_COMMITMENT_BYTES_V1,
    },
    runtime::{definition::RestrictionV1, lifecycle::RootScopeV1},
};

use crate::{
    execution_attempt::{ExecutionAttemptError, norito_decode_attempt_error},
    state::WorldReadOnly,
};
use mv::storage::StorageReadOnly as _;

/// The new protocol bounds original registration/metadata before any native decoding. This
/// does not narrow the frozen general multisig codec or registered-account semantics.
const MAX_ORIGINAL_REGISTRATION_BYTES: usize = 64 * 1024;

/// Read one explicitly governed account only, preserving the original native refusal owner.
pub(super) fn account_eligibility(
    world: &impl WorldReadOnly,
    account: &iroha_data_model::account::AccountId,
) -> Result<InstitutionalAccountEligibilityV1, ExecutionAttemptError<String>> {
    use crate::smartcontracts::isi::multisig;
    let unavailable = InstitutionalMultisigSpecV1::Unavailable;
    let key = multisig::multisig_account_state_key(account);
    let multisig_spec = match world.smart_contract_state().get(&key) {
        None => InstitutionalMultisigSpecV1::Missing,
        Some(bytes) if bytes.len() > MAX_ORIGINAL_REGISTRATION_BYTES => {
            unavailable(InstitutionalSpecRefusalV1::Oversize)
        }
        Some(_) => {
            // The original reader also checks both native metadata mirrors. Bound those exact
            // documents before invoking it; unrelated account metadata is neither read nor sent.
            let oversized_metadata = world.account(account).is_ok_and(|original| {
                [multisig::spec_key(), multisig::home_domain_key()]
                    .iter()
                    .filter_map(|key| original.metadata().get(key))
                    .any(|document| document.get().len() > MAX_ORIGINAL_REGISTRATION_BYTES)
            });
            if oversized_metadata {
                unavailable(InstitutionalSpecRefusalV1::Oversize)
            } else {
                match multisig::read_registered_account_state(world, account) {
                    Ok(None) => InstitutionalMultisigSpecV1::Missing,
                    Err(ExecutionAttemptError::Rejected(_)) => {
                        unavailable(InstitutionalSpecRefusalV1::InvalidRegistration)
                    }
                    Err(ExecutionAttemptError::Deferred(owner)) => {
                        return Err(ExecutionAttemptError::Deferred(owner));
                    }
                    Ok(Some(original)) => {
                        let size =
                            norito::canonical_frame_len(&original.spec).map_err(|error| {
                                norito_decode_attempt_error(error, |error| error.to_string())
                            })?;
                        if size > MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1 {
                            unavailable(InstitutionalSpecRefusalV1::Oversize)
                        } else {
                            let canonical_frame = norito::encode_canonical(&original.spec)
                                .map_err(|error| {
                                    norito_decode_attempt_error(error, |error| error.to_string())
                                })?;
                            InstitutionalMultisigSpecV1::Present { canonical_frame }
                        }
                    }
                }
            }
        }
    };
    Ok(InstitutionalAccountEligibilityV1 {
        account_id: account.clone(),
        retail_enrolled: crate::retail_fee::has_protected_enrollment_record(world, account),
        multisig_spec,
    })
}

/// Capture one complete known selection only after native execution has ended.
///
/// The baseline emits no new write. Valid effective containment proves that no new
/// institutional payment may start, without stalling ordinary pricing or cancel recovery.
/// # Errors
/// Any counterfeit reserved-family write, unknown service or inconsistent original selection.
/// Native bounded reads retain an original local refusal instead of publishing an ineligible verdict.
pub(crate) fn capture_runtime_selection(
    world: &impl WorldReadOnly,
    network: NetworkId,
    height: u64,
    now_ms: u64,
    witness: &mut ExecWitness,
) -> Result<(), ExecutionAttemptError<String>> {
    // The baseline has no new witness semantics. Do not inspect, reject, remove or replace
    // any of its recorder bytes; the separately selected service owns the new reservation.
    let Some(protocol) = super::selected_protocol(world)? else {
        return Ok(());
    };
    if witness.writes.iter().any(|entry| {
        entry.key.first() == Some(&(ExecutionWitnessKeyTagV1::InstitutionalRuntimeSelection as u8))
    }) {
        return Err("ordinary recorder cannot supply institutional runtime authority".into());
    }
    if protocol.selector.network_id != network {
        return Err("compiled institutional selector belongs to another execution network".into());
    }
    let selection = world.runtime_selection();
    let catalog = crate::runtime::release_catalog().map_err(|error| error.to_string())?;
    let propose = catalog
        .institutional_payment
        .interfaces
        .get("iroha.institutional_fee.propose_payment.v1")
        .ok_or("compiled institutional propose interface is missing")?;
    let admission_closed = selection.restrictions.iter().any(|entry| {
        (entry.definition == *propose || entry.definition == protocol.implementation)
            && match entry.restriction {
                RestrictionV1::Deprecated(_) => false,
                RestrictionV1::AdmissionClosed(at)
                | RestrictionV1::CompletionOnly(at)
                | RestrictionV1::Disabled(at) => at <= height,
            }
    });
    let bindings = selection
        .bindings
        .iter()
        .filter(|binding| {
            catalog
                .institutional_payment
                .interfaces
                .contains_key(binding.wire_id.as_str())
        })
        .cloned()
        .collect();
    let commitment = InstitutionalRuntimeSelectionCommitmentV1 {
        schema_version: 1,
        network_id: network,
        evaluated_height: height,
        evaluated_timestamp_ms: now_ms,
        root_scope: RootScopeV1::Universal,
        selection_id: selection.id().map_err(|error| error.to_string())?,
        services_profile_id: selection.services_profile,
        institutional_protocol: if admission_closed {
            InstitutionalProtocolStateV1::Inactive
        } else {
            InstitutionalProtocolStateV1::Selected(InstitutionalSelectedProtocolV1 {
                protocol_definition_id: protocol.protocol_definition_id,
                implementation_definition_id: protocol.implementation,
                selector_definition_id: protocol.selector_definition_id,
                selector_hash: protocol
                    .selector
                    .selector_hash()
                    .map_err(|error| error.to_string())?,
                execution_expectation_hash: iroha_data_model::institutional_fee::institutional_execution_expectation_hash_v1(
                    &super::exact_expectation(world),
                ).map_err(|error| norito_decode_attempt_error(error, |error| error.to_string()))?,
                selector: protocol.selector.clone(),
                bindings,
                account_eligibility: protocol
                    .selector
                    .institutional_multisig_accounts
                    .iter()
                    .map(|account| account_eligibility(world, account))
                    .collect::<Result<_, _>>()?,
            })
        },
    };
    commitment.validate()?;
    if norito::canonical_frame_len(&commitment)
        .map_err(|error| norito_decode_attempt_error(error, |error| error.to_string()))?
        > MAX_INSTITUTIONAL_RUNTIME_COMMITMENT_BYTES_V1
    {
        return Err("institutional runtime commitment exceeds its declared finite bound".into());
    }
    let value = norito::encode_canonical(&commitment)
        .map_err(|error| norito_decode_attempt_error(error, |error| error.to_string()))?;
    witness.writes.push(ExecKv {
        key: INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1.to_vec(),
        value,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        runtime::{ReleaseCatalog, catalog::test_catalog},
        state::World,
    };
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        account::{AccountId, MultisigMember, MultisigPolicy},
        institutional_fee::InstitutionalFeeWindowPolicyV1,
        runtime::definition::RestrictionEntryV1,
    };

    fn candidate() -> (ReleaseCatalog, World, NetworkId) {
        let source = crate::runtime::release_catalog().unwrap().clone();
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"capture-fixture",
        )));
        let members = [81, 82]
            .into_iter()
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
            .collect();
        let selector = InstitutionalFeeWindowPolicyV1 {
            schema_version: 1,
            network_id: network,
            max_approval_window_ms: 86_400_000,
            institutional_multisig_accounts: vec![AccountId::new_multisig(
                MultisigPolicy::new(2, members).unwrap(),
            )],
        };
        let catalog = source.with_institutional_selector(selector).unwrap();
        let change = catalog
            .institutional_activation(&source.baseline, &source.definitions, network, 150, [8; 32])
            .unwrap();
        let selected = change
            .apply(&source.baseline, &source.definitions)
            .unwrap()
            .selection;
        // Component fixture for publisher semantics only: neither this World nor a computed
        // ordinary-write root is presented as certified runtime activation or finality.
        let world = World::new();
        let mut block = world.block();
        for (id, descriptor) in &catalog.definitions {
            block.runtime_definitions.insert(*id, descriptor.clone());
        }
        *block.runtime_selection.get_mut() = selected;
        block.commit();
        (catalog, world, network)
    }

    #[test]
    fn baseline_preserves_its_exact_recorder_without_publishing_new_semantics() {
        let world = World::new();
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"baseline")));
        let mut witness = ExecWitness::default();
        capture_runtime_selection(&world.view(), network, 2, 1000, &mut witness).unwrap();
        assert!(witness.writes.is_empty());
        witness.writes.push(ExecKv {
            key: vec![0xDD, 1],
            value: vec![1],
        });
        capture_runtime_selection(&world.view(), network, 2, 1000, &mut witness).unwrap();
        assert_eq!(witness.writes.len(), 1);
        assert_eq!(witness.writes[0].key, vec![0xDD, 1]);
    }

    #[test]
    fn exact_new_service_proves_contained_admission_without_stalling_pricing() {
        let (catalog, world, network) = candidate();
        let propose =
            catalog.institutional_payment.interfaces["iroha.institutional_fee.propose_payment.v1"];
        let mut block = world.block();
        block
            .runtime_selection
            .get_mut()
            .restrictions
            .push(RestrictionEntryV1 {
                definition: propose,
                restriction: RestrictionV1::AdmissionClosed(151),
            });
        block.commit();
        test_catalog::with_catalog(catalog, || {
            let mut counterfeit = ExecWitness::default();
            counterfeit.writes.push(ExecKv {
                key: vec![0xDD, 1],
                value: vec![1],
            });
            assert!(
                capture_runtime_selection(&world.view(), network, 150, 1000, &mut counterfeit)
                    .is_err()
            );
            assert_eq!(counterfeit.writes.len(), 1);
            assert_eq!(counterfeit.writes[0].key, vec![0xDD, 1]);
            for (height, inactive) in [(150, false), (151, true)] {
                let mut witness = ExecWitness::default();
                witness.writes.push(ExecKv {
                    key: b"original-price-witness".to_vec(),
                    value: vec![1, 2, 3],
                });
                capture_runtime_selection(&world.view(), network, height, 1000, &mut witness)
                    .unwrap();
                assert_eq!(witness.writes[0].value, vec![1, 2, 3]);
                let (proof, root) =
                    crate::receiver_snapshot::institutional_runtime_selection_witness_proof_v1(
                        &witness,
                    )
                    .unwrap();
                assert!(proof.verify(root));
                let commitment = proof.commitment().unwrap();
                assert_eq!(commitment.evaluated_height, height);
                assert_eq!(
                    matches!(
                        commitment.institutional_protocol,
                        InstitutionalProtocolStateV1::Inactive
                    ),
                    inactive
                );
                assert_eq!(
                    commitment.selection_id,
                    world.view().runtime_selection().id().unwrap()
                );
                let mut duplicate = witness;
                duplicate.writes.push(ExecKv {
                    key: INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1.to_vec(),
                    value: proof.value,
                });
                assert!(
                    crate::receiver_snapshot::institutional_runtime_selection_witness_proof_v1(
                        &duplicate
                    )
                    .is_err()
                );
            }
        });
    }

    #[test]
    fn eligibility_uses_exact_native_registration_and_protected_enrollment() {
        crate::institutional_fee::with_pending_original(|stx, original| {
            let account = &original.terms.account_id;
            let key = crate::smartcontracts::isi::multisig::multisig_account_state_key(account);
            let bytes = stx.world.smart_contract_state.get(&key).unwrap().clone();
            let eligible = account_eligibility(&stx.world, account).unwrap();
            assert!(!eligible.retail_enrolled);
            assert_eq!(
                eligible.multisig_spec,
                InstitutionalMultisigSpecV1::Present {
                    canonical_frame: original.original_multisig_spec.clone(),
                }
            );
            stx.world
                .smart_contract_state
                .insert(key.clone(), vec![0; MAX_ORIGINAL_REGISTRATION_BYTES + 1]);
            assert_eq!(
                account_eligibility(&stx.world, account)
                    .unwrap()
                    .multisig_spec,
                InstitutionalMultisigSpecV1::Unavailable(InstitutionalSpecRefusalV1::Oversize)
            );
            stx.world.smart_contract_state.insert(key.clone(), vec![0]);
            assert_eq!(
                account_eligibility(&stx.world, account)
                    .unwrap()
                    .multisig_spec,
                InstitutionalMultisigSpecV1::Unavailable(
                    InstitutionalSpecRefusalV1::InvalidRegistration
                )
            );
            stx.world.smart_contract_state.remove(key.clone());
            assert_eq!(
                account_eligibility(&stx.world, account)
                    .unwrap()
                    .multisig_spec,
                InstitutionalMultisigSpecV1::Missing,
                "matching metadata does not replace native registration"
            );
            stx.world
                .smart_contract_state
                .insert(key.clone(), bytes.clone());
            let refused = norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
                || account_eligibility(&stx.world, account),
            )
            .unwrap_err();
            assert!(
                matches!(refused, ExecutionAttemptError::Deferred(_)),
                "a local read refusal is never an ineligibility fact"
            );
            assert_eq!(stx.world.smart_contract_state.get(&key), Some(&bytes));
            assert_eq!(account_eligibility(&stx.world, account).unwrap(), eligible);

            let enrolled = iroha_data_model::validation_fee::RetailFeeAccountStateV1::enroll(
                account.clone(),
                stx.block_unix_timestamp_ms(),
                0,
            )
            .unwrap();
            crate::retail_fee::write_account(&mut stx.world, &enrolled).unwrap();
            let ineligible = account_eligibility(&stx.world, account).unwrap();
            assert!(ineligible.retail_enrolled);
            assert_eq!(ineligible.multisig_spec, eligible.multisig_spec);
        });
    }
}
