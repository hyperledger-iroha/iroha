//! ZK verify syscalls must accept only `&NoritoBytes` envelopes. Wrong types are rejected.

use ivm::{IVM, IVMHost, Memory, PointerType, host::DefaultHost, syscalls};

#[test]
fn reject_non_norito_bytes_pointer_type() {
    // Minimal valid Norito payload bytes (structure won't be fully decoded due to type)
    let bogus_payload = vec![0u8; 8];
    // Use Blob instead of NoritoBytes to trigger type check failure
    let tlv = make_tlv(PointerType::Blob as u16, &bogus_payload);

    let mut vm = IVM::new(1_000_000);
    vm.memory.preload_input(0, &tlv).expect("preload input");
    vm.set_register(10, Memory::INPUT_START);
    let mut host = DefaultHost::new();

    for &num in &[
        syscalls::SYSCALL_ZK_VERIFY_TRANSFER,
        syscalls::SYSCALL_ZK_VERIFY_UNSHIELD,
        syscalls::SYSCALL_ZK_VOTE_VERIFY_BALLOT,
        syscalls::SYSCALL_ZK_VOTE_VERIFY_TALLY,
    ] {
        let res = host.syscall(num, &mut vm);
        assert!(
            matches!(res, Err(ivm::VMError::NoritoInvalid)),
            "expected NoritoInvalid for 0x{num:02x}"
        );
    }
}
use crate::common::make_raw_tlv as make_tlv;
