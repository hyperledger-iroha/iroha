//! Synthetic instructions of synthetic accounts.
use super::super::{
    TAIRA_DISCRIMINANT, calls, convert, converted,
    tests::{ACTION, fixture, framed, kept, known, refused, registered},
};
use super::*;
use iroha_core::smartcontracts::isi::triggers::set::{ExecutableRef, Set};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    Level, NetworkId,
    account::{AccountId, address::ChainDiscriminantGuard},
    asset::{AssetBalanceScope, AssetId},
    block::BlockHeader,
    smart_contract::ContractAddress,
    transaction::{
        ExecutableBatchItem,
        executable::{ContractArgumentRecord, IvmBytecode},
    },
    trigger::TriggerId,
};
use iroha_model_base::topology::DataSpaceId;
use ivm_abi::pointer_abi::encode_tlv;

/// An instruction as the old State stores it: its wire name and the frame of its content.
fn stored<T: NoritoSerialize>(name: &str, content: &T) -> String {
    framed(&(name.to_owned(), norito::encode_canonical(content).unwrap()))
}

fn written(new: impl Into<InstructionBox>) -> String {
    json::to_json(&new.into()).unwrap()
}

fn definition() -> AssetDefinitionId {
    AssetDefinitionId::from_uuid_bytes([
        1, 2, 3, 4, 5, 6, 0x40, 8, 0x80, 10, 11, 12, 13, 14, 15, 16,
    ])
    .unwrap()
}

fn old_asset(account: &AccountController) -> RetiredAsset {
    RetiredAsset {
        account: account.clone(),
        definition: definition(),
        scope: AssetBalanceScope::Global,
    }
}

/// A transfer of an asset, as the old State stores it and as this release writes it.
fn transferred(
    (from, new_from): (&AccountController, &AccountId),
    (to, new_to): (&AccountController, &AccountId),
) -> (String, String) {
    let old = stored(
        TransferBox::WIRE_ID,
        &RetiredTransfer::Asset(RetiredAssetTransfer {
            source: old_asset(from),
            object: Quantity::from(3_u32),
            destination: to.clone(),
        }),
    );
    let new = TransferBox::Asset(Transfer::asset_quantity(
        AssetId::new(definition(), new_from.clone()),
        Quantity::from(3_u32),
        new_to.clone(),
    ));
    (old, written(new))
}

