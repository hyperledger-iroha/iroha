/// Actual generic raw-IVM runs retain consumed work through every rejection boundary.
mod raw_ivm_work {
    use super::*;
    use crate::executor::Executor;
    use crate::smartcontracts::ivm::host::CoreHost;
    use ivm::pointer_abi::PointerType;
    use ivm_abi::encoding::wide;
    use ivm_abi::error::VmTrap;
    use ivm_abi::instruction::wide as opcode;

    const GAS: u64 = 50_000_000;

    fn fixture() -> State {
        state_after_genesis(World::with(
            [],
            [Account::new(ALICE_ID.clone()).build(&ALICE_ID)],
            [],
        ))
    }

    fn next_block(state: &State) -> crate::state::StateBlock<'_> {
        state.block(BlockHeader::new(
            core::num::NonZeroU64::new(state.committed_height() as u64 + 1)
                .expect("post-genesis fixture height"),
            state.view().latest_block_hash(),
            None,
            0,
            0,
        ))
    }

    fn tlv(kind: PointerType, payload: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(kind as u16).to_be_bytes());
        bytes.push(1);
        bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(payload);
        bytes.extend_from_slice(Hash::new(payload).as_ref());
        bytes
    }

    // Literal descriptors bind each pointer to canonical, hashed TLV bytes; no
    // test register injection or unindexed literal access reaches the executor.
    fn program(literals: &[Vec<u8>], instructions: &[u32]) -> Vec<u8> {
        let mut bytes = ivm::ProgramMetadata {
            max_cycles: 0,
            ..ivm::ProgramMetadata::default()
        }
        .encode();
        if !literals.is_empty() {
            let data_offset = 16 + literals.len() * 8;
            let data_len: usize = literals.iter().map(Vec::len).sum();
            let pad = (4 - (data_offset + data_len) % 4) % 4;
            bytes.extend_from_slice(b"LTLB");
            bytes.extend_from_slice(&u32::try_from(literals.len()).unwrap().to_le_bytes());
            bytes.extend_from_slice(&u32::try_from(pad).unwrap().to_le_bytes());
            bytes.extend_from_slice(&u32::try_from(data_len).unwrap().to_le_bytes());
            let mut offset = data_offset;
            for literal in literals {
                let descriptor = ivm::encode_literal_descriptor(
                    ivm::LiteralKindV1::PointerTlv,
                    u64::try_from(offset).unwrap(),
                )
                .unwrap();
                bytes.extend_from_slice(&descriptor.to_le_bytes());
                offset += literal.len();
            }
            for literal in literals {
                bytes.extend_from_slice(literal);
            }
            bytes.extend(std::iter::repeat_n(0, pad));
        }
        for instruction in instructions {
            bytes.extend_from_slice(&instruction.to_le_bytes());
        }
        let mut cache = IvmCache::new();
        assert!(matches!(
            cache.summarize_executable(&bytes).unwrap(),
            ExecutableProgramSummary::Generic(_)
        ));
        bytes
    }

    fn signed(state: &State, program: &[u8], gas: u64) -> SignedTransaction {
        TransactionBuilder::new(
            state.network_id,
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(gas)),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(
            program.to_vec(),
        )))
        .sign(ALICE_KEYPAIR.private_key())
    }

    // Independently execute the exact program to establish actual VM completion
    // and gas consumption before inspecting the higher-level failure boundary.
    fn run_vm(program: &[u8], gas: u64) -> (Result<(), ivm::VMError>, u64, CoreHost) {
        let mut vm = ivm::IVM::new(gas);
        vm.load_program_for_profile(program, crate::ivm_test_support::declared_profile(program))
            .unwrap();
        vm.set_gas_limit(gas);
        let mut host = CoreHost::with_accounts(ALICE_ID.clone(), Arc::new(vec![ALICE_ID.clone()]));
        host.set_generic_execution();
        host.set_output_limits_from_parameters(
            iroha_data_model::parameter::SmartContractParameters::default(),
        );
        let result = vm.run_with_host(&mut host);
        let used = gas.saturating_sub(vm.remaining_gas());
        (result, used, host)
    }

    #[test]
    fn generic_admission_pool_pressure_defers_before_execution_or_gas() {
        use crate::execution_attempt::ExecutionAttemptError;
        use crate::smartcontracts::ivm::cache::PreparedContractCache;
        use iroha_allocation::{AllocationBudget, AllocationRefusal};

        let state = fixture();
        let bytes = program(&[], &[wide::encode_halt()]);
        let transaction = signed(&state, &bytes, GAS);
        let budget = AllocationBudget::new(0);
        let mut cache = IvmCache::with_prepared_contract_cache(
            0,
            PreparedContractCache::with_execution_budget(0, budget.clone()),
        );
        let before_proof = enforce_transaction_contract_permission_before_proof_verification(
            &state.view(),
            &ALICE_ID,
            &transaction,
            &mut cache,
            state.committed_height() as u64 + 1,
            DataSpaceId::UNIVERSAL,
        );
        let Err(ExecutionAttemptError::Deferred(expected)) = before_proof else {
            panic!("pre-proof admission must retain local pool refusal");
        };
        assert!(matches!(
            expected.allocation_refusal(),
            Some(AllocationRefusal::ExceedsLimit { limit_bytes: 0, .. })
        ));
        let mut block = next_block(&state);
        let fragments = block.committed_fragment_count();
        let mut tx =
            block.transaction_for_fastpq_testing(Hash::from(transaction.hash_as_entrypoint()));
        tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        let result =
            Executor::Initial.execute_transaction(&mut tx, &ALICE_ID, &transaction, &mut cache);
        assert!(
            matches!(result, Err(ExecutionAttemptError::Deferred(original))
            if original.reason() == expected.reason() && original.allocation_refusal() == expected.allocation_refusal())
        );
        assert!(tx.is_execution_deferred());
        assert!(
            tx.borrow_execution_deferral().is_none(),
            "terminal exported the owner once"
        );
        assert_eq!(tx.last_tx_gas_used, 0);
        assert_eq!(budget.peak_reserved_bytes(), 0);
        drop(tx);
        assert_eq!(block.committed_fragment_count(), fragments);
    }

    #[test]
    fn runtime_rejection_retains_real_vm_work_under_signed_and_remaining_block_limits() {
        let mut code = vec![wide::encode_ri(opcode::arithmetic::ADDI, 5, 5, 1); 100];
        code.push(wide::encode_halt());
        let program = program(&[], &code);
        for (signed_limit, remaining_work, already_used) in [(5_u64, None, 0_u64), (10, Some(3), 4)]
        {
            let effective = signed_limit.min(remaining_work.unwrap_or(u64::MAX));
            let (vm_result, expected_gas, _) = run_vm(&program, effective);
            assert!(matches!(
                vm_result,
                Err(ivm::VMError::Trap(VmTrap::OutOfGas))
            ));
            assert!((1..=effective).contains(&expected_gas));
            let state = fixture();
            let transaction = signed(&state, &program, signed_limit);
            let mut block = next_block(&state);
            // Alice's first signed transaction reserves its controller record separately
            // from VM work. Leave exactly the intended work budget after that charge.
            assert!(block.world.account_controller(&ALICE_ID).is_none());
            let controller = iroha_data_model::account::AccountController::single(
                ALICE_KEYPAIR.public_key().clone(),
            );
            let record_gas = crate::gas::account_controller_record_gas(&controller);
            block.gas_limit_per_block =
                remaining_work.map_or(0, |work| already_used + record_gas + work);
            block.gas_used_in_block = already_used;
            let fragments = block.committed_fragment_count();
            let mut tx =
                block.transaction_for_fastpq_testing(Hash::from(transaction.hash_as_entrypoint()));
            tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
            tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
            let error = Executor::Initial
                .execute_transaction(&mut tx, &ALICE_ID, &transaction, &mut IvmCache::new())
                .map_err(crate::execution_attempt::expect_completed_rejection)
                .expect_err("the actual raw VM must exhaust its effective gas limit");
            assert!(
                matches!(error, ValidationFail::IvmFault(ref fault) if fault.kind == iroha_data_model::executor::fault::IvmFaultKindV1::OutOfGas),
                "{error:?}"
            );
            assert_eq!(tx.last_tx_gas_used, expected_gas);
            assert_eq!(tx.block_controller_record_gas(), record_gas);
            assert_eq!(tx.world.account_controller(&ALICE_ID), Some(&controller));
            drop(tx);
            assert!(block.world.account_controller(&ALICE_ID).is_none());
            assert_eq!(block.committed_fragment_count(), fragments);
            assert_eq!(
                block.gas_used_in_block, already_used,
                "outer disposition owns block accounting"
            );
        }
    }

    #[test]
    fn bound_raw_contract_runtime_rejection_retains_actual_work() {
        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let (program, manifest) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                r#"
seiyaku RawMeteredFailure { permission CanInvokeContractEntrypoint;
  kotoage fn run() authorize(CanInvokeContractEntrypoint) {
    ledger::account::set_metadata(
      account: context::authority(),
      key: Name::parse("raw_contract_not_written"),
      value: Json::parse("true")
    );
  }
}
"#,
            )
            .expect("compile actual raw contract");
        let mut cache = IvmCache::new();
        assert!(matches!(
            cache.summarize_executable(&program).unwrap(),
            ExecutableProgramSummary::Contract(_)
        ));
        let code_hash = ivm::contract_code_hash(&program);
        let state = fixture();
        let address =
            ContractAddress::derive(&state.network_id, &ALICE_ID, 150, DataSpaceId::UNIVERSAL)
                .unwrap();
        let mut block = next_block(&state);
        let mut setup = block.transaction();
        setup.world.contract_code.insert(
            iroha_data_model::smart_contract::ContractArtifactId::new(
                address.dataspace_id().unwrap(),
                code_hash,
            ),
            program.clone(),
        );
        setup.world.contract_manifests.insert(
            iroha_data_model::smart_contract::ContractArtifactId::new(
                address.dataspace_id().unwrap(),
                code_hash,
            ),
            manifest
                .try_signed(
                    manifest_signing.context(),
                    manifest_signing.max_frame_bytes(),
                    &ALICE_KEYPAIR,
                )
                .expect("sign bounded fixture manifest"),
        );
        setup.world.accounts.insert(
            address.subject_id(),
            iroha_data_model::account::AccountValue::new(
                iroha_data_model::account::AccountDetails::default(),
            ),
        );
        setup
            .world
            .contract_instances
            .insert(address.clone(), code_hash);
        setup
            .world
            .contract_subject_addresses
            .insert(address.subject_id(), address.clone());
        setup.world.contract_subject_bindings.insert(
            address.clone(),
            crate::smartcontracts::code::ContractSubjectBinding::new_direct(
                &address,
                ALICE_ID.clone(),
            )
            .with_active_code_hash(code_hash),
        );
        setup.apply();
        block
            .commit_world_overlay_for_testing()
            .expect("bound contract fixture World setup");

        let mut metadata = Metadata::default();
        for (key, value) in [
            ("contract_address", address.to_string()),
            ("contract_code_hash", code_hash.to_string()),
            ("contract_entrypoint", "run".to_owned()),
        ] {
            metadata.insert(key.parse().unwrap(), Json::new(value));
        }
        let transaction = TransactionBuilder::new(
            state.network_id,
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(10)),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
        .sign(ALICE_KEYPAIR.private_key());
        let mut block = next_block(&state);
        let mut setup = block.transaction();
        let permission: Permission =
            iroha_executor_data_model::permission::smart_contract::CanUseContractPermission {
                contract: address,
                permission: "CanInvokeContractEntrypoint".parse().unwrap(),
            }
            .into();
        Grant::account_permission(permission, ALICE_ID.clone())
            .execute(&ALICE_ID, &mut setup)
            .unwrap();
        setup.apply();
        let fragments = block.committed_fragment_count();
        let mut tx =
            block.transaction_for_fastpq_testing(Hash::from(transaction.hash_as_entrypoint()));
        tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        let error = Executor::Initial
            .execute_transaction(&mut tx, &ALICE_ID, &transaction, &mut cache)
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err("the genuinely bound and permitted raw contract must exhaust VM gas");
        assert!(
            matches!(&error, ValidationFail::IvmFault(fault) if fault.kind == iroha_data_model::executor::fault::IvmFaultKindV1::OutOfGas),
            "{error:?}"
        );
        assert!((1..=10).contains(&tx.last_tx_gas_used));
        drop(tx);
        assert_eq!(block.committed_fragment_count(), fragments);
        assert!(
            block
                .world
                .account(&ALICE_ID)
                .unwrap()
                .metadata()
                .get("raw_contract_not_written")
                .is_none()
        );
    }

    #[test]
    fn artifact_validation_rejection_retains_completed_vm_work() {
        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        // Generic-v1 cannot call this syscall. The canonical inline builder
        // supplies the NoritoBytes pointer required by the typed bridge; a
        // contract bytes argument is a Blob and cannot stand in for that type.
        let (program, manifest) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                r#"
seiyaku UnverifiedBallot { permission CanInvokeContractEntrypoint;
    kotoage fn run() authorize(CanInvokeContractEntrypoint) {
        let instruction = ledger::governance::build_submit_ballot(
            election_id: "raw-work-election",
            ciphertext: b"ciphertext",
            nullifier: b"0123456789abcdef0123456789abcdef",
            backend: "halo2/ipa",
            proof: b"unverified-proof",
            verification_key: b"unverified-key",
        );
        ledger::governance::submit_ballot(value: instruction);
    }
}
"#,
            )
            .unwrap();
        let code_hash = ivm::contract_code_hash(&program);
        let state = fixture();
        let address =
            ContractAddress::derive(&state.network_id, &ALICE_ID, 151, DataSpaceId::UNIVERSAL)
                .unwrap();
        let mut block = next_block(&state);
        let mut setup = block.transaction();
        setup.world.contract_code.insert(
            iroha_data_model::smart_contract::ContractArtifactId::new(
                address.dataspace_id().unwrap(),
                code_hash,
            ),
            program.clone(),
        );
        setup.world.contract_manifests.insert(
            iroha_data_model::smart_contract::ContractArtifactId::new(
                address.dataspace_id().unwrap(),
                code_hash,
            ),
            manifest
                .try_signed(
                    manifest_signing.context(),
                    manifest_signing.max_frame_bytes(),
                    &ALICE_KEYPAIR,
                )
                .expect("sign bounded fixture manifest"),
        );
        setup.world.accounts.insert(
            address.subject_id(),
            iroha_data_model::account::AccountValue::new(
                iroha_data_model::account::AccountDetails::default(),
            ),
        );
        setup
            .world
            .contract_instances
            .insert(address.clone(), code_hash);
        setup
            .world
            .contract_subject_addresses
            .insert(address.subject_id(), address.clone());
        setup.world.contract_subject_bindings.insert(
            address.clone(),
            crate::smartcontracts::code::ContractSubjectBinding::new_direct(
                &address,
                ALICE_ID.clone(),
            )
            .with_active_code_hash(code_hash),
        );
        setup.apply();
        block
            .commit_world_overlay_for_testing()
            .expect("bound contract fixture World setup");

        let mut metadata = Metadata::default();
        for (key, value) in [
            ("contract_address", address.to_string()),
            ("contract_code_hash", code_hash.to_string()),
            ("contract_entrypoint", "run".to_owned()),
        ] {
            metadata.insert(key.parse().unwrap(), Json::new(value));
        }
        let transaction = TransactionBuilder::new(
            state.network_id,
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(GAS)),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
        .sign(ALICE_KEYPAIR.private_key());
        let mut block = next_block(&state);
        let mut setup = block.transaction();
        let permission: Permission =
            iroha_executor_data_model::permission::smart_contract::CanUseContractPermission {
                contract: address,
                permission: "CanInvokeContractEntrypoint".parse().unwrap(),
            }
            .into();
        Grant::account_permission(permission, ALICE_ID.clone())
            .execute(&ALICE_ID, &mut setup)
            .unwrap();
        setup.apply();
        let fragments = block.committed_fragment_count();
        let mut tx =
            block.transaction_for_fastpq_testing(Hash::from(transaction.hash_as_entrypoint()));
        tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        let error = Executor::Initial
            .execute_transaction(&mut tx, &ALICE_ID, &transaction, &mut IvmCache::new())
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err(
                "completed VM must fail artifact export without actual ballot verification",
            );
        assert!(
            matches!(&error, ValidationFail::NotPermitted(reason)
            if reason == "missing ZK_VOTE_VERIFY_BALLOT prior to SubmitBallot"),
            "{error:?}"
        );
        assert!((1..=GAS).contains(&tx.last_tx_gas_used));
        // The exact error comes from post-run artifact validation, before the
        // queued ballot could apply; no proof latch or accepted artifact is seeded.
        assert!(tx.world.elections.get("raw-work-election").is_none());
        drop(tx);
        assert_eq!(block.committed_fragment_count(), fragments);
    }

    fn account_write_program(failing_tail: bool) -> Vec<u8> {
        let key: Name = "raw_work_written".parse().unwrap();
        let missing: Name = "raw_work_missing_role".parse().unwrap();
        let literals = [
            tlv(
                PointerType::AccountId,
                &norito::to_bytes(&*ALICE_ID).unwrap(),
            ),
            tlv(PointerType::Name, &norito::to_bytes(&key).unwrap()),
            tlv(PointerType::Json, &norito::to_bytes(&Json::new(7)).unwrap()),
            tlv(PointerType::Name, &norito::to_bytes(&missing).unwrap()),
        ];
        let mut code = vec![
            wide::encode_literal(opcode::memory::LDLIT, 10, 0),
            wide::encode_literal(opcode::memory::LDLIT, 11, 1),
            wide::encode_literal(opcode::memory::LDLIT, 12, 2),
            ivm::encoding::wide::encode_scall(ivm::syscalls::SYSCALL_SET_ACCOUNT_DETAIL),
        ];
        if failing_tail {
            code.extend([
                wide::encode_literal(opcode::memory::LDLIT, 10, 3),
                ivm::encoding::wide::encode_scall(ivm::syscalls::SYSCALL_DELETE_ROLE),
            ]);
        }
        code.push(wide::encode_halt());
        program(&literals, &code)
    }

    #[test]
    fn artifact_application_rejection_retains_work_and_rolls_back_prior_actual_write() {
        let program = account_write_program(true);
        let (vm_result, expected_gas, host) = run_vm(&program, GAS);
        vm_result.expect("the VM completes both real instruction syscalls");
        assert!(expected_gas > 0);
        let artifacts = host.into_execution_artifacts(None).unwrap();
        assert_eq!(artifacts.queued_instructions().len(), 2);
        let state = fixture();
        let transaction = signed(&state, &program, GAS);
        let mut block = next_block(&state);
        let fragments = block.committed_fragment_count();
        let mut tx =
            block.transaction_for_fastpq_testing(Hash::from(transaction.hash_as_entrypoint()));
        // Authorize the real role instruction so its missing target, not permission admission,
        // tests rollback after the preceding account write.
        tx.world.account_permissions.insert(
            ALICE_ID.clone(),
            BTreeSet::from([executor_permission::role::CanManageRoles.into()]),
        );
        tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        let error = Executor::Initial
            .execute_transaction(&mut tx, &ALICE_ID, &transaction, &mut IvmCache::new())
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err("the deferred missing-role instruction must reject after the first write");
        assert!(
            matches!(error, ValidationFail::InstructionFailed(
            iroha_data_model::isi::error::InstructionExecutionError::Find(
                iroha_data_model::query::error::FindError::Role(ref role)))
                if role == &"raw_work_missing_role".parse::<RoleId>().unwrap()),
            "{error:?}"
        );
        assert_eq!(
            tx.world
                .account(&ALICE_ID)
                .unwrap()
                .metadata()
                .get("raw_work_written"),
            Some(&Json::new(7))
        );
        assert_eq!(tx.last_tx_gas_used, expected_gas);
        drop(tx);
        assert!(
            block
                .world
                .account(&ALICE_ID)
                .unwrap()
                .metadata()
                .get("raw_work_written")
                .is_none()
        );
        assert_eq!(block.committed_fragment_count(), fragments);
    }

    #[test]
    fn successful_raw_vm_retains_exact_root_work_once_and_applies_actual_artifact() {
        let program = account_write_program(false);
        let (vm_result, expected_gas, _) = run_vm(&program, GAS);
        vm_result.unwrap();
        assert!(expected_gas > 0);
        let state = fixture();
        let transaction = signed(&state, &program, GAS);
        let mut block = next_block(&state);
        let fragments = block.committed_fragment_count();
        let mut tx =
            block.transaction_for_fastpq_testing(Hash::from(transaction.hash_as_entrypoint()));
        tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        Executor::Initial
            .execute_transaction(&mut tx, &ALICE_ID, &transaction, &mut IvmCache::new())
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .unwrap();
        assert_eq!(tx.last_tx_gas_used, expected_gas);
        tx.apply();
        assert_eq!(
            block
                .world
                .account(&ALICE_ID)
                .unwrap()
                .metadata()
                .get("raw_work_written"),
            Some(&Json::new(7))
        );
        assert_eq!(block.committed_fragment_count(), fragments + 1);
    }

    #[test]
    fn generic_artifact_group_limit_rejects_before_first_actual_write() {
        let program = account_write_program(true);
        let (vm_result, expected_gas, host) = run_vm(&program, GAS);
        vm_result.expect("actual VM completes both deferred instruction syscalls");
        let artifacts = host.into_execution_artifacts(None).unwrap();
        let instructions = artifacts.queued_instructions();
        assert_eq!(instructions.len(), 2);
        let exact_bytes: u64 = instructions
            .iter()
            .map(|instruction| u64::try_from(instruction.encode().len()).unwrap())
            .sum();
        assert!(exact_bytes > 1);
        let mut cache = IvmCache::new();
        for (count_cap, byte_cap, expected_limit) in [
            (
                1,
                0,
                Some("overlay exceeds max instructions: 2 > 1".to_owned()),
            ),
            (
                0,
                exact_bytes - 1,
                Some(format!(
                    "overlay exceeds max bytes: more than {}",
                    exact_bytes - 1
                )),
            ),
            (2, exact_bytes, None),
        ] {
            let state = fixture();
            let source = signed(&state, &program, GAS);
            let mut block = next_block(&state);
            let fragments = block.committed_fragment_count();
            let mut tx =
                block.transaction_for_fastpq_testing(Hash::from(source.hash_as_entrypoint()));
            // Authorize the real role instruction so its missing target, not permission admission,
            // tests rollback after the preceding account write.
            tx.world.account_permissions.insert(
                ALICE_ID.clone(),
                BTreeSet::from([executor_permission::role::CanManageRoles.into()]),
            );
            tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
            tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
            tx.pipeline.overlay_max_instructions = count_cap;
            tx.pipeline.overlay_max_bytes = byte_cap;
            let error = Executor::Initial.execute_transaction(&mut tx, &ALICE_ID, &source, &mut cache).map_err(crate::execution_attempt::expect_completed_rejection)
                .expect_err("the actual group either exceeds admission or reaches its missing-role instruction");
            assert_eq!(
                tx.last_tx_gas_used, expected_gas,
                "cap refusal after a completed VM must retain exactly its real work"
            );
            if let Some(reason) = expected_limit {
                assert!(
                    matches!(&error, ValidationFail::NotPermitted(actual) if actual == &reason),
                    "{error:?}"
                );
                assert!(tx.execution_effect_limit_exceeded());
                assert!(
                    tx.world
                        .account(&ALICE_ID)
                        .unwrap()
                        .metadata()
                        .get("raw_work_written")
                        .is_none(),
                    "the complete exported group is admitted before its first effect"
                );
            } else {
                // The exact boundary passes the real artifact group. Its second
                // instruction then fails through the normal missing-role policy.
                assert!(
                    matches!(&error, ValidationFail::InstructionFailed(
                    iroha_data_model::isi::error::InstructionExecutionError::Find(
                        iroha_data_model::query::error::FindError::Role(role)))
                    if role == &"raw_work_missing_role".parse::<RoleId>().unwrap()),
                    "{error:?}"
                );
                assert!(!tx.execution_effect_limit_exceeded());
                assert_eq!(
                    tx.world
                        .account(&ALICE_ID)
                        .unwrap()
                        .metadata()
                        .get("raw_work_written"),
                    Some(&Json::new(7))
                );
            }
            drop(tx);
            assert!(
                block
                    .world
                    .account(&ALICE_ID)
                    .unwrap()
                    .metadata()
                    .get("raw_work_written")
                    .is_none()
            );
            assert_eq!(block.committed_fragment_count(), fragments);
        }
    }

    #[test]
    fn signed_quarantine_gas_cap_narrows_the_root_limit_with_exact_boolean_classification() {
        let program = account_write_program(false);
        let (independent_result, expected_gas, _) = run_vm(&program, GAS);
        independent_result.unwrap();
        assert!(expected_gas > 1);
        let mut cache = IvmCache::new();
        // The cap is the root gas limit. A reserved syscall quote must be affordable before its
        // unused part is refunded, so the smallest sufficient limit can exceed the gas a
        // completed run is finally charged. Measure it with disposable quarantine roots.
        let minimal_gas = {
            let state = fixture();
            let mut metadata = iroha_model_base::metadata::Metadata::default();
            metadata.insert(
                crate::tx::QUARANTINE_METADATA_KEY.parse().unwrap(),
                Json::new(true),
            );
            let source = TransactionBuilder::new(
                state.network_id,
                ALICE_ID.clone(),
                FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(GAS)),
            )
            .with_metadata(metadata)
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program.clone())))
            .sign(ALICE_KEYPAIR.private_key());
            super::effect_budget::minimal_sufficient_gas_cap(
                |cap| {
                    let mut block = next_block(&state);
                    let mut tx = block
                        .transaction_for_fastpq_testing(Hash::from(source.hash_as_entrypoint()));
                    tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
                    tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
                    tx.pipeline.quarantine_tx_max_gas = cap;
                    Executor::Initial
                        .execute_transaction(&mut tx, &ALICE_ID, &source, &mut cache)
                        .map_err(crate::execution_attempt::expect_completed_rejection)
                        .is_ok()
                },
                expected_gas,
                GAS,
            )
        };
        assert!(minimal_gas >= expected_gas);
        // The capped root meets exactly the boundary the same program meets under that gas
        // limit in an independent VM.
        let independent_minimal_gas = super::effect_budget::minimal_sufficient_gas_cap(
            |gas| run_vm(&program, gas).0.is_ok(),
            expected_gas,
            GAS,
        );
        assert_eq!(
            minimal_gas, independent_minimal_gas,
            "expected_gas={expected_gas}"
        );
        assert!(matches!(
            run_vm(&program, minimal_gas - 1).0,
            Err(error) if error.fault_kind()
                == Some(iroha_data_model::executor::fault::IvmFaultKindV1::OutOfGas)
        ));
        for case in 0..7 {
            // `min(signed limit, cap)` governs a quarantine root; 0 means no cap, and only an
            // exact authenticated boolean `true` classifies a transaction as quarantined.
            let (marker, cap, success) = match case {
                0 => (Some(Json::new(true)), minimal_gas, true),
                1 => (Some(Json::new(true)), minimal_gas - 1, false),
                2 => (Some(Json::new(true)), GAS.saturating_mul(2), true),
                3 => (Some(Json::new(true)), 0, true),
                4 => (Some(Json::new(false)), 1, true),
                5 => (Some(Json::new("true")), 1, true),
                _ => (None, 1, true),
            };
            let state = fixture();
            let mut metadata = iroha_model_base::metadata::Metadata::default();
            if let Some(marker) = marker {
                metadata.insert(crate::tx::QUARANTINE_METADATA_KEY.parse().unwrap(), marker);
            }
            let source = TransactionBuilder::new(
                state.network_id,
                ALICE_ID.clone(),
                FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(GAS)),
            )
            .with_metadata(metadata)
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program.clone())))
            .sign(ALICE_KEYPAIR.private_key());
            let mut block = next_block(&state);
            let fragments = block.committed_fragment_count();
            let mut tx =
                block.transaction_for_fastpq_testing(Hash::from(source.hash_as_entrypoint()));
            tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
            tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
            tx.pipeline.quarantine_tx_max_gas = cap;
            let result = Executor::Initial
                .execute_transaction(&mut tx, &ALICE_ID, &source, &mut cache)
                .map_err(crate::execution_attempt::expect_completed_rejection);
            assert!(
                !tx.execution_effect_limit_exceeded(),
                "actual VM work is not fee-exempt instruction preflight"
            );
            if success {
                result.unwrap();
                assert_eq!(tx.last_tx_gas_used, expected_gas);
                tx.apply();
            } else {
                assert!(
                    matches!(&result, Err(ValidationFail::IvmFault(fault))
                        if fault.kind == iroha_data_model::executor::fault::IvmFaultKindV1::OutOfGas),
                    "{result:?}"
                );
                // The capped root retains the work it consumed, never more than the cap.
                assert!(tx.last_tx_gas_used > 0 && tx.last_tx_gas_used <= cap);
                assert!(
                    tx.world
                        .account(&ALICE_ID)
                        .unwrap()
                        .metadata()
                        .get("raw_work_written")
                        .is_none(),
                    "an exhausted root applies no queued write"
                );
                drop(tx);
            }
            assert_eq!(
                block.committed_fragment_count(),
                fragments + usize::from(success)
            );
            assert_eq!(
                block
                    .world
                    .account(&ALICE_ID)
                    .unwrap()
                    .metadata()
                    .get("raw_work_written")
                    .is_some(),
                success
            );
        }
    }
}
