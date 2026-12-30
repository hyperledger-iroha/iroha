// A nested contract call stays within the caller's exact execution profile.
mod nested_profile_tests {
    //! Mixed-profile nested calls (ordinary and runtime lifecycle policies, in either direction)
    //! are refused deterministically at the authenticated callee-preparation boundary, before
    //! any argument is copied, runtime checked out or host state changed. Same-profile calls
    //! must still respect the invoking State's execution policy.
    use super::*;
    use iroha_data_model::executor::{IvmAdmissionError, fault::IvmFaultKindV1};
    use ivm_abi::error::{VmErrorRef, VmTrap};

    const CALLER: &str = r"
seiyaku ProfileCaller { view fn main() authorize(anyone) -> int { return 0; } }
";
    const CALLEE: &str = r"
seiyaku ProfileCallee { view fn value() authorize(anyone) -> int { return 42; } }
";

    /// A contract test state whose root selects the runtime lifecycle host profile (C10).
    fn lifecycle_state(authority: &AccountId) -> State {
        let state = contract_test_state(authority);
        for module in [
            crate::runtime::catalog::additions::RUNTIME_LIFECYCLE.module,
            crate::runtime::catalog::additions::CONTRACT_LIFECYCLE.module,
        ] {
            crate::runtime::activate_additions_for_testing(&state.world, module)
                .expect("activate the lifecycle additions");
        }
        state
    }

    /// Install a contract compiled for the runtime lifecycle host profile.
    fn install_lifecycle_contract(
        state: &State,
        authority: &AccountId,
        source: &str,
        nonce: u64,
    ) -> ContractAddress {
        let compiler = kotodama_lang::compiler::Compiler::new_with_options(
            kotodama_lang::compiler::CompilerOptions {
                mode: kotodama_lang::compiler::CompilerMode::Production,
                host_policy: ivm::SyscallPolicy::AbiV1RuntimeLifecycle,
                ..kotodama_lang::compiler::CompilerOptions::default()
            },
        );
        let (code, _manifest) = compiler
            .compile_source_with_manifest(source)
            .expect("compile lifecycle-profile contract");
        assert_eq!(
            ivm::IvmProfileId::declared(&code),
            Some(ivm::IvmProfileId::C10_RUNTIME_LIFECYCLE)
        );
        install_contract_artifact_with_interface_and_lifecycle(
            state,
            authority,
            code,
            nonce,
            false,
            |_| {},
        )
    }

    fn artifact_of(state: &State, contract: &ContractAddress) -> (Hash, Vec<u8>) {
        let view = state.view();
        let code_hash = *view
            .world()
            .contract_instances()
            .get(contract)
            .expect("installed contract");
        let artifact = ContractArtifactId::new(contract.dataspace_id().unwrap(), code_hash);
        let bytes = view
            .world()
            .contract_code()
            .get(&artifact)
            .expect("installed code")
            .to_vec();
        (code_hash, bytes)
    }

    /// A prepared-contract cache that already holds `contract` under the profile its root
    /// resolves for it.
    fn warm_cache(state: &State, contract: &ContractAddress) -> PreparedContractCache {
        let cache = PreparedContractCache::default();
        let (code_hash, bytes) = artifact_of(state, contract);
        let view = state.view();
        let prepared = cache
            .get_or_prepare_in_world(view.world(), code_hash, &bytes)
            .expect("warm the callee");
        assert_eq!(
            Some(prepared.profile_id()),
            ivm::IvmProfileId::declared(&bytes)
        );
        cache
    }

