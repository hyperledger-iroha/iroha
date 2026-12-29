//! Rejection coverage for the retired JSON A0 administration envelope.

use crate::common::make_raw_pointer_tlv as make_tlv;
use iroha_primitives::json::Json;
use ivm::{
    IVM, IVMHost, PointerType, VMError,
    mock_wsv::{AccountId, MockWorldStateView, WsvHost},
    syscalls,
};
use ivm_abi::codec::encode_canonical_norito;

#[test]
fn json_admin_envelopes_are_rejected_for_every_a0_tag_without_mutation() {
    let caller = AccountId::new(
        "ed012059C8A4DA1EBB5380F74ABA51F502714652FDCCE9611FAFB9904E4A3C4D382774"
            .parse()
            .expect("public key"),
    );
    let mut host = WsvHost::new_with_subject(MockWorldStateView::new(), caller, Default::default());
    let mut vm = IVM::new(u64::MAX);
    let envelope =
        Json::from_str_norito(r#"{"type":"wsv.create_trigger","payload":{"name":"legacy"}}"#)
            .expect("JSON envelope");
    let payload = encode_canonical_norito(&envelope).expect("canonical Json");
    let pointer = vm
        .alloc_input_tlv(&make_tlv(PointerType::Json, &payload))
        .expect("allocate JSON envelope");
    vm.set_register(10, pointer);

    for tag in [
        0,
        syscalls::SMARTCONTRACT_INSTRUCTION_TAG_SUBMIT_BALLOT,
        syscalls::SMARTCONTRACT_INSTRUCTION_TAG_UNSHIELD,
        syscalls::SMARTCONTRACT_INSTRUCTION_TAG_RECORD_SCCP_MESSAGE,
        99,
    ] {
        vm.set_register(11, tag);
        assert_eq!(
            host.syscall(syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION, &mut vm),
            Err(VMError::NoritoInvalid),
            "JSON pointer must be rejected before interpreting tag {tag}"
        );
    }
    assert_eq!(host.wsv.trigger_state("legacy"), None);
}
