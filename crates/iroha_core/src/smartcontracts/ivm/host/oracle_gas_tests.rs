//! Execute the Oracle candidate's native queues through real SCALL reservation and refund.

use super::*;
use iroha_data_model::smart_contract::manifest::ContractPermissionDescriptorV1;
use ivm::syscalls::*;

const POLICY: ivm::SyscallPolicy = ivm::SyscallPolicy::AbiV1Oracle;
const LIMIT: u64 = 10_000_000;
const CONTROLS: [u32; 7] = [
    SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY,
    SYSCALL_SET_ASSET_TRANSFER_DAILY_LIMIT,
    SYSCALL_SET_ASSET_HOLDING_LIMIT,
    SYSCALL_ACCOUNT_RECOVERY_PROPOSE,
    SYSCALL_ACCOUNT_RECOVERY_APPROVE,
    SYSCALL_ACCOUNT_RECOVERY_CANCEL,
    SYSCALL_ACCOUNT_RECOVERY_FINALIZE,
];

// The fixture stages r10..r14 in r14..r18. Use the same authenticated frame and
// protected Unit return with and without SCALL to isolate its exact gas delta.
pub(super) fn probe(number: Option<u32>) -> IVM {
    let mut code = Vec::new();
    for (to, from) in [(13, 17), (14, 18)] {
        code.extend_from_slice(
            &encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, to, from, 0)
                .to_le_bytes(),
        );
    }
    if let Some(number) = number {
        code.extend_from_slice(&encoding::wide::encode_scall(number).to_le_bytes());
    }
    let template = build_authenticated_test_contract_program(&code, false);
    let parsed = ivm::ProgramMetadata::parse(&template).unwrap();
    let profile = ivm::IvmProfileId::of_policy(POLICY);
    let mut interface = parsed.contract_interface.unwrap();
    interface.abi_hash = profile.abi_hash();
    interface.permissions.push(ContractPermissionDescriptorV1 {
        name: "Admin".parse().unwrap(),
        scope: ContractPermissionScopeV1::Instance,
    });
    let mut program = parsed.metadata.encode_for_profile(profile);
    program.extend_from_slice(&interface.encode_section());
    program.extend_from_slice(&template[parsed.code_offset..]);
    let mut vm = IVM::new(LIMIT);
    vm.load_program_for_profile(&program, profile)
        .unwrap_or_else(|error| panic!("load {number:?}: {error:?}"));
    vm
}

fn contract_payload(number: u32, address: &ContractAddress) -> Vec<u8> {
    let hash = Hash::new(b"test bytecode");
    let artifact_id = ContractArtifactId::new(DataSpaceId::UNIVERSAL, hash);
    match number {
        SYSCALL_REGISTER_SMART_CONTRACT_CODE => {
            let fixture = crate::manifest_signing_test_support::ManifestSigningFixture::new();
            let (_, manifest) = kotodama_lang::compiler::Compiler::new()
                .compile_source_with_manifest(
                    "seiyaku Probe { kotoage fn main() authorize(anyone) {} }",
                )
                .unwrap();
            let artifact_id =
                ContractArtifactId::new(DataSpaceId::UNIVERSAL, manifest.code_hash.unwrap());
            let manifest = manifest
                .try_signed(fixture.context(), fixture.max_frame_bytes(), &ALICE_KEYPAIR)
                .unwrap();
            norito_blob(&scode::RegisterSmartContractCode {
                artifact_id,
                manifest,
            })
        }
        SYSCALL_REGISTER_SMART_CONTRACT_BYTES => norito_blob(&scode::RegisterSmartContractBytes {
            artifact_id,
            code: vec![1, 2, 3],
        }),
        SYSCALL_REMOVE_SMART_CONTRACT_BYTES => norito_blob(&scode::RemoveSmartContractBytes {
            artifact_id,
            reason: None,
        }),
        SYSCALL_ACTIVATE_CONTRACT_INSTANCE => norito_blob(&scode::ActivateContractInstance {
            contract_address: address.clone(),
            expected_revision: 1,
            code_hash: hash,
        }),
        SYSCALL_DEACTIVATE_CONTRACT_INSTANCE => norito_blob(&scode::DeactivateContractInstance {
            contract_address: address.clone(),
            expected_revision: 1,
            reason: None,
        }),
        _ => panic!("unexpected contract syscall {number:#x}"),
    }
}

