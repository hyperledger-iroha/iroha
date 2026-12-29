//! Strict V1 `SMARTCONTRACT_EXECUTE_QUERY` request boundary in the mock WSV host.

use crate::common::make_raw_pointer_tlv as make_tlv;
use crate::common::sample_account;
use iroha_data_model::query::{QueryRequest, SingularQueryBox, executor::FindParameters};
use iroha_primitives::json::Json;
use ivm::{
    IVM, IVMHost, PointerType, VMError,
    mock_wsv::{AccountId, MockWorldStateView, WsvHost},
    syscalls,
};
use ivm_abi::codec::encode_canonical_norito;

fn execute_query(
    host: &mut WsvHost,
    vm: &mut IVM,
    pointer_type: PointerType,
    payload: &[u8],
) -> Result<u64, VMError> {
    let pointer = vm
        .alloc_input_tlv(&make_tlv(pointer_type, payload))
        .expect("allocate request TLV");
    vm.set_register(10, pointer);
    host.syscall(syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY, vm)
}

#[test]
fn canonical_query_request_is_validated_before_not_implemented() {
    let caller = sample_account();
    let mut host = WsvHost::new_with_subject(MockWorldStateView::new(), caller, Default::default());
    let mut vm = IVM::new(u64::MAX);
    let request = QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters));
    let canonical = encode_canonical_norito(&request).expect("canonical QueryRequest");

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let ambient_guard = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    let probe = vec!["ambient".to_owned(), "layout".to_owned()];
    let before = norito::to_bytes(&probe).expect("encode ambient probe");
    assert_eq!(
        execute_query(&mut host, &mut vm, PointerType::NoritoBytes, &canonical),
        Err(VMError::NotImplemented {
            syscall: syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY,
        })
    );
    assert_eq!(
        norito::to_bytes(&probe).expect("re-encode ambient probe"),
        before,
        "canonical decoding must restore ambient Norito flags"
    );
    drop(ambient_guard);
}

#[test]
fn alternate_wrong_nominal_wrong_pointer_and_malformed_queries_are_rejected() {
    let caller = sample_account();
    let mut host = WsvHost::new_with_subject(MockWorldStateView::new(), caller, Default::default());
    let mut vm = IVM::new(u64::MAX);
    let request = QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters));
    let canonical = encode_canonical_norito(&request).expect("canonical QueryRequest");

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&request).expect("alternate-layout QueryRequest")
    };
    assert_ne!(alternate, canonical);
    assert_eq!(
        execute_query(&mut host, &mut vm, PointerType::NoritoBytes, &alternate),
        Err(VMError::NoritoInvalid)
    );

    let wrong_nominal = encode_canonical_norito(&Json::from(norito::json::Value::Object(
        norito::json::Map::new(),
    )))
    .expect("canonical wrong nominal value");
    assert_eq!(
        execute_query(&mut host, &mut vm, PointerType::NoritoBytes, &wrong_nominal),
        Err(VMError::NoritoInvalid)
    );
    assert_eq!(
        execute_query(&mut host, &mut vm, PointerType::Json, &canonical),
        Err(VMError::NoritoInvalid)
    );
    assert_eq!(
        execute_query(&mut host, &mut vm, PointerType::NoritoBytes, &[0xFF]),
        Err(VMError::NoritoInvalid)
    );
}
