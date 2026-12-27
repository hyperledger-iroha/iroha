//! A deployed ABI V1 contract stays callable under its original address.

use super::{
    ALICE_ID, ALICE_KEYPAIR, CertifiedChain, Duration, GenesisBuilder, Grant, HashOf, NetworkId,
    NodeTestChain, NonZeroU64, SAMPLE_GENESIS_ACCOUNT_KEYPAIR, State, StateReadOnly,
    TransactionEntrypoint, Validator, WorldReadOnly, accepted_executable, committed_everywhere,
    payment_fee, submit_accepted, submit_instruction, wait_until,
};
use crate::{
    manifest_signing_test_support::ManifestSigningFixture,
    smartcontracts::code::{ContractSubjectBinding, fetch_contract_lifecycle_binding},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    alias_setup::ResolvedAccountAliasV1,
    isi::smart_contract_code::{
        CommitContractDeployment, RegisterSmartContractBytes, RegisterSmartContractCode,
    },
    smart_contract::{
        CONTRACT_DEPLOY_NONCE_METADATA_KEY, ContractAddress, ContractArtifactId,
        manifest::ContractManifest,
    },
    transaction::{Executable, executable::ContractInvocation},
};
use iroha_executor_data_model::permission::account::{
    AccountAliasPermissionScope, CanManageAccountAlias,
};
use iroha_model_base::{state_path::StatePath, topology::DataSpaceId};
use mv::storage::StorageReadOnly as _;

const ALIAS: &str = "cutover::universal";

pub(super) struct Fixture {
    artifact: ContractArtifactId,
    code: Vec<u8>,
    manifest: ContractManifest,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let (code, manifest) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                r"seiyaku Opening {
                    state StateMap<int, int> Values;
                    kotoage fn write() authorize(anyone) { Values[1] = 9; }
                    kotoage fn update() authorize(anyone) { Values[1] = 19; }
                }",
            )
            .expect("compile the opening contract");
        let artifact =
            ContractArtifactId::new(DataSpaceId::UNIVERSAL, ivm::contract_code_hash(&code));
        assert_eq!(manifest.code_hash, Some(artifact.code_hash));
        assert_eq!(
            manifest.abi_hash,
            Some(Hash::prehashed(ivm::syscalls::compute_abi_hash(
                ivm::SyscallPolicy::AbiV1
            )))
        );
        let signing = ManifestSigningFixture::new();
        let manifest = manifest
            .try_signed(
                signing.context(),
                signing.max_frame_bytes(),
                &SAMPLE_GENESIS_ACCOUNT_KEYPAIR,
            )
            .expect("bounded author signature");
        Self {
            artifact,
            code,
            manifest,
        }
    }

    // Both signed plans use the same author-signed artifact. Alice's alias
    // grant covers just this one name.
    pub(super) fn append_to(&self, builder: GenesisBuilder) -> GenesisBuilder {
        Self::grant_alias(
            builder
                .append_instruction(RegisterSmartContractBytes {
                    artifact_id: self.artifact,
                    code: self.code.clone(),
                })
                .append_instruction(RegisterSmartContractCode {
                    artifact_id: self.artifact,
                    manifest: self.manifest.clone(),
                }),
        )
    }

    pub(super) fn grant_alias(builder: GenesisBuilder) -> GenesisBuilder {
        builder.append_instruction(Grant::account_permission(
            CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Alias(ResolvedAccountAliasV1::new(
                    "cutover@universal".parse().unwrap(),
                    DataSpaceId::UNIVERSAL,
                )),
            },
            ALICE_ID.clone(),
        ))
    }

    pub(super) fn deploy(&self, chain: &NodeTestChain, validators: &[Validator]) -> Deployed<'_> {
        let address = ContractAddress::derive(
            &NetworkId::from_genesis_hash(chain.genesis.hash()),
            &ALICE_ID,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .unwrap();
        let hash = submit_instruction(
            chain,
            validators,
            &ALICE_KEYPAIR,
            CommitContractDeployment {
                expected_deploy_nonce: 0,
                contract_address: address.clone(),
                code_hash: self.artifact.code_hash,
                contract_alias: ALIAS.parse().unwrap(),
                lease_expiry_ms: None,
                expected_previous_contract_address: None,
            }
            .into(),
        );
        verify_execution(validators, hash);
        let deployed = Deployed {
            fixture: self,
            address,
            bound_at_ms: validators[0]
                .state
                .view()
                .native_execution_tip()
                .unwrap()
                .creation_time_ms(),
        };
        for node in validators {
            deployed.assert_active(&node.state);
            deployed.assert_written(&node.state, None);
        }
        deployed
    }
}

