//! Local decode pressure must never become an on-chain JSON trap.
use iroha_crypto::Hash;
use iroha_data_model::account::AccountId;
use iroha_model_base::name::Name;
use iroha_primitives::json::Json;
use ivm::{CoreHost, IVM, IVMHost, PointerType, VMError, syscalls};
use ivm_abi::error::{VmDeferral, VmTrap};
use norito::core::{DecodeLimits, with_decode_limits_scope};

fn input(vm: &mut IVM, kind: PointerType, bytes: &[u8]) -> u64 {
    let mut tlv = (kind as u16).to_be_bytes().to_vec();
    tlv.push(1);
    tlv.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    tlv.extend_from_slice(bytes);
    tlv.extend_from_slice(Hash::new(bytes).as_ref());
    vm.alloc_input_tlv(&tlv).unwrap()
}

fn machine(json: &[u8]) -> IVM {
    let mut vm = IVM::new(1_000_000);
    let key: Name = "owner".parse().unwrap();
    let ptr = input(&mut vm, PointerType::Json, json);
    let name = input(
        &mut vm,
        PointerType::Name,
        &norito::encode_canonical(&key).unwrap(),
    );
    vm.set_register(10, ptr);
    vm.set_register(11, name);
    vm
}

#[test]
fn account_getter_returns_the_framed_commitment() {
    let account = AccountId::new(
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .unwrap(),
    );
    let json = Json::from_raw_json(format!(r#"{{"owner":"{account}"}}"#)).unwrap();
    let mut vm = machine(&norito::encode_canonical(&json).unwrap());
    ivm::json::typed_getter(
        &mut vm,
        syscalls::SYSCALL_JSON_GET_ACCOUNT_ID,
        |_, address| address,
    )
    .unwrap();
    let (active, words) = ivm::sum::read_words(
        &vm,
        vm.register(10),
        ivm::sum::SumLayoutV1::option(1).unwrap(),
    )
    .unwrap();
    assert!(active);
    let output = vm.memory.validate_tlv(words[0]).unwrap();
    assert_eq!(output.type_id, PointerType::AccountId);
    let payload = output.payload;
    assert_eq!(payload.len(), 98);
    assert_eq!(&payload[..4], b"NRT0");
    assert_eq!(&payload[23..31], &58_u64.to_le_bytes());
    assert_eq!(payload[39], 0);
    assert_eq!(&payload[40..48], &50_u64.to_le_bytes());
    assert_eq!(&payload[48..], account.id_bytes().as_bytes());
}

#[test]
fn setter_distinguishes_local_refusal_from_a_malformed_frame() {
    let json = Json::from_raw_json("{}".to_owned()).unwrap();
    let mut vm = machine(&norito::encode_canonical(&json).unwrap());
    let mut host = CoreHost::new();
    let set = syscalls::SYSCALL_JSON_SET_I64;
    let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let address = vm.register(10);
    let error = with_decode_limits_scope(limits, || host.syscall(set, &mut vm)).unwrap_err();
    assert!(
        matches!(error, VMError::Deferred(VmDeferral::DecodeDeferred(_))),
        "{error:?}"
    );
    assert_eq!(vm.register(10), address);
    host.syscall(set, &mut vm).unwrap();
    let mut malformed = machine(b"NRT0");
    assert!(matches!(
        host.syscall(set, &mut malformed),
        Err(VMError::Trap(VmTrap::DecodeError))
    ));
}

#[test]
fn getter_retries_a_refused_decode_but_traps_on_a_wrong_field_type() {
    let json = Json::from_raw_json(r#"{"owner":{"tag":true}}"#.to_owned()).unwrap();
    let mut vm = machine(&norito::encode_canonical(&json).unwrap());
    let root = vm.register(10);
    let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
    let get = |vm: &mut IVM, number| ivm::json::typed_getter(vm, number, |_, address| address);
    let refused =
        with_decode_limits_scope(limits, || get(&mut vm, syscalls::SYSCALL_JSON_GET_JSON));
    assert!(matches!(
        refused,
        Err(VMError::Deferred(VmDeferral::DecodeDeferred(_)))
    ));
    assert_eq!(vm.register(10), root);
    assert!(matches!(
        get(&mut vm, syscalls::SYSCALL_JSON_GET_ACCOUNT_ID),
        Err(VMError::Trap(VmTrap::DecodeError))
    ));
    assert_eq!(vm.register(10), root);
    get(&mut vm, syscalls::SYSCALL_JSON_GET_JSON).expect("retry on the same VM");
}