#[test]
fn every_account_of_the_known_instructions_moves_and_nothing_else() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut addresses = Map::new();
    let (from, _, a) = known(31, &mut addresses);
    let (to, _, b) = known(32, &mut addresses);
    let domain = DomainId::try_new("shop", "universal").unwrap();
    let nft: NftId = "ticket$shop.universal".parse().unwrap();
    let (key, value): (Name, _) = ("note".parse().unwrap(), Json::new("kept".to_owned()));
    let asset = AssetId::new(definition(), b.clone());
    let pairs = [
        transferred((&from, &a), (&to, &b)),
        (
            stored(
                TransferBox::WIRE_ID,
                &RetiredTransfer::Domain(RetiredDomainTransfer {
                    source: from.clone(),
                    object: domain.clone(),
                    destination: to.clone(),
                }),
            ),
            written(TransferBox::Domain(Transfer::domain(
                a.clone(),
                domain,
                b.clone(),
            ))),
        ),
        (
            stored(
                TransferBox::WIRE_ID,
                &RetiredTransfer::AssetDefinition(RetiredDefinitionTransfer {
                    source: from.clone(),
                    object: definition(),
                    destination: to.clone(),
                }),
            ),
            written(TransferBox::AssetDefinition(Transfer::asset_definition(
                a.clone(),
                definition(),
                b.clone(),
            ))),
        ),
        (
            stored(
                TransferBox::WIRE_ID,
                &RetiredTransfer::Nft(RetiredNftTransfer {
                    source: from.clone(),
                    object: nft.clone(),
                    destination: to.clone(),
                }),
            ),
            written(TransferBox::Nft(Transfer::nft(a.clone(), nft, b))),
        ),
        (
            stored(
                MintBox::WIRE_ID,
                &RetiredMint::Asset(RetiredSupply {
                    object: Quantity::from(4_u32),
                    destination: old_asset(&to),
                }),
            ),
            written(MintBox::Asset(Mint::asset_quantity(
                Quantity::from(4_u32),
                asset.clone(),
            ))),
        ),
        (
            stored(
                BurnBox::WIRE_ID,
                &RetiredBurn::Asset(RetiredSupply {
                    object: Quantity::from(5_u32),
                    destination: old_asset(&to),
                }),
            ),
            written(BurnBox::Asset(Burn::asset_quantity(
                Quantity::from(5_u32),
                asset,
            ))),
        ),
        (
            stored(
                SetKeyValueBox::WIRE_ID,
                &RetiredSetValue::Account(RetiredAccountValue {
                    object: from.clone(),
                    key: key.clone(),
                    value: value.clone(),
                }),
            ),
            written(SetKeyValueBox::Account(SetKeyValue::account(
                a.clone(),
                key.clone(),
                value,
            ))),
        ),
        (
            stored(
                RemoveKeyValueBox::WIRE_ID,
                &RetiredRemoveValue::Account(RetiredAccountKey {
                    object: from,
                    key: key.clone(),
                }),
            ),
            written(RemoveKeyValueBox::Account(RemoveKeyValue::account(a, key))),
        ),
    ];
    for (position, (old, new)) in pairs.into_iter().enumerate() {
        assert_ne!(old, new, "{position}");
        assert_eq!(
            instruction(&old, &addresses).unwrap().as_ref(),
            Some(&new),
            "{position}"
        );
        // An account that nobody registered gets the ID of the published rule. For a single key
        // that is the ID which this release derives from the key.
        assert_eq!(
            instruction(&old, &Map::new()).unwrap(),
            Some(new),
            "{position}"
        );
    }
}

/// The text of these instructions is the one that this release writes, so it stays.
#[test]
fn a_known_instruction_without_an_account_keeps_its_bytes() {
    let domain = DomainId::try_new("shop", "universal").unwrap();
    let nft: NftId = "ticket$shop.universal".parse().unwrap();
    let trigger: TriggerId = "tick".parse().unwrap();
    let (key, value): (Name, _) = ("note".parse().unwrap(), Json::new("kept".to_owned()));
    let set = |set: SetKeyValueBox| (stored(SetKeyValueBox::WIRE_ID, &set), written(set));
    let remove =
        |remove: RemoveKeyValueBox| (stored(RemoveKeyValueBox::WIRE_ID, &remove), written(remove));
    let mint = MintBox::TriggerRepetitions(Mint::trigger_repetitions(2, trigger.clone()));
    let burn = BurnBox::TriggerRepetitions(Burn::trigger_repetitions(2, trigger.clone()));
    let run = ExecuteTrigger::new(trigger.clone()).with_args("a plain text".to_owned());
    let log = Log::new(Level::INFO, "ran".to_owned());
    let pairs = [
        (stored(MintBox::WIRE_ID, &mint), written(mint)),
        (stored(BurnBox::WIRE_ID, &burn), written(burn)),
        (stored(ExecuteTrigger::WIRE_ID, &run), written(run)),
        (stored(Log::WIRE_ID, &log), written(log)),
        set(SetKeyValueBox::Domain(SetKeyValue::domain(
            domain.clone(),
            key.clone(),
            value.clone(),
        ))),
        set(SetKeyValueBox::AssetDefinition(
            SetKeyValue::asset_definition(definition(), key.clone(), value.clone()),
        )),
        set(SetKeyValueBox::Nft(SetKeyValue::nft(
            nft.clone(),
            key.clone(),
            value.clone(),
        ))),
        set(SetKeyValueBox::Trigger(SetKeyValue::trigger(
            trigger.clone(),
            key.clone(),
            value,
        ))),
        remove(RemoveKeyValueBox::Domain(RemoveKeyValue::domain(
            domain,
            key.clone(),
        ))),
        remove(RemoveKeyValueBox::AssetDefinition(
            RemoveKeyValue::asset_definition(definition(), key.clone()),
        )),
        remove(RemoveKeyValueBox::Nft(RemoveKeyValue::nft(
            nft,
            key.clone(),
        ))),
        remove(RemoveKeyValueBox::Trigger(RemoveKeyValue::trigger(
            trigger, key,
        ))),
    ];
    for (position, (old, new)) in pairs.into_iter().enumerate() {
        assert_eq!(old, new, "{position}");
        assert_eq!(instruction(&old, &Map::new()), Ok(None), "{position}");
    }
}

