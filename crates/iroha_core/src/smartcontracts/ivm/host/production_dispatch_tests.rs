//! Exercise the ledger host dispatcher with guest inputs and independent output assertions.
use super::*;

#[test]
fn ledger_json_build_checks_schema_words_and_publishes_exact_fields() {
    use ivm_abi::{
        json::{JsonConstructionNodeV1, JsonConstructionSchemaV1},
        state_value::{StateValueKindV1, StateValueNodeV1, StateValueSchemaV1},
    };

    let mut host = CoreHost::new(ALICE_ID.clone());
    let mut vm = IVM::new(u64::MAX);
    let number = ivm_sys::SYSCALL_JSON_BUILD;
    let leaf = |kind| JsonConstructionNodeV1::Value {
        schema: StateValueSchemaV1 {
            nodes: vec![StateValueNodeV1::Leaf(kind)],
        },
    };
    let schema = norito_blob(&JsonConstructionSchemaV1 {
        nodes: vec![
            JsonConstructionNodeV1::Object {
                keys: vec!["title".into(), "active".into(), "label".into()],
            },
            leaf(StateValueKindV1::String),
            leaf(StateValueKindV1::Bool),
            leaf(StateValueKindV1::Name),
        ],
    });
    let label = norito_blob(&"rose".parse::<Name>().unwrap());
    let title = b"front desk";
    let words = vm.alloc_heap(24).unwrap();
    let descriptor = store_tlv(&mut vm, PointerType::NoritoBytes, &schema);
    let text = store_tlv(&mut vm, PointerType::Blob, title);
    let name = store_tlv(&mut vm, PointerType::Name, &label);
    vm.store_u64(words, text).unwrap();
    vm.store_u64(words + 16, name).unwrap();
    vm.set_register(10, descriptor);
    vm.set_register(11, words);

    // Neither a truncated table nor a non-Boolean word can publish a result.
    for (count, flag) in [(2, 0), (3, 2)] {
        vm.store_u64(words + 8, flag).unwrap();
        vm.set_register(12, count);
        assert!(matches!(
            host.syscall(number, &mut vm),
            Err(VMError::Trap(VmTrap::DecodeError))
        ));
        assert_eq!(vm.register(10), descriptor);
        assert!(host.queued.is_empty());
    }

    vm.store_u64(words + 8, 0).unwrap();
    vm.set_register(12, 3);
    let quote = host.prepare_syscall(number, vm.syscall_quote()).unwrap();
    let paid = host.syscall(number, &mut vm).unwrap();
    let output = vm.validate_tlv(vm.register(10)).unwrap();
    assert_eq!(output.type_id, PointerType::Json);
    let expected =
        Json::from(norito::json!({"active":false, "label":"rose", "title":"front desk"}));
    assert_eq!(output.payload, norito_blob(&expected));
    // Base, schema, pointer payloads, three input words, three keys and encoded output.
    let bytes = schema.len() + title.len() + label.len() + output.payload.len();
    assert_eq!(paid, 32 + bytes as u64 + 3 + 3);
    assert!(paid <= quote);
    assert!(host.queued.is_empty());
}

