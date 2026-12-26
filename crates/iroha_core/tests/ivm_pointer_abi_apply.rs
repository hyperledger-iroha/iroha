//! Verify IVM pointer ABI applies queued instructions correctly.

use iroha_core::{
    smartcontracts::ivm::{cache::IvmCache, host::CoreHostImpl},
    state::{State, World, WorldReadOnly},
    tx::AcceptedTransaction,
};
use iroha_data_model::{
    account::NewAccount,
    asset::{AssetBalancePolicy, AssetBalanceScope},
    prelude::*,
};
use iroha_executor_data_model::permission::asset::CanTransferAsset;
use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
use ivm::{IVM, PointerType, ProgramMetadata, syscalls as ivm_sys};
use ivm_abi::{encoding, instruction};
use kotodama_lang::compiler::Compiler;
use mv::storage::StorageReadOnly;
use norito::NoritoSerialize;

const AED: [u8; 16] = [
    0x68, 0x72, 0x45, 0x4e, 0x9c, 0x04, 0x46, 0x41, 0xaa, 0x58, 0x1e, 0xc5, 0xf3, 0x80, 0x16, 0x19,
];
const CBDC: [u8; 16] = [
    0x2e, 0x3d, 0x34, 0xbe, 0xb8, 0xa8, 0x42, 0x39, 0xb3, 0xd9, 0x59, 0x07, 0x70, 0xf1, 0x18, 0x9e,
];

fn tlv_envelope<T: NoritoSerialize>(type_id: PointerType, val: &T) -> Vec<u8> {
    let payload = norito::to_bytes(val).expect("encode payload");
    let mut blob = Vec::with_capacity(2 + 1 + 4 + payload.len() + iroha_crypto::Hash::LENGTH);
    blob.extend_from_slice(&(type_id as u16).to_be_bytes());
    blob.push(1u8); // version
    blob.extend_from_slice(&(u32::try_from(payload.len()).unwrap()).to_be_bytes());
    blob.extend_from_slice(&payload);
    let hash: [u8; 32] = iroha_crypto::Hash::new(&payload).into();
    blob.extend_from_slice(&hash);
    blob
}
fn quantity_tlv(value: &Quantity) -> Vec<u8> {
    ivm_abi::numeric_tlv::encode_quantity(value).expect("encode quantity pointer envelope")
}
/// Generic program whose pointer arguments are its authenticated literal-table TLVs.
fn literal_program(literals: &[Vec<u8>], code: &[u32]) -> Vec<u8> {
    let mut program = ProgramMetadata::default().encode();
    let data_offset = 16 + literals.len() * 8;
    let data_len: usize = literals.iter().map(Vec::len).sum();
    let pad = (4 - (data_offset + data_len) % 4) % 4;
    program.extend_from_slice(b"LTLB");
    for field in [literals.len(), pad, data_len] {
        program.extend_from_slice(
            &u32::try_from(field)
                .expect("literal table field fits u32")
                .to_le_bytes(),
        );
    }
    let mut offset = data_offset;
    for literal in literals {
        let descriptor = ivm::encode_literal_descriptor(
            ivm::LiteralKindV1::PointerTlv,
            u64::try_from(offset).expect("literal offset fits u64"),
        )
        .expect("literal offset fits its descriptor");
        program.extend_from_slice(&descriptor.to_le_bytes());
        offset += literal.len();
    }
    for literal in literals {
        program.extend_from_slice(literal);
    }
    program.extend(std::iter::repeat_n(0, pad));
    for word in code.iter().copied().chain([encoding::wide::encode_halt()]) {
        program.extend_from_slice(&word.to_le_bytes());
    }
    program
}
/// The ordinary block after the applied signed genesis (height one).
///
/// Committing a fixture block's World overlay publishes no block, so every fixture block
/// executes at the height the authenticated consensus schedule admits next.
fn ordinary_header(state: &State) -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        core::num::NonZeroU64::new(2).expect("ordinary height"),
        state.view().latest_block_hash(),
        None,
        0,
        0,
    )
}
/// Statelessly admit a signed transaction against the State's signed genesis policy.
fn admitted(state: &State, transaction: SignedTransaction) -> AcceptedTransaction<'static> {
    let parameters = state.transaction_admission_parameters();
    AcceptedTransaction::accept(
        transaction,
        state.network_id_ref(),
        parameters.sumeragi().max_clock_drift(),
        parameters.transaction(),
        parameters
            .require_crypto_policy()
            .expect("signed genesis crypto policy"),
    )
    .expect("stateless transaction admission")
}

