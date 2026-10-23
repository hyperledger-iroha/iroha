//! Source-frozen native experiment and fast adapter/rejection checks.

use super::*;
use std::{fs, path::Path, time::Instant};

const CASE: &str = "map0-class0-motion";

fn fixture() -> (Request, Statement) {
    let (_, request, statement) = super::super::tests::cases()
        .into_iter()
        .find(|(name, _, _)| name == CASE)
        .expect("independently observed complete canonical movement case");
    (request, statement)
}
fn row_accepts(compiled: &Compiled, row: usize, values: &[F]) -> bool {
    let fixed = compiled.fixed[row]
        .iter()
        .copied()
        .map(field)
        .collect::<Vec<_>>();
    let residues = compiled.residues(values, &fixed);
    assert_eq!(residues.len(), compiled.constraint_count());
    residues.into_iter().all(|value| value == F::ZERO)
}
fn accepts(compiled: &Compiled) -> bool {
    (0..TRACE_SIZE).all(|row| row_accepts(compiled, row, &compiled.row(row)))
}

/// Each mutation is independently applied to the unchanged positive input. All
/// are domain-valid native inputs; none may count a builder/parser refusal as
/// a verification rejection. Whole-context changes additionally test transcript
/// binding even when the alternative local relation is itself satisfiable.
fn public_mutations(request: &Request, statement: &Statement) -> Vec<(String, Request, Statement)> {
    let mut out = vec![];
    for index in 0..9 {
        let mut changed = request.clone();
        let name = match index {
            0 => {
                changed.identity.network[0] ^= 1;
                "request-network"
            }
            1 => {
                changed.identity.session[17] ^= 1;
                "request-session"
            }
            2 => {
                changed.identity.epoch ^= 1;
                "request-epoch-low"
            }
            3 => {
                changed.identity.epoch ^= 1_u64 << 40;
                "request-epoch-high"
            }
            4 => {
                changed.identity.start_tick += 1;
                "request-start-tick"
            }
            5 => {
                changed.identity.roster.swap(0, 1);
                "request-roster-order"
            }
            6 => {
                changed.identity.roster[1][17] ^= 1;
                "request-roster-member"
            }
            7 => {
                changed.identity.map_digest[12] ^= 1;
                "request-map-digest"
            }
            8 => {
                changed.controls[1][1][2] ^= 1;
                "request-control"
            }
            _ => unreachable!(),
        };
        out.push((name.into(), changed, statement.clone()));
    }
    for (name, field) in [
        ("request-incoming-position", X),
        ("request-incoming-timer", ATTACK_CD),
    ] {
        let mut changed = request.clone();
        changed.incoming.players[0][field] += 1;
        out.push((name.into(), changed, statement.clone()));
    }
    for index in 0..2 {
        let mut changed = request.clone();
        let name = if index == 0 {
            changed.incoming.accounts[0][1] ^= 1;
            "request-incoming-account-high-limb"
        } else {
            changed.incoming.history[0][3] += 1;
            "request-incoming-history"
        };
        out.push((name.into(), changed, statement.clone()));
    }
    for index in 0..3 {
        let mut changed = statement.clone();
        let name = match index {
            0 => {
                changed.identity.map ^= 1;
                "statement-map-id"
            }
            1 => {
                changed.identity.network[0] ^= 1;
                "statement-network"
            }
            2 => {
                changed.controls[0][0][2] ^= 1;
                "statement-control"
            }
            _ => unreachable!(),
        };
        out.push((name.into(), request.clone(), changed));
    }
    for boundary in 0..5 {
        let mut changed = statement.clone();
        changed.boundaries[boundary].players[0][X] += 1;
        out.push((
            format!("boundary-{boundary}-position"),
            request.clone(),
            changed,
        ));
    }
    for index in 0..4 {
        let mut changed = statement.clone();
        let name = match index {
            0 => {
                changed.boundaries[4].accounts[0][1] ^= 1;
                "output-account-high-limb"
            }
            1 => {
                changed.boundaries[4].history[0][3] += 1;
                "output-existing-history"
            }
            2 => {
                changed.claims[0][0].delta[0] += 1;
                "intermediate-motion"
            }
            3 => {
                changed.claims[0][0].blocked[0][0] ^= 1;
                "intermediate-wall"
            }
            _ => unreachable!(),
        };
        out.push((name.into(), request.clone(), changed));
    }
    let mut changed_request = request.clone();
    changed_request.identity.session[0] ^= 1;
    let mut changed_statement = statement.clone();
    changed_statement.identity = changed_request.identity.clone();
    out.push((
        "valid-alternate-session".into(),
        changed_request,
        changed_statement,
    ));
    let mut changed_request = request.clone();
    let mut changed_statement = statement.clone();
    changed_request.incoming.accounts[0][4] ^= 1;
    for boundary in &mut changed_statement.boundaries {
        boundary.accounts[0][4] ^= 1;
    }
    out.push((
        "valid-alternate-incoming-and-all-boundaries".into(),
        changed_request,
        changed_statement,
    ));
    assert_eq!(out.len(), 27);
    out
}

