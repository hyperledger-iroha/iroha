//! Paid native retirement effects after an all-validator scheduled service activation.
//!
//! The test-only setup corridor installs the already approved change-set record. The ordinary
//! activation hook, signed floor instruction, paid retirement, archive and finality paths run.

use super::*;
use crate::{
    execution_attempt::ExecutionAttemptError,
    runtime::{catalog::additions, change_set::record_attestation},
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    isi::{InstructionBox, Log, runtime_boundary::RaiseRuntimeStartupFloorV1},
    parameter::{Parameter, RuntimeCheckpointPolicyV1},
    runtime::{
        checkpoint::{StartupFloorAttestationV1, StartupFloorV1},
        lifecycle::{ChangeSetRecordV1, ChangeSetStatusV1, RuntimeNoticeV1, SupportAttestationV1},
    },
};

fn key() -> KeyPair {
    KeyPair::from_seed(vec![0xCE; 32], Algorithm::Ed25519)
}
fn commit(chain: &mut CertifiedTestChain, instruction: impl Into<InstructionBox>) -> bool {
    let at = 1_000 + chain.height() * 1_000;
    let signed = chain.sign(&key(), vec![instruction.into()], at - 1);
    let outcomes = chain.commit_at(at, vec![signed]);
    if outcomes != vec![true] {
        eprintln!(
            "retirement instruction result at {}: {:?}",
            chain.height(),
            chain.committed(chain.height()).block().execution_outputs()
        );
    }
    outcomes == vec![true]
}
fn log(chain: &mut CertifiedTestChain) {
    assert!(commit(
        chain,
        Log::new(iroha_logger::Level::INFO, "retirement fixture work".into())
    ));
}

#[test]
fn governed_exclusion_requires_original_ordered_intent_and_respects_lift_or_reactivation() {
    let mut previous = crate::runtime::release_catalog().unwrap().baseline.clone();
    let id = previous.bindings[0].implementation;
    let disable = SelectionTransitionV1::Restrict {
        definition: id,
        restriction: RestrictionKindV1::Disabled,
    };
    let deactivate = SelectionTransitionV1::Deactivate(id);
    assert!(governed_exclusions(&previous, &[]).is_empty());
    assert!(governed_exclusions(&previous, &[deactivate.clone()]).is_empty());
    assert_eq!(
        governed_exclusions(&previous, &[disable.clone(), deactivate.clone()]),
        BTreeSet::from([id])
    );
    assert!(
        governed_exclusions(
            &previous,
            &[disable.clone(), SelectionTransitionV1::Lift(id)]
        )
        .is_empty()
    );
    assert!(
        governed_exclusions(
            &previous,
            &[
                disable,
                deactivate.clone(),
                SelectionTransitionV1::Activate(id)
            ]
        )
        .is_empty()
    );
    previous
        .restrictions
        .push(iroha_data_model::runtime::definition::RestrictionEntryV1 {
            definition: id,
            restriction: RestrictionV1::Disabled(2),
        });
    assert!(
        governed_exclusions(&previous, &[]).is_empty(),
        "old restrictions alone confer no new authorization"
    );
    assert_eq!(
        governed_exclusions(&previous, &[deactivate]),
        BTreeSet::from([id])
    );
}