/// Apply an ordinary signed transaction and publish its World changes to the fixture.
fn execute(state: &State, transaction: SignedTransaction) {
    let accepted = admitted(state, transaction);
    let mut block = state.block(ordinary_header(state));
    iroha_core::tx::execute_component_transaction_for_testing(
        &mut block,
        accepted,
        &mut IvmCache::new(),
        None,
    )
    .expect("execute admitted transaction");
    block
        .commit_world_overlay_for_testing()
        .expect("commit transaction overlay");
}

fn asset_state(domain: DomainId, definitions: impl IntoIterator<Item = AssetDefinition>) -> State {
    crate::native_genesis::certified_state(World::with(
        [Domain::new(domain).build(&ALICE_ID)],
        [
            NewAccount::new(ALICE_ID.clone()).build(&ALICE_ID),
            NewAccount::new(BOB_ID.clone()).build(&BOB_ID),
        ],
        definitions,
    ))
}

fn balance(state: &State, asset: &AssetId) -> Quantity {
    state
        .view()
        .world
        .assets()
        .get(asset)
        .map_or_else(Quantity::zero, |value| value.clone().into_inner())
}

fn opaque_asset_definition(bytes: [u8; 16]) -> AssetDefinitionId {
    let definition = AssetDefinitionId::from_uuid_bytes(bytes).expect("opaque asset definition id");
    let parsed = definition
        .to_string()
        .parse::<AssetDefinitionId>()
        .expect("parse asset literal");
    assert_eq!(parsed, definition);
    parsed
}

fn expected_transfer(
    source: &AssetId,
    amount: impl Into<Quantity>,
    to: &AccountId,
) -> InstructionBox {
    TransferBox::from(Transfer::asset_quantity(source.clone(), amount, to.clone())).into()
}

fn assert_literal_transfer(
    state: &State,
    from: AccountId,
    to: AccountId,
    asset_def: AssetDefinitionId,
    scope: AssetBalanceScope,
) {
    let amount = Quantity::from(500_u64);
    let dataspace = DataSpaceId::UNIVERSAL;
    let program = literal_program(
        &[
            tlv_envelope(PointerType::AccountId, &from),
            tlv_envelope(PointerType::AccountId, &to),
            tlv_envelope(PointerType::AssetDefinitionId, &asset_def),
            quantity_tlv(&amount),
            tlv_envelope(PointerType::DataSpaceId, &dataspace),
        ],
        &[
            encoding::wide::encode_literal(instruction::wide::memory::LDLIT, 10, 0),
            encoding::wide::encode_literal(instruction::wide::memory::LDLIT, 11, 1),
            encoding::wide::encode_literal(instruction::wide::memory::LDLIT, 12, 2),
            encoding::wide::encode_literal(instruction::wide::memory::LDLIT, 13, 3),
            encoding::wide::encode_literal(instruction::wide::memory::LDLIT, 14, 4),
            encoding::wide::encode_scall(ivm_sys::SYSCALL_TRANSFER_ASSET_SCOPED),
        ],
    );

    let source = AssetId::with_scope(asset_def.clone(), from.clone(), scope);
    let destination = AssetId::with_scope(asset_def, to.clone(), scope);
    execute(
        state,
        TransactionBuilder::new(
            *state.network_id_ref(),
            from.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Mint::asset_quantity(1000u64, source.clone())])
        .sign(ALICE_KEYPAIR.private_key()),
    );
    {
        let view = state.view();
        let mut host = CoreHostImpl::new(from.clone());
        host.set_query_state(&view);
        let mut vm = IVM::new(500_000);
        vm.load_program(&program).expect("load literal program");
        vm.run_with_host(&mut host).expect("queue transfer");
        let queued = host
            .drain_instructions()
            .expect("ordinary instruction inspection retains no attachment owner");
        assert_eq!(queued, [expected_transfer(&source, amount, &to)]);
    }
    // Execute the same program through its signed transaction root.
    execute(
        state,
        TransactionBuilder::new(
            *state.network_id_ref(),
            from,
            FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(500_000)),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
        .sign(ALICE_KEYPAIR.private_key()),
    );
    assert_eq!(balance(state, &source), Quantity::from(500u32));
    assert_eq!(balance(state, &destination), Quantity::from(500u32));
}

