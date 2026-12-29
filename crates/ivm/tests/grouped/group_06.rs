//! Grouped IVM integration tests.

#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]

#[path = "../common.rs"]
mod common;
#[cfg(feature = "ivm_zk_tests")]
#[path = "../poseidon_test_common.rs"]
mod poseidon_test_common;
#[cfg(target_os = "macos")]
#[path = "../sha256_test_common.rs"]
mod sha256_test_common;

#[path = "../kotodama_documentation_examples.rs"]
mod kotodama_documentation_examples;
#[path = "../metal_fallback.rs"]
mod metal_fallback;
#[path = "../metal_sha256.rs"]
mod metal_sha256;
#[path = "../mint_circuit.rs"]
mod mint_circuit;
#[path = "../mixed_hardware_consensus.rs"]
mod mixed_hardware_consensus;
#[path = "../mixed_ops.rs"]
mod mixed_ops;
#[path = "../mock_wsv.rs"]
mod mock_wsv;
#[path = "../mock_wsv_instruction_box.rs"]
mod mock_wsv_instruction_box;
#[path = "../nop.rs"]
mod nop;
#[path = "../norito_nft_decode.rs"]
mod norito_nft_decode;
#[path = "../nullifier.rs"]
mod nullifier;
#[path = "../nullifier_computation.rs"]
mod nullifier_computation;
#[path = "../numeric_syscalls.rs"]
mod numeric_syscalls;
#[path = "../numeric_v1_sdk_fixture.rs"]
mod numeric_v1_sdk_fixture;
#[path = "../op_semantics.rs"]
mod op_semantics;
#[path = "../op_semantics_alignment_more.rs"]
mod op_semantics_alignment_more;
#[path = "../op_semantics_branch_loop.rs"]
mod op_semantics_branch_loop;
#[path = "../op_semantics_jalr.rs"]
mod op_semantics_jalr;
#[path = "../op_semantics_random.rs"]
mod op_semantics_random;
#[path = "../op_semantics_rv.rs"]
mod op_semantics_rv;
#[path = "../opcode_validation.rs"]
mod opcode_validation;
#[path = "../oversize_program.rs"]
mod oversize_program;
#[path = "../pairing_circuit.rs"]
mod pairing_circuit;
#[path = "../parallel.rs"]
mod parallel;
#[path = "../pointer_abi_tests.rs"]
mod pointer_abi_tests;
#[path = "../pointer_tlv.rs"]
mod pointer_tlv;
#[path = "../pointer_tlv_neg.rs"]
mod pointer_tlv_neg;
#[path = "../pointer_tlv_version.rs"]
mod pointer_tlv_version;
#[path = "../pointer_type_ids_golden.rs"]
mod pointer_type_ids_golden;
#[path = "../pointer_type_policy.rs"]
mod pointer_type_policy;
#[path = "../pointer_types_doc_generated.rs"]
mod pointer_types_doc_generated;
#[path = "../pointer_types_doc_generated_ivm_md.rs"]
mod pointer_types_doc_generated_ivm_md;
#[path = "../pointer_types_markdown.rs"]
mod pointer_types_markdown;