    /// The call is refused with the same metered `PermissionDenied`, whether the callee was
    /// prepared before or not, and publishes no State, no return value and no descriptor change.
    fn assert_nested_policy_refused(
        state: &State,
        authority: &AccountId,
        caller: &ContractAddress,
        callee: &ContractAddress,
        warm: PreparedContractCache,
    ) {
        let mut refusals = Vec::new();
        for cache in [PreparedContractCache::default(), warm] {
            let (result, vm, overlay) = call_contract_syscall_with_prepared_cache(
                state,
                authority,
                caller,
                callee,
                "value",
                &Json::new(()),
                cache,
            );
            let error = result.expect_err("the active policy refuses this nested call");
            assert!(
                matches!(
                    error.as_unmetered(),
                    VmErrorRef::Trap(VmTrap::PermissionDenied)
                ),
                "the refusal is a deterministic permission fault, not a deferral: {error:?}"
            );
            assert!(error.execution_deferral().is_none());
            let ivm::VMError::Trap(VmTrap::Metered { gas, .. }) = &error else {
                panic!("the boundary charge is metered: {error:?}");
            };
            assert!(*gas > 0, "the boundary is charged");
            assert_eq!(error.fault_kind(), Some(IvmFaultKindV1::PermissionDenied));
            assert!(overlay.is_empty(), "a refused call publishes no State");
            assert!(
                matches!(vm.load_u64(vm.register(14)), Ok(0)),
                "a refused call writes no return value"
            );
            refusals.push(format!("{error:?}"));
        }
        assert_eq!(
            refusals[0], refusals[1],
            "cache warmth changes neither the refusal nor its charge"
        );
    }

    #[test]
    fn an_ordinary_caller_cannot_call_a_lifecycle_callee() {
        let authority = fixture_account("alice");
        let state = lifecycle_state(&authority);
        let caller = install_contract(&state, &authority, CALLER, 0);
        let callee = install_lifecycle_contract(&state, &authority, CALLEE, 1);
        assert_eq!(
            ivm::IvmProfileId::declared(&artifact_of(&state, &caller).1),
            Some(ivm::IvmProfileId::C10_ABI_V1)
        );
        assert_nested_policy_refused(
            &state,
            &authority,
            &caller,
            &callee,
            warm_cache(&state, &callee),
        );
    }

    #[test]
    fn a_lifecycle_caller_cannot_call_an_ordinary_callee() {
        let authority = fixture_account("alice");
        let state = lifecycle_state(&authority);
        let caller = install_lifecycle_contract(&state, &authority, CALLER, 0);
        let callee = install_contract(&state, &authority, CALLEE, 1);
        assert_nested_policy_refused(
            &state,
            &authority,
            &caller,
            &callee,
            warm_cache(&state, &callee),
        );
    }

    const TRACE: u64 = 4096;

    fn install_zk_callee(state: &State, authority: &AccountId) -> ContractAddress {
        use kotodama_lang::compiler::{Compiler, CompilerOptions};

        let (code, _) = Compiler::new_with_options(CompilerOptions {
            force_zk: true,
            zk_trace_cycles: std::num::NonZeroU64::new(TRACE).unwrap(),
            ..CompilerOptions::default()
        })
        .compile_source_with_manifest(CALLEE)
        .expect("compile ZK callee");
        install_contract_artifact_with_interface_and_lifecycle(
            state,
            authority,
            code,
            1,
            false,
            |_| {},
        )
    }

