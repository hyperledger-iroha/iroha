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
    oracle_program(&code)
}

fn oracle_program(code: &[u8]) -> IVM {
    let template = build_authenticated_test_contract_program(code, false);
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
        .unwrap_or_else(|error| panic!("load Oracle probe {code:?}: {error:?}"));
    vm
}

fn contract_payload(number: u32, address: &ContractAddress) -> (Vec<u8>, InstructionBox) {
    // Keep the original typed value. In particular, never regenerate the signed
    // manifest or derive our expectation by decoding the host's output.
    fn preserve<T: NoritoSerialize + Into<InstructionBox>>(
        request: T,
    ) -> (Vec<u8>, InstructionBox) {
        (norito_blob(&request), request.into())
    }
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
            preserve(scode::RegisterSmartContractCode {
                artifact_id,
                manifest,
            })
        }
        SYSCALL_REGISTER_SMART_CONTRACT_BYTES => preserve(scode::RegisterSmartContractBytes {
            artifact_id,
            code: vec![1, 2, 3],
        }),
        SYSCALL_REMOVE_SMART_CONTRACT_BYTES => preserve(scode::RemoveSmartContractBytes {
            artifact_id,
            reason: None,
        }),
        SYSCALL_ACTIVATE_CONTRACT_INSTANCE => preserve(scode::ActivateContractInstance {
            contract_address: address.clone(),
            expected_revision: 1,
            code_hash: hash,
        }),
        SYSCALL_DEACTIVATE_CONTRACT_INSTANCE => preserve(scode::DeactivateContractInstance {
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
    request: &mut Option<InstructionBox>,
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
            let (bytes, original) = contract_payload(number, address);
            *request = Some(original);
            document(vec![], PointerType::NoritoBytes, &bytes, price)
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

// Derive expected effects from fixture values, independently of register reads,
// host decoding, instruction assembly and gas. Each regular operand must survive
// the round trip, including both revisions and the order of evidence hashes.
fn expected_native_queue(
    number: u32,
    address: &ContractAddress,
    definition: &AssetDefinitionId,
    alternate: bool,
    request: Option<InstructionBox>,
) -> Vec<InstructionBox> {
    use iroha_data_model::{
        account::{AccountController, rekey::AccountAlias},
        asset::{
            AssetTransferAvailability, AssetTransferControlWindow, AssetTransferLimit, Mintable,
        },
        escrow::control::{AssetLockWaterfallSettlementV1, controlled_asset_lock_id},
        isi::{
            SetAssetHoldingLimit, SetAssetTransferAvailability, SetAssetTransferControl,
            account_recovery::{
                ApproveAccountRecovery, CancelAccountRecovery, FinalizeAccountRecovery,
                ProposeAccountRecovery,
            },
            asset_fi::TransferToLinkedFiV1,
            escrow::{CancelAssetLock, DrawdownAssetLock, ExpireAssetLock},
            escrow_control::{
                CancelControlledAssetLockV1, DrawdownControlledAssetLockV1,
                ExpireControlledAssetLockV1,
            },
        },
    };
    let alice = ALICE_ID.clone();
    let bob = BOB_ID.clone();
    let domain = fixture_domain_id();
    let name: Name = "Admin".parse().unwrap();
    let asset = definition.clone();
    let nft = NftId::of(domain.clone(), "collectible".parse().unwrap());
    let amount = Quantity::from(5_u32);
    let remaining = Quantity::from(13_u32);
    let metadata = || Json::new("あ".repeat(if alternate { 2048 } else { 1 }));
    let permission = || Permission::new("read_assets".to_owned(), Json::new(()));
    let contract_permission = || {
        Permission::from(CanUseContractPermission {
            contract: address.clone(),
            permission: name.clone(),
        })
    };
    // Construct the expected alias independently of the host's literal parser.
    let recovery_alias = || {
        AccountAlias::new(
            "alice".parse().unwrap(),
            Some("wonderland".parse().unwrap()),
            DataSpaceId::UNIVERSAL,
        )
    };
    let generation = std::num::NonZeroU64::MIN;
    let escrow_id = EscrowId::from_kotodama_name(&name);
    let evidence_hashes = if alternate {
        Vec::new()
    } else {
        vec![Hash::new(b"one"), Hash::new(b"two")]
    };
    let lock = || controlled_asset_lock_id(address, b"key");
    let waterfall = matches!(
        number,
        SYSCALL_ASSET_LOCK_DRAWDOWN_WATERFALL
            | SYSCALL_ASSET_LOCK_CANCEL_WATERFALL
            | SYSCALL_ASSET_LOCK_EXPIRE_WATERFALL
    )
    .then_some(AssetLockWaterfallSettlementV1 {
        expected_policy_revision: 8,
        expected_link_revision: 9,
    });
    let instruction: InstructionBox = match number {
        SYSCALL_REGISTER_DOMAIN => RegisterBox::from(Register::domain(Domain::new(domain))).into(),
        SYSCALL_UNREGISTER_DOMAIN => UnregisterBox::from(Unregister::domain(domain)).into(),
        SYSCALL_TRANSFER_DOMAIN => TransferBox::from(Transfer::domain(alice, domain, bob)).into(),
        SYSCALL_REGISTER_ACCOUNT => RegisterBox::from(Register::account(Account::new(bob))).into(),
        SYSCALL_UNREGISTER_ACCOUNT => UnregisterBox::from(Unregister::account(bob)).into(),
        SYSCALL_REGISTER_PEER => {
            RegisterPeerWithPop::new(PeerId::new(BOB_KEYPAIR.public_key().clone()), vec![1, 2])
                .into()
        }
        SYSCALL_UNREGISTER_PEER => UnregisterBox::from(Unregister::peer(PeerId::new(
            BOB_KEYPAIR.public_key().clone(),
        )))
        .into(),
        SYSCALL_ADD_SIGNATORY => AddSignatory::new(alice, BOB_KEYPAIR.public_key().clone()).into(),
        SYSCALL_REMOVE_SIGNATORY => {
            RemoveSignatory::new(alice, BOB_KEYPAIR.public_key().clone()).into()
        }
        SYSCALL_SET_ACCOUNT_QUORUM => SetAccountQuorum::new(alice, NonZeroU16::MIN).into(),
        SYSCALL_REGISTER_ASSET => {
            let spec = iroha_primitives::numeric::NumericSpec::fractional(2);
            let definition =
                AssetDefinition::new(asset, "key", spec, AssetBalancePolicy::Global, Some(domain))
                    .with_mintable(Mintable::limited_from_u32(3).unwrap());
            RegisterBox::from(Register::asset_definition(definition)).into()
        }
        SYSCALL_UNREGISTER_ASSET => UnregisterBox::from(Unregister::asset_definition(asset)).into(),
        SYSCALL_MINT_ASSET => {
            MintBox::from(Mint::asset_quantity(amount, AssetId::of(asset, bob))).into()
        }
        SYSCALL_BURN_ASSET => {
            BurnBox::from(Burn::asset_quantity(amount, AssetId::of(asset, bob))).into()
        }
        SYSCALL_TRANSFER_V1 => TransferAssetBatch::new(vec![TransferAssetBatchEntry::new(
            alice, bob, asset, amount,
        )])
        .into(),
        SYSCALL_TRANSFER_ASSET_SCOPED => TransferBox::from(Transfer::asset_quantity(
            AssetId::of(asset, alice),
            amount,
            bob,
        ))
        .into(),
        SYSCALL_SET_ASSET_TRANSFER_AVAILABILITY => SetAssetTransferAvailability::new(
            alice,
            asset,
            7,
            AssetTransferAvailability::Enabled,
            AssetTransferAvailability::Enabled,
            alternate.then(|| "key".to_owned()),
        )
        .into(),
        SYSCALL_SET_ASSET_TRANSFER_DAILY_LIMIT => SetAssetTransferControl::new(
            alice,
            asset,
            vec![AssetTransferLimit {
                window: AssetTransferControlWindow::Day,
                cap_amount: alternate.then_some(amount),
            }],
        )
        .into(),
        SYSCALL_SET_ASSET_HOLDING_LIMIT => {
            SetAssetHoldingLimit::new(alice, asset, alternate.then_some(amount)).into()
        }
        SYSCALL_ACCOUNT_RECOVERY_PROPOSE => ProposeAccountRecovery::new(
            recovery_alias(),
            AccountController::single(BOB_KEYPAIR.public_key().clone()),
            generation,
        )
        .into(),
        SYSCALL_ACCOUNT_RECOVERY_APPROVE => {
            ApproveAccountRecovery::new(recovery_alias(), generation).into()
        }
        SYSCALL_ACCOUNT_RECOVERY_CANCEL => {
            CancelAccountRecovery::new(recovery_alias(), generation).into()
        }
        SYSCALL_ACCOUNT_RECOVERY_FINALIZE => {
            FinalizeAccountRecovery::new(recovery_alias(), generation).into()
        }
        SYSCALL_NFT_MINT_ASSET => {
            let mut expected = vec![InstructionBox::from(RegisterBox::from(Register::nft(
                Nft::new(nft.clone(), Metadata::default()),
            )))];
            if !alternate {
                expected
                    .push(TransferBox::from(Transfer::nft(address.subject_id(), nft, bob)).into());
            }
            return expected;
        }
        SYSCALL_NFT_TRANSFER_ASSET => TransferBox::from(Transfer::nft(alice, nft, bob)).into(),
        SYSCALL_NFT_BURN_ASSET => UnregisterBox::from(Unregister::nft(nft)).into(),
        SYSCALL_NFT_SET_METADATA => {
            SetKeyValueBox::from(SetKeyValue::nft(nft, name, metadata())).into()
        }
        SYSCALL_SET_ACCOUNT_DETAIL => {
            SetKeyValueBox::from(SetKeyValue::account(bob, name, metadata())).into()
        }
        SYSCALL_CREATE_ROLE => RegisterBox::from(Register::role(
            Role::new(RoleId::new(name), alice).add_permission(permission()),
        ))
        .into(),
        SYSCALL_DELETE_ROLE => UnregisterBox::from(Unregister::role(RoleId::new(name))).into(),
        SYSCALL_GRANT_ROLE => Grant::account_role(RoleId::new(name), bob).into(),
        SYSCALL_REVOKE_ROLE => Revoke::account_role(RoleId::new(name), bob).into(),
        SYSCALL_GRANT_PERMISSION => Grant::account_permission(permission(), bob).into(),
        SYSCALL_REVOKE_PERMISSION => Revoke::account_permission(permission(), bob).into(),
        SYSCALL_GRANT_CONTRACT_PERMISSION => {
            Grant::account_permission(contract_permission(), bob).into()
        }
        SYSCALL_REVOKE_CONTRACT_PERMISSION => {
            Revoke::account_permission(contract_permission(), bob).into()
        }
        SYSCALL_CREATE_TRIGGER => {
            let action = Action::new(
                vec![InstructionBox::from(Log::new(
                    Level::INFO,
                    "noop".to_owned(),
                ))],
                Repeats::Exactly(1),
                alice,
                DataEventFilter::Any,
            )
            .unwrap();
            Register::trigger(Trigger::new("trigger".parse().unwrap(), action)).into()
        }
        SYSCALL_REMOVE_TRIGGER => {
            UnregisterBox::from(Unregister::trigger(TriggerId::new(name))).into()
        }
        SYSCALL_SET_TRIGGER_ENABLED => SetKeyValueBox::from(SetKeyValue::trigger(
            TriggerId::new(name),
            "__enabled".parse().unwrap(),
            Json::from(alternate),
        ))
        .into(),
        SYSCALL_REGISTER_SMART_CONTRACT_CODE
        | SYSCALL_REGISTER_SMART_CONTRACT_BYTES
        | SYSCALL_ACTIVATE_CONTRACT_INSTANCE
        | SYSCALL_DEACTIVATE_CONTRACT_INSTANCE
        | SYSCALL_REMOVE_SMART_CONTRACT_BYTES => request.expect("original typed contract request"),
        SYSCALL_ESCROW_OPEN_OFFER => OpenAssetEscrow {
            escrow_id,
            asset_definition: asset,
            amount,
            evidence_hashes,
        }
        .into(),
        SYSCALL_ESCROW_ACCEPT => AcceptAssetEscrow { escrow_id }.into(),
        SYSCALL_ESCROW_MARK_PAYMENT_SENT => MarkEscrowPaymentSent { escrow_id }.into(),
        SYSCALL_ESCROW_RELEASE => ReleaseAssetEscrow { escrow_id }.into(),
        SYSCALL_ESCROW_CANCEL => CancelAssetEscrow { escrow_id }.into(),
        SYSCALL_ESCROW_OPEN_DISPUTE => OpenEscrowDispute {
            escrow_id,
            evidence_hashes,
        }
        .into(),
        SYSCALL_ESCROW_RESOLVE_DISPUTE => ResolveEscrowDispute {
            escrow_id,
            buyer_amount: amount,
            seller_amount: remaining,
            evidence_hashes,
        }
        .into(),
        SYSCALL_ASSET_LOCK_DRAWDOWN | SYSCALL_ASSET_LOCK_DRAWDOWN_WATERFALL => {
            DrawdownControlledAssetLockV1 {
                drawdown: DrawdownAssetLock::new(lock(), amount, remaining),
                waterfall,
            }
            .into()
        }
        SYSCALL_ASSET_LOCK_CANCEL | SYSCALL_ASSET_LOCK_CANCEL_WATERFALL => {
            CancelControlledAssetLockV1 {
                cancel: CancelAssetLock::new(lock(), remaining),
                waterfall,
            }
            .into()
        }
        SYSCALL_ASSET_LOCK_EXPIRE | SYSCALL_ASSET_LOCK_EXPIRE_WATERFALL => {
            ExpireControlledAssetLockV1 {
                expiry: ExpireAssetLock::new(lock()),
                waterfall,
            }
            .into()
        }
        SYSCALL_TRANSFER_TO_LINKED_FI => TransferToLinkedFiV1 {
            asset_definition_id: asset,
            account_id: bob,
            amount,
            expected_policy_revision: 8,
            expected_link_revision: 9,
        }
        .into(),
        _ => panic!("missing native queue expectation for {number:#x}"),
    };
    vec![instruction]
}

// InstructionBox equality checks the instruction type ID and encoded payload.
// Match the payload variant too, so an attachment cannot masquerade as a plain
// instruction. Compare the complete invocation snapshot for every effect.
fn matches_native_queue(
    queued: &[QueuedEffect],
    expected: &[InstructionBox],
    address: &ContractAddress,
) -> bool {
    let subject = address.subject_id();
    queued.len() == expected.len()
        && queued.iter().zip(expected).all(|(effect, want)| {
            matches!(&effect.payload, QueuedEffectPayload::Instruction(actual) if actual == want)
                && effect.authority == subject
                && effect.entrypoint_authorization.is_none()
                && effect
                    .contract_runtime_context
                    .as_ref()
                    .is_some_and(|frame| {
                        &frame.contract_address == address
                            && frame.contract_subject == subject
                            && frame.contract_alias.is_none()
                            && frame.entrypoint == "main"
                    })
        })
}

fn native_queue_address() -> ContractAddress {
    ContractAddress::derive(
        &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .unwrap(),
        &ALICE_ID,
        222,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap()
}

fn native_queue_fixture() -> (ContractAddress, AssetDefinitionId, State) {
    let address = native_queue_address();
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
    (address, definition, state)
}

#[test]
fn oracle_native_reservations_cover_metered_queues_and_refund_the_difference() {
    let (address, definition, state) = native_queue_fixture();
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
    let mut by_charge = BTreeMap::<u64, Vec<Vec<InstructionBox>>>::new();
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
            let mut request = None;
            let (args, reserve, charge) = arguments(
                &mut vm,
                number,
                &address,
                &definition,
                alternate,
                &mut request,
            );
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
            let mut expected =
                expected_native_queue(number, &address, &definition, alternate, request);
            assert!(
                matches_native_queue(&host.queued, &expected, &address),
                "wrong queued effect for {number:#x}, alternate={alternate}: {:?}",
                host.queued
            );
            // The two NFT effects have the same total cost in either order.
            if expected.len() == 2 {
                expected.reverse();
                assert!(!matches_native_queue(&host.queued, &expected, &address));
                expected.reverse();
            }
            // Include controls. Approving and cancelling a recovery share
            // the same alias, generation and gas but are different instructions.
            let alternatives = by_charge.entry(actual).or_default();
            for other in alternatives.iter() {
                assert!(
                    !matches_native_queue(&host.queued, other, &address),
                    "equal-price substitution for {number:#x}, alternate={alternate}"
                );
            }
            alternatives.push(expected);
        }
    }
    assert_eq!(by_charge.values().map(Vec::len).sum::<usize>(), cases);
    assert_eq!(cases, 51 + 7 + CONTROLS.len() + 3);
}

/// Exercise both orders in Kotodama.OracleTrace.restaged and restaged_return.
/// Include the argument moves and the protected Unit result checks.
#[test]
fn oracle_ordered_queue_matches_the_lean_threshold_and_net_charge() {
    let (address, definition, state) = native_queue_fixture();
    let view = state.view();
    let mut baseline = probe(None);
    baseline.run().unwrap();
    // The baseline has the same root, two moves and protected Unit return.
    let overhead = LIMIT - baseline.remaining_gas();
    let setup = authenticated_test_probe_setup_gas();
    assert_eq!(setup, 21);
    // Eight return instructions cost 15. Validate the Unit node and one word.
    assert_eq!(overhead, setup + 2 + 15 + 1 + 8);
    let mint = SYSCALL_NFT_MINT_ASSET;
    let toggle = SYSCALL_SET_TRIGGER_ENABLED;
    for (first, second, threshold, charged_on_short, partial_count) in [
        (mint, toggle, 385, 5, 0),
        // Enabling costs 5 + 68. Restaging costs 2 before the mint's 385.
        (toggle, mint, 458 + 2, 73 + 2 + 5, 1),
    ] {
        let body = [
            encoding::wide::encode_scall(first),
            encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, 10, 19, 0),
            encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, 11, 20, 0),
            encoding::wide::encode_scall(second),
        ]
        .map(u32::to_le_bytes)
        .concat();
        let mut expected = expected_native_queue(first, &address, &definition, true, None);
        expected.extend(expected_native_queue(
            second,
            &address,
            &definition,
            true,
            None,
        ));
        assert_eq!(expected.len(), 2);
        // Extend the ordinary return path until the exact body threshold
        // leaves seven gas for the final eight-gas result word.
        let padding = threshold + 1 - (280 + 24);
        let mut padded = body.clone();
        let clear = encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, 18, 0, 0);
        for _ in 0..padding {
            padded.extend_from_slice(&clear.to_le_bytes());
        }
        for (available, extra, code) in [
            4,
            5,
            73,
            74,
            75,
            79,
            80,
            threshold - 1,
            threshold,
            threshold + 1,
        ]
        .into_iter()
        .map(|available| (available, 0, &body))
        .chain([
            (threshold, padding, &padded),
            (threshold + 1, padding, &padded),
        ]) {
            let mut vm = oracle_program(code);
            let mut host = CoreHostImpl::new(ALICE_ID.clone());
            host.set_query_state(&view);
            host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
                contract_address: address.clone(),
                contract_subject: address.subject_id(),
                contract_alias: None,
                entrypoint: "main".to_owned(),
            }));
            for (number, reg) in [(first, 14), (second, 19)] {
                let (args, reserve, actual) =
                    arguments(&mut vm, number, &address, &definition, true, &mut None);
                assert_eq!(args.len(), 2);
                assert_eq!(
                    (reserve, actual),
                    if number == mint { (380, 200) } else { (69, 68) }
                );
                vm.set_register(reg, args[0]);
                vm.set_register(reg + 1, args[1]);
            }
            let budget = setup + available;
            vm.set_gas_limit(budget);
            let result = vm.run_with_host(&mut host);
            let (spent, completed) = if available < threshold {
                assert!(
                    matches!(result, Err(ivm::VMError::Trap(VmTrap::OutOfGas))),
                    "first={first:#x}, available={available}: {result:?}"
                );
                match (first, available) {
                    (_, 4) => (setup, 0),
                    // At 73 even enable cannot reserve 69 after the opcode.
                    (_, 5 | 73) => (setup + 5, 0),
                    // Enable refunds one gas. At 74 only the first move fits.
                    (SYSCALL_SET_TRIGGER_ENABLED, 74) => (setup + 74, 1),
                    // Both moves fit, but the mint opcode still needs five gas.
                    (SYSCALL_SET_TRIGGER_ENABLED, 75 | 79) => (setup + 75, 1),
                    (SYSCALL_SET_TRIGGER_ENABLED, 80) => (setup + 80, 1),
                    // Mint first always stops at its reserve. Enable first at
                    // threshold - 1 stops one gas short of the mint reserve.
                    _ => (setup + charged_on_short, partial_count),
                }
            } else if extra != 0 && available == threshold {
                // The word debit fails before subtracting gas. Both callbacks
                // completed, but the root cannot publish even its Unit result.
                assert!(matches!(result, Err(ivm::VMError::Trap(VmTrap::OutOfGas))));
                assert!(vm.call_result_word_count().is_err());
                assert!(vm.public_call_result_word(0).is_err());
                (setup + 280 + extra + 15 + 1, 2)
            } else {
                result.unwrap();
                assert_eq!(vm.call_result_word_count().unwrap(), 1);
                assert_eq!(vm.public_call_result_word(0).unwrap(), 0);
                (overhead + 278 + extra, 2)
            };
            assert_eq!(
                vm.remaining_gas(),
                budget - spent,
                "first={first:#x}, available={available}, extra={extra}"
            );
            assert_eq!(vm.syscall_reserved_gas(), 0);
            // Only completed callbacks may have staged effects at this boundary.
            assert!(
                matches_native_queue(&host.queued, &expected[..completed], &address),
                "first={first:#x}, available={available}, extra={extra}"
            );
        }
    }
}

