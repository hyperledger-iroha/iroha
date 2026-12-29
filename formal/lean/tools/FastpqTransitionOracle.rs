//! Replay the funded, sorted transition sequence and the complete source statement.
//! Usage: FastpqTransitionOracle FRAME DIGEST_FILE INPUT_FILE CONTEXT_FILE PUBLIC_FILE
//! [--decimal|--retire]. The first two output files match FastpqJournalOracle.
//! PUBLIC_FILE records data space bytes, slot, old and new touched roots, permission
//! root and transaction set hash. Standard output contains bare and canonical bytes
//! of each public object, the ordering hash, intermediate roots and statement digest.

use std::{env, fmt::Write as _, fs, path::Path};

use fastpq_prover::Error;
use fastpq_prover::gadgets::public_transfer_statement::{
    TransferSmtBuildLimits, encode_quantity_units_v1,
    execution_effect::{
        ExecutionEffectExpectations, ExecutionEffectLimits, materialization_allocation_bytes,
        materialize_source_execution_effect_statement, preparation_allocation_bytes,
        prepare_source_execution_effect_statement,
    },
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::Hash;
use iroha_data_model::fastpq::{
    FastpqExecutionEffectKindV1 as Kind, FastpqExecutionEffectStatementV1 as Statement,
    FastpqExecutionEffectsV1 as Tape, FastpqOperationKind as Operation,
    FastpqOrdinarySourceStatementLeafV1 as Leaf, FastpqPublicInputs,
    execution_effect_statement_digest_v1,
};

#[path = "FastpqJournalOracle.rs"]
#[expect(
    dead_code,
    reason = "only the shared fixture and wire helpers are needed"
)]
mod journal;
use journal::{fixtures, fixtures::hex, wire};

/// Pin only the layout observed in the 64-bit development build.
#[cfg(target_pointer_width = "64")]
fn check_layout() {
    use iroha_allocation::AllocationCharge;
    use iroha_data_model::fastpq::FastpqStateTransition as Row;
    use std::mem::{align_of, offset_of, size_of};

    assert_eq!((size_of::<Row>(), align_of::<Row>()), (152, 8));
    assert_eq!((size_of::<Operation>(), align_of::<Operation>()), (80, 8));
    assert_eq!(
        (
            size_of::<AllocationCharge>(),
            align_of::<AllocationCharge>()
        ),
        (24, 8)
    );
    assert_eq!(offset_of!(Row, operation), 0);
    assert_eq!(offset_of!(Row, key), 80);
    assert_eq!(offset_of!(Row, pre_value), 104);
    assert_eq!(offset_of!(Row, post_value), 128);
}

fn check_byte_refusal(error: Error, size: usize, limit: usize) {
    assert!(matches!(error, Error::VerifierLimitExceeded {
        limit: "max_execution_effect_bytes", actual, max
    } if actual == size && max == limit));
}

fn check_credit_refusal(error: Error, demand: usize) {
    assert!(matches!(error, Error::AllocationReservation(reason)
        if reason.requested_bytes == demand && reason.remaining_bytes == demand - 1));
}

/// Rebuild a touched root from the public leaf and the private sibling path.
fn fold(leaf: [u32; 8], path: u32, siblings: &[[u8; 32]]) -> [u8; 32] {
    assert_eq!(siblings.len(), 32);
    let mut current: [u8; 32] = leaf
        .map(u32::to_le_bytes)
        .as_flattened()
        .try_into()
        .unwrap();
    for (level, sibling) in siblings.iter().enumerate() {
        let (left, right) = if path >> level & 1 == 0 {
            (&current, sibling)
        } else {
            (sibling, &current)
        };
        current = Hash::new([b"fastpq:v1:smt:node|".as_slice(), left, right].concat()).into();
    }
    current
}