/// Locate one constrained private cell in each named canonical row. The selected
/// offset is checked against actual graph widths, and a local residue check must
/// prove the selected mutation violates an equation before the native negative.
fn private_targets(adapter: &Adapter) -> Vec<(&'static str, usize, usize)> {
    let arithmetic = (0..adapter.compiled.active_rows)
        .filter(|row| adapter.compiled.logical_widths[adapter.compiled.schedule[*row]] != 0)
        .collect::<Vec<_>>();
    let p = adapter.statement.boundaries[0].players[0];
    let c = &adapter.statement.claims[0][0];
    let widths = [
        decode(adapter.statement.controls[0][0])
            .unwrap()
            .0
            .air
            .width(),
        scalar(p, c.decoded).unwrap().0.air.width(),
        movement(c.scalar, c.decoded, c.trig).unwrap().0.air.width(),
        wall_hit([0; 3], [0; 3], [0; 6]).unwrap().0.air.width(),
    ];
    [("decode", 0), ("scalar", 1), ("movement", 6), ("wall", 7)]
        .into_iter()
        .zip(widths)
        .map(|((name, ordinal), width)| {
            let row = arithmetic[ordinal];
            assert_eq!(
                adapter.compiled.logical_widths[adapter.compiled.schedule[row]], width,
                "{name} canonical row"
            );
            let base = adapter.compiled.row(row);
            let column = (0..base.len())
                .find(|column| {
                    let mut bad = base.clone();
                    bad[*column] = bad[*column].add(F::ONE);
                    !row_accepts(&adapter.compiled, row, &bad)
                })
                .expect("constrained private arithmetic field");
            (name, row, NOTE_COPY_WIDTH_V1 + column)
        })
        .collect()
}

#[test]
fn native_schedule_matches_canonical_boundaries_and_reuses_exact_programs() {
    let (request, statement) = fixture();
    let adapter = Adapter::new(&request, &statement).unwrap();
    assert!(accepts(&adapter.compiled));
    assert_eq!(statement.boundaries[0], request.incoming);
    assert_ne!(
        statement.boundaries[0].players[0][X],
        statement.boundaries[4].players[0][X]
    );
    assert_eq!(statement.boundaries[0].history.len(), 4);
    assert_eq!(statement.boundaries[4].history.len(), 2);
    assert!(adapter.compiled.pad < 32, "no per-wall duplicate circuits");
    assert!(adapter.compiled.active_rows < TRACE_SIZE);
    for (row, fixed) in adapter.compiled.fixed.iter().enumerate() {
        let gates = &fixed[adapter.compiled.operand_width..];
        assert_eq!(gates.iter().sum::<i64>(), 1);
        assert_eq!(gates[adapter.compiled.schedule[row]], 1);
    }
    let columns = adapter.columns();
    let fixed_columns = adapter.profile_fixed_columns_v1().unwrap();
    assert_eq!(columns.len(), adapter.base_width_v1());
    for row in [
        0,
        adapter.compiled.active_rows - 1,
        adapter.compiled.active_rows,
        TRACE_SIZE - 1,
    ] {
        for (column, value) in adapter.compiled.row(row).iter().enumerate() {
            assert_eq!(columns[NOTE_COPY_WIDTH_V1 + column][row], *value);
        }
        for (column, value) in adapter.compiled.fixed[row].iter().enumerate() {
            assert_eq!(fixed_columns[column][row], field(*value));
        }
    }
    let copies = adapter.copy_schedule_v1().unwrap();
    assert_eq!(copies.policies.len(), TRACE_SIZE);
    assert_eq!(
        copies.sigma[TRACE_SIZE - 1][NOTE_COPY_WIDTH_V1 - 1],
        (TRACE_SIZE * NOTE_COPY_WIDTH_V1) as u32
    );
}

