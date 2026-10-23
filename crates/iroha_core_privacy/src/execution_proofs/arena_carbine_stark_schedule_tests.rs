//! Actual carbine adapter equations, canonical outputs and transcript binding.
use super::*;

pub(in super::super) fn fixture() -> (Request, CarbineStatement) {
    super::super::tests::named("map0-both")
}
pub(in super::super) fn row_accepts(c: &Compiled, row: usize, current: &[F], next: &[F]) -> bool {
    let fixed = c.fixed[row].iter().copied().map(field).collect::<Vec<_>>();
    let residues = c.residues(current, next, &fixed);
    assert_eq!(residues.len(), c.constraint_count());
    residues.into_iter().all(|v| v == F::ZERO)
}
pub(in super::super) fn accepts(c: &Compiled) -> bool {
    let trace = c.witness();
    (0..c.active_rows + 1)
        .chain(std::iter::once(TRACE_SIZE - 1))
        .all(|row| row_accepts(c, row, &trace[row], &trace[(row + 1) % TRACE_SIZE]))
}
pub(in super::super) fn public_mutations(
    request: &Request,
    statement: &CarbineStatement,
) -> Vec<(String, Request, CarbineStatement)> {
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
                changed.transition.identity.map ^= 1;
                "statement-map-id"
            }
            1 => {
                changed.transition.identity.network[0] ^= 1;
                "statement-network"
            }
            2 => {
                changed.transition.controls[0][0][2] ^= 1;
                "statement-control"
            }
            _ => unreachable!(),
        };
        out.push((name.into(), request.clone(), changed));
    }
    for boundary in 0..5 {
        let mut changed = statement.clone();
        changed.transition.boundaries[boundary].players[0][X] += 1;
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
                changed.transition.boundaries[4].accounts[0][1] ^= 1;
                "output-account-high-limb"
            }
            1 => {
                // Final mutual death removes every outgoing victim record.
                // Mutate the latest still-populated complete boundary instead.
                let boundary = changed
                    .transition
                    .boundaries
                    .iter()
                    .rposition(|b| !b.history.is_empty())
                    .expect("cohort has retained input history");
                changed.transition.boundaries[boundary].history[0][3] += 1;
                "output-existing-history"
            }
            2 => {
                changed.transition.claims[0][0].delta[0] += 1;
                "intermediate-motion"
            }
            3 => {
                changed.transition.claims[0][0].blocked[0][0] ^= 1;
                "intermediate-wall"
            }
            _ => unreachable!(),
        };
        out.push((name.into(), request.clone(), changed));
    }
    let mut changed_request = request.clone();
    changed_request.identity.session[0] ^= 1;
    let mut changed_statement = statement.clone();
    changed_statement.transition.identity = changed_request.identity.clone();
    out.push((
        "valid-alternate-session".into(),
        changed_request,
        changed_statement,
    ));
    let mut changed_request = request.clone();
    let mut changed_statement = statement.clone();
    changed_request.incoming.accounts[0][6] += 4;
    for boundary in &mut changed_statement.transition.boundaries {
        boundary.accounts[0][6] += 4;
    }
    for stage in &mut changed_statement.final_death.accounts {
        stage[0][6] += 4;
    }
    out.push((
        "valid-alternate-incoming-and-all-boundaries".into(),
        changed_request,
        changed_statement,
    ));
    for tick in 0..2 {
        for slot in 0..2 {
            for (field, label) in [(0, "gather-ammo"), (7, "gather-emission")] {
                let mut changed = statement.clone();
                changed.combat[tick].gather[slot][field] ^= 1;
                out.push((format!("{label}-{tick}-{slot}"), request.clone(), changed));
            }
            let mut changed = statement.clone();
            changed.combat[tick].hits[slot].fraction_q20 += 1;
            out.push((
                format!("ray-fraction-{tick}-{slot}"),
                request.clone(),
                changed,
            ));
            let mut changed = statement.clone();
            changed.combat[tick].contacts[slot][1 - slot][HP] ^= 1;
            out.push((
                format!("contact-health-{tick}-{slot}"),
                request.clone(),
                changed,
            ));
            // A zero-to-positive change changes history shape and is a build
            // refusal, not an in-domain native verification negative.
            if statement.combat[tick].dealt[slot] > 0 {
                let mut changed = statement.clone();
                changed.combat[tick].dealt[slot] -= 1;
                out.push((format!("dealt-{tick}-{slot}"), request.clone(), changed));
            }
        }
    }
    assert_eq!(out.len(), 45);
    out
}