/// A short reservation fails before producing the statement. The reverse path
/// checks its offered frame size before partitioning preparation credits.
fn check_refusals(
    owned: &Statement,
    leaf: &Leaf,
    expected: ExecutionEffectExpectations,
    exact: ExecutionEffectLimits,
    trees: TransferSmtBuildLimits,
) {
    let tape = &owned.effects;
    let size = exact.max_public_bytes;
    let low = ExecutionEffectLimits {
        max_public_bytes: size - 1,
        ..exact
    };
    let ordering = norito::canonical_frame_len(&owned.transitions).unwrap();
    assert!(ordering < size);
    let demand = materialization_allocation_bytes(tape, exact, trees).unwrap();
    // The producer checks the ordering frame before its enclosing statement.
    for (bytes, cap) in [
        (demand - 1, ordering - 1),
        (demand, ordering - 1),
        (demand, ordering),
        (demand, size - 1),
        (demand, size),
    ] {
        let pool = AllocationBudget::new(bytes);
        let mut credit = pool.try_reserve_bytes(bytes).unwrap();
        let result = materialize_source_execution_effect_statement(
            tape,
            leaf,
            ExecutionEffectLimits {
                max_public_bytes: cap,
                ..exact
            },
            trees,
            &pool,
            &mut credit,
        );
        if bytes < demand {
            check_credit_refusal(result.unwrap_err(), demand);
            assert_eq!(credit.remaining_bytes(), bytes);
        } else {
            if cap < size {
                let expected_size = if cap < ordering { ordering } else { size };
                check_byte_refusal(result.unwrap_err(), expected_size, cap);
            } else {
                let built = result.unwrap();
                assert_eq!(
                    built.statement().digest(cap).unwrap(),
                    expected.statement_digest
                );
            }
            assert_eq!(credit.remaining_bytes(), 0);
        }
        drop(credit);
        assert_eq!(pool.reserved_bytes(), 0);
    }
    let demand = preparation_allocation_bytes(tape, exact).unwrap();
    let pool = AllocationBudget::new(demand - 1);
    let mut credit = pool.try_reserve_bytes(demand - 1).unwrap();
    // Each public preflight must stop at the first over-cap prefix, even
    // when a later allocation partition would also fail.
    let mut source_prefix = norito::canonical_frame_len(&tape.context).unwrap();
    for effect in &tape.effects {
        source_prefix += norito::canonical_frame_len(effect).unwrap();
        let cap = ExecutionEffectLimits {
            max_public_bytes: source_prefix - 1,
            ..exact
        };
        let err = preparation_allocation_bytes(tape, cap).unwrap_err();
        check_byte_refusal(err, source_prefix, cap.max_public_bytes);
    }
    let mut row_prefix = 0;
    for row in &owned.transitions {
        for bytes in [&row.key, &row.pre_value, &row.post_value] {
            row_prefix += bytes.len();
            let cap = ExecutionEffectLimits {
                max_public_bytes: row_prefix - 1,
                ..exact
            };
            let err = prepare_source_execution_effect_statement(
                owned,
                leaf,
                expected,
                cap,
                &pool,
                &mut credit,
            )
            .unwrap_err();
            check_byte_refusal(err, row_prefix, cap.max_public_bytes);
            assert_eq!(credit.remaining_bytes(), demand - 1);
        }
    }
    for limit in [low, exact] {
        let err = prepare_source_execution_effect_statement(
            owned,
            leaf,
            expected,
            limit,
            &pool,
            &mut credit,
        )
        .unwrap_err();
        if limit == low {
            check_byte_refusal(err, size, low.max_public_bytes);
        } else {
            check_credit_refusal(err, demand);
        }
        assert_eq!(credit.remaining_bytes(), demand - 1);
    }
    drop(credit);
    assert_eq!(pool.reserved_bytes(), 0);
}

fn public_line(inputs: FastpqPublicInputs) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\n",
        hex(&inputs.dsid),
        inputs.slot,
        hex(&inputs.old_root),
        hex(&inputs.new_root),
        hex(&inputs.perm_root),
        hex(&inputs.tx_set_hash)
    )
}