#[test]
fn an_instruction_that_is_not_completely_known_is_refused() {
    let none = Map::new();
    let log = Log::new(Level::INFO, "ran".to_owned());
    // This release reads the first name too, and it would carry the second one as unread bytes.
    for name in ["iroha.grant", "iroha.a_later_name", "iroha.transfer_batch"] {
        assert_eq!(instruction(&stored(name, &log), &none), Err(881), "{name}");
    }
    let other = stored(TransferBox::WIRE_ID, &log);
    assert_eq!(instruction(&other, &none), Err(882));
    assert_eq!(instruction(&framed(&log), &none), Err(880));
    assert_eq!(instruction("\"text\"", &none), Err(880));
    let run = |text: &str| {
        let run = ExecuteTrigger::new("tick".parse().unwrap()).with_args(text.to_owned());
        instruction(&stored(ExecuteTrigger::WIRE_ID, &run), &none)
    };
    assert_eq!(run("pay testuABC"), Err(886));
    assert_eq!(run("pay taira"), Ok(None));
}

fn invocation(arguments: Option<Vec<u8>>) -> ContractInvocation {
    let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::new(b"synthetic trigger network"),
    ));
    let key = KeyPair::from_seed(vec![33; 32], Algorithm::Ed25519);
    let deployer = AccountId::new(key.public_key().clone());
    ContractInvocation {
        contract_address: ContractAddress::derive(&network, &deployer, 1, DataSpaceId::UNIVERSAL)
            .unwrap(),
        expected_code_hash: Hash::new(b"synthetic program"),
        entrypoint: "restore".to_owned(),
        arguments: arguments.map(|bytes| ContractArgumentRecord::try_new(bytes).unwrap()),
    }
}

fn arguments(atoms: Vec<EntrypointValueAtomV1>) -> Vec<u8> {
    norito::encode_canonical(&EntrypointArgumentRecordV1 {
        schema_hash: [7; 32],
        atoms,
    })
    .unwrap()
}

fn pointer(kind: PointerType, payload: &[u8]) -> EntrypointValueAtomV1 {
    EntrypointValueAtomV1::Pointer(encode_tlv(kind, payload).unwrap())
}