// Keep the expected maximum and net prices independent of the schedule under test.
// A flat-price document reserves 64 per encoded byte and refunds it on success.
fn arguments(
    vm: &mut IVM,
    number: u32,
    address: &ContractAddress,
    definition: &AssetDefinitionId,
    alternate: bool,
) -> (Vec<u64>, u64, u64) {
    let domain = fixture_domain_id();
    let name: Name = "Admin".parse().unwrap();
    let nft = NftId::of(domain.clone(), "collectible".parse().unwrap());
    let alice = store_tlv(vm, PointerType::AccountId, &norito_blob(&*ALICE_ID));
    let bob = store_tlv(vm, PointerType::AccountId, &norito_blob(&*BOB_ID));
    let domain = store_tlv(vm, PointerType::DomainId, &norito_blob(&domain));
    let asset = store_tlv(vm, PointerType::AssetDefinitionId, &norito_blob(definition));
    let name = store_tlv(vm, PointerType::Name, &norito_blob(&name));
    let nft = store_tlv(vm, PointerType::NftId, &norito_blob(&nft));
    let key = store_tlv(vm, PointerType::Blob, b"key");
    let amount = store_quantity(vm, &5_u32.into());
    let remaining = store_quantity(vm, &13_u32.into());
    let flat = |args, price| (args, price, price);
    let mut document = |mut args: Vec<u64>, ty, payload: &[u8], price| {
        args.push(store_tlv(vm, ty, payload));
        (args, price + 64 * payload.len() as u64, price)
    };
    match number {
        SYSCALL_REGISTER_DOMAIN => flat(vec![domain], 200),
        SYSCALL_UNREGISTER_DOMAIN => flat(vec![domain], 32_918),
        SYSCALL_TRANSFER_DOMAIN => flat(vec![domain, bob], 200),
        SYSCALL_REGISTER_ACCOUNT => flat(vec![bob], 32_968),
        SYSCALL_UNREGISTER_ACCOUNT => flat(vec![bob], 32_918),
        SYSCALL_REGISTER_PEER | SYSCALL_UNREGISTER_PEER => {
            let peer = PeerId::new(BOB_KEYPAIR.public_key().clone());
            let (value, price) = if number == SYSCALL_REGISTER_PEER {
                (Json::new(RegisterPeerWithPop::new(peer, vec![1, 2])), 220)
            } else {
                (Json::new(peer), 150)
            };
            document(vec![], PointerType::Json, &norito_blob(&value), price)
        }
        SYSCALL_ADD_SIGNATORY | SYSCALL_REMOVE_SIGNATORY => {
            let value = Json::new(BOB_KEYPAIR.public_key().clone());
            document(vec![alice], PointerType::Json, &norito_blob(&value), 32_896)
        }
        SYSCALL_SET_ACCOUNT_QUORUM => flat(vec![alice, 1], 32_896),
        SYSCALL_REGISTER_ASSET => {
            use iroha_data_model::asset::{Mintable, definition::ivm_registration};
            let spec = iroha_primitives::numeric::NumericSpec::fractional(2);
            let mintable = Mintable::limited_from_u32(3).unwrap();
            flat(
                vec![
                    asset,
                    key,
                    ivm_registration::numeric_spec_word(spec),
                    ivm_registration::mintable_word(mintable),
                    domain,
                ],
                200,
            )
        }
        SYSCALL_UNREGISTER_ASSET => flat(vec![asset], 150),
        SYSCALL_MINT_ASSET | SYSCALL_BURN_ASSET => flat(vec![bob, asset, amount], 150),
        SYSCALL_TRANSFER_V1 | SYSCALL_TRANSFER_ASSET_SCOPED => {
            flat(vec![alice, bob, asset, amount, 0], 180)
        }
        SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY
        | SYSCALL_SET_ASSET_TRANSFER_DAILY_LIMIT
        | SYSCALL_SET_ASSET_HOLDING_LIMIT => {
            let availability = number == SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY;
            let layout = ivm::sum::SumLayoutV1::option(1).unwrap();
            let option = if alternate {
                let value = if availability { key } else { amount };
                ivm::sum::allocate_words(vm, layout, 1, &[value]).unwrap()
            } else {
                ivm::sum::allocate_words(vm, layout, 0, &[]).unwrap()
            };
            let args = if availability {
                vec![alice, asset, 7, 3, option]
            } else {
                vec![alice, asset, option]
            };
            (args, vm.remaining_gas(), 128)
        }
        SYSCALL_ACCOUNT_RECOVERY_PROPOSE
        | SYSCALL_ACCOUNT_RECOVERY_APPROVE
        | SYSCALL_ACCOUNT_RECOVERY_CANCEL
        | SYSCALL_ACCOUNT_RECOVERY_FINALIZE => {
            let alias = store_tlv(vm, PointerType::Blob, b"alice@wonderland.universal");
            let mut args = vec![alias];
            if number == SYSCALL_ACCOUNT_RECOVERY_PROPOSE {
                let controller = iroha_data_model::account::AccountController::single(
                    BOB_KEYPAIR.public_key().clone(),
                );
                args.push(store_tlv(
                    vm,
                    PointerType::NoritoBytes,
                    &norito_blob(&controller),
                ));
            }
            args.push(1);
            let price = if number == SYSCALL_ACCOUNT_RECOVERY_FINALIZE {
                32_896
            } else {
                128
            };
            (args, vm.remaining_gas(), price)
        }
        SYSCALL_NFT_MINT_ASSET => {
            let issuer = store_tlv(
                vm,
                PointerType::AccountId,
                &norito_blob(&address.subject_id()),
            );
            if alternate {
                (vec![nft, issuer], 380, 200)
            } else {
                flat(vec![nft, bob], 380)
            }
        }
        SYSCALL_NFT_TRANSFER_ASSET => flat(vec![alice, nft, bob], 180),
        SYSCALL_NFT_BURN_ASSET => flat(vec![nft], 150),
        SYSCALL_NFT_SET_METADATA | SYSCALL_SET_ACCOUNT_DETAIL => {
            let object = if number == SYSCALL_SET_ACCOUNT_DETAIL {
                bob
            } else {
                nft
            };
            let value = Json::new("あ".repeat(if alternate { 2048 } else { 1 }));
            let payload = norito_blob(&value);
            let ptr = store_tlv(vm, PointerType::Json, &payload);
            (
                vec![object, name, ptr],
                64 + payload.len() as u64,
                64 + value.get().len() as u64,
            )
        }
        SYSCALL_CREATE_ROLE => {
            let permissions = Json::new(vec!["read_assets".to_owned()]);
            document(
                vec![name],
                PointerType::Json,
                &norito_blob(&permissions),
                200,
            )
        }
        SYSCALL_DELETE_ROLE | SYSCALL_REMOVE_TRIGGER => flat(vec![name], 150),
        SYSCALL_GRANT_ROLE
        | SYSCALL_REVOKE_ROLE
        | SYSCALL_GRANT_CONTRACT_PERMISSION
        | SYSCALL_REVOKE_CONTRACT_PERMISSION => flat(vec![bob, name], 96),
        SYSCALL_GRANT_PERMISSION | SYSCALL_REVOKE_PERMISSION => {
            let perm = Permission::new("read_assets".to_owned(), Json::new(()));
            document(
                vec![bob],
                PointerType::Json,
                &norito_blob(&Json::new(perm)),
                96,
            )
        }
        SYSCALL_CREATE_TRIGGER => {
            let action = Action::new(
                vec![InstructionBox::from(Log::new(
                    Level::INFO,
                    "noop".to_owned(),
                ))],
                Repeats::Exactly(1),
                ALICE_ID.clone(),
                DataEventFilter::Any,
            )
            .unwrap();
            let trigger = Trigger::new("trigger".parse().unwrap(), action);
            document(
                vec![],
                PointerType::Json,
                &norito_blob(&Json::new(trigger)),
                250,
            )
        }
        SYSCALL_SET_TRIGGER_ENABLED => (
            vec![name, u64::from(alternate)],
            69,
            if alternate { 68 } else { 69 },
        ),
        SYSCALL_REGISTER_SMART_CONTRACT_CODE
        | SYSCALL_REGISTER_SMART_CONTRACT_BYTES
        | SYSCALL_ACTIVATE_CONTRACT_INSTANCE
        | SYSCALL_DEACTIVATE_CONTRACT_INSTANCE
        | SYSCALL_REMOVE_SMART_CONTRACT_BYTES => {
            let price = if number == SYSCALL_REGISTER_SMART_CONTRACT_CODE {
                320
            } else {
                128
            };
            document(
                vec![],
                PointerType::NoritoBytes,
                &contract_payload(number, address),
                price,
            )
        }
        SYSCALL_ESCROW_ACCEPT
        | SYSCALL_ESCROW_MARK_PAYMENT_SENT
        | SYSCALL_ESCROW_RELEASE
        | SYSCALL_ESCROW_CANCEL => flat(vec![name], 128),
        SYSCALL_ESCROW_OPEN_OFFER
        | SYSCALL_ESCROW_OPEN_DISPUTE
        | SYSCALL_ESCROW_RESOLVE_DISPUTE => {
            let mut args = match number {
                SYSCALL_ESCROW_OPEN_OFFER => vec![name, asset, amount],
                SYSCALL_ESCROW_OPEN_DISPUTE => vec![name],
                _ => vec![name, amount, remaining],
            };
            if alternate {
                args.push(0);
                flat(args, 128)
            } else {
                let evidence = norito_blob(&vec![Hash::new(b"one"), Hash::new(b"two")]);
                document(args, PointerType::NoritoBytes, &evidence, 128)
            }
        }
        SYSCALL_ASSET_LOCK_DRAWDOWN => flat(vec![key, amount, remaining], 128),
        SYSCALL_ASSET_LOCK_CANCEL => flat(vec![key, remaining], 128),
        SYSCALL_ASSET_LOCK_EXPIRE => flat(vec![key], 128),
        SYSCALL_ASSET_LOCK_DRAWDOWN_WATERFALL => flat(vec![key, amount, remaining, 8, 9], 128),
        SYSCALL_ASSET_LOCK_CANCEL_WATERFALL => flat(vec![key, remaining, 8, 9], 128),
        SYSCALL_ASSET_LOCK_EXPIRE_WATERFALL => flat(vec![key, 8, 9], 128),
        SYSCALL_TRANSFER_TO_LINKED_FI => flat(vec![asset, bob, amount, 8, 9], 128),
        _ => panic!("missing native instruction probe for {number:#x}"),
    }
}