#[test]
fn apply_queued_isis_from_corehost_transfer_asset() {
    let domain = DomainId::try_new("wonderland", "universal").expect("domain");
    let id = AssetDefinitionId::derive_from_components(domain.clone(), "coin".parse().unwrap());
    let definition = AssetDefinition::numeric(
        id.clone(),
        "coin",
        AssetBalancePolicy::DataspaceRestricted,
        Some(domain.clone()),
    )
    .build(&ALICE_ID);
    let state = asset_state(domain, [definition]);
    assert_literal_transfer(
        &state,
        ALICE_ID.clone(),
        BOB_ID.clone(),
        id,
        AssetBalanceScope::Dataspace(DataSpaceId::UNIVERSAL),
    );
}

#[test]
fn apply_queued_isis_from_corehost_transfer_asset_with_encoded_ids() {
    let from = AccountId::parse_encoded(&ALICE_ID.canonical_i105().expect("encode source"))
        .expect("parse encoded source");
    let to = AccountId::parse_encoded(&BOB_ID.canonical_i105().expect("encode destination"))
        .expect("parse encoded destination");
    assert_eq!(from, *ALICE_ID);
    assert_eq!(to, *BOB_ID);

    let domain = DomainId::try_new("centralbank", "universal").expect("domain");
    let id = opaque_asset_definition(AED);
    let definition = AssetDefinition::numeric(id.clone(), "aed", AssetBalancePolicy::Global, None)
        .build(&ALICE_ID);
    let state = asset_state(domain, [definition]);
    // A scoped call on a global definition must still debit and credit global balances.
    assert_literal_transfer(&state, from, to, id, AssetBalanceScope::Global);
}

/// Feed the named event to the prepared entrypoint and retain its exact ordered queue.
fn queue_exchange(
    state: &State,
    reserve: &AccountId,
    source: &str,
    payload: &Json,
) -> Vec<InstructionBox> {
    const GAS_LIMIT: u64 = 10_000_000;
    let program = Compiler::new()
        .compile_source(source)
        .expect("compile exchange");
    let contract = ivm::prepare_contract(program.into()).expect("verify and prepare exchange");
    let schema = contract
        .entrypoint_descriptor("main")
        .expect("main entrypoint")
        .argument_schema
        .as_ref()
        .expect("event argument schema");
    let record = ivm_abi::arguments::encode_argument_record_from_json(schema, payload)
        .expect("encode event argument");
    let arguments = ivm::prepare_argument_record_with_gas_limit(schema, record.into(), GAS_LIMIT)
        .expect("prepare event argument");
    let mut vm = IVM::new(GAS_LIMIT);
    vm.load_prepared(&contract).expect("load exchange");
    vm.select_entrypoint("main")
        .expect("select exchange entrypoint");
    arguments
        .precharge_vm(&mut vm)
        .expect("fund argument decoding");

    let view = state.view();
    let mut host = CoreHostImpl::new(reserve.clone());
    host.set_query_state(&view);
    host.set_entrypoint_argument_record(Some(arguments));
    vm.run_with_host(&mut host).expect("queue both transfers");
    host.drain_instructions().expect("drain exchange transfers")
}