#[test]
fn a_call_is_carried_only_if_its_arguments_name_no_account() {
    use EntrypointValueAtomV1 as Atom;
    assert_eq!(call(&invocation(None)), Ok(()));
    let plain = vec![
        Atom::Bool(true),
        pointer(PointerType::Blob, b"a plain text"),
    ];
    assert_eq!(call(&invocation(Some(arguments(plain)))), Ok(()));
    let refused = [
        (vec![pointer(PointerType::AccountId, b"any")], 885),
        (vec![pointer(PointerType::AssetId, b"any")], 885),
        (vec![pointer(PointerType::NoritoBytes, b"any")], 885),
        // Not a typed value at all.
        (vec![Atom::Pointer(vec![1, 2, 3])], 885),
        (
            vec![pointer(PointerType::Json, br#"{"to":"testuABC"}"#)],
            886,
        ),
        (
            vec![Atom::Unit, pointer(PointerType::Blob, b"testuABC")],
            886,
        ),
    ];
    for (atoms, code) in refused {
        let shown = format!("{atoms:?}");
        assert_eq!(
            call(&invocation(Some(arguments(atoms)))),
            Err(code),
            "{shown}"
        );
    }
    // Not an argument record.
    assert_eq!(call(&invocation(Some(vec![1, 2, 3]))), Err(885));
}

fn text(executable: &ExecutableRef) -> String {
    json::to_json(executable).unwrap()
}

/// Core itself reads the result: `convert` lets `Set` parse it and write the same bytes.
#[test]
fn a_stored_trigger_moves_its_accounts_in_both_images() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut addresses, raw) = fixture();
    let (from, _, a) = known(31, &mut addresses);
    let (to, _, b) = known(32, &mut addresses);
    let (old, new) = transferred((&from, &a), (&to, &b));
    let transfer: InstructionBox = json::from_str(&new).unwrap();
    let log: InstructionBox = Log::new(Level::INFO, "ran".to_owned()).into();
    let list = ExecutableRef::Instructions(vec![log.clone(), transfer.clone()].into());
    let batch = ExecutableRef::Batch(
        vec![
            ExecutableBatchItem::Instruction(transfer),
            ExecutableBatchItem::ContractCall(invocation(None)),
            ExecutableBatchItem::Instruction(log),
        ]
        .into(),
    );
    for executable in [list, batch] {
        let expected = raw.replace(r#"{"Instructions":[]}"#, &text(&executable));
        let source = expected.replace(&new, &old);
        assert_eq!(source.matches(&old).count(), 2, "one per image");
        assert_eq!(
            convert(&source, &addresses).unwrap(),
            expected.replace(
                r#""authority":"original""#,
                &format!(r#""authority":"{}""#, addresses["original"])
            )
        );
    }
}

/// The calls are also read from the table of the source, where this release cannot read the
/// instruction beside the call.
#[test]
fn the_calls_of_a_source_table_are_found_beside_an_old_instruction() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (mut addresses, raw) = fixture();
    let (from, _, a) = known(31, &mut addresses);
    let (to, _, b) = known(32, &mut addresses);
    let (old, _) = transferred((&from, &a), (&to, &b));
    let run = invocation(None);
    let batch = format!(
        r#"{{"Batch":[{{"Instruction":{old}}},{{"ContractCall":{}}}]}}"#,
        json::to_json(&run).unwrap()
    );
    let source = raw.replace(r#"{"Instructions":[]}"#, &batch);
    let found = calls(&source).unwrap();
    let rows: Vec<_> = found
        .iter()
        .map(|call| (call.id.as_str(), call.store, call.current))
        .collect();
    assert_eq!(
        rows,
        [
            ("tick", "time_triggers", true),
            ("prior", "time_triggers", false)
        ]
    );
    for call in found {
        assert_eq!(call.invocation, run);
        assert!(call.expected.is_none(), "a call inside a batch");
    }
}

/// Before 26 December 2026 each of these refused every later cut. Now only a trigger of genesis
/// still does.
#[test]
fn a_program_an_instruction_or_an_argument_keeps_its_trigger_back_with_its_owner() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (addresses, raw) = fixture();
    let log = Log::new(Level::INFO, "ran".to_owned());
    let unknown = format!(
        r#"{{"Instructions":[{}]}}"#,
        stored("iroha.a_later_name", &log)
    );
    let program = HashOf::<IvmBytecode>::from_untyped_unchecked(Hash::new(b"a program"));
    let argument = arguments(vec![pointer(PointerType::AccountId, b"any")]);
    let batch = vec![ExecutableBatchItem::ContractCall(invocation(Some(
        argument,
    )))];
    let cases = [
        (unknown, 881),
        (text(&ExecutableRef::Ivm(program)), 884),
        (text(&ExecutableRef::Batch(batch.into())), 885),
        (r#"{"Other":[]}"#.to_owned(), 887),
        (r#"{"Batch":[{"Other":[]}]}"#.to_owned(), 887),
    ];
    for (executable, code) in cases {
        let source = raw.replace(r#"{"Instructions":[]}"#, &executable);
        let action = ACTION.replace(r#"{"Instructions":[]}"#, &executable);
        assert_eq!(
            converted(&source, &addresses).unwrap(),
            (
                json::to_json(&Set::default()).unwrap(),
                vec![
                    kept(code, "time_triggers/tick", false, &action),
                    kept(code, "time_triggers/prior", true, &action),
                ]
            ),
            "{executable}"
        );
        assert_eq!(
            convert(&registered(&source, "1"), &addresses),
            Err(refused(code, "time_triggers", "tick")),
            "{executable}"
        );
    }
}
