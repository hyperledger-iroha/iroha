// A certified Parliament activation binds code through its own path.
//
// Included into the `world.rs` test module, whose Parliament certificate fixtures it uses.

/// Two registered artifacts and one contract address that runs the first of them.
struct UpdatableContractFixture {
    contract_address: ContractAddress,
    original: Hash,
    update: Hash,
    update_abi: Hash,
}

fn register_signed_artifact(stx: &mut StateTransaction<'_, '_>, answer: u64) -> (Hash, Hash) {
    let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    let source = format!(
        "seiyaku Updatable {{ view fn inspect() authorize(anyone) -> int {{ return {answer}; }} }}"
    );
    let (code, _) = kotodama_lang::compiler::Compiler::new()
        .compile_source_with_manifest(&source)
        .expect("compile contract fixture");
    let manifest = ivm::verify_contract_artifact_with_declared_profile(&code)
        .expect("verify contract fixture")
        .manifest;
    let code_hash = manifest.code_hash.expect("artifact code hash");
    let abi_hash = manifest.abi_hash.expect("artifact ABI hash");
    let artifact_id = ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash);
    scode::RegisterSmartContractBytes { artifact_id, code }.expect_execute(
        &ALICE_ID,
        stx,
        "register artifact bytes",
    );
    let manifest = manifest
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &ALICE_KEYPAIR,
        )
        .expect("sign bounded fixture manifest");
    scode::RegisterSmartContractCode {
        artifact_id,
        manifest,
    }
    .expect_execute(&ALICE_ID, stx, "register artifact manifest");
    (code_hash, abi_hash)
}

/// Seed a contract that ALICE owns, runs at revision 2, and has an update ready to bind.
fn seed_updatable_contract(stx: &mut StateTransaction<'_, '_>) -> UpdatableContractFixture {
    Register::account(Account::new(ALICE_ID.clone())).expect_execute(
        &ALICE_ID,
        stx,
        "seed owner and proposer",
    );
    let (original, _) = register_signed_artifact(stx, 1);
    let (update, update_abi) = register_signed_artifact(stx, 2);
    assert_ne!(original, update, "the fixture needs two artifacts");
    let contract_address =
        ContractAddress::derive(stx.network_id(), &ALICE_ID, 91, DataSpaceId::UNIVERSAL)
            .expect("contract address");
    super::ensure_contract_subject_binding(
        &ALICE_ID,
        stx,
        &contract_address,
        Some(
            crate::smartcontracts::code::ContractSubjectBinding::new_direct(
                &contract_address,
                ALICE_ID.clone(),
            ),
        ),
    )
    .expect("seed account-owned contract subject");
    activation(&contract_address, 1, original).expect_execute(
        &ALICE_ID,
        stx,
        "the owner activates code while no entry covers the address",
    );
    UpdatableContractFixture {
        contract_address,
        original,
        update,
        update_abi,
    }
}

fn activation(
    contract_address: &ContractAddress,
    expected_revision: u64,
    code_hash: Hash,
) -> scode::ActivateContractInstance {
    scode::ActivateContractInstance {
        contract_address: contract_address.clone(),
        expected_revision,
        code_hash,
    }
}

fn protect(stx: &mut StateTransaction<'_, '_>, entries: &[&str]) {
    let parameter = iroha_data_model::parameter::custom::CustomParameter::new(
        iroha_data_model::parameter::custom::CustomParameterId(
            crate::smartcontracts::code::PROTECTED_CONTRACT_NAMESPACES_PARAMETER
                .parse()
                .expect("parameter id"),
        ),
        Json::new(
            entries
                .iter()
                .map(|entry| (*entry).to_owned())
                .collect::<Vec<_>>(),
        ),
    );
    stx.world
        .set_parameter_for_testing(Parameter::Custom(parameter))
        .expect("valid fixture parameters");
}

/// `gov_protected_namespaces` reserves an address for Parliament, so it must not stop Parliament's
/// own activation there.
#[test]
fn parliament_due_certificate_updates_a_contract_in_a_protected_namespace() {
    let state = component_state_with_crypto_policy(blank_test_state());
    let block = new_dummy_block_at_height(
        NonZeroU64::new(PARLIAMENT_DUE_CERTIFICATE_HEIGHT).expect("due height is nonzero"),
    );
    let mut state_block = state.block(block.as_ref().header());
    let (certificate, fixture) = {
        let mut seed = state_block.transaction();
        let fixture = seed_updatable_contract(&mut seed);
        protect(&mut seed, &["universal"]);
        let certificate = seed_due_parliament_certificate(
            &mut seed,
            ProposalKind::ContractLifecycleGovernance(ContractLifecycleGovernanceProposalV1 {
                proposal_operator: ALICE_ID.clone(),
                contract_address: fixture.contract_address.clone(),
                expected_revision: 2,
                action: ContractLifecycleGovernanceActionV1::Activate(
                    iroha_data_model::governance::types::ActivateContractGovernanceActionV1 {
                        code_hash: ContractCodeHash::new(fixture.update.into()),
                        abi_hash: ContractAbiHash::new(fixture.update_abi.into()),
                        abi_version: AbiVersion::new(1),
                        manifest_provenance: None,
                    },
                ),
            }),
        );
        seed.apply();
        (certificate, fixture)
    };

    let mut execution = state_block.transaction();
    assert_eq!(
        execution
            .world
            .contract_instances
            .get(&fixture.contract_address),
        Some(&fixture.original),
        "the certificate has not executed yet"
    );
    let protected = crate::smartcontracts::code::protected_contract_namespaces(
        execution.world.parameters.get(),
    )
    .expect("read the stored protected namespaces")
    .unwrap_or_default();
    assert!(
        crate::smartcontracts::code::protected_contract_namespaces_cover(
            &protected,
            &fixture.contract_address,
            &execution.nexus.dataspace_catalog,
        ),
        "the stored list must cover the address when the certificate executes: {protected:?}"
    );
    assert_eq!(
        execute_due_parliament_certificate_v1(certificate.governance_attempt_id, &mut execution)
            .expect("execute certified contract activation"),
        DueParliamentCertificateExecutionV1::Applied
    );
    assert_eq!(
        execution
            .world
            .contract_instances
            .get(&fixture.contract_address),
        Some(&fixture.update),
        "the certified update must bind at the covered address"
    );
    assert_eq!(
        execution
            .world
            .governance_proposals
            .get(&certificate.proposal_id)
            .expect("governed proposal")
            .status,
        crate::state::GovernanceProposalStatus::Enacted
    );
    assert_eq!(
        execution
            .world
            .contract_subject_bindings
            .get(&fixture.contract_address)
            .expect("lifecycle binding")
            .lifecycle
            .revision,
        3,
        "the certified update must consume one revision"
    );
}
