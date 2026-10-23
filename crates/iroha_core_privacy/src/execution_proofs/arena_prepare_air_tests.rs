//! Canonical full-boundary comparisons and rejection tests for the CPU-only slice.

use super::*;

fn claim(before: [i64; P], bytes: [u8; 8], map: &Map) -> PlayerClaim {
    let (row, values) = decode(bytes).unwrap();
    let decoded = row.evaluate(&values).try_into().unwrap();
    let (row, values) = scalar(before, decoded).unwrap();
    let scalar: [i64; P] = row.evaluate(&values).try_into().unwrap();
    let trig = std::array::from_fn(|i| {
        let (row, value) = trig(decoded[3], [1, 0, 2, 1][i]).unwrap();
        row.evaluate(&[value])[0]
    });
    let (row, values) = movement(scalar, decoded, trig).unwrap();
    let delta: [i64; 2] = row.evaluate(&values).try_into().unwrap();
    let mut blocked = [vec![], vec![]];
    let mut after_x = before[X];
    for axis in 0..2 {
        let from = [
            if axis == 0 { before[X] } else { after_x },
            before[Y],
            before[Z] + 850,
        ];
        let mut to = from;
        let bounds = [map.bounds[axis], map.bounds[axis + 2]];
        to[axis] = (before[X + axis] + delta[axis]).clamp(bounds[0] + 350, bounds[1] - 350);
        blocked[axis] = map
            .walls
            .iter()
            .map(|wall| {
                let (row, value) = wall_hit(from, to, *wall).unwrap();
                row.evaluate(&[value])[0]
            })
            .collect();
        if axis == 0 {
            let (row, value) =
                axis_choice(before[X], before[X] + delta[0], bounds, &blocked[0]).unwrap();
            after_x = row.evaluate(&[value])[0];
        }
    }
    PlayerClaim {
        decoded,
        scalar,
        trig,
        delta,
        blocked,
        after_x,
    }
}

pub(super) fn cases() -> Vec<(String, Request, Statement)> {
    cases_from_text(
        include_str!("../../tests/fixtures/arena_prepare_reference.txt"),
        true,
    )
}

pub(super) fn cases_from_text(
    text: &str,
    derive_claims: bool,
) -> Vec<(String, Request, Statement)> {
    let maps = compiled_maps();
    text.lines()
        .map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next().unwrap().to_owned();
            let mut words = words.map(|s| s.parse::<i64>().unwrap());
            let controls = std::array::from_fn(|_| {
                std::array::from_fn(|_| {
                    std::array::from_fn(|_| u8::try_from(words.next().unwrap()).unwrap())
                })
            });
            let boundaries: [Boundary; 5] = std::array::from_fn(|_| {
                let globals = std::array::from_fn(|_| words.next().unwrap());
                let players =
                    std::array::from_fn(|_| std::array::from_fn(|_| words.next().unwrap()));
                let accounts = std::array::from_fn(|_| {
                    std::array::from_fn(|_| u32::try_from(words.next().unwrap()).unwrap())
                });
                let n = usize::try_from(words.next().unwrap()).unwrap();
                let history = (0..n)
                    .map(|_| std::array::from_fn(|_| u32::try_from(words.next().unwrap()).unwrap()))
                    .collect();
                Boundary {
                    globals,
                    players,
                    accounts,
                    history,
                }
            });
            assert!(words.next().is_none(), "extra fixture fields {name}");
            let map = boundaries[0].globals[1] as usize;
            let identity = Identity {
                network: b"cpu-fixture-not-admitted".to_vec(),
                session: [0x42; 32],
                epoch: (9_u64 << 32) + 17,
                start_tick: boundaries[0].globals[TICK] as u32,
                roster: [[0x31; 32], [0x72; 32]],
                map: map as u8,
                map_digest: maps[map].digest,
            };
            let claims = std::array::from_fn(|tick| {
                std::array::from_fn(|slot| {
                    if derive_claims {
                        claim(
                            boundaries[2 * tick].players[slot],
                            controls[tick][slot],
                            &maps[map],
                        )
                    } else {
                        PlayerClaim {
                            decoded: [0; 5],
                            trig: [0; 4],
                            scalar: [0; P],
                            delta: [0; 2],
                            blocked: [vec![], vec![]],
                            after_x: 0,
                        }
                    }
                })
            });
            let request = Request {
                incoming: boundaries[0].clone(),
                identity: identity.clone(),
                controls,
            };
            (
                name,
                request,
                Statement {
                    identity,
                    controls,
                    boundaries,
                    claims,
                },
            )
        })
        .collect()
}

fn accepted(request: &Request, statement: &Statement) -> bool {
    relation(request, statement).is_ok_and(|rows| rows.iter().all(Row::satisfied))
}
fn baseline() -> (Request, Statement) {
    let (_, request, statement) = cases().remove(0);
    assert!(accepted(&request, &statement));
    (request, statement)
}