#[test]
fn oracle_native_reservations_cover_metered_queues_and_refund_the_difference() {
    let address = ContractAddress::derive(
        &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .unwrap(),
        &ALICE_ID,
        222,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let definition =
        AssetDefinitionId::derive_from_components(fixture_domain_id(), "rose".parse().unwrap());
    let state = scoped_transfer_state(
        &ALICE_ID,
        &BOB_ID,
        definition.clone(),
        "rose",
        AssetBalancePolicy::Global,
        Some(fixture_domain_id()),
    );
    let view = state.view();
    let mut baseline = probe(None);
    baseline.run().unwrap();
    let frame_and_return = LIMIT - baseline.remaining_gas();
    let native = syscalls_for_policy(POLICY)
        .iter()
        .copied()
        .filter(|&number| {
            ivm::host::host_syscall_metering_spec(POLICY, number)
                .unwrap()
                .formula
                == ivm::host::HostSyscallGasFormula::NativeInstruction
        });
    let mut cases = 0;
    for number in native.chain(CONTROLS) {
        let variants = matches!(
            number,
            SYSCALL_NFT_MINT_ASSET
                | SYSCALL_SET_TRIGGER_ENABLED
                | SYSCALL_NFT_SET_METADATA
                | SYSCALL_SET_ACCOUNT_DETAIL
                | SYSCALL_ESCROW_OPEN_OFFER
                | SYSCALL_ESCROW_OPEN_DISPUTE
                | SYSCALL_ESCROW_RESOLVE_DISPUTE
                | SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY
                | SYSCALL_SET_ASSET_TRANSFER_DAILY_LIMIT
                | SYSCALL_SET_ASSET_HOLDING_LIMIT
        );
        for alternate in [false, true].into_iter().take(if variants { 2 } else { 1 }) {
            cases += 1;
            let mut vm = probe(Some(number));
            let mut host = CoreHostImpl::new(ALICE_ID.clone());
            host.set_query_state(&view);
            host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
                contract_address: address.clone(),
                contract_subject: address.subject_id(),
                contract_alias: None,
                entrypoint: "main".to_owned(),
            }));
            if number == SYSCALL_TRANSFER_V1 {
                host.begin_fastpq_batch().unwrap();
            }
            let (args, reserve, charge) =
                arguments(&mut vm, number, &address, &definition, alternate);
            for (i, value) in args.iter().copied().enumerate() {
                vm.set_register(10 + i, value);
            }
            let quoted = host.prepare_syscall(number, vm.syscall_quote()).unwrap();
            assert_eq!(quoted, reserve, "reserve for {number:#x}");
            for register in 10..=14 {
                vm.set_register(register, 0);
            }
            for (i, value) in args.into_iter().enumerate() {
                vm.set_register(14 + i, value);
            }
            let before = vm.remaining_gas();
            vm.run_with_host(&mut host)
                .unwrap_or_else(|error| panic!("dispatch {number:#x}: {error:?}"));
            if number == SYSCALL_TRANSFER_V1 {
                host.finish_fastpq_batch().unwrap();
            }
            let count = if number == SYSCALL_NFT_MINT_ASSET && !alternate {
                2
            } else {
                1
            };
            assert_eq!(
                host.queued.len(),
                count,
                "queued effect count for {number:#x}"
            );
            let actual: u64 = host
                .queued
                .iter()
                .map(|queued| {
                    let instruction = queued.instruction().expect("queued native instruction");
                    crate::gas::meter_instruction(instruction, &crate::gas::DEFAULT_ZK_GAS).unwrap()
                })
                .sum();
            assert_eq!(actual, charge, "native charge for {number:#x}");
            assert!(actual <= quoted, "reserve exceeded for {number:#x}");
            let opcode = ivm::gas::cost_of(encoding::wide::encode_scall(number)).unwrap();
            assert_eq!(
                before - vm.remaining_gas(),
                frame_and_return + opcode + actual,
                "net debit for {number:#x}"
            );
            assert_eq!(vm.syscall_reserved_gas(), 0);
        }
    }
    assert_eq!(cases, 51 + 7 + CONTROLS.len() + 3);
}