/// Replay Kotodama.OracleTrace.Mixed.mixed_boundaries through authenticated
/// dispatch. The batch reserves the remaining balance. The mint for the
/// current owner refunds 180 before the next instruction can run.
#[test]
fn oracle_mixed_queue_matches_lean_at_both_funding_boundaries() {
    let (address, definition, state) = native_queue_fixture();
    let view = state.view();
    let mint = SYSCALL_NFT_MINT_ASSET;
    let apply = SYSCALL_TRANSFER_V1_BATCH_APPLY;
    let entry =
        TransferAssetBatchEntry::new(ALICE_ID.clone(), BOB_ID.clone(), definition.clone(), 4_u64);
    let batch = TransferAssetBatch::new(vec![entry]);
    let payload = norito_blob(&batch);
    let transfer = InstructionBox::from(batch);
    let mint_effects = expected_native_queue(mint, &address, &definition, true, None);
    assert_eq!(mint_effects.len(), 1);
    assert_eq!(
        crate::gas::meter_instruction(&transfer, &crate::gas::DEFAULT_ZK_GAS).unwrap(),
        180
    );
    let setup = authenticated_test_probe_setup_gas();
    assert_eq!(setup, 21);
    // Opening balance after setup, remaining gas, completed queues, success.
    // At 392 both calls fit but the protected return still needs 24. At
    // 415 the final word is one gas short, leaving seven units untouched.
    for (first, second, cases) in [
        (
            mint,
            apply,
            &[
                (384, 379, 0, false),
                (391, 0, 1, false),
                (392, 0, 2, false),
                (415, 7, 2, false),
                (416, 0, 2, true),
                (572, 156, 2, true),
            ][..],
        ),
        (
            apply,
            mint,
            &[
                (20, 15, 0, false),
                (21, 0, 0, false),
                (184, 0, 0, false),
                (185, 0, 1, false),
                (571, 379, 1, false),
                (572, 156, 2, true),
            ][..],
        ),
    ] {
        let body = [
            encoding::wide::encode_scall(first),
            encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, 10, 19, 0),
            encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, 11, 20, 0),
            encoding::wide::encode_scall(second),
        ]
        .map(u32::to_le_bytes)
        .concat();
        let mut expected = [mint_effects[0].clone(), transfer.clone()];
        if first == apply {
            expected.reverse();
        }
        for &(opening, left, completed, success) in cases {
            let mut vm = oracle_program(&body);
            let mut host = CoreHostImpl::new(ALICE_ID.clone());
            host.set_query_state(&view);
            host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
                contract_address: address.clone(),
                contract_subject: address.subject_id(),
                contract_alias: None,
                entrypoint: "main".to_owned(),
            }));
            let (args, quote, price) =
                arguments(&mut vm, mint, &address, &definition, true, &mut None);
            assert_eq!((quote, price), (380, 200));
            let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &payload);
            let (mint_base, batch_base) = if first == mint { (14, 19) } else { (19, 14) };
            vm.set_register(mint_base, args[0]);
            vm.set_register(mint_base + 1, args[1]);
            vm.set_register(batch_base, pointer);
            vm.set_register(batch_base + 1, 0);
            vm.set_gas_limit(setup + opening);
            let result = vm.run_with_host(&mut host);
            if success {
                result.unwrap();
                assert_eq!(vm.call_result_word_count().unwrap(), 1);
                assert_eq!(vm.public_call_result_word(0).unwrap(), 0);
            } else {
                assert!(
                    matches!(result, Err(ivm::VMError::Trap(VmTrap::OutOfGas))),
                    "first={first:#x}, opening={opening}: {result:?}"
                );
            }
            assert_eq!(
                vm.remaining_gas(),
                left,
                "first={first:#x}, opening={opening}"
            );
            assert_eq!(vm.syscall_reserved_gas(), 0);
            assert!(
                matches_native_queue(&host.queued, &expected[..completed], &address),
                "first={first:#x}, opening={opening}"
            );
        }
    }
}