#[test]
fn complete_canonical_tick_boundaries_match() {
    let cases = cases();
    assert_eq!(cases.len(), 142);
    let mut maximum = [0; 3];
    for (name, request, statement) in cases
        .into_iter()
        .filter(|(name, _, _)| !name.starts_with("reject-"))
    {
        for tick in 0..2 {
            for slot in 0..2 {
                assert_eq!(
                    statement.boundaries[2 * tick + 1].players[slot][PROTECTION],
                    statement.boundaries[2 * tick + 2].players[slot][PROTECTION],
                    "no-emission gather preserves protection {name}"
                );
            }
        }
        let rows = relation(&request, &statement).unwrap_or_else(|e| panic!("{name}: {e}"));
        maximum[0] = maximum[0].max(rows.len());
        for (i, row) in rows.iter().enumerate() {
            maximum[1] = maximum[1].max(row.air.width());
            maximum[2] = maximum[2].max(row.air.constraint_count());
            assert!(row.satisfied(), "{name}: row {i}, fixed {:?}", row.fixed);
        }
    }
    eprintln!(
        "CPU preparation maximum rows={}, row columns={}, row constraints={}; no native layout/proof qualification",
        maximum[0], maximum[1], maximum[2]
    );
}

#[test]
fn exact_request_identity_and_controls_cannot_be_rebound() {
    let (request, statement) = baseline();
    for field in 0..9 {
        let mut bad = statement.clone();
        match field {
            0 => bad.identity.network[0] ^= 1,
            1 => bad.identity.session[17] ^= 1,
            2 => bad.identity.epoch ^= 1,
            3 => bad.identity.epoch ^= 1_u64 << 40,
            4 => bad.identity.start_tick += 1,
            5 => bad.identity.roster.swap(0, 1),
            6 => bad.identity.roster[1][17] ^= 1,
            7 => bad.identity.map ^= 1,
            8 => bad.identity.map_digest[12] ^= 1,
            _ => unreachable!(),
        }
        assert!(!accepted(&request, &bad), "identity field {field}");
    }
    for tick in 0..2 {
        for slot in 0..2 {
            for byte in 0..8 {
                let mut bad = statement.clone();
                bad.controls[tick][slot][byte] ^= 1;
                assert!(!accepted(&request, &bad), "control {tick}/{slot}/{byte}");
            }
        }
    }
    let mut bad = request.clone();
    bad.identity.map_digest[0] ^= 1;
    let mut rebound = statement.clone();
    rebound.identity = bad.identity.clone();
    assert!(
        !accepted(&bad, &rebound),
        "caller cannot rebind compiled map digest"
    );
}

#[test]
fn every_full_boundary_field_is_constrained() {
    let (request, statement) = baseline();
    let mut n = 0;
    for b in 0..5 {
        for f in 0..G {
            let mut bad = statement.clone();
            bad.boundaries[b].globals[f] ^= 1;
            assert!(!accepted(&request, &bad), "global {b}/{f}");
            n += 1;
        }
        for slot in 0..2 {
            for f in 0..P {
                let mut bad = statement.clone();
                bad.boundaries[b].players[slot][f] ^= 1;
                assert!(!accepted(&request, &bad), "player {b}/{slot}/{f}");
                n += 1;
            }
            for f in 0..9 {
                let mut bad = statement.clone();
                bad.boundaries[b].accounts[slot][f] ^= 1;
                assert!(!accepted(&request, &bad), "account {b}/{slot}/{f}");
                n += 1;
            }
        }
    }
    assert_eq!(n, 465);
}

#[test]
fn existing_ordered_nonlethal_history_cannot_be_lost_or_rewritten() {
    let (request, statement) = baseline();
    assert!(statement.boundaries[0].history.len() >= 4);
    assert_eq!(
        statement.boundaries[3].history.len(),
        2,
        "300-tick entries expire on next prepare"
    );
    for b in 1..5 {
        for record in 0..statement.boundaries[b].history.len() {
            for field in 0..4 {
                let mut bad = statement.clone();
                bad.boundaries[b].history[record][field] ^= 1;
                assert!(!accepted(&request, &bad), "history {b}/{record}/{field}");
            }
        }
        let mut bad = statement.clone();
        bad.boundaries[b].history.remove(0);
        assert!(!accepted(&request, &bad), "omission at {b}");
        let mut bad = statement.clone();
        bad.boundaries[b].history.swap(0, 1);
        assert!(!accepted(&request, &bad), "reordering at {b}");
        let mut bad = statement.clone();
        let extra = bad.boundaries[b].history.last().copied().unwrap();
        bad.boundaries[b].history.push(extra);
        assert!(
            !accepted(&request, &bad),
            "appended damage is outside this slice at {b}"
        );
    }
    // A coherent false carried value cannot be hidden by changing all later boundaries.
    let mut bad = statement.clone();
    for b in 1..5 {
        bad.boundaries[b].history.last_mut().unwrap()[3] += 1;
    }
    assert!(!accepted(&request, &bad));
    let mut bad = statement.clone();
    for b in 1..5 {
        bad.boundaries[b].accounts[0][3] ^= 1;
    }
    assert!(
        !accepted(&request, &bad),
        "full high account limb continuity"
    );
}

