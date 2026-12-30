// Governance must preserve an artifact's signed registration when service selection changes.
mod c10_registration_tests {
    use super::*;
    use crate::runtime::catalog::{additions::IVM_C10, ivm_c10};
    use iroha_data_model::{
        ivm_c10::{ContractManifestC10V1, RegisterSmartContractCodeC10V1, RegisterTriggerC10V1},
        runtime::{
            definition::{RestrictionEntryV1, RestrictionV1},
            lifecycle::RuntimeRejectionV1,
        },
    };

    const REGISTER: &str = RegisterSmartContractCodeC10V1::WIRE_ID;

    #[test]
    fn stored_bytes_recheck_the_trace_ceiling_at_registration_and_activation() {
        let signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        for governed in [false, true] {
            let state = component_state_with_crypto_policy(blank_test_state());
            if governed {
                crate::runtime::activate_additions_for_testing(&state.world, IVM_C10.module)
                    .unwrap();
            }
            let mut block = state.block(first_test_block_header());
            let mut tx = block.transaction();
            bootstrap_alice_account(&mut tx);
            let (code, manifest) = contract_artifact_with_header(
                ivm::ProgramMetadata {
                    mode: ivm::ivm_mode::ZK,
                    max_cycles: 4096,
                    ..ivm::ProgramMetadata::default()
                },
                ivm::CONTRACT_FEATURE_BIT_ZK,
            );
            let hash = manifest.code_hash.unwrap();
            let key = ContractArtifactId::new(DataSpaceId::UNIVERSAL, hash);
            let address = governance_deploy_payload(&ALICE_ID, 1, hash, manifest.abi_hash.unwrap())
                .contract_address;
            tx.pipeline.ivm_max_cycles_upper_bound = NonZeroU64::new(4096).unwrap();
            register_verified_contract_code_bytes(&ALICE_ID, key, code, &mut tx).unwrap();
            let register = |tx: &mut StateTransaction<'_, '_>| {
                if governed {
                    RegisterSmartContractCodeC10V1 {
                        artifact_id: key,
                        manifest: ContractManifestC10V1::try_from(manifest.clone())
                            .unwrap()
                            .try_signed(
                                signing.context(),
                                signing.max_frame_bytes(),
                                &ALICE_KEYPAIR,
                            )
                            .unwrap(),
                    }
                    .execute(&ALICE_ID, tx)
                } else {
                    smart_contract_code::RegisterSmartContractCode {
                        artifact_id: key,
                        manifest: manifest
                            .clone()
                            .try_signed(
                                signing.context(),
                                signing.max_frame_bytes(),
                                &ALICE_KEYPAIR,
                            )
                            .unwrap(),
                    }
                    .execute(&ALICE_ID, tx)
                }
            };
            let over_limit = |error: InstructionExecutionError| {
                assert!(
                    matches!(&error, InstructionExecutionError::InvalidParameter(
                    InvalidParameterError::SmartContract(message)
                ) if message.contains("`max_cycles` exceeds upper bound")),
                    "{error:?}"
                );
            };
            tx.pipeline.ivm_max_cycles_upper_bound = NonZeroU64::new(4095).unwrap();
            over_limit(register(&mut tx).unwrap_err());
            assert!(RegisteredManifest::get(&tx.world, &key).is_none());
            tx.pipeline.ivm_max_cycles_upper_bound = NonZeroU64::new(4096).unwrap();
            register(&mut tx).unwrap();
            activation_manifest(&mut tx, &address, hash).expect("the exact limit is inclusive");
            tx.pipeline.ivm_max_cycles_upper_bound = NonZeroU64::new(4095).unwrap();
            over_limit(
                activation_manifest(&mut tx, &address, hash)
                    .err()
                    .expect("activation must respect the new limit"),
            );
            assert!(RegisteredManifest::get(&tx.world, &key).is_some());
        }
    }

    #[test]
    fn closing_registration_preserves_the_signed_family_and_blocks_new_instances() {
        let state = blank_test_state();
        crate::runtime::activate_additions_for_testing(&state.world, IVM_C10.module).unwrap();
        let mut block = state.block(first_test_block_header());
        let mut tx = block.transaction();
        let (code, manifest) = minimal_contract_artifact();
        let hash = manifest.code_hash.unwrap();
        let abi = manifest.abi_hash.unwrap();
        let key = ContractArtifactId::new(DataSpaceId::UNIVERSAL, hash);
        let address = governance_deploy_payload(&ALICE_ID, 1, hash, abi).contract_address;
        let signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let signer = checked_keypair_with_algorithm(Algorithm::Ed25519);
        let governed = ContractManifestC10V1::try_from(manifest.clone())
            .unwrap()
            .try_signed(signing.context(), signing.max_frame_bytes(), &signer)
            .unwrap();
        let ordinary = manifest
            .try_signed(signing.context(), signing.max_frame_bytes(), &signer)
            .unwrap();
        tx.world.contract_code.insert(key, code);
        assert!(upsert_manifest(&mut tx, key, abi.into(), governed.provenance.as_ref()).unwrap());
        assert!(!upsert_manifest(&mut tx, key, abi.into(), None).unwrap());
        activation_manifest(&mut tx, &address, hash)
            .expect("selected service admits new instances");
        assert!(tx.take_c10_execution().is_some());

        let selected = tx.world.runtime_selection.get();
        let mut closed = crate::runtime::founded_selection().unwrap();
        closed.installed_storage = selected.installed_storage.clone();
        ivm_c10::validate_transition(selected, &closed).unwrap();
        *tx.world.runtime_selection.get_mut() = closed;
        let inactive = InstructionExecutionError::Runtime(RuntimeRejectionV1::DefinitionInactive {
            wire_id: REGISTER.to_owned(),
        });
        assert_eq!(
            upsert_manifest(&mut tx, key, abi.into(), ordinary.provenance.as_ref()),
            Err(inactive.clone())
        );
        assert_eq!(
            activation_manifest(&mut tx, &address, hash).err(),
            Some(inactive)
        );
        assert!(tx.world.contract_manifests.get(&key).is_none());
        assert_eq!(tx.world.c10_contract_manifests.get(&key), Some(&governed));
        assert!(
            crate::smartcontracts::code::registered_manifest::RegisteredManifest::captured_c10(
                &tx.world, &key
            )
            .unwrap()
        );
        assert!(tx.take_c10_execution().is_none());
    }