#[test]
fn native_layout_respects_existing_security_and_resource_caps() {
    let (request, statement) = fixture();
    let adapter = Adapter::new(&request, &statement).unwrap();
    let bound = adapter.maximum_wire_bytes().unwrap();
    assert!(bound <= MAX_PROOF_BYTES);
    assert!(
        NOTE_COPY_CONSTRAINT_COUNT_V1 + adapter.profile_constraint_count_v1() <= MAX_CONSTRAINTS
    );
    assert!(adapter.base_width_v1() <= MAX_COLUMNS);
    assert!(NOTE_COPY_FIXED_WIDTH_V1 + adapter.profile_fixed_width_v1() <= MAX_COLUMNS);
    println!(
        "preparation native candidate active_rows={} trace_rows={} programs={} base_columns={} profile_constraints={} profile_fixed={} wire_bound={bound}; no proof run",
        adapter.compiled.active_rows,
        TRACE_SIZE,
        adapter.compiled.pad + 1,
        adapter.base_width_v1(),
        adapter.profile_constraint_count_v1(),
        adapter.profile_fixed_width_v1()
    );
}

#[test]
fn complete_public_transcript_changes_for_independent_valid_domain_mutations() {
    let (request, statement) = fixture();
    let adapter = Adapter::new(&request, &statement).unwrap();
    let original = adapter.public_input_digest_v1().unwrap();
    for (name, request, statement) in public_mutations(&request, &statement) {
        let changed = Adapter::new(&request, &statement)
            .unwrap_or_else(|e| panic!("{name}: build refusal {e}"));
        assert_ne!(
            changed.public_input_digest_v1().unwrap(),
            original,
            "{name}"
        );
        if name.starts_with("valid-alternate-") {
            assert!(
                accepts(&changed.compiled),
                "{name}: alternative is locally legal"
            );
        }
    }
    // Every incoming field, including carries that do not affect this movement,
    // is present in the exact public transcript rather than a 14-field projection.
    let original = public_values(&request, &statement).unwrap();
    for boundary in 0..5 {
        for index in 0..G {
            let mut changed = statement.clone();
            changed.boundaries[boundary].globals[index] ^= 1;
            assert_ne!(public_values(&request, &changed).unwrap(), original);
        }
        for slot in 0..2 {
            for index in 0..P {
                let mut changed = statement.clone();
                changed.boundaries[boundary].players[slot][index] ^= 1;
                assert_ne!(public_values(&request, &changed).unwrap(), original);
            }
            for index in 0..9 {
                let mut changed = statement.clone();
                changed.boundaries[boundary].accounts[slot][index] ^= 1;
                assert_ne!(public_values(&request, &changed).unwrap(), original);
            }
        }
    }
}