#[test]
fn retirement_publication_capacity_counts_only_genuinely_new_definitions_before_mutation() {
    let world = World::new();
    crate::runtime::activate_additions_for_testing(&world, additions::RUNTIME_LIFECYCLE.module)
        .unwrap();
    crate::runtime::activate_additions_for_testing(&world, additions::RUNTIME_RETIREMENT.module)
        .unwrap();
    let mut block = world.block();
    let definitions = block.runtime_definitions.iter().count();
    for counter in 0..MAX_RETIREMENT_DEFINITIONS - definitions {
        let id = DefinitionId(Hash::new(counter.to_le_bytes()).into());
        assert!(block.runtime_definitions.get(&id).is_none());
        block.runtime_retirements.insert(
            id,
            RuntimeRetirementStateV1 {
                history_started: 2,
                last_required: Some(2),
                governed_excluded_at: None,
                receipt: None,
            },
        );
    }
    let empty = std::collections::BTreeMap::new();
    check_publication_capacity(&block, block.runtime_selection.get(), &empty, &[]).unwrap();
    let (id, descriptor) = block.runtime_definitions.iter().next().unwrap();
    let duplicate = std::collections::BTreeMap::from([(*id, descriptor.clone())]);
    check_publication_capacity(&block, block.runtime_selection.get(), &duplicate, &[]).unwrap();
    let (id, descriptor) = crate::runtime::release_catalog()
        .unwrap()
        .definitions
        .iter()
        .find(|(id, _)| {
            block.runtime_definitions.get(id).is_none()
                && block.runtime_retirements.get(id).is_none()
        })
        .unwrap();
    let published = std::collections::BTreeMap::from([(*id, descriptor.clone())]);
    assert!(
        check_publication_capacity(&block, block.runtime_selection.get(), &published, &[]).is_err()
    );
    assert!(
        block.runtime_definitions.get(id).is_none(),
        "rejected preflight cannot publish"
    );
    // Excluding an identity this root never published starts one permanent row, so it is
    // counted exactly like a publication. One that already has its row adds nothing.
    let exclude = |id: DefinitionId| {
        [
            SelectionTransitionV1::Restrict {
                definition: id,
                restriction: RestrictionKindV1::Disabled,
            },
            SelectionTransitionV1::Deactivate(id),
        ]
    };
    assert!(
        check_publication_capacity(&block, block.runtime_selection.get(), &empty, &exclude(*id))
            .is_err()
    );
    assert!(
        check_publication_capacity(
            &block,
            block.runtime_selection.get(),
            &empty,
            &[SelectionTransitionV1::Deactivate(*id)]
        )
        .is_ok(),
        "a deactivation without its governed restriction starts no row"
    );
    let counted = DefinitionId(Hash::new(0_usize.to_le_bytes()).into());
    assert!(block.runtime_retirements.get(&counted).is_some());
    check_publication_capacity(
        &block,
        block.runtime_selection.get(),
        &empty,
        &exclude(counted),
    )
    .unwrap();
    assert!(
        block.runtime_retirements.get(id).is_none(),
        "rejected preflight cannot start history"
    );
}