/// Construct the before and after documents independently of the host update.
/// Keep the set of counters fixed while sizing the final canonical JSON. ASCII
/// suffixes contribute exactly one byte each and keep every Name below 255 bytes.
fn usage_documents(plan_id: &AssetDefinitionId, key: &Name, bytes: usize) -> (Json, Json) {
    let document = |units: u32, extra: usize| {
        let mut counters = BTreeMap::new();
        counters.insert(key.clone(), Quantity::from(units));
        for i in 0..20 {
            let padding = extra / 20 + usize::from(i < extra % 20);
            let name = format!("history{i:02}{}", "x".repeat(padding));
            counters.insert(name.parse().unwrap(), Quantity::one());
        }
        Json::try_new(SubscriptionState {
            plan_id: plan_id.clone(),
            provider: BOB_ID.clone(),
            subscriber: ALICE_ID.clone(),
            status: SubscriptionStatus::Active,
            current_period_start_ms: 0,
            current_period_end_ms: 1_000,
            next_charge_ms: 1_000,
            cancel_at_period_end: false,
            cancel_at_ms: None,
            failure_count: 0,
            usage_accumulated: counters,
            billing_trigger_id: "sub-usage".parse().unwrap(),
        })
        .unwrap()
    };
    let extra = bytes.checked_sub(document(15, 0).get().len()).unwrap();
    let updated = document(15, extra);
    assert_eq!(updated.get().len(), bytes);
    (document(10, extra), updated)
}