#[test]
fn oracle_sysvar_payload_uses_the_schedule_and_saturates() {
    for bytes in [0, 1, 4096, usize::MAX] {
        let cost = ivm::gas::syscall_byte_gas(ivm::gas::HOST_BYTE_GAS_BASE, 0, bytes);
        assert_eq!(CoreHost::sysvar_gas(bytes), cost);
        assert_eq!(cost, 16_u64.saturating_add(bytes as u64));
    }
}

#[test]
fn oracle_batch_preflights_the_aggregate_price_before_queueing() {
    let profile = ivm::IvmProfileId::of_policy(POLICY);
    let mut program = ivm::ProgramMetadata::default().encode_for_profile(profile);
    let scall = encoding::wide::encode_scall(SYSCALL_TRANSFER_V1_BATCH_APPLY);
    program.extend_from_slice(&scall.to_le_bytes());
    program.extend_from_slice(&encoding::wide::encode_halt().to_le_bytes());
    let asset =
        AssetDefinitionId::derive_from_components(fixture_domain_id(), "rose".parse().unwrap());
    let entry = TransferAssetBatchEntry::new(ALICE_ID.clone(), BOB_ID.clone(), asset, 4_u64);
    let batch = TransferAssetBatch::new(vec![entry; 2]);
    let payload = norito_blob(&batch);
    let expected = InstructionBox::from(batch);
    let price = crate::gas::meter_instruction(&expected, &crate::gas::DEFAULT_ZK_GAS).unwrap();
    assert_eq!(price, 360);
    for available in [price - 1, price, price + 17] {
        let mut host = CoreHost::new(ALICE_ID.clone());
        let mut vm = IVM::new(available + ivm::gas::cost_of(scall).unwrap());
        vm.load_program_for_profile(&program, profile).unwrap();
        let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
        vm.set_register(10, pointer);
        let result = vm.run_with_host(&mut host);
        if available < price {
            assert!(
                matches!(result, Err(ivm::VMError::Trap(VmTrap::OutOfGas))),
                "{result:?}"
            );
            assert!(host.queued.is_empty());
        } else {
            result.unwrap();
            assert_eq!(host.queued.len(), 1);
            assert_eq!(host.queued[0].instruction().unwrap(), &expected);
        }
        assert_eq!(vm.remaining_gas(), available.saturating_sub(price));
        assert_eq!(vm.syscall_reserved_gas(), 0);
    }
}