#[test]
fn governed_retirement_records_last_use_effective_floor_original_proof_and_permanent_exclusion() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let world = World::new();
            crate::runtime::activate_additions_for_testing(
                &world,
                additions::RUNTIME_LIFECYCLE.module,
            )
            .unwrap();
            let old = world.view().runtime_selection().bindings[0].implementation;
            let mut config = TestChainConfig::new(world, 1_000);
            config.clock_bootstrap_in_genesis = true;
            config.genesis_parameters.push(Parameter::Custom(
                RuntimeCheckpointPolicyV1 {
                    cadence_ms: 1,
                    retain_all_ms: 10_000,
                    retain_spacing_ms: 0,
                    recovery_window_ms: 1,
                    floor_notice_ms: 0,
                }
                .to_custom_parameter()
                .unwrap(),
            ));
            let mut chain = CertifiedTestChain::start(config).unwrap();
            let mut change = {
                let view = chain.state().view();
                crate::runtime::release_catalog()
                    .unwrap()
                    .activation(
                        additions::RUNTIME_RETIREMENT.module,
                        view.world().runtime_selection(),
                        &PublishedDefinitions(view.world().runtime_definitions()),
                        chain.network_id(),
                        3,
                        [6; 32],
                    )
                    .unwrap()
            };
            let (never_active, never_active_descriptor) = {
                let view = chain.state().view();
                crate::runtime::release_catalog()
                    .unwrap()
                    .definitions
                    .iter()
                    .find(|(id, descriptor)| {
                        matches!(descriptor, DefinitionDescriptorV1::Implementation(_))
                            && view.world().runtime_definitions().get(id).is_none()
                            && !change
                                .publish
                                .iter()
                                .any(|value| value.id().unwrap() == **id)
                    })
                    .map(|(id, descriptor)| (*id, descriptor.clone()))
                    .expect("an independently compiled, never-selected native definition")
            };
            // Two more compiled native definitions that this root never publishes. Governance
            // excludes the first by identity in the same change; nothing names the second.
            let (unpublished, unpublished_descriptor, stranger) = {
                let view = chain.state().view();
                let mut absent = crate::runtime::release_catalog()
                    .unwrap()
                    .definitions
                    .iter()
                    .filter(|(id, descriptor)| {
                        matches!(descriptor, DefinitionDescriptorV1::Implementation(implementation)
                            if matches!(implementation.code, ImplementationCodeV1::Native { .. }))
                            && **id != never_active
                            && view.world().runtime_definitions().get(id).is_none()
                            && !change
                                .publish
                                .iter()
                                .any(|value| value.id().unwrap() == **id)
                    })
                    .map(|(id, descriptor)| (*id, descriptor.clone()));
                let (unpublished, descriptor) = absent.next().unwrap();
                (unpublished, descriptor, absent.next().unwrap().0)
            };
            change.transitions.extend([
                SelectionTransitionV1::Restrict {
                    definition: unpublished,
                    restriction: RestrictionKindV1::Disabled,
                },
                SelectionTransitionV1::Deactivate(unpublished),
            ]);
            {
                let view = chain.state().view();
                let applied = change
                    .apply(
                        view.world().runtime_selection(),
                        &PublishedDefinitions(view.world().runtime_definitions()),
                    )
                    .expect("excluding an unpublished identity keeps the drafted successor");
                assert!(!applied.published.contains_key(&unpublished));
            }
            let mut record = ChangeSetRecordV1 {
                support_window_blocks: std::num::NonZeroU64::MIN,
                change_set: change.clone(),
                status: ChangeSetStatusV1::Scheduled,
                proposed_ms: 0,
                approved_height: 1,
                approved_ms: 0,
                notice: RuntimeNoticeV1 {
                    blocks: 1,
                    ms: 0,
                    approval_cushion_ms: 0,
                },
                attestations: Vec::new(),
            };
            for validator in fixture_keys() {
                record_attestation(
                    &mut record,
                    SupportAttestationV1 {
                        network: chain.network_id(),
                        root: change.root,
                        change_set: change.id().unwrap(),
                        predecessor: change.predecessor,
                        successor: change.successor,
                        tested_checkpoint: 1,
                        valid_from: 0,
                        valid_until: u64::MAX,
                        release: [7; 32],
                        validator: validator.public_key().clone(),
                    }
                    .sign(validator.private_key())
                    .unwrap(),
                );
            }
            chain.setup_world_at(2_000, |tx| {
                tx.world
                    .runtime_definitions
                    .insert(never_active, never_active_descriptor);
                tx.world
                    .runtime_change_sets
                    .insert(change.id().unwrap(), record);
            });
            log(&mut chain); // H2: original service, scheduled authorized transition retained.
            log(&mut chain); // H3: real activation seeds the complete conservative census.
            assert!(enabled(chain.state().view().world().runtime_selection()).unwrap());
            {
                let view = chain.state().view();
                // The first census includes inactive and disabled immutable definitions,
                // not merely the new active closure. No earlier use can become absence.
                for (id, _) in view.world().runtime_definitions().iter() {
                    let row = view.world().runtime_retirements().get(id).unwrap();
                    assert_eq!(row.history_started, 3);
                    assert_eq!(row.last_required, Some(3));
                    assert!(row.receipt.is_none());
                }
                // The identity excluded without publication has history but no descriptor and
                // no height that needed it; the unnamed one has neither.
                assert!(
                    view.world()
                        .runtime_definitions()
                        .get(&unpublished)
                        .is_none()
                );
                assert_eq!(
                    view.world().runtime_retirements().get(&unpublished),
                    Some(&RuntimeRetirementStateV1 {
                        history_started: 3,
                        last_required: None,
                        governed_excluded_at: Some(3),
                        receipt: None,
                    })
                );
                assert!(view.world().runtime_retirements().get(&stranger).is_none());
            }
            let last = chain
                .state()
                .view()
                .world()
                .runtime_retirements()
                .get(&old)
                .unwrap()
                .last_required;
            assert_eq!(last, Some(3));
            assert_eq!(
                chain
                    .state()
                    .view()
                    .world()
                    .runtime_retirements()
                    .get(&old)
                    .unwrap()
                    .governed_excluded_at,
                Some(3),
                "the successful governed Disable/Deactivate survives removal of its restriction"
            );
            // Upstream approval was installed on the World-only predecessor.
            // Adopt keyed State through both governed steps before certifying
            // the floor. Neither adoption may renew use of the retired code.
            crate::runtime::keyed_state::activate_for_test(&mut chain);
            assert!(crate::runtime::keyed_state::selected(
                chain.state().world_view().runtime_selection()
            ));
            log(&mut chain);
            let floor_height = chain.height();
            assert_eq!(
                chain
                    .state()
                    .view()
                    .world()
                    .runtime_retirements()
                    .get(&old)
                    .unwrap()
                    .last_required,
                last
            );
            assert!(!commit(
                &mut chain,
                RetireRuntimeDefinitionV1 { definition: old }
            ));
            assert!(
                !commit(
                    &mut chain,
                    RetireRuntimeDefinitionV1 {
                        definition: unpublished
                    }
                ),
                "an identity exclusion still waits for an effective startup floor"
            );
            let floor_block = chain.committed(floor_height);
            let floor = StartupFloorV1 {
                network: chain.network_id(),
                height: floor_height,
                block_hash: *floor_block.block_hash().as_ref(),
                committed_ms: floor_block.block_time_ms(),
            };
            let mut attestations: Vec<_> = fixture_keys()
                .into_iter()
                .map(|validator| {
                    StartupFloorAttestationV1 {
                        floor: floor.id().unwrap(),
                        validator: validator.public_key().clone(),
                    }
                    .sign(validator.private_key())
                    .unwrap()
                })
                .collect();
            attestations.sort_by(|left, right| {
                left.attestation.validator.cmp(&right.attestation.validator)
            });
            assert!(commit(
                &mut chain,
                RaiseRuntimeStartupFloorV1 {
                    floor,
                    attestations
                }
            ));
            assert!(!commit(
                &mut chain,
                RetireRuntimeDefinitionV1 {
                    definition: never_active
                }
            ));
            let unapproved = chain
                .state()
                .view()
                .world()
                .runtime_retirements()
                .get(&never_active)
                .unwrap()
                .clone();
            assert_eq!(unapproved.governed_excluded_at, None);
            assert!(
                unapproved.receipt.is_none(),
                "publication and inactivity cannot authorize censorship"
            );
            assert!(
                !commit(
                    &mut chain,
                    RetireRuntimeDefinitionV1 {
                        definition: stranger
                    }
                ),
                "an identity no governed change excluded has no history to finalize"
            );
            assert!(
                chain
                    .state()
                    .view()
                    .world()
                    .runtime_retirements()
                    .get(&stranger)
                    .is_none()
            );
            assert!(commit(
                &mut chain,
                RetireRuntimeDefinitionV1 {
                    definition: unpublished
                }
            ));
            {
                let view = chain.state().view();
                let proof = crate::runtime::retirement::receipt_proof(&view, unpublished)
                    .unwrap()
                    .expect("the identity exclusion is an ordinary certified retirement write");
                assert_eq!(proof.receipt.history_started, 3);
                assert_eq!(proof.receipt.last_required, None);
                assert_eq!(proof.receipt.excluded_at, chain.height());
                assert_eq!(proof.receipt.startup_floor, floor);
                let coverage = crate::runtime::retirement::verify_coverage(
                    &view,
                    unpublished,
                    &proof,
                    &mut |_| panic!("no registered child root"),
                )
                .unwrap();
                assert_eq!(coverage.definition(), unpublished);
                let original = chain.state().runtime_retirement_cut().unwrap();
                crate::runtime::retirement::source_candidate::verify_local_receipt(
                    original.view(),
                    proof.receipt.root,
                    unpublished,
                    &proof,
                )
                .expect("the source join accepts a receipt for a never-published identity");
                validate_root(view.world(), proof.receipt.root, chain.height()).unwrap();
                assert!(
                    view.world()
                        .runtime_definitions()
                        .get(&unpublished)
                        .is_none(),
                    "the root still holds no descriptor of the excluded code"
                );
                // The receipt is permanent: this root can never publish that identity, while
                // an identity nothing excluded stays publishable.
                let selection = view.world().runtime_selection();
                let publish = |id, descriptor| {
                    check_publication_capacity(
                        view.world(),
                        selection,
                        &std::collections::BTreeMap::from([(id, descriptor)]),
                        &[],
                    )
                };
                assert_eq!(
                    publish(unpublished, unpublished_descriptor.clone()).unwrap_err(),
                    "change set publishes a permanently excluded runtime definition"
                );
                let catalog = crate::runtime::release_catalog().unwrap();
                publish(stranger, catalog.definitions[&stranger].clone()).unwrap();
            }
            assert!(commit(
                &mut chain,
                RetireRuntimeDefinitionV1 { definition: old }
            ));
            let first = {
                let view = chain.state().view();
                let proof = crate::runtime::retirement::receipt_proof(&view, old)
                    .unwrap()
                    .unwrap();
                let coverage =
                    crate::runtime::retirement::verify_coverage(&view, old, &proof, &mut |_| {
                        panic!("no registered child root")
                    })
                    .unwrap();
                assert_eq!(coverage.definition(), old);
                assert_eq!(coverage.roots(), 1);
                assert_ne!(coverage.evidence(), Hash::new([]));
                let original = chain
                    .state()
                    .runtime_retirement_cut()
                    .expect("retirement source observation binds the complete original World");
                crate::runtime::retirement::source_candidate::verify_local_receipt(
                    original.view(),
                    proof.receipt.root,
                    old,
                    &proof,
                )
                .expect("the source join verifies the original paid retirement carrier");
                let mut substituted = proof.clone();
                substituted.block.commit_qc[0] ^= 1;
                assert!(
                    crate::runtime::retirement::source_candidate::verify_local_receipt(
                        original.view(),
                        proof.receipt.root,
                        old,
                        &substituted,
                    )
                    .is_err()
                );
                let mut missing_alias = None;
                let code_coverage = crate::runtime::retirement::verify_native_code_coverage(
                    &view,
                    old,
                    &mut |alias, root| {
                        assert_eq!(root, proof.receipt.root);
                        if alias == old {
                            Ok(Some(proof.clone()))
                        } else {
                            missing_alias = Some(alias);
                            Ok(None)
                        }
                    },
                );
                assert!(code_coverage.is_err());
                let missing_alias = missing_alias.expect("shared native alias must block removal");
                let catalog = crate::runtime::release_catalog().unwrap();
                let DefinitionDescriptorV1::Implementation(old_implementation) =
                    &catalog.definitions[&old]
                else {
                    panic!("fixture target is native");
                };
                let DefinitionDescriptorV1::Implementation(other) =
                    &catalog.definitions[&missing_alias]
                else {
                    panic!("missing alias is native");
                };
                assert_eq!(old_implementation.code, other.code);
                // The joined API requires the State-owned complete-World observation, then
                // refuses the same still-unretired compiled alias without granting deletion.
                {
                    use crate::runtime::retirement::{
                        source_candidate, source_ownership::*, tests::change_retained_source,
                    };
                    use sha2::Digest as _;
                    let directory = tempfile::tempdir().unwrap();
                    let bytes = b"fn reviewed_retirement_owner() {}\n";
                    std::fs::write(directory.path().join("retired.rs"), bytes).unwrap();
                    let manifest = SourceManifestV1 {
                        version: 1,
                        units: vec![SourceUnitV1 {
                            path: "retired.rs".into(),
                            bytes: bytes.len() as u64,
                            sha256: sha2::Sha256::digest(bytes).into(),
                            native_owners: vec![old_implementation.code.clone()],
                            retained_uses: Vec::new(),
                        }],
                    };
                    let request = SourceRemovalRequestV1 {
                        paths: vec!["retired.rs".into()],
                        native_owners: vec![old_implementation.code.clone()],
                    };
                    let sources = check_sources(
                        directory.path(),
                        &manifest,
                        manifest_digest(&manifest).unwrap(),
                        &request,
                        SourceReadLimits {
                            max_file_bytes: 4096,
                            max_total_bytes: 4096,
                        },
                    )
                    .unwrap();
                    let mut missing = None;
                    let Err(refusal) = source_candidate::verify_source_candidate(
                        &sources,
                        &original,
                        &[],
                        &mut |alias, root| {
                            assert_eq!(root, proof.receipt.root);
                            if alias == old {
                                Ok(Some(proof.clone()))
                            } else {
                                missing = Some(alias);
                                Ok(None)
                            }
                        },
                    ) else {
                        panic!("the missing native alias must prevent source removal");
                    };
                    assert_eq!(
                        missing,
                        Some(missing_alias),
                        "source verification must reach the same unretired alias: {refusal:?}"
                    );
                    assert!(matches!(
                        refusal,
                        source_candidate::CandidateError::Evidence(
                            ExecutionAttemptError::Rejected(
                                crate::runtime::retirement::Error::Invalid(reason)
                            )
                        ) if reason == format!(
                            "reviewed native alias {missing_alias} lacks an original root receipt"
                        )
                    ));
                    // The retained native file owner detects changed custody before the digest
                    // comparison. Preserve that original I/O refusal instead of reclassifying it.
                    change_retained_source(
                        &sources,
                        directory.path().join("retired.rs"),
                        b"changed",
                    );
                    assert!(matches!(
                        source_candidate::verify_source_candidate(
                            &sources,
                            &original,
                            &[],
                            &mut |_, _| unreachable!(
                                "changed source refuses before proof acquisition"
                            )
                        ),
                        Err(source_candidate::CandidateError::Sources(
                            Error::Io { path, source }
                        )) if path == "retired.rs" && source.kind() == std::io::ErrorKind::Other
                    ));
                }
                assert_eq!(proof.receipt.last_required, Some(3));
                assert_eq!(proof.receipt.startup_floor, floor);
                validate_root(view.world(), proof.receipt.root, chain.height()).unwrap();
                let mut foreign = proof.receipt.root;
                foreign.instance[0] ^= 1;
                assert!(validate_root(view.world(), foreign, chain.height()).is_err());
                let mut lifted = view.world().runtime_selection().clone();
                lifted.active.push(old);
                lifted.active.sort_unstable();
                assert!(
                    check_transition(view.world(), view.world().runtime_selection(), &lifted)
                        .is_err()
                );
                proof
            };
            assert!(commit(
                &mut chain,
                RetireRuntimeDefinitionV1 { definition: old }
            ));
            let view = chain.state().view();
            let refreshed = crate::runtime::retirement::receipt_proof(&view, old)
                .unwrap()
                .unwrap();
            assert_eq!(refreshed.receipt.excluded_at, first.receipt.excluded_at);
            assert_eq!(refreshed.receipt.last_required, first.receipt.last_required);
            assert!(refreshed.receipt.receipt_height > first.receipt.receipt_height);
            assert!(
                crate::runtime::retirement::verify_coverage(
                    &view,
                    old,
                    &first,
                    &mut |_| unreachable!()
                )
                .is_err()
            );
            let mut substituted = refreshed;
            substituted.receipt.startup_floor.block_hash[0] ^= 1;
            assert!(
                crate::runtime::retirement::verify_coverage(
                    &view,
                    old,
                    &substituted,
                    &mut |_| unreachable!()
                )
                .is_err()
            );
            drop(view);
            // Test a missing census member on a disposable restore candidate.
            // No fixture edit can republish the already certified keyed tip.
            {
                let mut incomplete = chain.state().world.block();
                incomplete.runtime_retirements.remove(old);
                assert!(validate_root(&incomplete, first.receipt.root, chain.height()).is_err());
            }
            let view = chain.state().view();
            validate_root(view.world(), first.receipt.root, chain.height()).unwrap();
        })
        .unwrap()
        .join()
        .unwrap();
}