struct UsageBatchFixture {
    state: State,
    args: Json,
    payload: Vec<u8>,
    write: InstructionBox,
    transfer: InstructionBox,
}

impl UsageBatchFixture {
    fn new(bytes: usize) -> Self {
        let domain = fixture_domain_id();
        let definition = |name: &str| {
            AssetDefinitionId::derive_from_components(domain.clone(), name.parse().unwrap())
        };
        let plan_id = definition("usage_plan");
        let asset_id = definition("usd");
        let unit: Name = "compute_ms".parse().unwrap();
        let plan = SubscriptionPlan {
            provider: BOB_ID.clone(),
            billing: SubscriptionBilling {
                cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                    period_ms: 1_000,
                }),
                bill_for: SubscriptionBillFor::PreviousPeriod,
                retry_backoff_ms: 100,
                max_failures: 3,
                grace_ms: 500,
            },
            pricing: SubscriptionPricing::Usage(SubscriptionUsagePricing {
                unit_price: Quantity::from(2_u32),
                unit_key: unit.clone(),
                asset_definition: asset_id.clone(),
            }),
        };
        let mut plan_def = AssetDefinition::numeric(
            plan_id.clone(),
            "usage_plan",
            AssetBalancePolicy::Global,
            None,
        )
        .build(&BOB_ID);
        plan_def.metadata.insert(
            SUBSCRIPTION_PLAN_METADATA_KEY.parse().unwrap(),
            Json::try_new(plan).unwrap(),
        );
        let charge_def =
            AssetDefinition::numeric(asset_id.clone(), "usd", AssetBalancePolicy::Global, None)
                .build(&BOB_ID);
        let asset = Asset::new(
            AssetId::of(asset_id.clone(), ALICE_ID.clone()),
            Quantity::from(100_u32),
        );
        let nft_id = NftId::of(domain.clone(), "sub-usage".parse().unwrap());
        let key: Name = SUBSCRIPTION_METADATA_KEY.parse().unwrap();
        let (previous, updated) = usage_documents(&plan_id, &unit, bytes);
        let mut metadata = Metadata::default();
        metadata.insert(key.clone(), previous);
        let nft = Nft::new(nft_id.clone(), metadata).build(&ALICE_ID);
        let world = World::with_assets(
            [Domain::new(domain).build(&BOB_ID)],
            [
                build_fixture_account(&ALICE_ID, &BOB_ID),
                build_fixture_account(&BOB_ID, &BOB_ID),
            ],
            [plan_def, charge_def],
            [asset],
            [nft],
        );
        let args = Json::try_new(SubscriptionUsageDelta {
            subscription_nft_id: nft_id.clone(),
            unit_key: unit,
            delta: Quantity::from(5_u32),
        })
        .unwrap();
        let write = InstructionBox::from(SetKeyValue::nft(nft_id, key, updated));
        let batch = TransferAssetBatch::new(vec![TransferAssetBatchEntry::new(
            ALICE_ID.clone(),
            BOB_ID.clone(),
            asset_id,
            4_u64,
        )]);
        let payload = norito_blob(&batch);
        let transfer = InstructionBox::from(batch);
        let meter = |isi: &InstructionBox| {
            crate::gas::meter_instruction(isi, &crate::gas::DEFAULT_ZK_GAS).unwrap()
        };
        assert_eq!(meter(&write), 64 + u64::try_from(bytes).unwrap());
        assert_eq!(meter(&transfer), 180);
        Self {
            state: State::new_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            ),
            args,
            payload,
            write,
            transfer,
        }
    }

    fn check(
        &self,
        calls: [u32; 2],
        opening: u64,
        balances: &[u64],
        completed: usize,
        left: u64,
        success: bool,
    ) {
        use ivm::execution_step_recorder::{
            DiagnosticStepOutcome, DiagnosticStepRecord, DiagnosticStepRecorder,
        };

        let view = self.state.view();
        let address = native_queue_address();
        let words = calls.map(encoding::wide::encode_scall);
        let body = words.map(u32::to_le_bytes).concat();
        let expected = calls.map(|number| match number {
            SYSCALL_SUBSCRIPTION_RECORD_USAGE => self.write.clone(),
            SYSCALL_TRANSFER_V1_BATCH_APPLY => self.transfer.clone(),
            _ => unreachable!(),
        });
        let setup = authenticated_test_probe_setup_gas();
        assert_eq!(setup, 21);
        // The subscription reads host arguments and leaves r10 alone. The
        // prologue moves the batch TLV from r14 to r10 before either order.
        for diagnostic in [false, true] {
            let mut vm = oracle_program(&body);
            let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, &self.payload);
            vm.set_register(14, pointer);
            vm.set_gas_limit(setup + opening);
            let mut host = CoreHostImpl::with_accounts_and_args(
                ALICE_ID.clone(),
                Arc::new(vec![BOB_ID.clone(), ALICE_ID.clone()]),
                self.args.clone(),
            );
            host.set_query_state(&view);
            host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
                contract_address: address.clone(),
                contract_subject: address.subject_id(),
                contract_alias: None,
                entrypoint: "main".to_owned(),
            }));
            let result = if diagnostic {
                let budget = iroha_allocation::AllocationBudget::new(
                    32 * std::mem::size_of::<DiagnosticStepRecord>(),
                );
                let mut recorder = DiagnosticStepRecorder::try_new(32, &budget).unwrap();
                let outcome = vm.run_with_host_diagnostic_steps(&mut host, &mut recorder);
                let mut calls_seen = recorder
                    .records()
                    .iter()
                    .filter(|step| step.instruction.is_some_and(|word| words.contains(&word)));
                let mut before = opening;
                for (i, &after) in balances.iter().enumerate() {
                    let step = calls_seen.next().expect("missing SCALL");
                    assert_eq!(step.instruction, Some(words[i]));
                    assert_eq!(step.opcode_gas, Some(5));
                    assert_eq!(step.before.gas_remaining, before);
                    assert_eq!(step.after.gas_remaining, after);
                    let expected_outcome = if i < completed {
                        DiagnosticStepOutcome::Completed
                    } else {
                        DiagnosticStepOutcome::Trapped(ivm_abi::error::VmTrapKind::OutOfGas)
                    };
                    assert_eq!(step.outcome, expected_outcome);
                    before = after;
                }
                assert!(calls_seen.next().is_none());
                outcome
            } else {
                vm.run_with_host(&mut host)
            };
            if success {
                result.unwrap();
                assert_eq!(vm.call_result_word_count().unwrap(), 1);
                assert_eq!(vm.public_call_result_word(0).unwrap(), 0);
            } else {
                assert!(
                    matches!(result, Err(ivm::VMError::Trap(VmTrap::OutOfGas))),
                    "calls={calls:?}, opening={opening}: {result:?}"
                );
            }
            assert_eq!(
                vm.remaining_gas(),
                left,
                "calls={calls:?}, opening={opening}"
            );
            assert_eq!(vm.syscall_reserved_gas(), 0);
            assert!(
                matches_native_queue(&host.queued, &expected[..completed], &address),
                "calls={calls:?}, opening={opening}, diagnostic={diagnostic}"
            );
        }
    }
}

