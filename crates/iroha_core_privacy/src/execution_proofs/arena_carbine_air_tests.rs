//! Complete canonical outputs are independent observations; only private and
//! intermediate witness claims below are constructed by the candidate equations.
use super::*;

fn combat_claim(s: &Statement, tick: usize) -> CombatClaim {
    let prepared = &s.boundaries[2 * tick + 1];
    let map = &compiled_maps()[s.identity.map as usize];
    let gather = std::array::from_fn(|slot| {
        let (row, output) =
            super::super::gather(prepared.players[slot], s.claims[tick][slot].decoded).unwrap();
        row.evaluate(&output).try_into().unwrap()
    });
    let hits = std::array::from_fn(|slot| {
        let ray = ray_snapshot(prepared, &gather, map, slot);
        let graph = StagedArenaHitAirV1::compile(2, map.walls.len(), 0, slot).unwrap();
        graph.witness(&ray, graph.minimum_rows()).unwrap().1
    });
    let mut current = prepared.players;
    for slot in 0..2 {
        for (i, field) in GATHER_FIELDS.into_iter().enumerate() {
            current[slot][field] = gather[slot][i];
        }
    }
    let mut contacts = [current; 2];
    let mut dealt = [0; 2];
    for attacker in 0..2 {
        let victim = 1 - attacker;
        let facing = s.claims[tick][victim].trig;
        let (row, out) = contact(
            current,
            attacker,
            gather[attacker][7],
            hits[attacker],
            [facing[0], facing[1]],
        )
        .unwrap();
        let values = row.evaluate(&out);
        for (i, field) in [HP, STA, ABILITY_CD].into_iter().enumerate() {
            current[victim][field] = values[i];
        }
        contacts[attacker] = current;
        dealt[attacker] = values[3];
    }
    CombatClaim {
        gather,
        hits,
        contacts,
        dealt,
    }
}
pub(super) fn cases() -> Vec<(String, Request, CarbineStatement)> {
    include_str!("../../tests/fixtures/arena_carbine_reference.txt")
        .lines()
        .flat_map(|line| {
            super::super::tests::cases_from_text(line, !line.starts_with("reject-lethal"))
        })
        .map(|(name, request, transition)| {
            let combat = if name.starts_with("reject-") {
                // Deliberately nonsensical intermediates: rejected domain must
                // fail before arithmetic witness evaluation is attempted.
                std::array::from_fn(|_| CombatClaim {
                    gather: [[0; 9]; 2],
                    hits: [ArenaHitOutputV1 {
                        kind: 0,
                        identity: 0,
                        fraction_q20: 0,
                    }; 2],
                    contacts: [[[0; P]; 2]; 2],
                    dealt: [0; 2],
                })
            } else {
                std::array::from_fn(|t| combat_claim(&transition, t))
            };
            (name, request, CarbineStatement { transition, combat })
        })
        .collect()
}
pub(super) fn named(name: &str) -> (Request, CarbineStatement) {
    let (_, r, s) = cases().into_iter().find(|c| c.0 == name).unwrap();
    (r, s)
}
fn accepted(r: &Request, s: &CarbineStatement) -> bool {
    relation(r, s).is_ok_and(|r| r.satisfied())
}
fn rows_reject(r: &Request, s: &CarbineStatement) -> bool {
    match relation(r, s) {
        Err(_) => true,
        Ok(r) => !r.rows.iter().all(Row::satisfied),
    }
}

