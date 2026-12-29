// Free JSON of an ordinary account and the fixed depth of the snapshot scanner.
//
// The scanner counts the levels of the whole snapshot and refuses more than
// `norito::core::MAX_VALUE_NESTING_DEPTH`. One JSON value may have
// `iroha_primitives::json::MAX_JSON_NESTING_DEPTH` levels of its own, and no instruction names a
// smaller bound for account metadata. These tests measure how the two limits meet.

/// Levels above a value in the metadata of an account, in the present image of the snapshot: the
/// State, `world`, `accounts`, `blocks`, the row and its metadata.
const LEVELS_ABOVE_PRESENT_ACCOUNT_METADATA: usize = 6;
/// The undo image has one level more: its entry holds the block height next to the earlier row.
const LEVELS_ABOVE_EARLIER_ACCOUNT_METADATA: usize = 7;
/// The set of triggers holds one table for each kind of event, which is one level more than the
/// place of an account.
const LEVELS_ABOVE_PRESENT_TRIGGER_METADATA: usize = 7;

fn nested_value_account(state: &State) -> AccountId {
    state
        .world
        .accounts
        .view()
        .iter()
        .next()
        .map(|(account, _)| account.clone())
        .expect("snapshot fixture account")
}

/// Write one metadata value in its own block, as an accepted instruction does.
fn commit_account_metadata(state: &State, key: &str, value: String) {
    let owner = nested_value_account(state);
    let value = Json::from_raw_json(value).expect("a value the ledger JSON type accepts");
    let mut accounts = state.world.accounts.block();
    accounts
        .get_mut(&owner)
        .expect("snapshot fixture account remains registered")
        .insert(key.parse().expect("metadata key"), value);
    accounts.commit();
}

fn assert_refused_for_depth(result: Result<(), TryWriteError>, context: &str) {
    let limit = norito::core::MAX_VALUE_NESTING_DEPTH;
    let expected = format!(
        "JSON nesting depth {} exceeds configured limit {limit}",
        limit + 1
    );
    match result {
        Err(TryWriteError::RestartValidation(TryReadError::SnapshotResourceLimit(reason))) => {
            assert_eq!(reason, expected, "{context}");
        }
        other => panic!("{context}: the writer must refuse the depth, got {other:?}"),
    }
}

#[tokio::test]
async fn one_level_too_many_in_account_metadata_stops_the_real_writer() {
    let border = norito::core::MAX_VALUE_NESTING_DEPTH - LEVELS_ABOVE_PRESENT_ACCOUNT_METADATA;
    assert_eq!(border, 26);
    for arrays in [false, true] {
        let root = tempdir().unwrap();
        let store = root.path().join("snapshot");
        let key = checked_random_snapshot_keypair();
        let state = state_factory();

        commit_account_metadata(&state, "nested", snapshot_nested_value(border, arrays));
        try_write_snapshot(&state, &store, &key, TEST_CHUNK_SIZE)
            .expect("the last admissible level is written");
        assert_canonical_snapshot_generation(&store);
        validate_generated_snapshot_for_restart(&state, &exact_snapshot_payload_bytes(&state))
            .expect("the last admissible level is read after a restart");
        let pointer = std::fs::read(store.join(SNAPSHOT_CURRENT_FILE_NAME)).unwrap();

        // A new State, so that only the present image has the deeper value.
        let state = state_factory();
        commit_account_metadata(&state, "nested", snapshot_nested_value(border + 1, arrays));
        assert_refused_for_depth(
            try_write_snapshot(&state, &store, &key, TEST_CHUNK_SIZE),
            "one level above the border",
        );
        assert_eq!(
            std::fs::read(store.join(SNAPSHOT_CURRENT_FILE_NAME)).unwrap(),
            pointer,
            "the earlier snapshot stays selected and gets older with every block"
        );
        assert!(
            validate_generated_snapshot_for_restart(&state, &exact_snapshot_payload_bytes(&state))
                .is_err(),
            "the reader refuses the same text"
        );

        // An empty directory gets no snapshot at all.
        let empty = root.path().join("empty");
        assert_refused_for_depth(
            try_write_snapshot(&state, &empty, &key, TEST_CHUNK_SIZE),
            "a seat without an earlier snapshot",
        );
        assert!(!empty.join(SNAPSHOT_CURRENT_FILE_NAME).exists());
    }
}

