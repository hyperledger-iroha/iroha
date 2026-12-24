//! The two gates on `gov_protected_namespaces`: direct deployment and contract calls.
//!
//! Every case executes signed transactions in certified blocks, so a call reaches the transaction
//! gate and a deployment reaches its instruction handler the way they do on a node.

use core::num::NonZeroU64;
use std::time::Duration;

use iroha_core::{
    state::{GovernanceProposalRecord, GovernanceProposalStatus, World},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    governance::types::{
        AbiVersion, ContractAbiHash, ContractCodeHash, DeployContractProposal, ProposalKind,
    },
    isi::smart_contract_code::CommitContractDeployment,
    parameter::{CustomParameter, CustomParameterId, Parameter},
    prelude::*,
    smart_contract::ContractAddress,
    transaction::{FeePaymentIntent, executable::ContractInvocation},
};
use iroha_executor_data_model::permission::{
    account::{AccountAliasPermissionScope, CanManageAccountAlias},
    parameter::CanSetParameters,
};
use iroha_model_base::{name::Name, topology::DataSpaceId};
use iroha_primitives::json::Json;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

const CALL_REFUSED: &str =
    "deployment into governed contract address requires enacted governance proposal";
const DEPLOYMENT_REFUSED: &str = "protected contract namespaces require Parliament deployment";
const POLICY_REFUSED: &str = "invalid protected-contract namespace policy";

/// A chain with one deployed contract, whose account may also deploy directly and set parameters.
struct Gates {
    chain: CertifiedTestChain,
    /// Time of the next block. Every transaction is signed at it, so no two are equal.
    now_ms: u64,
    /// The contract every call goes to. It was installed without a governance proposal.
    called: ContractAddress,
    code_hash: Hash,
    abi_hash: Hash,
    /// Nonce of the next direct deployment.
    nonce: u64,
}

impl Gates {
    fn start() -> Self {
        let (program, manifest) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                r"
seiyaku GateProbe {
    permission Run;
    state StateMap<int, int> Applied;
    kotoage fn touch() authorize(Run) { Applied[7] = 9; }
}
",
            )
            .expect("compile the called contract");
        let code_hash = manifest.code_hash.expect("compiled code hash");
        let abi_hash = manifest.abi_hash.expect("compiled ABI hash");
        let world = World::with(
            std::iter::empty::<Domain>(),
            [Account::new(ALICE_ID.clone()).build(&ALICE_ID)],
            std::iter::empty::<AssetDefinition>(),
        );
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).expect("certified chain");
        let now_ms = 1_010;
        let called = chain.install_lifecycle_contract_for_testing(
            now_ms,
            &ALICE_KEYPAIR,
            100,
            program,
            manifest,
        );
        chain.setup_world_at(now_ms, |tx| {
            for permission in [
                Permission::from(CanSetParameters),
                Permission::from(CanManageAccountAlias {
                    scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::UNIVERSAL),
                }),
            ] {
                tx.world.add_account_permission(&ALICE_ID, permission);
            }
        });
        chain.commit_at(now_ms, Vec::new());
        Self {
            chain,
            now_ms: now_ms + 10,
            called,
            code_hash,
            abi_hash,
            nonce: 0,
        }
    }

    /// Commit one signed transaction and return the reason if it was rejected.
    fn commit(&mut self, transaction: SignedTransaction) -> Result<(), String> {
        let applied = self.chain.commit_at(self.now_ms, vec![transaction]);
        self.now_ms += 10;
        let committed = self.chain.committed(self.chain.height());
        let (_, output) = committed
            .block()
            .network_execution_output_at(0)
            .expect("the transaction has an output");
        if applied == [true] {
            Ok(())
        } else {
            Err(format!("{:?}", output.result()))
        }
    }

    fn submit(&mut self, instruction: impl Into<InstructionBox>) -> Result<(), String> {
        let transaction = self
            .chain
            .sign(&ALICE_KEYPAIR, [instruction.into()], self.now_ms);
        self.commit(transaction)
    }

    fn protect<S: AsRef<str>>(&mut self, namespaces: &[S]) {
        let namespaces: Vec<_> = namespaces
            .iter()
            .map(|namespace| namespace.as_ref().to_owned())
            .collect();
        self.submit(SetParameter::new(policy(Json::new(namespaces))))
            .expect("a valid list is committed");
    }

    fn call(&mut self) -> Result<(), String> {
        let mut builder = TransactionBuilder::new(
            self.chain.network_id(),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(50_000_000)),
        );
        builder.set_creation_time(Duration::from_millis(self.now_ms));
        let transaction = builder
            .with_executable(Executable::ContractCall(ContractInvocation {
                contract_address: self.called.clone(),
                expected_code_hash: self.code_hash,
                entrypoint: "touch".to_owned(),
                arguments: None,
            }))
            .sign(ALICE_KEYPAIR.private_key());
        self.commit(transaction)
    }

    /// The address the next direct deployment creates.
    fn next_deployment(&self) -> ContractAddress {
        ContractAddress::derive(
            &self.chain.network_id(),
            &ALICE_ID,
            self.nonce,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address")
    }

    fn deploy(&mut self) -> Result<(), String> {
        let deployment = CommitContractDeployment {
            expected_deploy_nonce: self.nonce,
            contract_address: self.next_deployment(),
            code_hash: self.code_hash,
            contract_alias: format!("probe{}::universal", self.nonce)
                .parse()
                .expect("contract alias"),
            lease_expiry_ms: None,
            expected_previous_contract_address: None,
        };
        self.submit(deployment)?;
        self.nonce += 1;
        Ok(())
    }

    /// Store a deploy proposal for the called contract, visible from the next block.
    fn propose(&self, code_hash: Hash, status: GovernanceProposalStatus) {
        let proposal = GovernanceProposalRecord {
            proposer: ALICE_ID.clone(),
            kind: ProposalKind::DeployContract(DeployContractProposal {
                proposal_operator: ALICE_ID.clone(),
                contract_address: self.called.clone(),
                code_hash: ContractCodeHash::new(<[u8; 32]>::from(code_hash)),
                abi_hash: ContractAbiHash::new(<[u8; 32]>::from(self.abi_hash)),
                abi_version: AbiVersion::new(1),
                manifest_provenance: None,
            }),
            created_height: self.chain.height(),
            status,
        };
        self.chain.setup_world_at(self.now_ms, |tx| {
            tx.world
                .governance_proposals_mut()
                .insert([0x51; 32], proposal);
        });
    }
}