/// Replay Kotodama.OracleTrace.Mixed.subscription_boundaries. The retained
/// host queue is inspected before any outer transaction rollback.
#[test]
fn oracle_subscription_and_batch_match_lean_at_funding_boundaries() {
    let usage = SYSCALL_SUBSCRIPTION_RECORD_USAGE;
    let batch = SYSCALL_TRANSFER_V1_BATCH_APPLY;
    let forward = [usage, batch];
    let reverse = [batch, usage];
    let fixture = UsageBatchFixture::new(3_840);
    // Arguments after the order are opening gas after setup, balances after
    // each attempted SCALL, retained effects, final balance and return status.
    fixture.check(forward, 4, &[4], 0, 4, false);
    fixture.check(forward, 4_100, &[4_095], 0, 4_095, false);
    // At 4,101 both calls complete. The protected return needs another 24
    // gas after the 4,094 debit. Its last eight-gas word is indivisible.
    fixture.check(forward, 4_101, &[192, 7], 2, 0, false);
    fixture.check(forward, 4_117, &[208, 23], 2, 7, false);
    fixture.check(forward, 4_118, &[209, 24], 2, 0, true);
    fixture.check(reverse, 20, &[15], 0, 15, false);
    fixture.check(reverse, 184, &[0], 0, 0, false);
    fixture.check(reverse, 4_285, &[4_100, 4_095], 1, 4_095, false);
    fixture.check(reverse, 4_286, &[4_101, 192], 2, 168, true);

    // The batch leaves 4,101. At 4,032 bytes the usage write exactly fits
    // and only the return fails. One extra byte rolls back just the write.
    UsageBatchFixture::new(4_032).check(reverse, 4_286, &[4_101, 0], 2, 0, false);
    let larger = UsageBatchFixture::new(4_033);
    larger.check(reverse, 4_286, &[4_101, 0], 1, 0, false);
    larger.check(reverse, 4_311, &[4_126, 24], 2, 0, true);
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
    assert_eq!(ivm::gas::cost_of(scall).unwrap(), 5);
    let empty = norito_blob(&TransferAssetBatch::new(Vec::new()));
    // Budgets include the five-unit opcode. At 20 the floor rejects the call
    // before reading either request. At 21 an empty batch reaches decoding
    // and the valid batch reaches gas preflight. Both consume the reserve.
    for (budget, is_empty, left) in [
        (4, false, 4),
        (20, false, 15),
        (21, false, 0),
        (364, false, 0),
        (365, false, 0),
        (382, false, 17),
        (20, true, 15),
        (21, true, 0),
        (382, true, 0),
    ] {
        let mut host = CoreHost::new(ALICE_ID.clone());
        let mut vm = IVM::new(budget);
        vm.load_program_for_profile(&program, profile).unwrap();
        let bytes = if is_empty { &empty } else { &payload };
        let pointer = store_tlv(&mut vm, PointerType::NoritoBytes, bytes);
        vm.set_register(10, pointer);
        let result = vm.run_with_host(&mut host);
        if is_empty && budget >= 21 {
            assert!(
                matches!(result, Err(ivm::VMError::Trap(VmTrap::DecodeError))),
                "empty batch with budget {budget}: {result:?}"
            );
            assert!(host.queued.is_empty());
        } else if budget < 5 + price {
            assert!(
                matches!(result, Err(ivm::VMError::Trap(VmTrap::OutOfGas))),
                "budget={budget}, empty={is_empty}: {result:?}"
            );
            assert!(host.queued.is_empty());
        } else {
            result.unwrap();
            assert_eq!(host.queued.len(), 1);
            assert_eq!(host.queued[0].instruction().unwrap(), &expected);
        }
        assert_eq!(
            vm.remaining_gas(),
            left,
            "budget={budget}, empty={is_empty}"
        );
        assert_eq!(vm.syscall_reserved_gas(), 0);
    }
}