#[test]
fn apply_queued_isis_from_compiled_json_driven_double_transfer() {
    const RATIO: u64 = 76;
    let reserve = ALICE_ID.clone();
    let recipient = BOB_ID.clone();
    let aed = opaque_asset_definition(AED);
    let cbdc = opaque_asset_definition(CBDC);
    let domain = DomainId::try_new("centralbank", "universal").expect("domain");
    let definitions = [(aed.clone(), "aed"), (cbdc.clone(), "cbdc")].map(|(id, name)| {
        AssetDefinition::numeric(id, name, AssetBalancePolicy::Global, None).build(&reserve)
    });
    let state = asset_state(domain.clone(), definitions);
    let recipient_aed = AssetId::of(aed.clone(), recipient.clone());
    let reserve_cbdc = AssetId::of(cbdc.clone(), reserve.clone());
    execute(
        &state,
        TransactionBuilder::new(
            *state.network_id_ref(),
            reserve.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([
            Mint::asset_quantity(1u64, recipient_aed.clone()),
            Mint::asset_quantity(2 * RATIO, reserve_cbdc.clone()),
        ])
        .sign(ALICE_KEYPAIR.private_key()),
    );
    // The reserve can only debit the recipient's AED with the recipient's grant.
    execute(
        &state,
        TransactionBuilder::new(
            *state.network_id_ref(),
            recipient.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Grant::account_permission(
            CanTransferAsset {
                asset: recipient_aed.clone(),
            },
            reserve.clone(),
        )])
        .sign(BOB_KEYPAIR.private_key()),
    );

    let source = format!(
        r#"
        seiyaku Exchange {{ permission TransferAsset;
          kotoage fn main(Json ev) authorize(TransferAsset) {{
            let reserve = AccountId::parse("{reserve}");
            let recipient = ev.get_account_id(Name::parse("account_id")).unwrap_or(reserve);
            let quantity zero = 0;
            let amount = ev.get_quantity(Name::parse("amount")).unwrap_or(zero);
            let decimal ratio = {RATIO};
            ledger::asset::transfer(source: recipient, destination: reserve, asset_definition: AssetDefinitionId::parse("{aed}"), amount: amount, dataspace: DataSpaceId::parse("0"));
            ledger::asset::transfer(source: reserve, destination: recipient, asset_definition: AssetDefinitionId::parse("{cbdc}"), amount: amount * ratio, dataspace: DataSpaceId::parse("0"));
          }}
        }}
        "#,
    );
    let payload = Json::from(norito::json!({
        "ev": {
            "account_domain": (domain.to_string()),
            "account_id": (recipient.to_string()),
            "amount": "1",
            "asset_definition_id": (aed.to_string()),
            "kind": "asset_change",
            "op": "added"
        }
    }));
    let queued = queue_exchange(&state, &reserve, &source, &payload);
    assert_eq!(
        queued,
        [
            expected_transfer(&recipient_aed, 1u64, &reserve),
            expected_transfer(&reserve_cbdc, RATIO, &recipient),
        ]
    );
    // The reserve signs the actual queue so one admitted root owns both effects.
    execute(
        &state,
        TransactionBuilder::new(
            *state.network_id_ref(),
            reserve.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(queued)
        .sign(ALICE_KEYPAIR.private_key()),
    );
    assert_eq!(balance(&state, &recipient_aed), Quantity::zero());
    assert_eq!(
        balance(&state, &AssetId::of(aed, reserve)),
        Quantity::from(1u64)
    );
    assert_eq!(balance(&state, &reserve_cbdc), Quantity::from(RATIO));
    assert_eq!(
        balance(&state, &AssetId::of(cbdc, recipient)),
        Quantity::from(RATIO)
    );
}