#[tokio::test]
async fn an_earlier_row_has_one_level_less_than_the_present_one() {
    let border = norito::core::MAX_VALUE_NESTING_DEPTH - LEVELS_ABOVE_EARLIER_ACCOUNT_METADATA;
    assert_eq!(border, 25);
    for (levels, written) in [(border, true), (border + 1, false)] {
        let root = tempdir().unwrap();
        let store = root.path().join("snapshot");
        let key = checked_random_snapshot_keypair();
        let state = state_factory();
        commit_account_metadata(&state, "nested", snapshot_nested_value(levels, true));
        try_write_snapshot(&state, &store, &key, TEST_CHUNK_SIZE)
            .expect("the present image has room for both values");

        // Any change of the same account moves its earlier row into the undo image.
        commit_account_metadata(&state, "other", "1".to_owned());
        let result = try_write_snapshot(&state, &store, &key, TEST_CHUNK_SIZE);
        if written {
            result.expect("the last admissible level of the undo image");
        } else {
            assert_refused_for_depth(result, "one level above the border of the undo image");
        }

        // The next block replaces the undo image, so this refusal lasts for one block.
        state.world.accounts.block().commit();
        try_write_snapshot(&state, &store, &key, TEST_CHUNK_SIZE)
            .expect("the present image alone is admissible again");
    }
}

/// The largest value a block can carry is too deep for the metadata of a trigger, and every account
/// may register a trigger of its own.
#[tokio::test]
async fn trigger_metadata_of_the_depth_a_block_carries_stops_the_real_writer() {
    use crate::smartcontracts::isi::triggers::specialized::{
        SpecializedAction, SpecializedTrigger,
    };
    use iroha_data_model::{
        events::execute_trigger::ExecuteTriggerEventFilter,
        prelude::{Executable, InstructionBox, Repeats, TriggerId},
    };

    let border = norito::core::MAX_VALUE_NESTING_DEPTH - LEVELS_ABOVE_PRESENT_TRIGGER_METADATA;
    assert_eq!(border, 25);
    for (levels, written) in [(border, true), (border + 1, false)] {
        let root = tempdir().unwrap();
        let store = root.path().join("snapshot");
        let key = checked_random_snapshot_keypair();
        let state = state_factory();
        let owner = nested_value_account(&state);
        let trigger: TriggerId = "nested_value".parse().unwrap();
        let value = Json::from_raw_json(snapshot_nested_value(levels, true)).unwrap();
        let mut triggers = state.world.triggers.block();
        {
            let mut transaction = triggers.transaction();
            let action = SpecializedAction::new(
                Executable::Instructions(
                    vec![InstructionBox::from(Log::new(
                        Level::INFO,
                        "nested value".to_owned(),
                    ))]
                    .into(),
                ),
                Repeats::Exactly(3),
                owner,
                ExecuteTriggerEventFilter::new(),
            )
            .unwrap();
            assert!(
                transaction
                    .add_by_call_trigger(SpecializedTrigger::new(trigger.clone(), action))
                    .unwrap()
            );
            transaction
                .inspect_by_id_mut(&trigger, |action| {
                    action
                        .metadata_mut()
                        .insert("nested".parse().unwrap(), value.clone())
                })
                .expect("the trigger is registered");
            transaction.apply();
        }
        triggers.commit();
        let result = try_write_snapshot(&state, &store, &key, TEST_CHUNK_SIZE);
        if written {
            result.expect("the last admissible level of trigger metadata");
        } else {
            assert_refused_for_depth(result, "the deepest value a block can carry");
        }
    }
}

#[tokio::test]
async fn the_instruction_for_account_metadata_accepts_every_depth_of_the_json_type() {
    use crate::smartcontracts::Execute as _;
    let limit = iroha_primitives::json::MAX_JSON_NESTING_DEPTH;
    assert_eq!(limit, 33);
    assert!(Json::from_raw_json(snapshot_nested_value(limit + 1, true)).is_err());

    let state = state_factory();
    let owner = nested_value_account(&state);
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 1, 0));
    let mut transaction = block.transaction();
    for levels in [1, 26, 27, limit] {
        let value = Json::from_raw_json(snapshot_nested_value(levels, true)).unwrap();
        iroha_data_model::isi::SetKeyValue::account(
            owner.clone(),
            "nested".parse().unwrap(),
            value,
        )
        .execute(&owner, &mut transaction)
        .unwrap_or_else(|error| panic!("{levels} levels: {error}"));
    }
}