#[test]
fn all_canonical_carbine_cases_use_actual_adapter_equations_and_four_rays() {
    let mut supported = 0;
    let mut refused = 0;
    let mut max_rows = 0;
    let mut max_width = 0;
    let mut max_constraints = 0;
    let mut max_fixed = 0;
    for (name, r, s) in super::super::tests::cases()
        .into_iter()
        .chain(super::super::final_death::tests::cases())
    {
        let compiled = Compiled::new(&r, &s);
        if name.starts_with("reject-") {
            assert!(compiled.is_err(), "{name}");
            refused += 1;
            continue;
        }
        let c = compiled.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(accepts(&c), "{name}");
        supported += 1;
        assert_eq!(c.ray_ranges.len(), 4);
        assert_eq!(c.local_rows, c.ray_ranges[0].start);
        assert_eq!(c.active_rows, c.ray_ranges[3].end);
        for range in &c.ray_ranges {
            assert_eq!(c.fixed[range.start][c.operand_width + hit::FIRST], 1);
            assert_eq!(c.fixed[range.end - 1][c.operand_width + hit::FINAL], 1);
            for row in range.clone() {
                assert_eq!(
                    c.fixed[row][c.operand_width + hit::TRANSITION],
                    i64::from(row + 1 < range.end)
                );
            }
        }
        for row in (0..c.local_rows).chain(c.active_rows..TRACE_SIZE) {
            assert_eq!(&c.fixed[row][c.operand_width..c.selectors], &[0, 0, 0]);
        }
        for (row, fixed) in c.fixed.iter().enumerate() {
            assert_eq!(fixed[c.selectors..].iter().sum::<i64>(), 1);
            assert_eq!(fixed[c.selectors + c.schedule[row]], 1);
        }
        max_rows = max_rows.max(c.active_rows);
        max_width = max_width.max(c.width());
        max_constraints = max_constraints.max(c.constraint_count());
        max_fixed = max_fixed.max(c.fixed_width);
    }
    assert_eq!((supported, refused), (254, 12));
    assert!(max_rows < TRACE_SIZE);
    // Include the unchanged managed-note shell, whose actual constants are
    // checked again by the native adapter when the full crate is compiled.
    assert!(max_width + 8 <= 4096);
    assert!(max_constraints + 151 <= 4096);
    assert!(max_fixed + 43 <= 4096);
    println!(
        "carbine actual schedule canonical_cases={supported} refusals={refused} max_active_rows={max_rows} trace_rows={TRACE_SIZE} max_profile_width={max_width} max_profile_constraints={max_constraints} max_profile_fixed={max_fixed}; native wire bound unqualified until actual crate"
    );
}
#[test]
fn carry_lifecycle_schedule_ray_claim_and_padding_mutations_reject() {
    for case in ["map0-both", "melee-map0-both"] {
        carry_lifecycle_schedule_ray_claim_and_padding_mutations_reject_case(case);
    }
}
fn carry_lifecycle_schedule_ray_claim_and_padding_mutations_reject_case(case: &str) {
    let (r, s) = if case == "map0-both" {
        fixture()
    } else {
        super::super::tests::named(case)
    };
    let c = Compiled::new(&r, &s).unwrap();
    let trace = c.witness();
    for range in &c.ray_ranges {
        for row in [range.start, range.start + 5, range.end - 1] {
            for column in 0..hit::CARRY {
                let mut bad = trace[row].clone();
                bad[column] = bad[column].add(F::ONE);
                assert!(
                    !row_accepts(&c, row, &bad, &trace[row + 1]),
                    "carry row{row} column{column}"
                );
            }
        }
        // Adjacent linkage must fail independently of a row's own program.
        let row = range.start + 5;
        let mut next = trace[row + 1].clone();
        next[25] = next[25].add(F::ONE);
        assert!(!row_accepts(&c, row, &trace[row], &next));
        // A different stage's valid witness cannot substitute at this row.
        assert!(!row_accepts(
            &c,
            range.start,
            &trace[range.start + 4],
            &trace[range.start + 1]
        ));
    }
    for row in [0, c.local_rows - 1, c.active_rows, TRACE_SIZE - 1] {
        let mut bad = trace[row].clone();
        bad[0] = F::ONE;
        assert!(!row_accepts(&c, row, &bad, &trace[(row + 1) % TRACE_SIZE]));
    }
    for column in hit::CARRY..c.width() {
        let mut bad = trace[c.active_rows].clone();
        bad[column] = F::ONE;
        assert!(
            !row_accepts(&c, c.active_rows, &bad, &trace[c.active_rows + 1]),
            "padding{column}"
        );
    }
    for tick in 0..2 {
        for slot in 0..2 {
            let mut bad = s.clone();
            bad.combat[tick].hits[slot].fraction_q20 += 1;
            let bad = Compiled::new(&r, &bad).expect("false fraction is in domain");
            assert!(!accepts(&bad));
        }
    }
}
#[test]
fn transcript_binds_every_request_boundary_claim_and_combat_field() {
    for case in ["map0-both", "melee-map0-both"] {
        transcript_binds_every_request_boundary_claim_and_combat_field_case(case);
    }
}
fn transcript_binds_every_request_boundary_claim_and_combat_field_case(case: &str) {
    let (r, s) = if case == "map0-both" {
        fixture()
    } else {
        super::super::tests::named(case)
    };
    let original = public_values(&r, &s).unwrap();
    for (name, r, s) in public_mutations(&r, &s) {
        let c = Compiled::new(&r, &s).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_ne!(public_values(&r, &s).unwrap(), original, "{name}");
        if name.starts_with("valid-alternate-") {
            assert!(accepts(&c), "{name}");
        }
    }
    for index in 0..G {
        let mut b = r.clone();
        b.incoming.globals[index] ^= 1;
        assert_ne!(public_values(&b, &s).unwrap(), original);
    }
    for slot in 0..2 {
        for index in 0..P {
            let mut b = r.clone();
            b.incoming.players[slot][index] ^= 1;
            assert_ne!(public_values(&b, &s).unwrap(), original);
        }
    }
    for entry in 0..r.incoming.history.len() {
        for index in 0..4 {
            let mut b = r.clone();
            b.incoming.history[entry][index] ^= 1;
            assert_ne!(public_values(&b, &s).unwrap(), original);
        }
    }
    for boundary in 0..5 {
        for field in 0..G {
            let mut b = s.clone();
            b.transition.boundaries[boundary].globals[field] ^= 1;
            assert_ne!(public_values(&r, &b).unwrap(), original);
        }
        for slot in 0..2 {
            for field in 0..P {
                let mut b = s.clone();
                b.transition.boundaries[boundary].players[slot][field] ^= 1;
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
            for field in 0..9 {
                let mut b = s.clone();
                b.transition.boundaries[boundary].accounts[slot][field] ^= 1;
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
            for field in 0..9 {
                let mut b = r.clone();
                b.incoming.accounts[slot][field] ^= 1;
                assert_ne!(public_values(&b, &s).unwrap(), original);
            }
        }
        for entry in 0..s.transition.boundaries[boundary].history.len() {
            for field in 0..4 {
                let mut b = s.clone();
                b.transition.boundaries[boundary].history[entry][field] ^= 1;
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
        }
    }
    for tick in 0..2 {
        for slot in 0..2 {
            for byte in 0..8 {
                let mut b = r.clone();
                b.controls[tick][slot][byte] ^= 1;
                assert_ne!(public_values(&b, &s).unwrap(), original);
                let mut b = s.clone();
                b.transition.controls[tick][slot][byte] ^= 1;
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
            for field in 0..9 {
                let mut b = s.clone();
                b.combat[tick].gather[slot][field] ^= 1;
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
            for player in 0..2 {
                for field in 0..P {
                    let mut b = s.clone();
                    b.combat[tick].contacts[slot][player][field] ^= 1;
                    assert_ne!(public_values(&r, &b).unwrap(), original);
                }
            }
            for field in 0..3 {
                let mut b = s.clone();
                let hit = &mut b.combat[tick].hits[slot];
                match field {
                    0 => hit.kind ^= 1,
                    1 => hit.identity ^= 1,
                    _ => hit.fraction_q20 ^= 1,
                };
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
            let mut b = s.clone();
            b.combat[tick].dealt[slot] ^= 1;
            assert_ne!(public_values(&r, &b).unwrap(), original);
            let original_claim = &s.transition.claims[tick][slot];
            for field in 0..original_claim.decoded.len() {
                let mut b = s.clone();
                b.transition.claims[tick][slot].decoded[field] ^= 1;
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
            for field in 0..original_claim.trig.len() {
                let mut b = s.clone();
                b.transition.claims[tick][slot].trig[field] ^= 1;
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
            for field in 0..original_claim.scalar.len() {
                let mut b = s.clone();
                b.transition.claims[tick][slot].scalar[field] ^= 1;
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
            for field in 0..original_claim.delta.len() {
                let mut b = s.clone();
                b.transition.claims[tick][slot].delta[field] ^= 1;
                assert_ne!(public_values(&r, &b).unwrap(), original);
            }
            for axis in 0..2 {
                for wall in 0..original_claim.blocked[axis].len() {
                    let mut b = s.clone();
                    b.transition.claims[tick][slot].blocked[axis][wall] ^= 1;
                    assert_ne!(public_values(&r, &b).unwrap(), original);
                }
            }
            let mut b = s.clone();
            b.transition.claims[tick][slot].after_x ^= 1;
            assert_ne!(public_values(&r, &b).unwrap(), original);
        }
    }
}

#[test]
fn fixed_selector_folding_matches_unfurled_actual_programs_under_mutations() {
    for case in ["map0-both", "melee-map0-both"] {
        fixed_selector_folding_matches_unfurled_actual_programs_under_mutations_case(case);
    }
}
fn fixed_selector_folding_matches_unfurled_actual_programs_under_mutations_case(case: &str) {
    let (r, s) = if case == "map0-both" {
        fixture()
    } else {
        super::super::tests::named(case)
    };
    let c = Compiled::new(&r, &s).unwrap();
    let trace = c.witness();
    let mut seen = vec![false; c.pad + 1];
    let mut comparisons = 0;
    for (row, stage) in c.schedule.iter().copied().enumerate() {
        if seen[stage] {
            continue;
        }
        seen[stage] = true;
        let fixed = c.fixed[row].iter().copied().map(field).collect::<Vec<_>>();
        let gates = &fixed[c.selectors..];
        assert_eq!(gates.iter().filter(|g| **g == F::ONE).count(), 1);
        assert!(gates.iter().all(|g| *g == F::ZERO || *g == F::ONE));
        let compare = |bank: &[F]| {
            let unfurled = c.packed.residues(bank, &fixed, gates);
            let folded = c.packed.fixed_selector_residues(bank, &fixed, gates);
            assert_eq!(
                unfurled.iter().all(|v| *v == F::ZERO),
                folded.iter().all(|v| *v == F::ZERO),
                "row {row} stage {stage}"
            );
        };
        let bank = &trace[row][hit::CARRY..];
        compare(bank);
        // Sample across normal, boolean and radix banks on every scheduled
        // program, including padding; the generic packed test checks every
        // column and exact selected equation, not only the acceptance result.
        for column in (0..c.packed.width())
            .step_by(31)
            .chain(std::iter::once(c.packed.width() - 1))
        {
            let mut bad = bank.to_vec();
            bad[column] = bad[column].add(F::ONE);
            compare(&bad);
            bad[(column + 17) % bank.len()] = bad[(column + 17) % bank.len()].sub(field(23));
            compare(&bad);
            comparisons += 2;
        }
        compare(&vec![field(7); bank.len()]);
        comparisons += 2;
    }
    assert!(seen[c.pad]);
    println!(
        "carbine/Katana {case} folded/unfurled actual-program mutation comparisons={comparisons}"
    );
}

#[test]
fn fixed_selector_residues_keep_degree_four_off_trace() {
    for case in ["map0-both", "melee-map0-both"] {
        fixed_selector_residues_keep_degree_four_off_trace_case(case);
    }
}
fn fixed_selector_residues_keep_degree_four_off_trace_case(case: &str) {
    let (r, s) = if case == "map0-both" {
        fixture()
    } else {
        super::super::tests::named(case)
    };
    let c = Compiled::new(&r, &s).unwrap();
    let trace = c.witness();
    assert!(c.logical_widths.iter().any(|w| *w > 0));
    let row = c.ray_ranges[0].start + 5;
    let mut values = (0..6)
        .map(|t| {
            let at = |slice: &[F], offset: i64| {
                slice
                    .iter()
                    .enumerate()
                    .map(|(i, v)| v.add(field(t * (i as i64 + offset))))
                    .collect::<Vec<_>>()
            };
            let current = at(&trace[row], 1);
            let next = at(&trace[row + 1], 3);
            let fixed = at(
                &c.fixed[row].iter().copied().map(field).collect::<Vec<_>>(),
                7,
            );
            c.residues(&current, &next, &fixed)
        })
        .collect::<Vec<_>>();
    for _ in 0..5 {
        values = values
            .windows(2)
            .map(|pair| {
                pair[1]
                    .iter()
                    .zip(&pair[0])
                    .map(|(b, a)| b.sub(*a))
                    .collect()
            })
            .collect();
    }
    assert!(
        values[0].iter().all(|v| *v == F::ZERO),
        "fifth differences must vanish for every actual adapter constraint"
    );
}

pub(in super::super) fn final_death_public_mutations(
    request: &Request,
    statement: &CarbineStatement,
) -> Vec<(String, Request, CarbineStatement)> {
    let mut out = Vec::new();
    for victim in 0..2 {
        let mut changed = statement.clone();
        changed.final_death.killer[victim] ^= 1;
        out.push((format!("death-killer-{victim}"), request.clone(), changed));
        for slot in 0..2 {
            for field in 0..9 {
                let mut changed = statement.clone();
                changed.final_death.accounts[victim][slot][field] ^= 1;
                out.push((
                    format!("death-account-{victim}-{slot}-{field}"),
                    request.clone(),
                    changed,
                ));
            }
        }
        for limb in 0..2 {
            let mut changed = statement.clone();
            changed.final_death.awards[victim][limb] ^= 1;
            out.push((
                format!("death-award-{victim}-{limb}"),
                request.clone(),
                changed,
            ));
        }
    }
    for field in [10, 19, 20] {
        let mut changed = statement.clone();
        changed.transition.boundaries[4].globals[field] ^= 1;
        out.push((
            format!("death-terminal-global-{field}"),
            request.clone(),
            changed,
        ));
    }
    assert_eq!(out.len(), 45);
    out
}

#[test]
fn final_death_transcript_and_in_domain_native_negative_candidates_are_bound() {
    let (_, request, statement) = super::super::final_death::tests::cases()
        .into_iter()
        .find(|c| c.0 == "death-map0-mutual-1-2")
        .unwrap();
    let original = public_values(&request, &statement).unwrap();
    assert!(accepts(&Compiled::new(&request, &statement).unwrap()));
    for (name, r, s) in final_death_public_mutations(&request, &statement) {
        assert_ne!(public_values(&r, &s).unwrap(), original, "{name}");
        let compiled = Compiled::new(&r, &s).unwrap_or_else(|e| panic!("in-domain {name}: {e}"));
        assert!(
            !accepts(&compiled),
            "actual fixed schedule must reject {name}"
        );
    }
    for victim in 0..2 {
        let mut changed = statement.clone();
        changed.final_death.lethal[victim] ^= 1;
        assert_ne!(public_values(&request, &changed).unwrap(), original);
        assert!(super::super::tests::rows_reject(&request, &changed));
    }
    for (name, r, s) in public_mutations(&request, &statement) {
        assert_ne!(public_values(&r, &s).unwrap(), original);
        let c = Compiled::new(&r, &s).unwrap_or_else(|e| panic!("existing cohort {name}: {e}"));
        if name.starts_with("valid-alternate-") {
            assert!(accepts(&c), "{name}");
        }
    }
}
