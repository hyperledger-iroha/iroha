#![doc = "ZK verify gating tests for `CoreHost`"]
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
#![cfg(feature = "zk-tests")]
//! `CoreHost` ZK verify gating tests: ensure Unshield/ZkTransfer are rejected
//! without a prior successful `ZK_VERIFY_*` syscall.

use std::sync::Arc;

use iroha_core::{
    kura::Kura, query::store::LiveQueryStore, smartcontracts::ivm::host::CoreHost, state::State,
};
use iroha_data_model::prelude::*;
use iroha_test_samples::ALICE_ID;
use ivm::{IVM, PointerType, ProgramMetadata, encoding, instruction, syscalls as ivm_sys};
use nonzero_ext::nonzero;

const VM_GAS_LIMIT: u64 = 10_000_000;

fn make_tlv(type_id: u16, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(7 + payload.len() + 32);
    v.extend_from_slice(&type_id.to_be_bytes());
    v.push(1);
    v.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    v.extend_from_slice(payload);
    let h: [u8; 32] = iroha_crypto::Hash::new(payload).into();
    v.extend_from_slice(&h);
    v
}

fn small_proof_attachment() -> iroha_data_model::proof::ProofAttachment {
    let proof = iroha_data_model::proof::ProofBox::new("halo2/ipa".into(), vec![0xAB; 32]);
    iroha_data_model::proof::ProofAttachment::new_ref(
        "halo2/ipa".into(),
        proof,
        iroha_data_model::proof::VerifyingKeyId::new("halo2/ipa", "fixture"),
    )
}

fn store_tlv(vm: &mut IVM, cursor: &mut u64, tlv: &[u8]) -> u64 {
    vm.memory
        .input_write_aligned(cursor, tlv, 8)
        .expect("write TLV into INPUT")
}

fn missing_verify_rejection(
    instruction_box: iroha_data_model::isi::InstructionBox,
    halo2_enabled: bool,
    encode_context: &str,
    apply_context: &str,
) -> iroha_data_model::ValidationFail {
    let state = State::new_for_testing(
        iroha_core::state::World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let header = iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut transaction = block.transaction();
    let authority = ALICE_ID.clone();
    let mut vm = IVM::new(VM_GAS_LIMIT);
    let mut host = CoreHost::with_accounts(authority.clone(), Arc::new(vec![authority.clone()]));
    host.set_halo2_config(&iroha_config::parameters::actual::Halo2 {
        enabled: halo2_enabled,
        curve: iroha_config::parameters::actual::ZkCurve::Pallas,
        backend: iroha_config::parameters::actual::Halo2Backend::Ipa,
        max_k: 16,
        verifier_budget_ms: 50,
        verifier_max_batch: 4,
        ..Default::default()
    });
    vm.set_host(host);

    let bytes = norito::to_bytes(&instruction_box).expect(encode_context);
    let tlv = make_tlv(PointerType::NoritoBytes as u16, &bytes);
    let mut cursor = 0;
    let pointer = store_tlv(&mut vm, &mut cursor, &tlv);
    vm.set_register(10, pointer);
    let mut program = ProgramMetadata::default().encode();
    program.extend_from_slice(
        &encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            u8::try_from(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION)
                .expect("syscall id fits in u8"),
        )
        .to_le_bytes(),
    );
    program.extend_from_slice(&encoding::wide::encode_halt().to_le_bytes());
    vm.load_program(&program).unwrap();
    vm.run().unwrap();
    CoreHost::with_host(&mut vm, |host| {
        host.apply_queued(&mut transaction, &authority)
    })
    .expect_err(apply_context)
}

#[test]
fn unshield_without_verify_is_rejected() {
    let authority: AccountId = ALICE_ID.clone();
    // Build a Norito-encoded Unshield instruction and pass via the vendor syscall bridge.
    let asset: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let unshield = iroha_data_model::isi::zk::Unshield {
        asset,
        to: authority.clone(),
        public_amount: 1_u128.into(),
        inputs: vec![[0u8; 32]],
        outputs: Vec::new(),
        proof: small_proof_attachment(),
        root_hint: None,
    };
    let err = missing_verify_rejection(
        unshield.into(),
        false,
        "encode Unshield InstructionBox to Norito",
        "unshield must be gated by verify",
    );
    match err {
        iroha_data_model::ValidationFail::NotPermitted(msg) => {
            assert!(
                msg.contains("missing ZK_VERIFY_UNSHIELD")
                    || msg.contains("missing ZK_VERIFY_TRANSFER")
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn zktransfer_without_verify_is_rejected() {
    // Build ZkTransfer instruction
    let asset: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "gold".parse().unwrap(),
    );
    let zkt = iroha_data_model::isi::zk::ZkTransfer {
        asset,
        inputs: vec![[1u8; 32]],
        outputs: vec![[2u8; 32]],
        proof: small_proof_attachment(),
        root_hint: None,
    };
    let err = missing_verify_rejection(
        zkt.into(),
        true,
        "encode ZkTransfer InstructionBox to Norito",
        "zktranfer must be gated by verify",
    );
    match err {
        iroha_data_model::ValidationFail::NotPermitted(msg) => {
            assert!(msg.contains("missing ZK_VERIFY_TRANSFER"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn submit_ballot_without_verify_is_rejected() {
    // Build SubmitBallot instruction
    let sb = iroha_data_model::isi::zk::SubmitBallot {
        election_id: "election1".to_string(),
        ciphertext: vec![0u8; 32],
        ballot_proof: small_proof_attachment(),
        nullifier: [1u8; 32],
    };
    let err = missing_verify_rejection(
        sb.into(),
        true,
        "encode SubmitBallot InstructionBox to Norito",
        "SubmitBallot must be gated by verify",
    );
    match err {
        iroha_data_model::ValidationFail::NotPermitted(msg) => {
            assert!(msg.contains("missing ZK_VOTE_VERIFY_BALLOT"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn finalize_election_without_verify_is_rejected() {
    // Build FinalizeElection instruction
    let fin = iroha_data_model::isi::zk::FinalizeElection {
        election_id: "election1".to_string(),
        tally: vec![1, 0, 0],
        tally_proof: small_proof_attachment(),
    };
    let err = missing_verify_rejection(
        fin.into(),
        true,
        "encode FinalizeElection InstructionBox to Norito",
        "FinalizeElection must be gated by verify",
    );
    match err {
        iroha_data_model::ValidationFail::NotPermitted(msg) => {
            assert!(msg.contains("missing ZK_VOTE_VERIFY_TALLY"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
}