/// The contract argument has its own canonical Norito frame. The typed field consumes
/// one level and the JSON validator charges each level below the document root.
#[test]
fn a_contract_argument_counts_its_json_root_toward_the_canonical_depth_limit() {
    let frame_limit = norito::core::MAX_VALUE_NESTING_DEPTH;
    let json_limit = iroha_primitives::json::MAX_JSON_NESTING_DEPTH;
    assert_eq!(json_limit, frame_limit + 1);
    let mut vm = ivm::IVM::new(1_000_000);
    for levels in 1..=json_limit {
        let value = Json::from_raw_json(snapshot_nested_value(levels, true)).unwrap();
        let payload = norito::encode_canonical(&value).unwrap();
        let mut argument = (ivm::PointerType::Json as u16).to_be_bytes().to_vec();
        argument.push(1);
        argument.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        argument.extend_from_slice(&payload);
        argument.extend_from_slice(Hash::new(&payload).as_ref());
        let pointer = vm.alloc_input_tlv(&argument).unwrap();
        let decoded = crate::smartcontracts::ivm::host::CoreHost::decode_tlv_json(&vm, pointer);
        if levels <= frame_limit {
            assert_eq!(decoded.unwrap(), value, "{levels} levels");
        } else {
            let error = norito::decode_canonical::<Json>(&payload).unwrap_err();
            assert_eq!(
                error.decode_resource_error(),
                Some(norito::core::DecodeResourceError::NestingDepthExceeded {
                    depth: levels,
                    limit: frame_limit,
                    context: "decode budget",
                })
            );
            assert!(matches!(
                decoded,
                Err(ivm::VMError::Trap(ivm::error::VmTrap::DecodeError))
            ));
        }
    }
}

/// A transaction alone has two levels above a metadata value, the same transaction in a block has
/// seven. A value of 27 to 31 levels is therefore admitted alone and makes its block unreadable.
/// TODO: admission must refuse what a block cannot carry; then both ranges end at the same depth.
#[test]
fn a_transaction_alone_admits_more_levels_than_the_block_that_carries_it() {
    use crate::sumeragi::payload;
    use iroha_data_model::{
        isi::{InstructionBox, SetKeyValue},
        transaction::{FeePaymentIntent, SignedTransaction},
    };
    use iroha_version::codec::{DecodeVersioned as _, EncodeVersioned as _};

    let limit = iroha_primitives::json::MAX_JSON_NESTING_DEPTH;
    let key = checked_random_snapshot_keypair();
    let owner = AccountId::new(key.public_key().clone());
    let instructions: [(&str, &dyn Fn(Json) -> InstructionBox); 2] = [
        ("account", &|value| {
            SetKeyValue::account(owner.clone(), "nested".parse().unwrap(), value).into()
        }),
        ("trigger", &|value| {
            SetKeyValue::trigger(
                "nested_value".parse().unwrap(),
                "nested".parse().unwrap(),
                value,
            )
            .into()
        }),
    ];
    for (name, instruction) in instructions {
        let mut alone = Vec::new();
        let mut carried = Vec::new();
        for levels in 1..=limit {
            let value = Json::from_raw_json(snapshot_nested_value(levels, true)).unwrap();
            let transaction = TransactionBuilder::new(
                snapshot_test_network_id(),
                owner.clone(),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([instruction(value)])
            .sign(key.private_key());
            if SignedTransaction::decode_all_versioned(&transaction.encode_versioned()).is_ok() {
                alone.push(levels);
            }
            let mut builder = iroha_data_model::block::builder::BlockBuilder::new(
                BlockHeader::new(nonzero!(2_u64), None, None, 1, 0),
            );
            builder.push_transaction(transaction);
            let block = builder.build(iroha_data_model::block::BlockSignatures::default());
            let wire = payload::encode(&block).expect("the proposer encodes every depth");
            match payload::decode(&wire) {
                Ok(_) => carried.push(levels),
                Err(payload::PayloadError::NotCanonical(_)) => {}
                Err(error) => panic!("{levels} levels: not a verdict about the bytes: {error}"),
            }
        }
        assert_eq!(carried, (1..=26).collect::<Vec<_>>(), "{name}, in a block");
        assert_eq!(alone, (1..=31).collect::<Vec<_>>(), "{name}, alone");
    }
}