#[test]
fn complete_canonical_two_tick_outputs_on_all_maps() {
    let cases = cases();
    assert_eq!(cases.len(), 52);
    let mut supported = 0;
    let mut max_rows = 0;
    let mut max_ray_rows = 0;
    for (name, r, s) in cases {
        if name.starts_with("reject-") {
            continue;
        }
        let relation = relation(&r, &s).unwrap_or_else(|e| panic!("{name}: {e}"));
        for (i, row) in relation.rows.iter().enumerate() {
            assert!(row.satisfied(), "{name} row{i} fixed{:?}", row.fixed);
        }
        for (i, ray) in relation.rays.iter().enumerate() {
            assert_eq!(
                ray.snapshot.walls.len(),
                compiled_maps()[r.identity.map as usize].walls.len()
            );
            let (trace, _) = ray
                .graph
                .witness(&ray.snapshot, ray.graph.minimum_rows())
                .unwrap();
            assert!(ray.satisfied(&trace), "{name} ray{i}");
            max_ray_rows = max_ray_rows.max(trace.len());
        }
        max_rows = max_rows.max(relation.rows.len());
        supported += 1;
    }
    assert_eq!(supported, 48);
    eprintln!(
        "carbine CPU: {supported} canonical cases; max local rows {max_rows}, max single ray rows {max_ray_rows}; no native layout/proof"
    );
}

#[test]
fn observed_hits_wall_stops_protection_order_and_second_tick_are_real() {
    for m in 0..4 {
        let (_, s) = named(&format!("map{m}-single"));
        assert_eq!(
            s.combat[0].hits[0].kind, 3,
            "map{m} actual unobstructed shot"
        );
        assert_eq!(s.transition.boundaries[2].players[1][HP], 97);
        let (_, s) = named(&format!("map{m}-wall-block"));
        assert_eq!(s.combat[0].hits[0].kind, 1, "map{m} actual opaque wall");
        assert_eq!(s.transition.boundaries[2].players[1][HP], 119);
        let (_, s) = named(&format!("map{m}-protection-order"));
        assert_ne!(s.combat[0].hits[0].kind, 3);
        assert_eq!(s.combat[0].hits[1].kind, 3);
        assert_eq!(
            [
                s.transition.boundaries[2].players[0][HP],
                s.transition.boundaries[2].players[1][HP]
            ],
            [97, 119]
        );
        let (_, s) = named(&format!("map{m}-second-slot-next-tick"));
        assert_eq!(s.transition.boundaries[2].players[1][HP], 97);
        assert_eq!(s.transition.boundaries[4].players[0][HP], 97);
        assert_eq!(
            s.transition.boundaries[4].history.last().unwrap(),
            &[302, 1, 0, 22]
        );
    }
}

#[test]
fn every_gather_and_contact_field_is_linked() {
    let (r, s) = named("map0-both");
    assert!(accepted(&r, &s));
    for tick in 0..2 {
        for slot in 0..2 {
            for i in 0..9 {
                let mut bad = s.clone();
                bad.combat[tick].gather[slot][i] ^= 1;
                assert!(rows_reject(&r, &bad), "gather{tick}/{slot}/{i}");
            }
            for p in 0..2 {
                for field in 0..P {
                    let mut bad = s.clone();
                    bad.combat[tick].contacts[slot][p][field] ^= 1;
                    assert!(rows_reject(&r, &bad), "contact{tick}/{slot}/{p}/{field}");
                }
            }
            let mut bad = s.clone();
            bad.combat[tick].dealt[slot] ^= 1;
            assert!(rows_reject(&r, &bad));
        }
    }
}

#[test]
fn history_appends_cannot_be_omitted_reordered_or_rewritten() {
    let (r, s) = named("map0-both");
    let n = s.transition.boundaries[1].history.len();
    assert_eq!(
        &s.transition.boundaries[2].history[n..],
        &[[301, 0, 1, 22], [301, 1, 0, 22]]
    );
    for field in 0..4 {
        let mut bad = s.clone();
        bad.transition.boundaries[2].history[n][field] ^= 1;
        assert!(rows_reject(&r, &bad));
    }
    let mut bad = s.clone();
    bad.transition.boundaries[2].history.swap(n, n + 1);
    assert!(rows_reject(&r, &bad));
    let mut bad = s.clone();
    bad.transition.boundaries[2].history.pop();
    assert!(rows_reject(&r, &bad));
    let mut bad = s.clone();
    bad.transition.boundaries[2].history.push([301, 0, 1, 22]);
    assert!(rows_reject(&r, &bad));
    // Carry all forged history consistently across the second tick: the first
    // append still has to equal this tick's constrained actual damage.
    let mut bad = s.clone();
    for b in &mut bad.transition.boundaries[2..] {
        for h in &mut b.history {
            if h[0] == 301 && h[3] == 22 {
                h[3] = 21;
            }
        }
    }
    assert!(rows_reject(&r, &bad));
}

