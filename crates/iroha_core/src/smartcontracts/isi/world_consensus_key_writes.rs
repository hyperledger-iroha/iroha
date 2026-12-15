// Each observation belongs to one boxed instruction in a fresh child transaction.
// Setup, admission failures and the parent block's earlier writes are excluded.
mod consensus_key_writes {
    use std::fmt::Write as _;

    use iroha_data_model::isi::instruction_wire_id;

    use super::*;

    const PINNED: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../specs/runtime_baseline_family_writes.tsv"
    );

    type Writes = BTreeMap<&'static str, usize>;
    type Cases = BTreeMap<(String, &'static str), Writes>;

    fn record(seed: u8, name: &str, activation_height: u64) -> ConsensusKeyRecord {
        let key = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
        ConsensusKeyRecord {
            id: ConsensusKeyId::new(ConsensusKeyRole::Validator, name),
            public_key: key.public_key().clone(),
            pop: Some(iroha_crypto::bls_normal_pop_prove(key.private_key()).unwrap()),
            activation_height,
            expiry_height: None,
            replaces: None,
            status: ConsensusKeyStatus::Pending,
        }
    }

    fn execute(
        tx: &mut StateTransaction<'_, '_>,
        instruction: &InstructionBox,
        case: &'static str,
        cases: &mut Cases,
    ) {
        let wire = instruction_wire_id(instruction).expect("registered key instruction");
        let baseline = &crate::runtime::release_catalog().unwrap().baseline;
        let selected = tx.world.runtime_selection.get();
        let expected = baseline
            .bindings
            .iter()
            .find(|b| b.wire_id == wire)
            .expect("baseline binding");
        assert_eq!(
            selected.bindings.iter().find(|b| b.wire_id == wire),
            Some(expected)
        );
        assert!(
            tx.world.family_writes_for_testing().is_empty(),
            "dirty setup"
        );
        Executor::default()
            .execute_instruction(tx, &ALICE_ID, instruction)
            .expect("selected execution");
        tx.ensure_execution_ready().expect("no pending deferral");
        let writes = tx.world.family_writes_for_testing();
        assert!(!writes.is_empty(), "{wire} {case} made no writes");
        assert!(cases.insert((wire.to_owned(), case), writes).is_none());
    }

    fn rejected(block: &mut StateBlock<'_>, instruction: &InstructionBox) -> ValidationFail {
        let mut tx = block.transaction_for_callback_testing();
        assert!(tx.world.family_writes_for_testing().is_empty());
        let err = Executor::default()
            .execute_instruction(&mut tx, &ALICE_ID, instruction)
            .expect_err("invalid operation");
        tx.ensure_execution_ready().expect("a completed rejection");
        assert!(tx.world.family_writes_for_testing().is_empty());
        err
    }

    fn exercise() -> Cases {
        let state = original_world_state(blank_state());
        let mut block = state.block(original_world_header(&state));
        let mut cases = Cases::new();
        let (height, params) = {
            let mut setup = block.transaction();
            bootstrap_alice_account(&mut setup);
            let height = setup.block_height();
            let params = setup.world.parameters.get().sumeragi.clone();
            setup.apply();
            (height, params)
        };
        let mut first = record(
            71,
            "corpus-primary",
            height + params.key_activation_lead_blocks,
        );
        let register: InstructionBox = consensus_keys::RegisterConsensusKey {
            id: first.id.clone(),
            record: first.clone(),
        }
        .into();
        assert_eq!(
            smart_contract_error_message(rejected(&mut block, &register)),
            "not permitted: CanManageConsensusKeys"
        );
        {
            let mut setup = block.transaction();
            Grant::account_permission(CanManageConsensusKeys, ALICE_ID.clone())
                .execute(&ALICE_ID, &mut setup)
                .unwrap();
            setup.apply();
        }
        let mut invalid = first.clone();
        invalid.pop = None;
        let no_proof = rejected(
            &mut block,
            &consensus_keys::RegisterConsensusKey {
                id: invalid.id.clone(),
                record: invalid,
            }
            .into(),
        );
        assert_eq!(
            smart_contract_error_message(no_proof),
            "BLS proof-of-possession required for consensus key"
        );
        {
            let mut tx = block.transaction_for_callback_testing();
            execute(&mut tx, &register, "fresh", &mut cases);
            check_record(&tx, &first);
            tx.apply();
        }
        assert!(matches!(
            rejected(&mut block, &register),
            ValidationFail::InstructionFailed(InstructionExecutionError::Repetition(_))
        ));
        let mut next = record(72, "corpus-successor", first.activation_height + 1);
        next.replaces = Some(first.id.clone());
        let rotate: InstructionBox = consensus_keys::RotateConsensusKey {
            id: next.id.clone(),
            record: next.clone(),
        }
        .into();
        {
            let mut tx = block.transaction_for_callback_testing();
            execute(&mut tx, &rotate, "fresh", &mut cases);
            first.status = ConsensusKeyStatus::Retiring;
            first.expiry_height = Some(next.activation_height + params.key_overlap_grace_blocks);
            check_record(&tx, &first);
            check_record(&tx, &next);
            tx.apply();
        }
        let disable: InstructionBox = consensus_keys::DisableConsensusKey {
            id: next.id.clone(),
        }
        .into();
        for case in ["indexed", "repeat", "repair_index"] {
            if case == "repair_index" {
                // Exercise the writer's conditional repair on a deliberately incomplete index.
                let mut setup = block.transaction();
                setup
                    .world
                    .consensus_keys_by_pk
                    .remove(next.public_key.to_string());
                setup.apply();
            }
            let mut tx = block.transaction_for_callback_testing();
            execute(&mut tx, &disable, case, &mut cases);
            next.status = ConsensusKeyStatus::Disabled;
            next.expiry_height = Some(height);
            check_record(&tx, &next);
            check_record(&tx, &first);
            tx.apply();
        }
        cases
    }

    fn check_record(tx: &StateTransaction<'_, '_>, expected: &ConsensusKeyRecord) {
        assert_eq!(tx.world.consensus_keys.get(&expected.id), Some(expected));
        let index = tx
            .world
            .consensus_keys_by_pk
            .get(&expected.public_key.to_string())
            .unwrap();
        assert_eq!(index.as_slice(), std::slice::from_ref(&expected.id));
    }

    fn inventory(cases: &Cases) -> String {
        let catalog = crate::runtime::release_catalog().unwrap();
        let baseline = &catalog.baseline;
        let covered: BTreeSet<_> = cases.keys().map(|(wire, _)| wire.as_str()).collect();
        let required: BTreeSet<_> = baseline
            .bindings
            .iter()
            .map(|b| b.wire_id.as_str())
            .filter(|wire| wire.starts_with("consensus::"))
            .collect();
        assert_eq!(covered, required, "exercise every consensus-key binding");
        let mut output = String::from(
            "# Successful boxed instructions in isolated World transactions. Only the cases below are covered.\n\
             # Counts include equal writes. Unmeasured instructions, reads and scans remain unclassified.\n",
        );
        writeln!(
            output,
            "# Baseline wires exercised: {} of {}",
            covered.len(),
            baseline.bindings.len()
        )
        .unwrap();
        output.push_str("# family\twire\tcase\tWorld field\tdistinct keys\n");
        for ((wire, case), writes) in cases {
            for (&field, count) in writes {
                let storage = catalog.world_storage[field];
                assert!(
                    baseline.installed_storage.contains(&storage),
                    "uninstalled {field}"
                );
                writeln!(output, "consensus\t{wire}\t{case}\t{field}\t{count}").unwrap();
            }
        }
        output
    }

    #[test]
    fn consensus_key_writes_match_the_baseline_family_inventory() {
        let cases = exercise();
        assert_eq!(inventory(&cases), std::fs::read_to_string(PINNED).unwrap());
    }

    #[test]
    #[ignore = "print the exercised World writes for independent review"]
    fn print_consensus_key_writes() {
        print!("{}", inventory(&exercise()));
    }
}
