//! CoreHost roundtrip harness for IVM syscalls.

use ivm::{
    CoreHost, EmbeddedContractInterfaceV1, EmbeddedEntrypointDescriptor, EmbeddedStateDescriptor,
    EmbeddedStateType, IVM, Memory, PointerType, ProgramMetadata, encoding, instruction, syscalls,
};

use crate::common;
use common::{encode_bytes_state_value as bytes_state_value, make_pointer_tlv as make_tlv};

fn state_path_tlv(path: &str) -> Vec<u8> {
    let path: iroha_data_model::state_path::StatePath = path.parse().expect("canonical state path");
    let payload = norito::to_bytes(&path).expect("encode state path");
    make_tlv(PointerType::NoritoBytes, &payload)
}

fn state_program(number: u32, write: bool) -> Vec<u8> {
    let access_key = "state:roundtrip_key".to_owned();
    let entrypoint = EmbeddedEntrypointDescriptor {
        name: if write { "update" } else { "inspect" }.to_owned(),
        kind: if write {
            iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage
        } else {
            iroha_data_model::smart_contract::manifest::EntryPointKind::View
        },
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: write.then(|| "Execute".to_owned()),
        read_keys: (!write).then_some(access_key.clone()).into_iter().collect(),
        write_keys: write.then_some(access_key).into_iter().collect(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
        entry_pc: 0,
    };
    let interface = EmbeddedContractInterfaceV1 {
        seiyaku_name: "HostRoundtripFixture".to_owned(),
        compiler_fingerprint: "ivm-integration-tests".to_owned(),
        abi_hash: syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![entrypoint],
        states: vec![EmbeddedStateDescriptor {
            name: "roundtrip_key".to_owned(),
            ty: EmbeddedStateType::Bytes,
        }],
        error_codes: Vec::new(),
    };
    let mut program = ProgramMetadata::default().encode();
    program.extend_from_slice(&interface.encode_section());
    program.extend_from_slice(
        &encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            u8::try_from(number).expect("state syscall fits compact encoding"),
        )
        .to_le_bytes(),
    );
    program.extend_from_slice(&encoding::wide::encode_halt().to_le_bytes());
    program
}

#[test]
fn host_roundtrip() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());

    let path_tlv = state_path_tlv("roundtrip_key");
    let value = bytes_state_value(&[0xA5, 0x5A, 0x01]);
    let value_tlv = make_tlv(PointerType::NoritoBytes, &value);
    let p_path = vm.alloc_input_tlv(&path_tlv).expect("alloc path");
    let p_val = vm.alloc_input_tlv(&value_tlv).expect("alloc value");

    let set_prog = state_program(syscalls::SYSCALL_STATE_SET, true);
    vm.set_register(10, p_path);
    vm.set_register(11, p_val);
    vm.load_program(&set_prog).expect("load set");
    vm.run().expect("state set");

    let get_prog = state_program(syscalls::SYSCALL_STATE_GET, false);
    vm.set_register(10, p_path);
    vm.load_program(&get_prog).expect("load get");
    vm.run().expect("state get");
    let p_out = vm.register(10);
    assert!((Memory::INPUT_START..Memory::INPUT_START + Memory::INPUT_SIZE).contains(&p_out));
    let tlv = vm.memory.validate_tlv(p_out).expect("validate output");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    assert_eq!(tlv.payload, &value[..]);
}
