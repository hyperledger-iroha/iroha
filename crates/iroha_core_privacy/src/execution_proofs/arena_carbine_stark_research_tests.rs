//! Source-frozen actual-native carbine experiment; never runs by default.
use super::super::schedule::{
    self,
    tests::{accepts, final_death_public_mutations, fixture, public_mutations},
};
use super::*;
use std::{fs, path::Path, time::Instant};
fn private_targets(adapter: &Adapter) -> Vec<(&'static str, usize, usize)> {
    let c = &adapter.compiled;
    let trace = c.witness();
    let local = (0..c.local_rows)
        .find(|row| c.logical_widths[c.schedule[*row]] > 0)
        .unwrap();
    let column = (29..c.width())
        .find(|col| {
            let mut bad = trace[local].clone();
            bad[*col] = bad[*col].add(F::ONE);
            !schedule::tests::row_accepts(c, local, &bad, &trace[local + 1])
        })
        .unwrap();
    vec![
        ("local", local, NOTE_COPY_WIDTH_V1 + column),
        (
            "ray0-carry",
            c.ray_ranges[0].start + 5,
            NOTE_COPY_WIDTH_V1 + 25,
        ),
        (
            "ray1-carry",
            c.ray_ranges[1].start + 5,
            NOTE_COPY_WIDTH_V1 + 25,
        ),
        (
            "tick1-carry",
            c.ray_ranges[2].start + 5,
            NOTE_COPY_WIDTH_V1 + 25,
        ),
    ]
}
#[test]
fn actual_adapter_caps_transcript_and_fixed_columns() {
    let mut cases = 0;
    let mut max_wire = 0;
    for (name, r, s) in super::super::tests::cases()
        .into_iter()
        .chain(super::super::final_death::tests::cases())
    {
        if name.starts_with("reject-") {
            continue;
        }
        let adapter = Adapter::new(&r, &s).unwrap_or_else(|e| panic!("{name}: {e}"));
        let wire = adapter.maximum_wire_bytes().unwrap();
        assert!(wire <= MAX_PROOF_BYTES, "{name}");
        max_wire = max_wire.max(wire);
        cases += 1;
    }
    assert_eq!(cases, 254);
    let (r, s) = fixture();
    let adapter = Adapter::new(&r, &s).unwrap();
    let bound = adapter.maximum_wire_bytes().unwrap();
    assert!(bound <= MAX_PROOF_BYTES);
    assert!(
        NOTE_COPY_CONSTRAINT_COUNT_V1 + adapter.profile_constraint_count_v1() <= MAX_CONSTRAINTS
    );
    assert!(adapter.base_width_v1() <= MAX_COLUMNS);
    assert!(NOTE_COPY_FIXED_WIDTH_V1 + adapter.profile_fixed_width_v1() <= MAX_COLUMNS);
    assert!(accepts(&adapter.compiled));
    let digest = adapter.public_input_digest_v1().unwrap();
    for (name, r, s) in public_mutations(&r, &s) {
        let changed = Adapter::new(&r, &s).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_ne!(changed.public_input_digest_v1().unwrap(), digest, "{name}");
    }
    let columns = adapter.columns();
    let fixed = adapter.profile_fixed_columns_v1().unwrap();
    // Fixed columns are rebuilt by the verifier from the public relation,
    // independent of the prover's witness columns.
    let independent = Adapter::new(&r, &s).unwrap();
    assert_eq!(fixed, independent.profile_fixed_columns_v1().unwrap());
    assert_eq!(adapter.compiled.schedule, independent.compiled.schedule);
    let trace = adapter.compiled.witness();
    assert_eq!(columns.len(), adapter.base_width_v1());
    for row in [
        0,
        adapter.compiled.local_rows,
        adapter.compiled.active_rows - 1,
        adapter.compiled.active_rows,
        TRACE_SIZE - 1,
    ] {
        for (i, v) in trace[row].iter().enumerate() {
            assert_eq!(columns[NOTE_COPY_WIDTH_V1 + i][row], *v);
        }
        for (i, v) in adapter.compiled.fixed[row].iter().enumerate() {
            assert_eq!(fixed[i][row], field(*v));
        }
    }
    let copies = adapter.copy_schedule_v1().unwrap();
    assert_eq!(copies.policies.len(), TRACE_SIZE);
    assert_eq!(
        copies.sigma[TRACE_SIZE - 1][NOTE_COPY_WIDTH_V1 - 1],
        (TRACE_SIZE * NOTE_COPY_WIDTH_V1) as u32
    );
    println!(
        "carbine native candidate canonical_layouts={cases} max_wire_bound={max_wire} active_rows={} trace_rows={TRACE_SIZE} programs={} base_columns={} profile_constraints={} profile_fixed={} wire_bound={bound}; no proof run",
        adapter.compiled.active_rows,
        adapter.compiled.pad + 1,
        adapter.base_width_v1(),
        adapter.profile_constraint_count_v1(),
        adapter.profile_fixed_width_v1()
    );
}
#[test]
fn unsupported_shapes_refuse_before_native_verification() {
    for (name, r, s) in super::super::tests::cases()
        .into_iter()
        .filter(|c| c.0.starts_with("reject-"))
    {
        let expected = match name.as_str() {
            "reject-lethal" | "reject-melee-lethal" => "unsupported player branch or domain",
            "reject-stance" | "reject-melee-stance" => {
                "carbine requires class-zero Arc carbine and no stance"
            }
            "reject-history-cap" => "history capacity exceeded",
            _ => panic!("unclassified refusal {name}"),
        };
        match verify(&r, &s, &[]) {
            Err(VerificationError::Build(reason)) => assert_eq!(reason, expected, "{name}"),
            other => panic!("{name}: {other:?}"),
        }
    }
    let (r, mut s) = fixture();
    s.transition.claims[0][0].blocked[0].pop();
    match verify(&r, &s, &[]) {
        Err(VerificationError::Build(reason)) => assert!(reason.contains("wall schedule")),
        other => panic!("{other:?}"),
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
#[ignore = "explicit source-reviewed native carbine proof experiment; expensive"]
fn actual_native_carbine_proof_and_adversarial_cohort() {
    run_native_cohort("map0-both", "carbine");
}

#[test]
#[ignore = "explicit source-reviewed native Katana fallback proof experiment; expensive"]
fn actual_native_katana_fallback_proof_and_adversarial_cohort() {
    run_native_cohort("melee-map0-both", "katana");
}

#[test]
#[ignore = "explicit source-reviewed native final-tick death proof experiment; expensive"]
fn actual_native_final_tick_death_proof_and_adversarial_cohort() {
    run_native_cohort("death-map0-mutual-1-2", "final-death");
}

fn run_native_cohort(case: &str, suite: &str) {
    let directory = std::path::PathBuf::from(format!(
        "target/qualification/{suite}/native-proofs-{}",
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
    let (request, statement) = if suite == "final-death" {
        let (_, r, s) = super::super::final_death::tests::cases()
            .into_iter()
            .find(|c| c.0 == case)
            .unwrap();
        (r, s)
    } else {
        super::super::tests::named(case)
    };
    let public = public_values(&request, &statement).unwrap();
    fs::write(directory.join("public-input.bin"), &public).unwrap();
    let adapter = Adapter::new(&request, &statement).unwrap();
    let bound = adapter.maximum_wire_bytes().unwrap();
    assert!(bound <= MAX_PROOF_BYTES);
    fs::write(directory.join("layout.txt"), format!(
        "case={case}\nactive_rows={}\ntrace_rows={TRACE_SIZE}\nprograms={}\nbase_columns={}\nprofile_constraints={}\nprofile_fixed={}\nmaximum_wire_bytes={bound}\npublic_input_sha256={:x}\nscope=unregistered_caller_bound_two_tick_carbine_and_katana_fallback_only\n",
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
    fs::write(directory.join(format!("{suite}.proof")), &proof).unwrap();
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
        "case={case}\nproof_bytes={}\nproof_sha256={:x}\nproving_seconds={proving_seconds:.6}\nverification_seconds={verification_seconds:.6}\nseparate_native_verification=passed\n",
        proof.len(),
        Sha256::digest(&proof)
    );
    fs::write(directory.join(format!("{suite}.txt")), &positive).unwrap();
    println!("{positive}");
    let mut mutations = public_mutations(&request, &statement);
    if suite == "final-death" {
        mutations.extend(final_death_public_mutations(&request, &statement));
    }
    let public_rejection_count = mutations.len();
    for (name, changed_request, changed_statement) in mutations {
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
        &directory.join("prover-reordered-local-ray.txt"),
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
        changed.transition.boundaries[boundary].players[0][X] += 1;
        let changed = Adapter::new(&request, &changed).expect("false output remains in domain");
        require_prover_constraint(
            &directory.join(format!("prover-false-boundary-{boundary}.txt")),
            &changed,
            &changed.columns(),
        );
    }
    let mut prover_rejection_count = 8;
    if suite == "final-death" {
        for stage in 0..2 {
            let mut changed = statement.clone();
            changed.final_death.accounts[stage][0][4] ^= 1;
            let changed =
                Adapter::new(&request, &changed).expect("false death account stays in domain");
            require_prover_constraint(
                &directory.join(format!("prover-false-death-account-{stage}.txt")),
                &changed,
                &changed.columns(),
            );
            prover_rejection_count += 1;
        }
        let mut changed = statement.clone();
        changed.transition.boundaries[4].globals[10] ^= 1;
        let changed = Adapter::new(&request, &changed).expect("false terminal stays in domain");
        require_prover_constraint(
            &directory.join("prover-false-death-terminal.txt"),
            &changed,
            &changed.columns(),
        );
        prover_rejection_count += 1;
    }
    fs::write(directory.join("result.txt"), format!("status=passed\npositive_proofs=1\nseparate_verifications=1\npublic_mutation_native_rejections={public_rejection_count}\ncorrupt_truncated_native_rejections=2\nactual_prover_constraint_rejections={prover_rejection_count}\ncore_authority=false\nfull_world=false\nregistry_enabled=false\n")).unwrap();
}