#[test]
fn oracle_lock_open_charges_the_instruction_and_the_full_custody_tlv() {
    use iroha_data_model::{
        escrow::control::{AssetLockControlV1, controlled_asset_lock_id},
        isi::{escrow::OpenAssetLock, escrow_control::OpenControlledAssetLockV1},
    };
    use std::num::NonZeroU64;

    let network: NetworkId =
        "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .unwrap();
    let address = ContractAddress::derive(&network, &ALICE_ID, 92, DataSpaceId::UNIVERSAL).unwrap();
    let mut host = CoreHost::new(ALICE_ID.clone());
    host.set_network_id(network);
    host.set_contract_runtime_context(Some(ContractRuntimeExecutionContext {
        contract_subject: address.subject_id(),
        contract_address: address.clone(),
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
        501,
        701,
    ];
    let table = vm.alloc_heap(64).unwrap();
    for (index, word) in words.into_iter().enumerate() {
        vm.store_u64(table + index as u64 * 8, word).unwrap();
    }
    vm.set_register(14, table);
    vm.run_with_host(&mut host).unwrap();
    assert_eq!(host.queued.len(), 1);
    // Distinct deadlines catch a swap of the cancellation and expiry words.
    // Derive custody from the request, independently of the queued opening.
    let id = controlled_asset_lock_id(&address, b"ns:1/lock");
    let custody =
        crate::smartcontracts::isi::escrow::escrow_custody_account_id(&network, &id, &asset);
    let expected = OpenControlledAssetLockV1 {
        source: ALICE_ID.clone(),
        key: b"ns:1/lock".to_vec(),
        lock: OpenAssetLock::with_options(
            id,
            asset,
            BOB_ID.clone(),
            100_u32,
            Some(address.subject_id()),
            Some(701),
            vec![],
        ),
        control: AssetLockControlV1 {
            controller: address.clone(),
            release_until_ms: NonZeroU64::new(300),
            cancel_not_before_ms: NonZeroU64::new(501),
        },
    };
    assert!(
        matches_native_queue(&host.queued, &[expected.into()], &address),
        "wrong controlled lock opening"
    );
    let instruction = host.queued[0].instruction().unwrap();
    let price = crate::gas::meter_instruction(instruction, &crate::gas::DEFAULT_ZK_GAS).unwrap();
    assert_eq!(price, 128);
    let result = authenticated_test_probe_result(&vm);
    let (kind, bytes) = vm.syscall_quote().quote_any_tlv_at(result).unwrap();
    assert_eq!(kind, PointerType::AccountId);
    let returned = vm.memory.validate_tlv(result).unwrap();
    assert_eq!(returned.type_id, PointerType::AccountId);
    assert_eq!(returned.payload, norito_blob(&custody).as_slice());
    assert_eq!(bytes, returned.payload.len());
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
