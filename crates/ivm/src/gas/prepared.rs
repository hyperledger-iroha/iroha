//! Identity of the additional inputs used to bound a prepared Kotodama call.
//!
//! Proof reports and the unselected Oracle candidate bind this identity.
//! The active schedule and profile selection remain independent of it.

use iroha_crypto::Hash;
use iroha_primitives::numeric_abi as numeric;
use ivm_abi::{entrypoint as entry, list, state_value as state, sum};

use super::native;
use crate::numeric_gas::POW10_BIT_LENGTH;
use crate::{Memory, argument_record as args, state_scan as scan};

/// Maximum diagnostic payload charged in addition to the admitted message.
pub const MAX_ABORT_PAYLOAD_BYTES: u64 = 64 * 1024;
/// Conservative depth charged by the Merkle path operations.
pub const MAX_MERKLE_LEVELS: u64 = 64;
/// Extra bytes budgeted by the host for a JSON getter response.
pub const JSON_RESULT_SLACK: usize = 16;
/// Number of public input registers from r10 through r15.
pub const NATIVE_INPUT_SLOTS: u64 = 6;

/// Canonical order of the additional prices, sizes and derived upper bounds.
/// The schedule already authenticates the opcode table and host formula rates.
#[must_use]
pub fn inputs() -> [(&'static str, u64); 51] {
    [
        ("native_transfer_gas", super::NATIVE_TRANSFER_GAS),
        ("state_value_codec_base", super::STATE_VALUE_CODEC_BASE),
        ("max_argument_record_gas", crate::max_argument_record_gas()),
        ("value_utility_base", crate::value_utilities::BASE_GAS),
        (
            "max_return_record_bytes",
            entry::MAX_ENTRYPOINT_RETURN_RECORD_BYTES as u64,
        ),
        ("heap_start", Memory::HEAP_START),
        ("heap_max_size", Memory::HEAP_MAX_SIZE),
        ("heap_size", Memory::HEAP_SIZE),
        ("argument_decode_base", args::ARGUMENT_DECODE_GAS_BASE),
        (
            "argument_decode_per_byte",
            args::ARGUMENT_DECODE_GAS_PER_BYTE,
        ),
        ("tlv_envelope_bytes", args::TLV_ENVELOPE_BYTES as u64),
        (
            "max_argument_record_bytes",
            entry::MAX_ENTRYPOINT_ARGUMENT_RECORD_BYTES as u64,
        ),
        (
            "max_argument_schema_bytes",
            entry::MAX_ENTRYPOINT_ARGUMENT_SCHEMA_BYTES as u64,
        ),
        (
            "max_argument_nodes",
            entry::MAX_ENTRYPOINT_ARGUMENT_TYPE_NODES as u64,
        ),
        (
            "max_argument_words",
            entry::MAX_ENTRYPOINT_ARGUMENT_WORDS as u64,
        ),
        (
            "max_return_words",
            entry::MAX_ENTRYPOINT_RETURN_WORDS as u64,
        ),
        (
            "max_entrypoint_list_capacity",
            u64::from(entry::MAX_ENTRYPOINT_LIST_CAPACITY_V1),
        ),
        ("max_state_value_nodes", state::MAX_STATE_VALUE_NODES as u64),
        ("max_state_value_words", state::MAX_STATE_VALUE_WORDS as u64),
        (
            "max_state_value_schema_bytes",
            state::MAX_STATE_VALUE_SCHEMA_BYTES as u64,
        ),
        (
            "max_state_value_record_bytes",
            state::MAX_STATE_VALUE_RECORD_BYTES as u64,
        ),
        (
            "max_state_list_capacity",
            u64::from(state::MAX_STATE_VALUE_LIST_CAPACITY_V1),
        ),
        ("list_header_words", list::LIST_HEADER_WORDS_V1),
        ("list_word_bytes", list::LIST_WORD_BYTES_V1),
        ("sum_header_words", sum::SUM_HEADER_WORDS_V1),
        ("sum_word_bytes", sum::SUM_WORD_BYTES_V1),
        (
            "state_scan_candidates",
            scan::MAX_STATE_SCAN_CANDIDATES_V1 as u64,
        ),
        ("state_scan_instance_bytes", scan::MAX_INSTANCE_BYTES as u64),
        (
            "state_scan_schema_bytes",
            scan::SCHEMA_ENCODING_BOUND as u64,
        ),
        (
            "state_cursor_bytes",
            iroha_data_model::smart_contract::state_cursor::MAX_STATE_CURSOR_BYTES_V1 as u64,
        ),
        ("max_returned_scan_gas", scan::MAX_RETURNED_GAS_V1),
        (
            "max_int_frame_bytes",
            numeric::MAX_INT_FRAME_BYTES_V1 as u64,
        ),
        (
            "max_decimal_frame_bytes",
            numeric::MAX_DECIMAL_FRAME_BYTES_V1 as u64,
        ),
        (
            "max_quantity_frame_bytes",
            numeric::MAX_QUANTITY_FRAME_BYTES_V1 as u64,
        ),
        (
            "numeric_envelope_overhead",
            numeric::NUMERIC_POINTER_ENVELOPE_OVERHEAD_V1 as u64,
        ),
        ("vrf_seed_absent", crate::vrf::epoch_seed_gas(false)),
        ("vrf_seed_present", crate::vrf::epoch_seed_gas(true)),
        ("native_custom_gas", native::BASE_CUSTOM),
        ("native_register_gas", native::BASE_REGISTER),
        (
            "native_record_read_escrow",
            native::KAIGI_RECORD_READ_ESCROW,
        ),
        (
            "max_nft_recipients",
            native::CREATE_NFTS_FOR_ALL_MAX_RECIPIENTS as u64,
        ),
        ("max_abort_payload_bytes", MAX_ABORT_PAYLOAD_BYTES),
        ("max_merkle_levels", MAX_MERKLE_LEVELS),
        ("json_result_slack", JSON_RESULT_SLACK as u64),
        ("native_input_slots", NATIVE_INPUT_SLOTS),
        (
            "numeric_frame_header_bytes",
            numeric::NUMERIC_FRAME_HEADER_BYTES_V1 as u64,
        ),
        ("native_unregister_gas", native::BASE_UNREGISTER),
        ("native_set_kv_gas", native::BASE_SET_KV),
        ("native_per_byte_json", native::PER_BYTE_JSON),
        (
            "trigger_registration_surcharge",
            native::TRIGGER_REGISTRATION_SURCHARGE,
        ),
        (
            "max_json_bytes",
            iroha_primitives::json::MAX_JSON_BYTES as u64,
        ),
    ]
}

fn digest(schedule: Hash, prices: &[(&str, u64)], widths: &[u16; 57]) -> Hash {
    let mut bytes = Vec::new();
    for (key, value) in prices {
        bytes.extend_from_slice(key.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(b"numeric_pow10_bit_lengths\0");
    for bits in widths {
        bytes.extend_from_slice(&bits.to_le_bytes());
    }
    Hash::new_from_chunks(&[b"kotodama-prepared-pricing-v1\0", schedule.as_ref(), &bytes])
}

/// Commit the named prepared-call inputs to the installed non-ZK schedule.
/// Image, compiler, host profile and proof scope are separate report fields.
#[must_use]
pub fn hash() -> Hash {
    digest(super::schedule_hash(), &inputs(), &POW10_BIT_LENGTH)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::gas::{self, ORACLE_EXTRA_INPUTS, oracle_metering_hash};

    use super::*;

    #[test]
    fn schedule_hash_binds_every_prepared_input_and_its_name() {
        let prices = inputs();
        let schedule = super::super::schedule_hash();
        let expected = hash();
        assert_eq!(
            expected.to_string(),
            "8b95958a8e28ade84d985df643c26e888c577480b7fa0f4171ca5002257567e9"
        );
        let tariff = Hash::new(gas::encode_gas_schedule_descriptor(
            &gas::oracle_gas_schedule_descriptor().unwrap(),
        ));
        let oracle = gas::schedule_hash_for_policy(crate::SyscallPolicy::AbiV1Oracle).unwrap();
        let bind = |prices| oracle_metering_hash(tariff, prices, &ORACLE_EXTRA_INPUTS);
        assert_eq!(bind(expected), oracle);
        let assert_changed = |changed, field: &str| {
            assert_ne!(changed, expected, "{field}");
            assert_ne!(bind(changed), oracle, "{field}");
        };
        assert_changed(
            digest(Hash::new(b"another schedule"), &prices, &POW10_BIT_LENGTH),
            "schedule",
        );
        for i in 0..POW10_BIT_LENGTH.len() {
            let mut changed = POW10_BIT_LENGTH;
            changed[i] ^= 1;
            assert_changed(digest(schedule, &prices, &changed), &format!("10^{i}"));
        }
        let mut names = BTreeSet::new();
        for (i, (name, _)) in prices.iter().enumerate() {
            assert!(!name.is_empty() && name.is_ascii() && !name.contains('\0'));
            assert!(names.insert(name));
            let mut changed = prices;
            changed[i].1 ^= 1;
            assert_changed(digest(schedule, &changed, &POW10_BIT_LENGTH), name);
            changed[i] = ("renamed", prices[i].1);
            assert_changed(digest(schedule, &changed, &POW10_BIT_LENGTH), name);
        }
        let mut reordered = prices;
        reordered.swap(0, 1);
        assert_changed(digest(schedule, &reordered, &POW10_BIT_LENGTH), "order");
    }
}