#[test]
fn rejected_control_and_world_branches_are_explicit() {
    let (request, statement) = baseline();
    for (byte, value) in [
        (0, 16),
        (0, 64),
        (0, 128),
        (1, 1),
        (2, 128),
        (3, 128),
        (7, 127),
    ] {
        let mut bad = statement.clone();
        let mut req = request.clone();
        bad.controls[0][0][byte] = value;
        req.controls = bad.controls;
        assert!(!accepted(&req, &bad), "unsupported control {byte}={value}");
    }
    for (field, value) in [(0, 1), (7, 1), (8, 1), (10, 1), (19, 1)] {
        let mut bad = statement.clone();
        bad.boundaries[0].globals[field] = value;
        assert!(
            relation(&request, &bad).is_err(),
            "unsupported global {field}"
        );
    }
    for (field, value) in [
        (ALIVE, 0),
        (RESPAWN, 1),
        (PENDING_CLASS, 1),
        (PENDING_WEAPON, 3),
    ] {
        let mut bad = statement.clone();
        bad.boundaries[0].players[0][field] = value;
        assert!(
            relation(&request, &bad).is_err(),
            "unsupported player {field}"
        );
    }
    let mut bad = statement.clone();
    bad.boundaries[0].globals[2] = i64::from(request.identity.start_tick) + 2;
    assert!(relation(&request, &bad).is_err());
}

#[test]
fn intermediate_motion_and_schedule_claims_are_constrained() {
    let (request, statement) = baseline();
    for field in 0..P {
        let mut bad = statement.clone();
        bad.claims[0][0].scalar[field] ^= 1;
        assert!(!accepted(&request, &bad), "scalar {field}");
    }
    for field in 0..4 {
        let mut bad = statement.clone();
        bad.claims[0][0].trig[field] ^= 1;
        assert!(!accepted(&request, &bad), "trig {field}");
    }
    for axis in 0..2 {
        let mut bad = statement.clone();
        bad.claims[0][0].delta[axis] += 1;
        assert!(!accepted(&request, &bad));
        for wall in 0..statement.claims[0][0].blocked[axis].len() {
            let mut bad = statement.clone();
            bad.claims[0][0].blocked[axis][wall] ^= 1;
            assert!(!accepted(&request, &bad), "wall {axis}/{wall}");
        }
        let mut bad = statement.clone();
        bad.claims[0][0].blocked[axis].pop();
        assert!(relation(&request, &bad).is_err());
    }
    let mut bad = statement.clone();
    bad.claims[0][0].after_x += 1;
    assert!(!accepted(&request, &bad));
    let mut bad = statement.clone();
    bad.claims.swap(0, 1);
    assert!(!accepted(&request, &bad), "tick schedule swap");
}

#[test]
fn genuine_canonical_emissions_and_hazard_damage_are_rejected() {
    let cases = cases();
    let mut count = 0;
    for (name, request, statement) in cases
        .iter()
        .filter(|(name, _, _)| name.starts_with("reject-"))
    {
        assert!(
            !accepted(request, statement),
            "unsupported canonical result {name}"
        );
        if name.starts_with("reject-emitted") || name == "reject-new-nonlethal-history" {
            let (row, values) = gather(
                statement.boundaries[1].players[0],
                statement.claims[0][0].decoded,
            )
            .unwrap();
            let values = row.evaluate(&values);
            assert_eq!(values[7], 1, "actual attack emission {name}");
            if name.starts_with("reject-emitted") {
                assert!(statement.boundaries[1].players[0][PROTECTION] > 0);
                assert_eq!(statement.boundaries[2].players[0][PROTECTION], 0);
            }
            assert!(row.satisfied(), "gather equations themselves match");
            if name == "reject-new-nonlethal-history" {
                assert_eq!(
                    statement.boundaries[2].history.len(),
                    statement.boundaries[1].history.len() + 1
                );
                let record = statement.boundaries[2].history.last().unwrap();
                assert_eq!(*record, [request.identity.start_tick, 0, 1, 27]);
                assert_eq!(
                    statement.boundaries[2].players[1][HP],
                    statement.boundaries[1].players[1][HP] - 27
                );
                assert_eq!(statement.boundaries[2].players[1][ALIVE], 1);
            }
        } else {
            assert!(
                statement.boundaries[2].players[0][HP] < statement.boundaries[1].players[0][HP]
            );
            let mut hazard_rows = vec![];
            no_hazard(
                &statement.boundaries[1],
                &compiled_maps()[request.identity.map as usize],
                &mut hazard_rows,
            )
            .unwrap();
            assert!(
                !hazard_rows.iter().all(Row::satisfied),
                "active hazard gate itself rejects {name}"
            );
        }
        count += 1;
    }
    assert_eq!(count, 11);
}

