//! WsvHost: INPUT_PUBLISH_TLV rejects invalid pointer-ABI envelopes.

use ivm::{
    IVM, VMError,
    mock_wsv::{AccountId, MockWorldStateView, WsvHost},
    syscalls,
};

use crate::common;
use common::account;
use common::make_raw_tlv as make_tlv;

fn wsv_host() -> WsvHost {
    let wsv = MockWorldStateView::new();
    let caller = account(
        "wonderland",
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03",
    );
    WsvHost::new_with_subject(wsv, caller.clone(), Default::default())
}

#[test]
fn wsv_host_input_publish_rejects_unknown_type_id() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_host(wsv_host());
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