#[test]
fn ledger_json_getters_distinguish_absence_from_wrong_type() {
    use ivm::syscalls::{
        SYSCALL_JSON_GET_BOOL, SYSCALL_JSON_GET_NAME, SYSCALL_JSON_GET_NFT_ID,
        SYSCALL_JSON_GET_STRING,
    };

    let mut host = CoreHost::new(ALICE_ID.clone());
    let mut vm = IVM::new(u64::MAX);
    let nft: NftId = "ticket$wonderland.universal".parse().unwrap();
    let badge = nft.to_string();
    let object = Json::from(norito::json!({
        "label":"rose", "badge":badge, "text":"front desk",
        "active":false, "ready":true, "invalid":17,
    }));
    let document = norito_blob(&object);
    let json = store_tlv(&mut vm, PointerType::Json, &document);
    let mut get = |vm: &mut IVM, number: u32, field: &str| {
        let key = norito_blob(&field.parse::<Name>().unwrap());
        let ptr = store_tlv(vm, PointerType::Name, &key);
        vm.set_register(10, json);
        vm.set_register(11, ptr);
        let quote = host.prepare_syscall(number, vm.syscall_quote()).unwrap();
        let paid = host.syscall(number, vm)?;
        let (some, words) = read_option_words(vm, vm.register(10), 1);
        let payload = match (some, number) {
            (false, _) => 0,
            (true, SYSCALL_JSON_GET_BOOL) => 8,
            (true, _) => vm.validate_tlv(words[0]).unwrap().payload.len(),
        };
        // The option itself occupies two ABI words, including for None.
        assert_eq!(
            paid,
            16 + (document.len() + key.len() + 16 + payload) as u64
        );
        assert!(paid <= quote);
        Ok::<_, VMError>((some, words))
    };
    for (number, field, kind, bytes) in [
        (
            SYSCALL_JSON_GET_NAME,
            "label",
            PointerType::Name,
            norito_blob(&"rose".parse::<Name>().unwrap()),
        ),
        (
            SYSCALL_JSON_GET_NFT_ID,
            "badge",
            PointerType::NftId,
            norito_blob(&nft),
        ),
        (
            SYSCALL_JSON_GET_STRING,
            "text",
            PointerType::Blob,
            b"front desk".to_vec(),
        ),
    ] {
        let (some, words) = get(&mut vm, number, field).unwrap();
        assert!(some);
        let value = vm.validate_tlv(words[0]).unwrap();
        assert_eq!(value.type_id, kind);
        assert_eq!(value.payload, bytes);
    }
    for (field, word) in [("active", 0), ("ready", 1)] {
        assert_eq!(
            get(&mut vm, SYSCALL_JSON_GET_BOOL, field).unwrap(),
            (true, vec![word])
        );
    }
    for number in [
        SYSCALL_JSON_GET_NAME,
        SYSCALL_JSON_GET_NFT_ID,
        SYSCALL_JSON_GET_STRING,
        SYSCALL_JSON_GET_BOOL,
    ] {
        assert_eq!(get(&mut vm, number, "absent").unwrap(), (false, vec![]));
        assert!(matches!(
            get(&mut vm, number, "invalid"),
            Err(VMError::Trap(VmTrap::DecodeError))
        ));
        assert_eq!(vm.register(10), json);
    }
    assert!(host.queued.is_empty());
}

