//! Grouped IVM integration tests.

#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]

#[path = "../acceleration_test_common.rs"]
mod acceleration_test_common;
#[path = "../common.rs"]
mod common;

#[path = "../control_flow_circuit.rs"]
mod control_flow_circuit;
#[path = "../control_flows.rs"]
mod control_flows;
#[path = "../core_host_build_path_map_key_syscall.rs"]
mod core_host_build_path_map_key_syscall;
#[path = "../core_host_decode_int_syscall.rs"]
mod core_host_decode_int_syscall;
#[path = "../core_host_input_publish_tlv.rs"]
mod core_host_input_publish_tlv;
#[path = "../core_host_json_schema_syscalls.rs"]
mod core_host_json_schema_syscalls;
#[path = "../core_host_name_decode_syscall.rs"]
mod core_host_name_decode_syscall;
#[path = "../core_host_pointer_abi.rs"]
mod core_host_pointer_abi;
#[path = "../core_host_policy.rs"]
mod core_host_policy;
#[path = "../core_host_state_syscalls.rs"]
mod core_host_state_syscalls;
#[path = "../crypto.rs"]
mod crypto;
#[path = "../crypto_vectors.rs"]
mod crypto_vectors;
#[path = "../cuda.rs"]
mod cuda;
#[path = "../cuda_available_stub.rs"]
mod cuda_available_stub;
#[path = "../cuda_disable_on_mismatch.rs"]
mod cuda_disable_on_mismatch;
#[path = "../cuda_env.rs"]
mod cuda_env;
#[path = "../cuda_extra.rs"]
mod cuda_extra;
#[path = "../cuda_fallback.rs"]
mod cuda_fallback;
#[path = "../cuda_parity_keccak_aes.rs"]
mod cuda_parity_keccak_aes;
#[path = "../cuda_sha256.rs"]
mod cuda_sha256;
#[path = "../cuda_source_contract.rs"]
mod cuda_source_contract;
#[path = "../debug_contains.rs"]
mod debug_contains;
#[path = "../decoder.rs"]
mod decoder;
#[path = "../decoder_alignment.rs"]
mod decoder_alignment;
#[path = "../decoder_compressed.rs"]
mod decoder_compressed;
#[path = "../decoder_mixed.rs"]
mod decoder_mixed;
#[path = "../decoder_roundtrip.rs"]
mod decoder_roundtrip;
#[path = "../default_host_input_publish_tlv.rs"]
mod default_host_input_publish_tlv;
#[path = "../dilithium_circuit.rs"]
mod dilithium_circuit;
#[path = "../docs_consistency.rs"]
mod docs_consistency;
#[path = "../drop_order.rs"]
mod drop_order;