#[test]
fn oracle_lock_open_charges_the_instruction_and_the_full_custody_tlv() {
    let network: NetworkId =
        "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .unwrap();
    let address = ContractAddress::derive(&network, &ALICE_ID, 92, DataSpaceId::UNIVERSAL).unwrap();
    let mut host = CoreHost::new(ALICE_ID.clone());
    host.set_network_id(network);
    host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
        contract_subject: address.subject_id(),
        contract_address: address,
        contract_alias: None,
        entrypoint: "main".to_owned(),
    }));
    let mut baseline = probe(None);
    baseline.run().unwrap();
    let mut vm = probe(Some(SYSCALL_ASSET_LOCK_OPEN));
    let asset =
        AssetDefinitionId::derive_from_components(fixture_domain_id(), "rose".parse().unwrap());
    let words = [
        store_tlv(&mut vm, PointerType::Blob, b"ns:1/lock"),
        store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&*ALICE_ID)),
        store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&*BOB_ID)),
        store_tlv(
            &mut vm,
            PointerType::AssetDefinitionId,
            &norito_blob(&asset),
        ),
        store_quantity(&mut vm, &100_u32.into()),
        300,
        701,
        701,
    ];
    let table = vm.alloc_heap(64).unwrap();
    for (index, word) in words.into_iter().enumerate() {
        vm.store_u64(table + index as u64 * 8, word).unwrap();
    }
    vm.set_register(14, table);
    vm.run_with_host(&mut host).unwrap();
    assert_eq!(host.queued.len(), 1);
    let instruction = host.queued[0].instruction().unwrap();
    let price = crate::gas::meter_instruction(instruction, &crate::gas::DEFAULT_ZK_GAS).unwrap();
    assert_eq!(price, 128);
    let result = authenticated_test_probe_result(&vm);
    let (kind, bytes) = vm.syscall_quote().quote_any_tlv_at(result).unwrap();
    assert_eq!(kind, PointerType::AccountId);
    let envelope = 2 + 1 + 4 + bytes as u64 + 32;
    let opcode = ivm::gas::cost_of(encoding::wide::encode_scall(SYSCALL_ASSET_LOCK_OPEN)).unwrap();
    assert_eq!(
        baseline.remaining_gas() - vm.remaining_gas(),
        opcode + price + envelope * ivm::gas::SYSCALL_GAS_PER_BYTE
    );
    assert_eq!(vm.syscall_reserved_gas(), 0);
}