    #[test]
    fn opening_registration_keeps_ordinary_manifest_provenance() {
        let state = blank_test_state();
        crate::runtime::activate_additions_for_testing(&state.world, IVM_C10.module).unwrap();
        let mut block = state.block(first_test_block_header());
        let mut tx = block.transaction();
        let selected = tx.world.runtime_selection.get().clone();
        *tx.world.runtime_selection.get_mut() = crate::runtime::founded_selection().unwrap();
        let (code, manifest) = minimal_contract_artifact();
        let key = ContractArtifactId::new(DataSpaceId::UNIVERSAL, manifest.code_hash.unwrap());
        let abi = manifest.abi_hash.unwrap();
        let signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let signer = checked_keypair_with_algorithm(Algorithm::Ed25519);
        let ordinary = manifest
            .try_signed(signing.context(), signing.max_frame_bytes(), &signer)
            .unwrap();
        tx.world.contract_code.insert(key, code);
        assert!(upsert_manifest(&mut tx, key, abi.into(), ordinary.provenance.as_ref()).unwrap());
        *tx.world.runtime_selection.get_mut() = selected;
        assert!(!upsert_manifest(&mut tx, key, abi.into(), None).unwrap());
        assert_eq!(tx.world.contract_manifests.get(&key), Some(&ordinary));
        assert!(tx.world.c10_contract_manifests.get(&key).is_none());
        assert!(tx.world.c10_contract_profiles.get(&key).is_none());
        assert!(tx.take_c10_execution().is_none());
    }

    #[test]
    fn private_registration_checks_the_selected_binding_and_effective_height() {
        let state = blank_test_state();
        crate::runtime::activate_additions_for_testing(&state.world, IVM_C10.module).unwrap();
        let mut block = state.block(first_test_block_header());
        let mut tx = block.transaction();
        let (code, manifest) = minimal_contract_artifact();
        let key = ContractArtifactId::new(DataSpaceId::UNIVERSAL, manifest.code_hash.unwrap());
        let abi = manifest.abi_hash.unwrap();
        tx.world.contract_code.insert(key, code);
        let binding = tx
            .world
            .runtime_selection
            .get()
            .bindings
            .iter()
            .find(|binding| binding.wire_id == REGISTER)
            .unwrap()
            .clone();
        for (definition, restriction) in [
            (binding.interface, RestrictionV1::AdmissionClosed(1)),
            (binding.implementation, RestrictionV1::CompletionOnly(1)),
            (binding.interface, RestrictionV1::Disabled(1)),
        ] {
            tx.world.runtime_selection.get_mut().restrictions = vec![RestrictionEntryV1 {
                definition,
                restriction,
            }];
            assert_eq!(
                upsert_manifest(&mut tx, key, abi.into(), None),
                Err(InstructionExecutionError::Runtime(
                    RuntimeRejectionV1::DefinitionRestricted {
                        definition,
                        restriction,
                    }
                ))
            );
            assert!(tx.world.c10_contract_manifests.get(&key).is_none());
            assert!(tx.world.c10_contract_profiles.get(&key).is_none());
            assert!(tx.take_c10_execution().is_none());
        }
        for restriction in [
            RestrictionV1::Deprecated(1),
            RestrictionV1::AdmissionClosed(2),
        ] {
            tx.world.runtime_selection.get_mut().restrictions = vec![RestrictionEntryV1 {
                definition: binding.interface,
                restriction,
            }];
            ensure_new_c10_registration(&tx, REGISTER).unwrap();
        }
        let trigger = RegisterTriggerC10V1::WIRE_ID;
        tx.world
            .runtime_selection
            .get_mut()
            .bindings
            .retain(|binding| binding.wire_id != trigger);
        assert_eq!(
            ensure_new_c10_registration(&tx, trigger),
            Err(InstructionExecutionError::Runtime(
                RuntimeRejectionV1::DefinitionInactive {
                    wire_id: trigger.to_owned(),
                }
            ))
        );
        let other = crate::runtime::founded_selection().unwrap().bindings[0].implementation;
        tx.world
            .runtime_selection
            .get_mut()
            .bindings
            .iter_mut()
            .find(|binding| binding.wire_id == REGISTER)
            .unwrap()
            .implementation = other;
        assert_eq!(
            ensure_new_c10_registration(&tx, REGISTER),
            Err(InstructionExecutionError::Runtime(
                RuntimeRejectionV1::ExpectationMismatch {
                    wire_id: Some(REGISTER.to_owned()),
                }
            ))
        );
    }
}