    #[test]
    fn deployed_zk_calls_and_view_binding_recheck_the_committed_trace_limit() {
        use iroha_data_model::pipeline_validity_policy::PipelineValidityPolicyV1;

        let authority = fixture_account("alice");
        let state = contract_test_state(&authority);
        let caller = install_contract(&state, &authority, CALLER, 0);
        let callee = install_zk_callee(&state, &authority);
        let _retention = exclusive_cache_configuration();
        let warm = warm_cache(&state, &callee);
        let (hash, _) = artifact_of(&state, &callee);
        let prepared = warm.get(hash).expect("resident callee");
        assert_eq!(prepared.metadata().max_cycles, TRACE);
        let mut host = CoreHost::new(authority.clone());
        host.bind_authorized_deployed_contract_view_runtime_context(
            &state.query_view(),
            &callee,
            None,
            &prepared,
            "value",
        )
        .map_err(crate::execution_attempt::expect_completed_rejection)
        .expect("the original policy admits the ZK view");

        let mut policy = PipelineValidityPolicyV1::protocol_default();
        policy.ivm_max_cycles_upper_bound = TRACE - 1;
        let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world)
            .expect("funded parameter fixture block");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Custom(policy.into_custom_parameter()),
            state.world.sccp_committee_generations.allocation_budget(),
        )
        .expect("valid committed admission ceiling");
        parameters.commit();

        let rejection = host
            .bind_authorized_deployed_contract_view_runtime_context(
                &state.query_view(),
                &callee,
                None,
                &prepared,
                "value",
            )
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err("the same ZK view now exceeds the active ceiling");
        assert!(matches!(
            rejection,
            ValidationFail::IvmAdmission(IvmAdmissionError::MaxCyclesExceedsUpperBound(info))
                if info.max_cycles == TRACE && info.upper_bound == TRACE - 1
        ));
        assert!(host.current_contract_runtime_context.is_none());
        assert!(host.current_entrypoint_authorization.is_none());
        assert!(
            warm.get(hash).is_some(),
            "the old preparation remains cached"
        );
        assert_nested_policy_refused(&state, &authority, &caller, &callee, warm);
    }

    #[test]
    fn deployed_zk_calls_require_an_available_backend_even_within_the_limit() {
        let authority = fixture_account("alice");
        let state = contract_test_state(&authority);
        let callee = install_zk_callee(&state, &authority);
        let (hash, _) = artifact_of(&state, &callee);
        let artifact = ContractArtifactId::new(callee.dataspace_id().unwrap(), hash);
        let _retention = exclusive_cache_configuration();
        let warm = warm_cache(&state, &callee);
        let mut block = state.block(BlockHeader::new(
            nonzero!(2_u64),
            state.view().latest_block_hash(),
            None,
            0,
            0,
        ));
        let prepared = QueryStateRef::Block(&block)
            .prepare_contract_cache_hit(&warm, hash)
            .expect("an enabled backend admits the ZK callee")
            .expect("resident callee");
        block.zk.pipa_r.enabled = false;
        block.zk.stark.enabled = false;
        assert!(matches!(
            QueryStateRef::Block(&block).prepare_contract_cache_hit(&warm, hash),
            Err(ivm::VMError::Trap(VmTrap::PermissionDenied))
        ));
        let tx = block.transaction();
        assert!(matches!(
            QueryStateRef::Transaction(&tx)
                .prepare_contract_cache_miss(&PreparedContractCache::default(), artifact),
            Err(ivm::VMError::Trap(VmTrap::PermissionDenied))
        ));
        let rejection = CoreHost::new(authority)
            .bind_authorized_deployed_contract_view_runtime_context(
                &tx, &callee, None, &prepared, "value",
            )
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err("a trace ceiling alone does not enable ZK execution");
        assert!(matches!(
            rejection,
            ValidationFail::IvmAdmission(IvmAdmissionError::UnsupportedFeatureBits(
                ivm::ivm_mode::ZK
            ))
        ));
    }

    #[test]
    fn same_profile_calls_are_unchanged() {
        let authority = fixture_account("alice");
        let state = lifecycle_state(&authority);
        let pairs = [
            (
                install_contract(&state, &authority, CALLER, 0),
                install_contract(&state, &authority, CALLEE, 1),
            ),
            (
                install_lifecycle_contract(&state, &authority, CALLER, 2),
                install_lifecycle_contract(&state, &authority, CALLEE, 3),
            ),
        ];
        for (caller, callee) in pairs {
            for cache in [
                PreparedContractCache::default(),
                warm_cache(&state, &callee),
            ] {
                let (result, vm, overlay) = call_contract_syscall_with_prepared_cache(
                    &state,
                    &authority,
                    &caller,
                    &callee,
                    "value",
                    &Json::new(()),
                    cache,
                );
                result.expect("a same-profile nested call completes");
                assert!(overlay.is_empty(), "a view call publishes no State");
                assert_eq!(
                    render_nested_result(
                        &vm,
                        iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::Int
                    ),
                    norito::json!("42")
                );
            }
        }
    }
}
