//! The block accessor is owned by the original native execution header, not its signer.
use super::*;

#[test]
fn block_clock_requires_native_header_and_never_uses_signed_logical_time() {
    let authority = ALICE_ID.clone();
    let state = contract_test_state(&authority);
    let header_ms = 1_800_000_000_000;
    for logical_ms in [0, header_ms - 60_000, header_ms + 60_000, u64::MAX] {
        let mut block = state.block(BlockHeader::new(
            nonzero!(2_u64),
            state.view().latest_block_hash(),
            None,
            header_ms,
            0,
        ));
        let transaction = block.transaction();
        let mut host = CoreHostImpl::new(authority.clone());
        let mut vm = IVM::new(1_000_000);
        vm.load_program(
            &ivm::ProgramMetadata::default()
                .encode_for_profile(ivm::HostProfileV1::ExecutionHeaderClock),
        )
        .unwrap();
        host.set_logical_execution_time_ms(logical_ms);
        vm.set_register(10, 99);
        assert!(matches!(
            host.syscall(ivm_sys::SYSCALL_SYSVAR_BLOCK_TIME_MS, &mut vm),
            Err(ivm::VMError::PermissionDenied)
        ));
        assert_eq!(
            vm.register(10),
            99,
            "missing context must not publish a substitute clock"
        );
        host.set_query_state(&transaction);
        host.syscall(ivm_sys::SYSCALL_SYSVAR_BLOCK_TIME_MS, &mut vm)
            .unwrap();
        assert_eq!(vm.register(10), header_ms);
        host.syscall(ivm_sys::SYSCALL_CURRENT_TIME_MS, &mut vm)
            .unwrap();
        assert_eq!(vm.register(10), logical_ms);
    }
}

#[test]
fn block_clock_query_snapshot_does_not_inherit_an_execution_header() {
    let authority = ALICE_ID.clone();
    let state = contract_test_state(&authority);
    let block = state.block(BlockHeader::new(
        nonzero!(2_u64),
        state.view().latest_block_hash(),
        None,
        42,
        0,
    ));
    let mut host = CoreHostImpl::new(authority);
    host.set_query_state(&block);
    let mut vm = IVM::new(1_000_000);
    vm.load_program(
        &ivm::ProgramMetadata::default()
            .encode_for_profile(ivm::HostProfileV1::ExecutionHeaderClock),
    )
    .unwrap();
    host.syscall(ivm_sys::SYSCALL_SYSVAR_BLOCK_TIME_MS, &mut vm)
        .unwrap();
    assert_eq!(vm.register(10), 42);
    drop(host);
    drop(block);
    let view = state.view();
    let mut host = CoreHostImpl::new(ALICE_ID.clone());
    host.set_query_state(&view);
    assert!(matches!(
        host.syscall(ivm_sys::SYSCALL_SYSVAR_BLOCK_TIME_MS, &mut vm),
        Err(ivm::VMError::PermissionDenied)
    ));
}

#[test]
fn signed_contract_execution_keeps_transaction_and_native_header_times_distinct() {
    let authority = ALICE_ID.clone();
    let state = contract_test_state(&authority);
    let original_parent = state
        .view()
        .latest_block_hash()
        .expect("original signed host genesis");
    assert_eq!(state.committed_height(), 1);
    // Component fixture only: ordinary change-set application selects the explicit profile.
    // Certified-chain governance is qualified separately; this fixture grants no production path.
    {
        let catalog = crate::runtime::release_catalog().unwrap();
        let mut world = state.world.block();
        let change = catalog
            .activation(
                crate::runtime::catalog::HEADER_CLOCK_MODULE,
                world.runtime_selection.get(),
                &crate::runtime::change_set::PublishedDefinitions(&world.runtime_definitions),
                state.network_id,
                1,
                [0x51; 32],
            )
            .unwrap();
        let applied = change
            .apply(
                world.runtime_selection.get(),
                &crate::runtime::change_set::PublishedDefinitions(&world.runtime_definitions),
            )
            .unwrap();
        for (id, descriptor) in applied.published {
            world.runtime_definitions.insert(id, descriptor);
        }
        *world.runtime_selection.get_mut() = applied.selection;
        world.commit();
    }
    let (artifact, _) = kotodama_lang::compiler::Compiler::new_with_options(
        kotodama_lang::compiler::CompilerOptions {
            host_profile: ivm::HostProfileV1::ExecutionHeaderClock,
            ..Default::default()
        },
    )
    .compile_source_with_manifest(
        r#"
seiyaku Clock {
    error enum ClockError { HeaderMismatch = 1, TransactionMismatch = 2 }
    kotoage fn check(int expected_header, int expected_transaction) authorize(anyone) {
        require(context::block_time_ms() == expected_header, ClockError::HeaderMismatch);
        require(context::transaction_time_ms() == expected_transaction, ClockError::TransactionMismatch);
    }
}"#,
    )
    .unwrap();
    let contract = install_contract_artifact_with_interface_and_lifecycle(
        &state,
        &authority,
        artifact,
        801,
        false,
        |_| {},
    );
    assert_eq!(state.committed_height(), 1);
    assert_eq!(
        state.view().latest_block_hash(),
        Some(original_parent),
        "contract installation retains the original signed genesis"
    );
    let header_ms = 1_800_000_000_000_u64;
    let mut cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    for transaction_ms in [header_ms - 30_000, header_ms + 30_000] {
        let invocation = contract_invocation_from_json(
            &state,
            contract.clone(),
            "check",
            &Json::from(norito::json!({
                "expected_header": (header_ms.to_string()), "expected_transaction": (transaction_ms.to_string())
            })),
        );
        let dataspace = contract.dataspace_id().unwrap();
        let mut builder = TransactionBuilder::new(
            state.network_id,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(
                Vec::new(),
                core::num::NonZeroU64::new(1_000_000),
            ),
        )
        .with_executable(Executable::ContractCall(invocation));
        builder.set_creation_time(std::time::Duration::from_millis(transaction_ms));
        let tx = builder.sign(ALICE_KEYPAIR.private_key());
        let mut block = state.block(BlockHeader::new(
            nonzero!(2_u64),
            state.view().latest_block_hash(),
            None,
            header_ms,
            0,
        ));
        let mut stx =
            block.transaction_for_fastpq_testing(iroha_crypto::Hash::from(tx.hash_as_entrypoint()));
        stx.current_dataspace_id = Some(dataspace);
        stx.world.current_dataspace_id = Some(dataspace);
        crate::executor::Executor::Initial
            .execute_transaction(&mut stx, &authority, &tx, &mut cache)
            .expect("compiled clock accessors must observe their separate original sources");
    }
}