#[test]
fn ledger_uid_quote_counts_only_member_balances_and_requires_live_grant() {
    use crate::state::asset_uid_reader::{SameUidReaderFixture as Fixture, reader_key};
    use iroha_data_model::{asset::AssetValue, prelude::BlockHeader};

    // Install retained policy rows and the active contract subject. The caller
    // is the owner, but the read is authorized only through the contract.
    let (f, state) = Fixture::new();
    let header = BlockHeader::new(NonZeroU64::MIN, None, None, 1_000, 0);
    let mut block = state.block(header);
    let mut tx = block.transaction();
    f.install(&mut tx);
    for (account, amount) in [(&f.source, 68_u32), (&f.destination, 22), (&f.foreign, 39)] {
        tx.world.assets.insert(
            AssetId::new(f.definition.clone(), account.clone()),
            AssetValue::new(Quantity::from(amount)),
        );
    }
    let number = ivm_sys::SYSCALL_ASSET_UID_HOLDING_QUOTE;
    for (incoming, expected_overflow) in [(10_u32, Some(0_u32)), (11, Some(1)), (11, None)] {
        if expected_overflow.is_none() {
            let mut grant = f.grant();
            grant.enabled = false;
            grant.revision += 1;
            Fixture::put(
                &mut tx,
                reader_key(&f.definition, &f.context.contract_address),
                &grant,
            );
        }
        let mut host: CoreHostImpl<'_, '_, QueryStateSlot<_>> = CoreHostImpl::new(f.owner.clone());
        host.set_query_state(&tx);
        host.set_contract_runtime_context(Some(f.context.clone()));
        let mut vm = IVM::new(50_000_000);
        let definition = store_tlv(
            &mut vm,
            PointerType::AssetDefinitionId,
            &norito_blob(&f.definition),
        );
        let account = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&f.source));
        let quantity = store_quantity(&mut vm, &Quantity::from(incoming));
        vm.set_register(10, definition);
        vm.set_register(11, account);
        vm.set_register(12, quantity);
        let quote = host.prepare_syscall(number, vm.syscall_quote()).unwrap();
        let before = vm.alloc_heap(0).unwrap();
        let input = vm.alloc_input_tlv(&[]).unwrap();
        let result = host.syscall(number, &mut vm);
        assert!(host.queued.is_empty());
        let Some(overflow) = expected_overflow else {
            assert!(matches!(result, Err(VMError::Trap(VmTrap::DecodeError))));
            assert_eq!(vm.register(10), definition);
            assert_eq!(vm.alloc_heap(0).unwrap(), before);
            assert_eq!(vm.alloc_input_tlv(&[]).unwrap(), input);
            continue;
        };
        let paid = result.unwrap();
        assert!(paid > 0 && paid <= quote);
        let table = vm.register(10);
        vm.ensure_owned_heap_range(table, 48).unwrap();
        let word = |offset: u64| vm.load_u64(table + offset).unwrap();
        let returned = vm.validate_tlv(word(0)).unwrap();
        assert_eq!(returned.type_id, PointerType::AssetDefinitionId);
        assert_eq!(returned.payload, norito_blob(&f.definition));
        let owner = vm.validate_tlv(word(8)).unwrap();
        assert_eq!(owner.type_id, PointerType::AccountId);
        assert_eq!(owner.payload, norito_blob(&f.source));
        let revision = vm.validate_tlv(word(16)).unwrap();
        assert_eq!(revision.type_id, PointerType::Int);
        assert_eq!(
            IntValueV1::decode_frame(revision.payload)
                .unwrap()
                .into_int(),
            BigInt::from(3_u64)
        );
        assert_eq!(
            CoreHost::decode_quantity(&vm, word(24)).unwrap(),
            Quantity::from(90_u32)
        );
        let (present, limit) = read_option_words(&vm, word(32), 1);
        assert!(present);
        assert_eq!(
            CoreHost::decode_quantity(&vm, limit[0]).unwrap(),
            Quantity::from(100_u32)
        );
        assert_eq!(
            CoreHost::decode_quantity(&vm, word(40)).unwrap(),
            Quantity::from(overflow)
        );
    }
}

#[test]
fn ledger_entrypoint_tracks_each_context_and_clears_after_rebind() {
    let mut host = CoreHost::new(ALICE_ID.clone());
    let mut vm = IVM::new(u64::MAX);
    let address = ContractAddress::derive(
        &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .unwrap(),
        &ALICE_ID,
        701,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let number = ivm_sys::SYSCALL_SYSVAR_ENTRYPOINT;
    // Equal lengths make stale context invisible to a gas-only check.
    for entrypoint in ["debit", "audit"] {
        host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
            contract_subject: address.subject_id(),
            contract_address: address.clone(),
            contract_alias: None,
            entrypoint: entrypoint.to_owned(),
        }));
        let price = 16 + entrypoint.len() as u64;
        assert_eq!(
            host.prepare_syscall(number, vm.syscall_quote()).unwrap(),
            price
        );
        assert_eq!(host.syscall(number, &mut vm).unwrap(), price);
        let output = vm.validate_tlv(vm.register(10)).unwrap();
        assert_eq!(output.type_id, PointerType::Blob);
        assert_eq!(output.payload, entrypoint.as_bytes());
    }
    host.set_generic_execution();
    assert!(host.current_contract_runtime_context.is_none());
    vm.set_register(10, 77);
    for result in [
        host.prepare_syscall(number, vm.syscall_quote()),
        host.syscall(number, &mut vm),
    ] {
        assert!(
            matches!(result, Err(VMError::Trap(VmTrap::GenericSyscallNotAllowed { syscall })) if syscall == number)
        );
    }
    assert_eq!(vm.register(10), 77);
    assert!(host.queued.is_empty());
}