#[test]
fn altered_private_fields_schedule_and_padding_fail_equations() {
    let (request, statement) = fixture();
    let adapter = Adapter::new(&request, &statement).unwrap();
    let targets = private_targets(&adapter);
    for (name, row, column) in &targets {
        let mut bad = adapter.compiled.row(*row);
        bad[*column - NOTE_COPY_WIDTH_V1] = bad[*column - NOTE_COPY_WIDTH_V1].add(F::ONE);
        assert!(!row_accepts(&adapter.compiled, *row, &bad), "{name}");
    }
    let decode = targets[0].1;
    let scalar = targets[1].1;
    assert!(
        !row_accepts(&adapter.compiled, decode, &adapter.compiled.row(scalar))
            || !row_accepts(&adapter.compiled, scalar, &adapter.compiled.row(decode))
    );
    let mut padding = adapter.compiled.row(adapter.compiled.active_rows);
    padding[0] = F::ONE;
    assert!(!row_accepts(
        &adapter.compiled,
        adapter.compiled.active_rows,
        &padding
    ));
}

#[test]
fn unsupported_shapes_are_builder_refusals_not_native_rejections() {
    let (request, statement) = fixture();
    let mut bad = statement.clone();
    bad.boundaries[0].globals[7] = 1; // a projectile is outside this component
    match verify(&request, &bad, &[]) {
        Err(VerificationError::Build(reason)) => assert!(reason.contains("unsupported")),
        result => panic!("expected domain refusal, not native verification: {result:?}"),
    }
    let mut bad = statement.clone();
    bad.claims[0][0].blocked[0].pop();
    match verify(&request, &bad, &[]) {
        Err(VerificationError::Build(reason)) => assert!(reason.contains("wall schedule")),
        result => panic!("expected wall-schedule refusal: {result:?}"),
    }
}

fn write_native_error(path: &Path, result: std::result::Result<(), VerificationError>) {
    // Write even unexpected successes and builder refusals before asserting.
    fs::write(path, format!("observed_result={result:?}\n")).unwrap();
    let error = match result {
        Err(VerificationError::Native(error)) => error,
        other => panic!("native verification rejection required; got {other:?}"),
    };
    fs::write(
        path,
        format!("classification=native_verification_rejection\nerror={error:?}\n"),
    )
    .unwrap();
}
fn require_prover_constraint(path: &Path, adapter: &Adapter, columns: &[Vec<F>]) {
    let started = Instant::now();
    let result = prove_proof_managed_note_stark_v1(adapter, columns);
    if let Ok(proof) = &result {
        fs::write(path.with_extension("unexpected.proof"), proof).unwrap();
        fs::write(path, "classification=unexpected_native_prover_success\n").unwrap();
    }
    // An actual native prover Constraint is mandatory. Builder refusal, parser
    // refusal, resource/profile error or a mere CPU mismatch cannot satisfy this.
    let error = result
        .as_ref()
        .expect_err("false witness unexpectedly proved");
    fs::write(
        path,
        format!(
            "classification=native_prover_result\nerror={error:?}\nelapsed_seconds={:.6}\n",
            started.elapsed().as_secs_f64()
        ),
    )
    .unwrap();
    assert_eq!(error, &Error::Constraint);
}

