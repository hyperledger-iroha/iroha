//! Subscription-specific V1 usage recorder.
//!
//! The provider receives permission to call a subscriber-owned trigger. Bind
//! the argument's NFT to the literal selected by that subscriber before the
//! host reads the same event and updates its usage counters.

use iroha_data_model::nft::NftId;
use iroha_model_base::name::Name;
use ivm_abi::{
    codec::decode_canonical_norito,
    encoding::wide::{
        encode_branch, encode_halt, encode_literal, encode_load, encode_ri, encode_scall,
    },
    instruction::wide::{
        arithmetic::ADDI,
        control::{BEQ, BNE},
        memory::{LDLIT, LOAD64},
    },
    pointer_abi::PointerType,
    sum::{SUM_HEADER_WORDS_V1, SUM_WORD_BYTES_V1},
    syscalls::{
        SYSCALL_ABORT, SYSCALL_GET_PUBLIC_INPUT, SYSCALL_INPUT_PUBLISH_TLV,
        SYSCALL_JSON_GET_NFT_ID, SYSCALL_SUBSCRIPTION_RECORD_USAGE, SYSCALL_TLV_EQ,
    },
};

// V1 Option<NftId> contains a tag and, only for Some, one pointer word.
const _: () = assert!(SUM_HEADER_WORDS_V1 == 1 && SUM_WORD_BYTES_V1 == 8);
const RECORD: [u32; 16] = [
    encode_literal(LDLIT, 10, 0),
    encode_scall(SYSCALL_INPUT_PUBLISH_TLV),
    encode_scall(SYSCALL_GET_PUBLIC_INPUT),
    encode_literal(LDLIT, 11, 1),
    encode_scall(SYSCALL_JSON_GET_NFT_ID),
    encode_load(LOAD64, 11, 10, 0),
    encode_ri(ADDI, 12, 0, 1),
    encode_branch(BEQ, 11, 12, 2),
    encode_scall(SYSCALL_ABORT),
    encode_load(LOAD64, 10, 10, 8),
    encode_literal(LDLIT, 11, 2),
    encode_scall(SYSCALL_TLV_EQ),
    encode_branch(BNE, 10, 0, 2),
    encode_scall(SYSCALL_ABORT),
    encode_scall(SYSCALL_SUBSCRIPTION_RECORD_USAGE),
    encode_halt(),
];

use super::program::{encode, literal, payloads};
const TYPES: [PointerType; 3] = [PointerType::Name, PointerType::Name, PointerType::NftId];

/// Build the canonical recorder for one NFT, including its domain.
/// Returns `None` if the typed literals or program cannot be encoded.
#[must_use]
pub fn program(id: &NftId) -> Option<Vec<u8>> {
    let event: Name = "trigger_event_json".parse().ok()?;
    let key: Name = "subscription_nft_id".parse().ok()?;
    encode(
        [
            literal(TYPES[0], &event)?,
            literal(TYPES[1], &key)?,
            literal(TYPES[2], id)?,
        ],
        &RECORD,
    )
}

/// Recover the exact subscription target of a canonical V1 usage recorder.
/// Reject any other program. The caller must separately check trigger identity,
/// authority, execution filter, repeats, retry policy and metadata.
#[must_use]
pub fn inspect(bytes: &[u8]) -> Option<NftId> {
    let literals = payloads(bytes, &TYPES)?;
    let id = decode_canonical_norito::<NftId>(literals[2]).ok()?;
    (program(&id)?.as_slice() == bytes).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivm_abi::metadata::ProgramMetadata;

    #[test]
    fn usage_program_binds_both_nft_name_and_domain() {
        let mut previous = Vec::new();
        for text in [
            "meter$first.universal",
            "meter$second.universal",
            "other$first.universal",
        ] {
            let id = text.parse().unwrap();
            let bytes = program(&id).unwrap();
            assert_eq!(inspect(&bytes).as_ref(), Some(&id));
            assert_eq!(bytes, program(&id).unwrap());
            assert!(!previous.contains(&bytes));
            previous.push(bytes);
        }
    }

    #[test]
    fn usage_program_uses_only_admitted_generic_v1_syscalls() {
        for word in RECORD {
            if let Some(number) = ivm_abi::instruction::wide::decoded_syscall_number(word) {
                assert!(ivm_abi::syscalls::is_generic_program_syscall_allowed(
                    ivm_abi::SyscallPolicy::AbiV1,
                    number,
                ));
            }
        }
    }

    #[test]
    fn usage_inspection_rejects_unbound_partial_or_altered_programs() {
        let id = "meter$first.universal".parse().unwrap();
        let bytes = program(&id).unwrap();
        let section = ProgramMetadata::parse(&bytes)
            .unwrap()
            .literal_section
            .unwrap();
        let mut unbound = ProgramMetadata::default().encode();
        unbound.extend_from_slice(&encode_scall(SYSCALL_SUBSCRIPTION_RECORD_USAGE).to_le_bytes());
        unbound.extend_from_slice(&encode_halt().to_le_bytes());
        assert!(inspect(&unbound).is_none());
        for end in [
            0,
            section.start,
            section.data_start,
            section.data_end - 1,
            bytes.len() - 1,
        ] {
            assert!(inspect(&bytes[..end]).is_none());
        }
        for at in [
            0,
            section.start + 4,
            section.entries_start,
            section.data_start + 7,
            section.data_start - 1,
            section.data_end - 1,
            section.code_offset + 7 * 4,
            section.code_offset + 12 * 4,
            section.code_offset + 14 * 4,
        ] {
            let mut altered = bytes.clone();
            altered[at] ^= 1;
            assert!(inspect(&altered).is_none(), "altered offset {at}");
        }
        let mut overflow = bytes.clone();
        overflow[section.data_start - 8..section.data_start - 1].fill(0xff);
        assert!(inspect(&overflow).is_none());
        let mut appended = bytes;
        appended.extend_from_slice(&encode_halt().to_le_bytes());
        assert!(inspect(&appended).is_none());
    }
}