#[test]
fn oracle_bounded_quotes_match_core_preparation() {
    let mut host = CoreHost::new(ALICE_ID.clone());
    let mut vm = probe(None);
    for number in [
        SYSCALL_TRANSFER_V1_BATCH_BEGIN,
        SYSCALL_TRANSFER_V1_BATCH_END,
        SYSCALL_VRF_EPOCH_SEED,
        SYSCALL_AXT_BEGIN,
        SYSCALL_SORACLOUD_READ_COMMITTED_STATE,
        SYSCALL_SORACLOUD_EMIT_STATE_MUTATION,
        SYSCALL_SORACLOUD_EMIT_MAILBOX_MESSAGE,
        SYSCALL_SORACLOUD_APPEND_JOURNAL,
        SYSCALL_SORACLOUD_PUBLISH_CHECKPOINT,
        SYSCALL_SORACLOUD_READ_CONFIG,
        SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE,
    ] {
        let spec = ivm::host::host_syscall_metering_spec(POLICY, number).unwrap();
        assert_eq!(spec.formula, ivm::host::HostSyscallGasFormula::ByteLinear);
        let input = [42; 17];
        let (argument, extra) = match number {
            SYSCALL_TRANSFER_V1_BATCH_BEGIN | SYSCALL_TRANSFER_V1_BATCH_END => (0, 0),
            SYSCALL_VRF_EPOCH_SEED => (123, 0),
            SYSCALL_AXT_BEGIN => (store_tlv(&mut vm, PointerType::AxtDescriptor, &input), 17),
            _ => (
                store_tlv(&mut vm, PointerType::SoracloudRequest, &input),
                17,
            ),
        };
        vm.set_register(10, argument);
        let quote = host.prepare_syscall(number, vm.syscall_quote()).unwrap();
        assert_eq!(quote, spec.minimum_gas + extra, "{number:#x}");
        if number == SYSCALL_VRF_EPOCH_SEED {
            host.vrf_epoch_seeds.insert(argument, [1; 32]);
            assert_eq!(
                host.prepare_syscall(number, vm.syscall_quote()).unwrap(),
                56
            );
        }
    }
    assert!(host.queued.is_empty());
}