fn replay(tape: &Tape, leaf: &Leaf) -> (FastpqPublicInputs, String) {
    let limits = ExecutionEffectLimits::default();
    let trees = TransferSmtBuildLimits::for_update_limit(2 * tape.effects.len()).unwrap();
    let demand = materialization_allocation_bytes(tape, limits, trees).unwrap();
    let budget = AllocationBudget::new(demand);
    let mut credit = budget.try_reserve_bytes(demand).unwrap();
    assert_eq!((leaf.statement_index, leaf.entry_index), (0, 0));
    let built = materialize_source_execution_effect_statement(
        tape,
        leaf,
        limits,
        trees,
        &budget,
        &mut credit,
    )
    .unwrap();
    let view = built.statement();
    assert!(std::ptr::eq(view.effects(), tape));
    let inputs = view.public_inputs();
    let mut dsid = [0; 16];
    dsid[..8].copy_from_slice(&leaf.dataspace_id.as_u64().to_le_bytes());
    assert_eq!(inputs.dsid, dsid);
    assert_eq!(inputs.slot, leaf.slot);
    assert_eq!(inputs.perm_root, leaf.perm_root);
    assert_eq!(inputs.tx_set_hash, leaf.tx_set_hash);
    assert_eq!(
        (inputs.old_root, inputs.new_root),
        built.witnesses().roots()
    );

    // The public view hides transition backing. Recover its exact fields through
    // the public owned DTO and require both encodings to agree byte for byte.
    let statement = wire(&view);
    let owned: Statement = norito::decode_canonical_with_limits(
        &statement.1,
        norito::DecodeLimits::new(8_192, 1_048_576, 65_536, 16_777_216, 64),
    )
    .unwrap();
    assert_eq!(wire(&owned), statement);
    assert_eq!(&owned.effects, tape);
    assert_eq!(owned.public_inputs, inputs);
    assert_eq!(owned.ordering_hash, view.ordering_hash());
    let digest = Hash::new(
        [
            b"fastpq:execution-effects:v1:statement|".as_slice(),
            &statement.1,
        ]
        .concat(),
    );
    assert_eq!(digest, view.digest(limits.max_public_bytes).unwrap());
    assert_eq!(
        digest,
        execution_effect_statement_digest_v1(&owned).unwrap()
    );

    let expected = ExecutionEffectExpectations {
        effects_digest: Hash::from_marked_bytes(leaf.effects_digest).unwrap(),
        statement_digest: digest,
        public_inputs: inputs,
    };
    let limits = ExecutionEffectLimits {
        max_public_bytes: statement.1.len(),
        ..limits
    };
    check_refusals(&owned, leaf, expected, limits, trees);
    let demand = preparation_allocation_bytes(tape, limits).unwrap();
    let pool = AllocationBudget::new(demand);
    let mut reserved = pool.try_reserve_bytes(demand).unwrap();
    let checked = prepare_source_execution_effect_statement(
        &owned,
        leaf,
        expected,
        limits,
        &pool,
        &mut reserved,
    )
    .unwrap();
    assert_eq!(reserved.remaining_bytes(), 0);
    assert_eq!(checked.work().public_bytes, statement.1.len());
    assert_eq!(checked.rows().len(), tape.effects.len() * 2);
    assert_eq!(checked.rows().len(), owned.transitions.len());
    let mut chronological: Vec<_> = checked.rows().iter().collect();
    chronological.sort_by_key(|row| (row.effect_ordinal, row.leg));
    let mut current = inputs.old_root;
    assert_eq!(built.witnesses().pairs().len(), tape.effects.len());
    for (i, proof) in built.witnesses().pairs().iter().flatten().enumerate() {
        let row = chronological[i];
        assert_eq!((row.effect_ordinal as usize, row.leg), (i / 2, i % 2));
        let update = row.update;
        assert_eq!(proof.path_bits, update.path.to_le_bytes());
        assert_eq!(proof.root_before, current);
        assert_eq!(fold(update.old_leaf, update.path, &proof.siblings), current);
        current = fold(update.new_leaf, update.path, &proof.siblings);
        assert_eq!(proof.root_after, current);
    }
    assert_eq!(current, inputs.new_root);
    let (body, frame) = wire(&inputs);
    let mut out = format!("public\t{body}\t{}\n", hex(&frame));
    for (index, (row, transition)) in checked.rows().iter().zip(&owned.transitions).enumerate() {
        let op = match &tape.effects[row.effect_ordinal as usize].kind {
            Kind::Transfer(_) => Operation::Transfer,
            Kind::Mint(_) => Operation::Mint,
            Kind::Burn(_) => Operation::Burn,
            Kind::Retire(_) => Operation::MetaSet,
        };
        assert_eq!(transition.operation, op);
        assert_eq!(transition.key, checked.keys()[row.key_index].key);
        assert_eq!(
            transition.pre_value,
            encode_quantity_units_v1(&row.before).unwrap()
        );
        assert_eq!(
            transition.post_value,
            encode_quantity_units_v1(&row.after).unwrap()
        );
        let (body, frame) = wire(transition);
        writeln!(out, "transition\t{index}\t{body}\t{}", hex(&frame)).unwrap();
    }
    // The private TransitionSequence uses the canonical Vec frame identity and
    // sequence encoder. Check that frame against the actual funded ordering hash.
    let (body, frame) = wire(&owned.transitions);
    let ordering =
        Hash::new([b"fastpq:execution-effects:v1:ordering|".as_slice(), &frame].concat());
    assert_eq!(<[u8; 32]>::from(ordering), view.ordering_hash());
    writeln!(
        out,
        "sequence\t{body}\t{}\t{}",
        hex(&frame),
        hex(ordering.as_ref())
    )
    .unwrap();
    out.push_str("intermediate");
    let roots = built.witnesses().intermediate_roots();
    assert_eq!(roots.len(), tape.effects.len() - 1);
    for root in roots {
        write!(out, "\t{}", hex(&root)).unwrap();
    }
    out.push('\n');
    writeln!(
        out,
        "statement\t{}\t{}\t{}",
        statement.0,
        hex(&statement.1),
        hex(digest.as_ref())
    )
    .unwrap();
    drop(checked);
    assert_eq!(pool.reserved_bytes(), 0);
    drop(built);
    assert_eq!(credit.remaining_bytes(), 0);
    assert_eq!(budget.reserved_bytes(), 0);
    (inputs, out)
}

fn main() {
    #[cfg(target_pointer_width = "64")]
    check_layout();
    let args: Vec<_> = env::args_os().skip(1).collect();
    assert!(
        matches!(args.len(), 5 | 6),
        "expected FRAME DIGEST_FILE INPUT_FILE CONTEXT_FILE PUBLIC_FILE [--decimal|--retire]"
    );
    let (tape, leaf) = fixtures::captured(Path::new(&args[0]), Path::new(&args[1]));
    journal::check_direct_transfers(&tape);
    let (tape, leaf) = match args.get(5) {
        Some(mode) => fixtures::synthetic(&tape, leaf, mode.to_str().unwrap()),
        None => (tape, leaf),
    };
    let (inputs, rows) = replay(&tape, &leaf);
    fs::write(&args[2], fixtures::input(&tape)).unwrap();
    fs::write(&args[3], journal::context_line(tape.context)).unwrap();
    fs::write(&args[4], public_line(inputs)).unwrap();
    print!("{rows}");
}