#[test]
fn every_private_arithmetic_column_rejects_a_single_field_mutation() {
    let (request, statement) = baseline();
    let rows = relation(&request, &statement).unwrap();
    // A representative row of each nontrivial graph shape, including exact
    // decoder, scalar timers, trig, division, wall hit and attack preparation.
    let mut shapes = std::collections::BTreeSet::new();
    let mut mutations = 0;
    for row in &rows {
        if row.air.width() < 2 || !shapes.insert((row.air.width(), row.air.constraint_count())) {
            continue;
        }
        let witness = row
            .air
            .witness(&[], &row.fixed)
            .into_iter()
            .map(field)
            .collect::<Vec<_>>();
        let fixed = row.fixed.iter().copied().map(field).collect::<Vec<_>>();
        for column in 0..witness.len() {
            let mut bad = witness.clone();
            bad[column] = bad[column].add(F::ONE);
            assert!(
                row.air
                    .residues(&bad, &bad, &fixed)
                    .iter()
                    .any(|x| *x != F::ZERO),
                "unconstrained column {column} shape {:?}",
                (row.air.width(), row.air.constraint_count())
            );
            mutations += 1;
        }
    }
    assert!(mutations > 1000);
    eprintln!("preparation private column mutation rejections: {mutations}");
}

#[test]
fn actual_canonical_q20_wall_intersections_match_closed_axis_intervals() {
    let maps = compiled_maps();
    let mut count = 0;
    for line in include_str!("../../tests/fixtures/arena_prepare_motion_reference.txt").lines() {
        let v = line
            .split_whitespace()
            .map(|s| s.parse::<i64>().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(v.len(), 9);
        let from = [v[2], v[3], v[4]];
        let to = [v[5], v[6], v[7]];
        assert_eq!(from[2], to[2]);
        assert!(from[0] == to[0] || from[1] == to[1]);
        assert!((from[0] - to[0]).abs() <= 100 && (from[1] - to[1]).abs() <= 100);
        let (mut row, value) =
            wall_hit(from, to, maps[v[0] as usize].walls[v[1] as usize]).unwrap();
        row.output(value, v[8], 0, 1).unwrap();
        assert!(row.satisfied(), "canonical slab {line}");
        count += 1;
    }
    assert_eq!(count, 2400);
}

#[test]
fn whole_statement_carry_rewrite_cannot_change_requested_incoming_state() {
    let (request, statement) = baseline();
    // Field zero is team, not slot. Same-team FFA is legal, but changing
    // every boundary cannot replace the incoming state selected by this request.
    for (kind, field) in [(0, 0), (1, 9), (2, 6)] {
        let mut bad = statement.clone();
        for b in &mut bad.boundaries {
            match kind {
                0 => b.players[1][field] = 0,
                1 => b.globals[field] += 1,
                2 => b.accounts[0][field] ^= 1,
                _ => unreachable!(),
            }
        }
        let map = &compiled_maps()[request.identity.map as usize];
        bad.claims = std::array::from_fn(|tick| {
            std::array::from_fn(|slot| {
                claim(
                    bad.boundaries[2 * tick].players[slot],
                    bad.controls[tick][slot],
                    map,
                )
            })
        });
        assert!(
            !accepted(&request, &bad),
            "coherent incoming rewrite {kind}"
        );
        let mut other_request = request.clone();
        other_request.incoming = bad.boundaries[0].clone();
        assert!(
            accepted(&other_request, &bad),
            "the alternate state is a valid local transition, but not the original requested boundary {kind}"
        );
    }
    let (_, same_request, same) = cases()
        .into_iter()
        .find(|(name, _, _)| name == "same-team-ffa")
        .unwrap();
    for b in &same.boundaries {
        assert_eq!(b.players[0][0], 0);
        assert_eq!(b.players[1][0], 0);
    }
    assert!(
        accepted(&same_request, &same),
        "canonical FFA team equality is legal"
    );
    let mut bad = same.clone();
    bad.identity.roster.swap(0, 1);
    for b in &mut bad.boundaries {
        b.players.swap(0, 1);
        b.accounts.swap(0, 1);
    }
    assert!(
        !accepted(&same_request, &bad),
        "permanent roster order cannot be permuted"
    );
}