#[test]
fn complete_boundary_and_request_binding_survive_composition() {
    let (r, s) = named("map0-second-slot-next-tick");
    for field in [
        HP, STA, ABILITY_CD, ATTACK_CD, AMMO, PROTECTION, X, Y, Z, MARK,
    ] {
        let mut bad = s.clone();
        bad.transition.boundaries[2].players[1][field] ^= 1;
        assert!(rows_reject(&r, &bad), "second input{field}");
    }
    for boundary in [0, 2, 4] {
        for field in 0..9 {
            let mut bad = s.clone();
            bad.transition.boundaries[boundary].accounts[1][field] ^= 1;
            assert!(rows_reject(&r, &bad));
        }
        for field in 0..G {
            let mut bad = s.clone();
            bad.transition.boundaries[boundary].globals[field] ^= 1;
            assert!(rows_reject(&r, &bad));
        }
    }
    for tick in 0..2 {
        for slot in 0..2 {
            for byte in 0..8 {
                let mut bad = s.clone();
                bad.transition.controls[tick][slot][byte] ^= 1;
                assert!(rows_reject(&r, &bad));
            }
        }
    }
    let mut bad = s.clone();
    bad.transition.identity.epoch ^= 1 << 40;
    assert!(rows_reject(&r, &bad));
    let mut bad = s.clone();
    bad.transition.identity.roster.swap(0, 1);
    assert!(rows_reject(&r, &bad));
    let mut bad = s.clone();
    bad.transition.identity.map_digest[7] ^= 1;
    assert!(rows_reject(&r, &bad));
}

#[test]
fn ray_claims_and_actual_private_schedule_are_constrained() {
    let (r, s) = named("map0-single");
    let relation = relation(&r, &s).unwrap();
    let ray = &relation.rays[0];
    let (trace, _) = ray
        .graph
        .witness(&ray.snapshot, ray.graph.minimum_rows())
        .unwrap();
    assert!(ray.satisfied(&trace));
    for i in [0, 5, 6, 20, trace.len() - 2] {
        for column in [0, 7, 25, 27, 28, 29, 36, 54, 56, 57] {
            let mut bad = trace.clone();
            bad[i][column] = bad[i][column].add(F::ONE);
            assert!(!ray.satisfied(&bad), "private ray row{i} column{column}");
        }
    }
    // Packed banks permit unused cells on active rows. Mutate a genuinely
    // used nonzero arithmetic cell, then test mandatory zero padding separately.
    for i in [0, 6, 20] {
        let column = trace[i]
            .iter()
            .enumerate()
            .skip(58)
            .find(|(_, v)| **v != F::ZERO)
            .unwrap()
            .0;
        let mut bad = trace.clone();
        bad[i][column] = bad[i][column].add(F::ONE);
        assert!(
            !ray.satisfied(&bad),
            "used arithmetic row{i} column{column}"
        );
    }
    let mut bad = trace.clone();
    let last = bad.len() - 1;
    bad[last][ray.graph.width() - 1] = F::ONE;
    assert!(!ray.satisfied(&bad));
    let mut bad = trace.clone();
    bad.swap(5, 16);
    assert!(!ray.satisfied(&bad));
    for change in 0..3 {
        let mut bad = s.clone();
        let hit = &mut bad.combat[0].hits[0];
        match change {
            0 => hit.kind = 1,
            1 => hit.identity = 0,
            _ => hit.fraction_q20 += 1,
        }
        assert!(!accepted(&r, &bad), "forged hit{change}");
    }
    let mut bad = s.clone();
    bad.combat[0].hits.swap(0, 1);
    assert!(!accepted(&r, &bad));
}

