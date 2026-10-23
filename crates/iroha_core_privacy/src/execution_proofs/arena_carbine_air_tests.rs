//! Complete canonical outputs are independent observations; only private and
//! intermediate witness claims below are constructed by the candidate equations.
use super::*;

pub(super) fn combat_claim(s: &Statement, tick: usize) -> CombatClaim {
    let prepared = &s.boundaries[2 * tick + 1];
    let map = &compiled_maps()[s.identity.map as usize];
    let gather = std::array::from_fn(|slot| {
        let (row, output) =
            super::super::gather(prepared.players[slot], s.claims[tick][slot].decoded).unwrap();
        row.evaluate(&output).try_into().unwrap()
    });
    let hits = std::array::from_fn(|slot| {
        let ray = ray_snapshot(prepared, &gather, map, slot).unwrap();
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
            gather[attacker][8],
            hits[attacker],
            [facing[0], facing[1]],
        )
        .unwrap();
        let values = row.evaluate(&out);
        for (i, field) in [HP, STA, ABILITY_CD].into_iter().enumerate() {
            current[victim][field] = values[i];
        }
        current[attacker][ATTACK_CD] = values[4];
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
pub(super) fn death_claim(prepared: &Boundary, contacts: [[i64; P]; 2]) -> DeathClaim {
    let lethal = contacts.map(|p| i64::from(p[HP] == 0));
    let killer = std::array::from_fn(|v| if lethal[v] != 0 { (1 - v) as i64 } else { 255 });
    let mut current = prepared.accounts;
    let mut accounts = [current; 2];
    let mut awards = [[0; 2]; 2];
    for victim in 0..2 {
        let (row, next, amount) =
            final_death::account_step(current, victim, lethal[victim]).unwrap();
        let values = row.evaluate(&next.into_iter().flatten().chain(amount).collect::<Vec<_>>());
        current = std::array::from_fn(|slot| {
            std::array::from_fn(|field| values[slot * 9 + field].try_into().unwrap())
        });
        accounts[victim] = current;
        awards[victim] = std::array::from_fn(|part| values[18 + part].try_into().unwrap());
    }
    DeathClaim {
        lethal,
        killer,
        accounts,
        awards,
    }
}
pub(super) fn cases() -> Vec<(String, Request, CarbineStatement)> {
    include_str!("../../tests/fixtures/arena_carbine_reference.txt")
        .lines()
        .chain(include_str!("../../tests/fixtures/arena_melee_reference.txt").lines())
        .flat_map(|line| {
            super::super::tests::cases_from_text(
                line,
                !line.starts_with("reject-") || !line.contains("lethal"),
            )
        })
        .map(|(name, request, transition)| {
            // Preserve the historical raw fixture and its provenance. This one
            // formerly unsupported observation is now explicitly admitted.
            let name = if name == "reject-melee" {
                "former-refusal-melee".to_owned()
            } else {
                name
            };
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
            let final_death = if name.starts_with("reject-") {
                DeathClaim {
                    lethal: [0; 2],
                    killer: [255; 2],
                    accounts: [[[0; 9]; 2]; 2],
                    awards: [[0; 2]; 2],
                }
            } else {
                death_claim(&transition.boundaries[3], combat[1].contacts[1])
            };
            (
                name,
                request,
                CarbineStatement {
                    transition,
                    combat,
                    final_death,
                },
            )
        })
        .collect()
}
pub(super) fn named(name: &str) -> (Request, CarbineStatement) {
    let (_, r, s) = cases().into_iter().find(|c| c.0 == name).unwrap();
    (r, s)
}
pub(super) fn accepted(r: &Request, s: &CarbineStatement) -> bool {
    relation(r, s).is_ok_and(|r| r.satisfied())
}
pub(super) fn rows_reject(r: &Request, s: &CarbineStatement) -> bool {
    match relation(r, s) {
        Err(_) => true,
        Ok(r) => !r.rows.iter().all(Row::satisfied),
    }
}

#[test]
fn complete_canonical_two_tick_outputs_on_all_maps() {
    let cases = cases();
    assert_eq!(cases.len(), 126);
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
    assert_eq!(supported, 121);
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
    let (mut row, output) = contact(
        gathered,
        0,
        c.gather[0][7],
        c.gather[0][8],
        c.hits[0],
        [trig[0], trig[1]],
    )
    .unwrap();
    for (i, field) in [HP, STA, ABILITY_CD].into_iter().enumerate() {
        row.output(
            output[i],
            c.contacts[0][1][field],
            PLAYER_BOUNDS[field].0,
            PLAYER_BOUNDS[field].1,
        )
        .unwrap();
    }
    row.output(output[3], c.dealt[0], 0, 75).unwrap();
    row.output(output[4], c.contacts[0][0][ATTACK_CD], 0, 65535)
        .unwrap();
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
    let mut snap = ray_snapshot(prepared, &s.combat[0].gather, map, 0).unwrap();
    snap.players[1].protection = 0;
    let graph = StagedArenaHitAirV1::compile(2, map.walls.len(), 0, 0).unwrap();
    bad.combat[0].hits[0] = graph.witness(&snap, graph.minimum_rows()).unwrap().1;
    assert!(!accepted(&r, &bad));
}

#[test]
fn unsupported_world_and_control_domains_refuse_explicitly() {
    for (name, r, s) in cases().into_iter().filter(|c| c.0.starts_with("reject-")) {
        let expected = match name.as_str() {
            "reject-lethal" | "reject-melee-lethal" => "unsupported player branch or domain",
            "reject-stance" | "reject-melee-stance" => {
                "carbine requires class-zero Arc carbine and no stance"
            }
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
    for button in [16, 64] {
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

#[test]
fn independent_melee_gather_and_ordered_contacts_match_original_phase_outputs() {
    let cases = cases();
    let mut observed = 0;
    for line in include_str!("../../tests/fixtures/arena_melee_intermediates.txt").lines() {
        let mut words = line.split_whitespace();
        let name = words.next().unwrap();
        let tick: usize = words.next().unwrap().parse().unwrap();
        let expected = words.map(|w| w.parse::<i64>().unwrap()).collect::<Vec<_>>();
        assert_eq!(expected.len(), 128);
        let (_, _, s) = cases.iter().find(|(n, _, _)| n == name).unwrap();
        let c = &s.combat[tick];
        let actual = c
            .gather
            .iter()
            .flatten()
            .copied()
            .chain(c.contacts.iter().flatten().flatten().copied())
            .chain(c.dealt)
            .collect::<Vec<_>>();
        assert_eq!(
            actual, expected,
            "original gather/resolve methods: {name} tick{tick}"
        );
        observed += 1;
    }
    assert_eq!(observed, 72 * 2);
    let (r, s) = named("former-refusal-melee");
    assert!(
        accepted(&r, &s),
        "the unchanged historical melee observation is now admitted"
    );
}

#[test]
fn katana_priority_reload_stamina_cooldown_and_parry_follow_canonical_outputs() {
    for name in [
        "melee-priority",
        "melee-reload-button",
        "melee-reload-interrupt-1",
        "melee-reload-interrupt-2",
        "melee-reload-interrupt-95",
    ] {
        let (_, s) = named(name);
        let c = &s.combat[0];
        let before = &s.transition.boundaries[0].players[0];
        let after = &s.transition.boundaries[2].players[0];
        assert_eq!(&c.gather[0][7..], &[1, 0], "Katana emission {name}");
        assert_eq!(
            after[AMMO], before[AMMO],
            "no ammunition refill or consumption {name}"
        );
        assert_eq!(after[RELOAD], 0);
        assert_eq!(after[ATTACK_CD], 36);
        assert_eq!(after[STA], (before[STA] + 1).min(100) - 25);
    }
    let (_, s) = named("melee-stamina-23");
    assert_eq!(&s.combat[0].gather[0][7..], &[0, 255]);
    assert_eq!(&s.combat[1].gather[0][7..], &[1, 0]);
    let (_, s) = named("melee-cooldown-2");
    assert_eq!(&s.combat[0].gather[0][7..], &[0, 255]);
    assert_eq!(&s.combat[1].gather[0][7..], &[1, 0]);
    let (_, s) = named("melee-guard-0-100");
    assert_eq!(s.combat[0].dealt[0], 0);
    assert_eq!(s.combat[0].gather[0][2], 36);
    assert_eq!(s.combat[0].contacts[0][0][ATTACK_CD], 66);
    assert_eq!(s.transition.boundaries[4].players[0][ATTACK_CD], 65);
    let (_, s) = named("melee-mark-2");
    assert_eq!(s.combat[0].dealt[0], 75);
    let (_, s) = named("melee-mark-1");
    assert_eq!(s.combat[0].dealt[0], 60, "mark expires in preparation");
}

#[test]
fn absent_or_refused_melee_has_explicit_inert_virtual_carbine_ray() {
    for name in [
        "melee-stamina-0",
        "melee-stamina-23",
        "melee-cooldown-2",
        "melee-guard-refusal",
    ] {
        let (_, s) = named(name);
        let c = &s.combat[0];
        assert_eq!(&c.gather[0][7..], &[0, 255], "{name}");
        assert_eq!(ray_profile(c.gather[0]).unwrap(), (false, 45000));
        assert_eq!(c.dealt[0], 0);
    }
    for (emission, weapon) in [(0, 0), (0, 1), (1, 255), (1, 2)] {
        let mut gather = [0; 9];
        gather[7] = emission;
        gather[8] = weapon;
        assert_eq!(ray_profile(gather).unwrap(), (false, 45000));
        let (r, mut s) = named("melee-stamina-0");
        s.combat[0].gather[0][7] = emission;
        s.combat[0].gather[0][8] = weapon;
        let relation =
            relation(&r, &s).expect("in-range forgery must reach the arithmetic relation");
        assert!(!relation.rows.iter().all(Row::satisfied));
    }
    for (emission, weapon) in [(-1, 255), (2, 0), (0, -1), (1, 256)] {
        let mut gather = [0; 9];
        gather[7] = emission;
        gather[8] = weapon;
        assert!(ray_profile(gather).is_err());
    }
}

#[test]
fn katana_range_and_body_expansion_are_not_carbine_geometry() {
    for (name, expected) in [
        ("melee-reach-2829", 3),
        ("melee-reach-2830", 3),
        ("melee-reach-2831", 0),
        ("melee-width-529", 3),
        ("melee-width-530", 3),
        ("melee-width-531", 0),
    ] {
        let (r, s) = named(name);
        assert!(accepted(&r, &s));
        assert_eq!(s.combat[0].hits[0].kind, expected, "{name}");
    }
    let (r, mut s) = named("melee-reach-2831");
    let map = &compiled_maps()[0];
    let mut snapshot =
        ray_snapshot(&s.transition.boundaries[1], &s.combat[0].gather, map, 0).unwrap();
    snapshot.melee = false;
    snapshot.range_mm = 45000;
    let graph = StagedArenaHitAirV1::compile(2, map.walls.len(), 0, 0).unwrap();
    s.combat[0].hits[0] = graph.witness(&snapshot, graph.minimum_rows()).unwrap().1;
    assert_eq!(s.combat[0].hits[0].kind, 3);
    assert!(
        !accepted(&r, &s),
        "a forged carbine hit cannot replace a Katana miss"
    );
}

#[test]
fn katana_weapon_stagger_and_ordered_full_player_carries_cannot_be_forged() {
    for name in [
        "melee-map0-both",
        "melee-map0-melee-carbine",
        "melee-map0-carbine-melee",
        "melee-guard-0-100",
    ] {
        let (r, s) = named(name);
        for tick in 0..2 {
            for slot in 0..2 {
                for at in [0, 2, 5, 7, 8] {
                    let mut bad = s.clone();
                    bad.combat[tick].gather[slot][at] ^= 1;
                    assert!(rows_reject(&r, &bad), "{name} gather{tick}/{slot}/{at}");
                }
                for player in 0..2 {
                    for at in [ATTACK_CD, HP, STA, ABILITY_CD, AMMO, PROTECTION, WEAPON] {
                        let mut bad = s.clone();
                        bad.combat[tick].contacts[slot][player][at] ^= 1;
                        assert!(
                            rows_reject(&r, &bad),
                            "{name} contact{tick}/{slot}/{player}/{at}"
                        );
                    }
                }
            }
        }
        let mut bad = s.clone();
        bad.combat[0].contacts.swap(0, 1);
        if s.combat[0].contacts[0] != s.combat[0].contacts[1] {
            assert!(rows_reject(&r, &bad), "{name} contact order");
        }
    }
}

#[test]
fn parried_melee_cooldown_addition_saturates_without_changing_carbine() {
    let (_, s) = named("melee-guard-0-100");
    let c = &s.combat[0];
    let mut gathered = s.transition.boundaries[1].players;
    for slot in 0..2 {
        for (i, field) in GATHER_FIELDS.into_iter().enumerate() {
            gathered[slot][field] = c.gather[slot][i];
        }
    }
    let trig = s.transition.claims[0][1].trig;
    // Exercise the helper's full u16 arithmetic boundary; in the composed
    // reachable emission path, gathering has already set the cooldown to 36.
    for cooldown in [0, 36, 65504, 65505, 65506, 65535] {
        gathered[0][ATTACK_CD] = cooldown;
        for weapon in [0, 1] {
            let (row, output) =
                contact(gathered, 0, 1, weapon, c.hits[0], [trig[0], trig[1]]).unwrap();
            let actual = row.evaluate(&output);
            assert_eq!(actual[3], 0);
            assert_eq!(
                actual[4],
                if weapon == 0 {
                    (cooldown + 30).min(65535)
                } else {
                    cooldown
                }
            );
        }
    }
}