#[test]
fn oracle_reserve_minimum_agrees_with_production_preparation() {
    let address = ContractAddress::derive(
        &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .unwrap(),
        &ALICE_ID,
        12,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap();
    let mut host = CoreHost::new(ALICE_ID.clone());
    host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
        contract_subject: address.subject_id(),
        contract_address: address.clone(),
        contract_alias: None,
        entrypoint: "main".to_owned(),
    }));
    let mut vm = probe(None);
    // CALL_CONTRACT validates these descriptors before considering the reserve.
    let binding = ivm_abi::contract_call::ContractCallBindingV1 {
        code_hash: Hash::new(b"callee"),
        entrypoint: 0,
    };
    let callee = store_tlv(&mut vm, PointerType::Blob, address.as_ref().as_bytes());
    let target = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &binding.to_bytes().unwrap(),
    );
    let result = vm.alloc_heap(8).unwrap();
    for (i, value) in [callee, target, 0, 0, result, 1].into_iter().enumerate() {
        vm.set_register(10 + i, value);
    }
    for number in CONTROLS.into_iter().chain([
        SYSCALL_VALUE_ENCODE,
        SYSCALL_BLOB_CONCAT,
        SYSCALL_UTF8_VALIDATE,
        SYSCALL_VALUE_TO_STRING,
        SYSCALL_STATE_VALUE_ENCODE,
        SYSCALL_STATE_VALUE_DECODE,
        SYSCALL_TRANSFER_V1_BATCH_APPLY,
        SYSCALL_ASSET_LOCK_OPEN,
        SYSCALL_GET_PUBLIC_INPUT,
        SYSCALL_ZK_ROOTS_GET,
        SYSCALL_ZK_VOTE_GET_TALLY,
        SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION,
        SYSCALL_CREATE_NFTS_FOR_ALL_USERS,
        SYSCALL_SET_SMARTCONTRACT_EXECUTION_DEPTH,
        SYSCALL_CALL_CONTRACT,
        SYSCALL_AXT_TOUCH,
        SYSCALL_VERIFY_DS_PROOF,
        SYSCALL_AXT_STAGE_ANCHORED_SPEND,
        SYSCALL_AXT_COMMIT,
        SYSCALL_SUBSCRIPTION_BILL,
        SYSCALL_SUBSCRIPTION_RECORD_USAGE,
    ]) {
        let spec = ivm::host::host_syscall_metering_spec(POLICY, number).unwrap();
        assert_eq!(
            spec.formula,
            ivm::host::HostSyscallGasFormula::ReserveAvailable
        );
        if number == SYSCALL_CALL_CONTRACT {
            // A depth or authorization refusal is metered before any child
            // execution. Even this first debit must fit in the reservation.
            assert_eq!(spec.minimum_gas, ivm::gas::G_CALL_CONTRACT);
            for available in 1..ivm::gas::G_CALL_CONTRACT {
                vm.set_syscall_spendable_gas(available);
                assert!(matches!(
                    host.prepare_syscall(number, vm.syscall_quote()),
                    Err(ivm::VMError::Trap(VmTrap::OutOfGas))
                ));
            }
        }
        vm.set_syscall_spendable_gas(spec.minimum_gas - 1);
        let quote = host.prepare_syscall(number, vm.syscall_quote());
        assert!(
            matches!(quote, Err(ivm::VMError::Trap(VmTrap::OutOfGas))),
            "{number:#x} {quote:?}"
        );
        for available in [spec.minimum_gas, spec.minimum_gas + 100] {
            vm.set_syscall_spendable_gas(available);
            let quote = host.prepare_syscall(number, vm.syscall_quote()).unwrap();
            assert_eq!(quote, available, "{number:#x}");
        }
    }
    assert!(host.queued.is_empty());
}