#[test]
fn private_contact_scratch_and_gather_damage_order_are_constrained() {
    let (_, s) = named("guard-0-100");
    let c = &s.combat[0];
    let mut gathered = s.transition.boundaries[1].players;
    for slot in 0..2 {
        for (i, field) in GATHER_FIELDS.into_iter().enumerate() {
            gathered[slot][field] = c.gather[slot][i];
        }
    }
    let trig = s.transition.claims[0][1].trig;
    let (mut row, output) =
        contact(gathered, 0, c.gather[0][7], c.hits[0], [trig[0], trig[1]]).unwrap();
    for (i, field) in [HP, STA, ABILITY_CD].into_iter().enumerate() {
        row.output(
            output[i],
            c.contacts[0][1][field],
            PLAYER_BOUNDS[field].0,
            PLAYER_BOUNDS[field].1,
        )
        .unwrap();
    }
    row.output(output[3], c.dealt[0], 0, 27).unwrap();
    assert!(row.satisfied());
    let trace = row
        .air
        .witness(&[], &row.fixed)
        .into_iter()
        .map(field)
        .collect::<Vec<_>>();
    let fixed = row.fixed.iter().copied().map(field).collect::<Vec<_>>();
    for col in 0..trace.len() {
        let mut bad = trace.clone();
        bad[col] = bad[col].add(F::ONE);
        assert!(
            row.air
                .residues(&bad, &bad, &fixed)
                .iter()
                .any(|v| *v != F::ZERO),
            "contact scratch{col}"
        );
    }
    let (r, s) = named("map0-both");
    let mut bad = s.clone();
    bad.combat[0].contacts.swap(0, 1);
    assert!(rows_reject(&r, &bad));
    let (r, s) = named("map0-protection-order");
    let mut bad = s.clone();
    // Pretend slot one cleared protection before slot zero's ray was gathered.
    let prepared = &s.transition.boundaries[1];
    let map = &compiled_maps()[0];
    let mut snap = ray_snapshot(prepared, &s.combat[0].gather, map, 0);
    snap.players[1].protection = 0;
    let graph = StagedArenaHitAirV1::compile(2, map.walls.len(), 0, 0).unwrap();
    bad.combat[0].hits[0] = graph.witness(&snap, graph.minimum_rows()).unwrap().1;
    assert!(!accepted(&r, &bad));
}

#[test]
fn unsupported_world_and_control_domains_refuse_explicitly() {
    for (name, r, s) in cases().into_iter().filter(|c| c.0.starts_with("reject-")) {
        let expected = match name.as_str() {
            "reject-lethal" => "unsupported player branch or domain",
            "reject-stance" => "carbine requires class-zero Arc carbine and no stance",
            "reject-melee" => "melee requests are outside carbine composition",
            "reject-history-cap" => "history capacity exceeded",
            _ => panic!("unclassified unsupported case {name}"),
        };
        assert_eq!(
            relation(&r, &s).err(),
            Some(expected),
            "canonical unsupported {name}"
        );
    }
    let (r, s) = named("map0-single");
    for (field, value) in [(7, 1), (8, 1), (10, 1), (2, 302)] {
        let mut r = r.clone();
        let mut s = s.clone();
        r.incoming.globals[field] = value;
        s.transition.boundaries[0].globals[field] = value;
        assert!(relation(&r, &s).is_err(), "global{field}");
    }
    for button in [2, 16, 64] {
        let mut r = r.clone();
        let mut s = s.clone();
        r.controls[0][0][0] = button;
        s.transition.controls[0][0][0] = button;
        assert!(
            relation(&r, &s).is_err() || !accepted(&r, &s),
            "unsupported button{button}"
        );
    }
    for (field, value) in [(WEAPON, 7), (STANCE, 1), (ALIVE, 0), (HP, 0), (RESPAWN, 10)] {
        let mut r = r.clone();
        let mut s = s.clone();
        r.incoming.players[0][field] = value;
        s.transition.boundaries[0].players[0][field] = value;
        assert!(relation(&r, &s).is_err(), "player{field}");
    }
}
