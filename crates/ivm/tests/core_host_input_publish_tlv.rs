//! CoreHost: INPUT_PUBLISH_TLV rejects invalid pointer-ABI envelopes.

use ivm::{CoreHost, IVM, VMError, syscalls};

use crate::common;
use common::make_raw_tlv as make_tlv;

#[test]
fn input_publish_rejects_unknown_type_id() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(CoreHost::new());
    let tlv = make_tlv(0x00FF, b"oops");
    let ptr = vm.alloc_input_tlv(&tlv).expect("alloc tlv");
    let prog = common::assemble_syscalls(&[syscalls::SYSCALL_INPUT_PUBLISH_TLV as u8]);
    vm.load_program(&prog).expect("load");
    vm.set_register(10, ptr);
    let err = vm
        .run()
        .expect_err("unknown pointer type should be rejected");
    assert!(matches!(err, VMError::NoritoInvalid));
}