#[test]
#[ignore = "explicit source-reviewed native preparation proof experiment; expensive"]
fn actual_native_movement_proof_and_adversarial_cohort() {
    let directory = std::path::PathBuf::from(format!(
        "target/qualification/preparation/native-proofs-{}",
        std::process::id()
    ));
    fs::create_dir_all(directory.parent().unwrap()).unwrap();
    fs::create_dir(&directory).unwrap();
    fs::write(
        directory.join("source.sha256"),
        hex::encode(source_digest()),
    )
    .unwrap();
    let source_manifest = source_files()
        .iter()
        .map(|(name, bytes)| format!("{:x}  {name}\n", Sha256::digest(bytes)))
        .collect::<String>();
    fs::write(directory.join("source-files.sha256"), source_manifest).unwrap();
    let (request, statement) = fixture();
    let public = public_values(&request, &statement).unwrap();
    fs::write(directory.join("public-input.bin"), &public).unwrap();
    let adapter = Adapter::new(&request, &statement).unwrap();
    let bound = adapter.maximum_wire_bytes().unwrap();
    assert!(bound <= MAX_PROOF_BYTES);
    fs::write(directory.join("layout.txt"), format!(
        "case={CASE}\nactive_rows={}\ntrace_rows={TRACE_SIZE}\nprograms={}\nbase_columns={}\nprofile_constraints={}\nprofile_fixed={}\nmaximum_wire_bytes={bound}\npublic_input_sha256={:x}\nscope=unregistered_caller_bound_two_tick_preparation_only\n",
        adapter.compiled.active_rows, adapter.compiled.pad + 1, adapter.base_width_v1(), adapter.profile_constraint_count_v1(),
        adapter.profile_fixed_width_v1(), Sha256::digest(&public))).unwrap();
    let columns = adapter.columns();
    let start = Instant::now();
    let result = prove_proof_managed_note_stark_v1(&adapter, &columns);
    if let Err(error) = &result {
        fs::write(
            directory.join("positive-prover-error.txt"),
            format!("error={error:?}\n"),
        )
        .unwrap();
    }
    let proof = result.unwrap();
    let proving_seconds = start.elapsed().as_secs_f64();
    fs::write(directory.join("movement.proof"), &proof).unwrap();
    let start = Instant::now();
    // Rebuild a distinct verifier adapter from the complete request/statement.
    let verified = verify(&request, &statement, &proof);
    fs::write(
        directory.join("positive-verifier-result.txt"),
        format!("result={verified:?}\n"),
    )
    .unwrap();
    verified.unwrap();
    let verification_seconds = start.elapsed().as_secs_f64();
    let positive = format!(
        "case={CASE}\nproof_bytes={}\nproof_sha256={:x}\nproving_seconds={proving_seconds:.6}\nverification_seconds={verification_seconds:.6}\nseparate_native_verification=passed\n",
        proof.len(),
        Sha256::digest(&proof)
    );
    fs::write(directory.join("movement.txt"), &positive).unwrap();
    println!("{positive}");
    for (name, changed_request, changed_statement) in public_mutations(&request, &statement) {
        write_native_error(
            &directory.join(format!("verify-{name}.txt")),
            verify(&changed_request, &changed_statement, &proof),
        );
    }
    let mut corrupt = proof.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 1;
    write_native_error(
        &directory.join("verify-corrupt.txt"),
        verify(&request, &statement, &corrupt),
    );
    write_native_error(
        &directory.join("verify-truncated.txt"),
        verify(&request, &statement, &proof[..proof.len() - 1]),
    );
    let targets = private_targets(&adapter);
    for (name, row, column) in &targets {
        let mut bad = columns.clone();
        bad[*column][*row] = bad[*column][*row].add(F::ONE);
        require_prover_constraint(
            &directory.join(format!("prover-private-{name}.txt")),
            &adapter,
            &bad,
        );
    }
    let mut swapped = columns.clone();
    for column in &mut swapped {
        column.swap(targets[0].1, targets[1].1);
    }
    require_prover_constraint(
        &directory.join("prover-reordered-decode-scalar.txt"),
        &adapter,
        &swapped,
    );
    let mut padding = columns.clone();
    padding[NOTE_COPY_WIDTH_V1][adapter.compiled.active_rows] = F::ONE;
    require_prover_constraint(
        &directory.join("prover-nonzero-padding.txt"),
        &adapter,
        &padding,
    );
    // Native negatives also generate the private trace for a false in-domain
    // public transition. Thus rejection is not only an old-transcript mismatch.
    for boundary in [1, 4] {
        let mut changed = statement.clone();
        changed.boundaries[boundary].players[0][X] += 1;
        let changed = Adapter::new(&request, &changed).expect("false output remains in domain");
        require_prover_constraint(
            &directory.join(format!("prover-false-boundary-{boundary}.txt")),
            &changed,
            &changed.columns(),
        );
    }
    fs::write(directory.join("result.txt"), "status=passed\npositive_proofs=1\nseparate_verifications=1\npublic_mutation_native_rejections=27\ncorrupt_truncated_native_rejections=2\nactual_prover_constraint_rejections=8\ncore_authority=false\nfull_world=false\nregistry_enabled=false\n").unwrap();
}