fn policy(payload: Json) -> Parameter {
    let name: Name = "gov_protected_namespaces".parse().expect("parameter name");
    Parameter::Custom(CustomParameter::new(CustomParameterId::new(name), payload))
}

#[track_caller]
fn assert_refused(outcome: &Result<(), String>, reason: &str) {
    let error = outcome.as_ref().expect_err("the gate must refuse");
    assert!(error.contains(reason), "unexpected refusal: {error}");
}

#[test]
fn calls_outside_the_listed_namespaces_need_no_proposal() {
    let mut gates = Gates::start();
    gates.call().expect("no list is committed");
    gates.protect(&["apps", "system"]);
    gates
        .call()
        .expect("a list that does not cover the contract must not stop calls to it");
    gates
        .deploy()
        .expect("a list that does not cover the address must not stop its deployment");
}

#[test]
fn calls_to_a_listed_contract_need_its_exact_enacted_proposal() {
    let mut gates = Gates::start();
    gates.protect(&["universal"]);
    assert_refused(&gates.call(), CALL_REFUSED);

    gates.propose(gates.code_hash, GovernanceProposalStatus::Proposed);
    assert_refused(&gates.call(), CALL_REFUSED);

    gates.propose(Hash::new(b"other code"), GovernanceProposalStatus::Enacted);
    assert_refused(&gates.call(), CALL_REFUSED);

    gates.propose(gates.code_hash, GovernanceProposalStatus::Enacted);
    gates
        .call()
        .expect("the enacted proposal names this address, code and ABI");
}

#[test]
fn both_gates_decide_every_membership_form_alike() {
    let mut gates = Gates::start();
    let called = gates.called.to_string();
    for form in ["*", "dataspace:0", "universal"] {
        gates.protect(&[form]);
        assert_refused(&gates.call(), CALL_REFUSED);
        assert_refused(&gates.deploy(), DEPLOYMENT_REFUSED);
    }

    // An exact address protects that address and no other.
    let deployed = gates.next_deployment().to_string();
    gates.protect(&[&called, &deployed]);
    assert_refused(&gates.call(), CALL_REFUSED);
    assert_refused(&gates.deploy(), DEPLOYMENT_REFUSED);
    gates.protect(&[&deployed]);
    gates.call().expect("only the other address is listed");
    assert_refused(&gates.deploy(), DEPLOYMENT_REFUSED);
    gates.protect(&[&called]);
    assert_refused(&gates.call(), CALL_REFUSED);
    gates.deploy().expect("only the other address is listed");

    for other in ["apps", "Universal", "dataspace:1", "dataspace:00"] {
        gates.protect(&[other]);
        gates.call().expect("no form matches");
        gates.deploy().expect("no form matches");
    }
}

#[test]
fn an_empty_list_lifts_both_gates() {
    let mut gates = Gates::start();
    gates.protect(&["*"]);
    assert_refused(&gates.call(), CALL_REFUSED);
    assert_refused(&gates.deploy(), DEPLOYMENT_REFUSED);
    gates.protect::<&str>(&[]);
    gates.call().expect("an empty list protects nothing");
    gates.deploy().expect("an empty list protects nothing");
}

#[test]
fn a_malformed_stored_list_closes_both_gates() {
    let mut gates = Gates::start();
    gates.chain.setup_world_at(gates.now_ms, |tx| {
        tx.world
            .set_parameter_for_testing(policy(Json::new("apps")))
            .expect("store a list that no reader accepts");
    });
    assert_refused(&gates.call(), POLICY_REFUSED);
    assert_refused(&gates.deploy(), POLICY_REFUSED);
    gates.protect(&["apps"]);
    gates
        .call()
        .expect("a valid list replaces the malformed one");
    gates
        .deploy()
        .expect("a valid list replaces the malformed one");
}