fn verify_execution(validators: &[Validator], hash: HashOf<TransactionEntrypoint>) {
    assert_eq!(validators.len(), 4);
    wait_until(
        validators,
        Duration::from_secs(300),
        "certified contract transaction",
        || committed_everywhere(validators, hash),
    );
    for node in validators {
        let view = node.state.view();
        let height = view.native_execution_tip().unwrap().height();
        let block = CertifiedChain::new(&view)
            .unwrap()
            .certified(height)
            .unwrap();
        let (_, output) = block.block().network_output_at(0).expect("submitted work");
        output
            .result
            .0
            .as_ref()
            .expect("contract transaction executed");
        assert!(!payment_fee(block.committed(), &hash).is_zero());
    }
}

pub(super) struct Deployed<'a> {
    fixture: &'a Fixture,
    pub(super) address: ContractAddress,
    bound_at_ms: u64,
}

impl Deployed<'_> {
    pub(super) fn assert_active(&self, state: &State) {
        let view = state.view();
        let world = view.world();
        let id = self.fixture.artifact;
        assert_eq!(
            world
                .accounts()
                .get(&ALICE_ID)
                .unwrap()
                .metadata
                .get(CONTRACT_DEPLOY_NONCE_METADATA_KEY),
            Some(&iroha_primitives::json::Json::new(1_u64)),
        );
        assert_eq!(world.contract_code().get(&id), Some(&self.fixture.code));
        assert_eq!(
            world.contract_manifests().get(&id),
            Some(&self.fixture.manifest)
        );
        let expected = ContractSubjectBinding::new_direct(&self.address, ALICE_ID.clone())
            .with_active_code_hash(id.code_hash);
        assert_eq!(
            fetch_contract_lifecycle_binding(world, &self.address).unwrap(),
            Some(&expected)
        );
        assert_eq!(
            world.contract_subject_addresses().get(&expected.subject),
            Some(&self.address)
        );
        let alias = ALIAS.parse().unwrap();
        assert_eq!(
            world.contract_address_by_alias_at(
                &alias,
                view.native_execution_tip().unwrap().creation_time_ms()
            ),
            Some(self.address.clone()),
        );
        let record = world.contract_alias_bindings().get(&self.address).unwrap();
        assert_eq!(record.bound_at_ms, self.bound_at_ms);
        assert_eq!(record.lease_expiry_ms, None);
        assert_eq!(record.grace_until_ms, None);
    }

    // Reconstruct the actual address-scoped StateMap path and typed Norito value
    // independently of the executing VM, including when starting from cold Kura.
    pub(super) fn assert_written(&self, state: &State, written: Option<i128>) {
        let path = ivm::host::canonical_state_map_path(&"Values".parse().unwrap(), &int_record(1))
            .unwrap();
        let scope = hex::encode(Hash::new(self.address.as_str().as_bytes()).as_ref());
        let key: StatePath = format!("sc/{scope}/{path}").parse().unwrap();
        let view = state.view();
        let stored = view.world().smart_contract_state().get(&key);
        assert_eq!(stored, written.map(int_record).as_ref());
    }

    pub(super) fn invoke(&self, chain: &NodeTestChain, validators: &[Validator], update: bool) {
        for node in validators {
            self.assert_active(&node.state);
            self.assert_written(&node.state, update.then_some(9));
        }
        let accepted = accepted_executable(
            chain,
            &validators[0].state.view(),
            &ALICE_KEYPAIR,
            Executable::ContractCall(ContractInvocation {
                contract_address: self.address.clone(),
                expected_code_hash: self.fixture.artifact.code_hash,
                entrypoint: if update { "update" } else { "write" }.to_owned(),
                arguments: None,
            }),
            NonZeroU64::new(100_000),
        );
        verify_execution(validators, submit_accepted(validators, accepted));
        for node in validators {
            self.assert_active(&node.state);
            self.assert_written(&node.state, Some(if update { 19 } else { 9 }));
        }
    }
}

fn int_record(value: i128) -> Vec<u8> {
    use ivm_abi::state_value::{
        StateValueAtomV1, StateValueKindV1, StateValueNodeV1, StateValueRecordV1,
        StateValueSchemaV1, state_value_schema_hash_v1,
    };
    let schema = StateValueSchemaV1 {
        nodes: vec![StateValueNodeV1::Leaf(StateValueKindV1::Int)],
    };
    let envelope =
        ivm_abi::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::from_i128(value))
            .unwrap();
    norito::encode_canonical(&StateValueRecordV1 {
        schema_hash: state_value_schema_hash_v1(&norito::encode_canonical(&schema).unwrap()),
        atoms: vec![StateValueAtomV1::Pointer(envelope)],
    })
    .unwrap()
}
