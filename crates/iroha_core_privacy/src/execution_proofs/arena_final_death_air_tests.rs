//! Independent original World observations and checked arithmetic adversaries.
use super::super::tests::{accepted, rows_reject};
use super::*;

pub(in super::super) fn cases() -> Vec<(String, Request, CarbineStatement)> {
    include_str!("../../tests/fixtures/arena_final_death_reference.txt")
        .lines()
        .flat_map(|line| {
            super::super::super::tests::cases_from_text(line, !line.starts_with("reject-"))
        })
        .map(|(name, request, transition)| {
            let rejected = name.starts_with("reject-");
            let combat = if rejected {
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
                std::array::from_fn(|t| super::super::tests::combat_claim(&transition, t))
            };
            let final_death = if rejected {
                DeathClaim {
                    lethal: [0; 2],
                    killer: [255; 2],
                    accounts: [[[0; 9]; 2]; 2],
                    awards: [[0; 2]; 2],
                }
            } else {
                super::super::tests::death_claim(&transition.boundaries[3], combat[1].contacts[1])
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

#[test]
fn canonical_final_death_full_boundaries_and_domain_refusals() {
    let cases = cases();
    assert_eq!(cases.len(), 140);
    let mut supported = 0;
    let mut rejected = 0;
    for (name, request, statement) in cases {
        if name.starts_with("reject-") {
            assert!(
                relation(&request, &statement).is_err(),
                "explicit domain refusal {name}"
            );
            rejected += 1;
        } else {
            let relation = relation(&request, &statement).unwrap_or_else(|e| panic!("{name}: {e}"));
            for (i, row) in relation.rows.iter().enumerate() {
                assert!(row.satisfied(), "{name} row{i}: {:?}", row.fixed);
            }
            assert!(
                relation.satisfied(),
                "complete canonical World and four rays: {name}"
            );
            supported += 1;
        }
    }
    assert_eq!((supported, rejected), (133, 7));
    eprintln!(
        "final death canonical observations: {supported} supported, {rejected} explicit refusals"
    );
}

#[test]
fn whole_batch_canonical_contacts_deaths_awards_and_completion_match() {
    let cases = cases();
    let mut observed = 0;
    for line in include_str!("../../tests/fixtures/arena_final_death_intermediates.txt").lines() {
        let words = line.split_whitespace().collect::<Vec<_>>();
        assert_eq!(words.len(), 158);
        let tick: usize = words[1].parse().unwrap();
        let (_, _, s) = cases.iter().find(|c| c.0 == words[0]).unwrap();
        let combat = &s.combat[tick];
        let expected = words[2..]
            .iter()
            .map(|n| n.parse::<i64>().unwrap())
            .collect::<Vec<_>>();
        let claim = if tick == 1 {
            s.final_death.clone()
        } else {
            super::super::tests::death_claim(&s.transition.boundaries[1], combat.contacts[1])
        };
        let death_events = (0..2)
            .filter(|v| claim.lethal[*v] != 0)
            .map(|v| v as i64)
            .chain(std::iter::repeat(255))
            .take(2);
        let actual = combat
            .gather
            .iter()
            .flatten()
            .copied()
            .chain(combat.contacts.iter().flatten().flatten().copied())
            .chain(combat.dealt)
            .chain(claim.killer)
            .chain(claim.lethal)
            .chain(claim.awards.into_iter().flatten().map(i64::from))
            .chain(claim.accounts[1].into_iter().flatten().map(i64::from))
            .chain(death_events)
            .collect::<Vec<_>>();
        assert_eq!(
            actual, expected,
            "original whole batch and completion: {} tick{tick}",
            words[0]
        );
        observed += 1;
    }
    assert_eq!(
        observed,
        cases.iter().filter(|c| !c.0.starts_with("reject-")).count() * 2
    );
}

#[test]
fn final_claim_stages_full_state_and_terminal_fields_cannot_be_detached() {
    let (name, request, statement) = cases()
        .into_iter()
        .find(|c| c.2.final_death.lethal == [1, 1])
        .expect("independent mutual death case");
    assert!(accepted(&request, &statement), "{name}");
    for victim in 0..2 {
        let mut bad = statement.clone();
        bad.final_death.lethal[victim] ^= 1;
        assert!(rows_reject(&request, &bad));
        let mut bad = statement.clone();
        bad.final_death.killer[victim] ^= 1;
        assert!(rows_reject(&request, &bad));
        for slot in 0..2 {
            for field in 0..9 {
                let mut bad = statement.clone();
                bad.final_death.accounts[victim][slot][field] ^= 1;
                assert!(
                    rows_reject(&request, &bad),
                    "stage{victim}/account{slot}/field{field}"
                );
            }
        }
        for part in 0..2 {
            let mut bad = statement.clone();
            bad.final_death.awards[victim][part] ^= 1;
            assert!(rows_reject(&request, &bad));
        }
        for field in 0..P {
            let mut bad = statement.clone();
            bad.transition.boundaries[4].players[victim][field] ^= 1;
            assert!(rows_reject(&request, &bad), "final player{victim}/{field}");
        }
    }
    for field in [10, 19, 20] {
        let mut bad = statement.clone();
        bad.transition.boundaries[4].globals[field] ^= 1;
        assert!(rows_reject(&request, &bad));
    }
    let mut bad = statement.clone();
    bad.final_death.accounts.swap(0, 1);
    assert!(
        rows_reject(&request, &bad),
        "death account stages are victim ordered"
    );
}

fn exact_account(
    initial: u64,
    remaining: u64,
    earnings: u64,
    kills: u32,
    deaths: u32,
    paid: u32,
) -> [u32; 9] {
    [
        initial as u32,
        (initial >> 32) as u32,
        remaining as u32,
        (remaining >> 32) as u32,
        earnings as u32,
        (earnings >> 32) as u32,
        kills,
        deaths,
        paid,
    ]
}
fn bound_account_step(
    before: Accounts,
    victim: usize,
    lethal: i64,
    after: Accounts,
    award: u64,
) -> Row {
    let (mut row, next, amount) = account_step(before, victim, lethal).unwrap();
    for slot in 0..2 {
        for field in 0..9 {
            row.output(next[slot][field], i64::from(after[slot][field]), 0, U32_MAX)
                .unwrap();
        }
    }
    row.output(amount[0], (award as u32) as i64, 0, U32_MAX)
        .unwrap();
    row.output(amount[1], (award >> 32) as i64, 0, U32_MAX)
        .unwrap();
    row
}

#[test]
fn checked_limb_carries_borrows_and_counter_overflow_never_wrap() {
    // Independent host u128 arithmetic supplies boundary vectors, including
    // values above the field modulus. No complete balance enters a field cell.
    for initial in [0_u64, 9, 10, (1_u64 << 32) - 1, 1_u64 << 32, u64::MAX] {
        for victim in 0..2 {
            let other = 1 - victim;
            let mut before = [exact_account(initial, initial, 0, 7, 3, 0); 2];
            before[other] = exact_account(0, 0, (1_u64 << 32) - 1, 7, 3, 0);
            let tranche = (u128::from(initial) / 10) as u64;
            let mut after = before;
            after[victim] =
                exact_account(initial, initial - tranche, 0, 7, 4, u32::from(tranche > 0));
            after[other] = exact_account(
                0,
                0,
                ((1_u128 << 32) - 1 + u128::from(tranche)) as u64,
                8,
                3,
                0,
            );
            assert!(
                bound_account_step(before, victim, 1, after, tranche).satisfied(),
                "initial{initial}/victim{victim}"
            );
            assert!(bound_account_step(before, victim, 0, before, 0).satisfied());
        }
    }
    let good = [
        exact_account(1000, 100, 0, 0, 0, 9),
        exact_account(0, 0, 900, 0, 0, 0),
    ];
    let final_accounts = [
        exact_account(1000, 0, 0, 0, 1, 10),
        exact_account(0, 0, 1000, 1, 0, 0),
    ];
    assert!(bound_account_step(good, 0, 1, final_accounts, 100).satisfied());
    for bad in 0..5 {
        let mut before = good;
        let mut after = final_accounts;
        match bad {
            0 => {
                before[0][7] = u32::MAX;
                after[0][7] = 0;
            }
            1 => {
                before[1][6] = u32::MAX;
                after[1][6] = 0;
            }
            2 => {
                before[0][8] = 10;
                after[0][8] = 11;
            }
            3 => {
                before[0][2] = 99;
                after[0][2] = u32::MAX;
                after[0][3] = u32::MAX;
            }
            4 => {
                before[1][4] = u32::MAX;
                before[1][5] = u32::MAX;
                after[1][4] = 99;
                after[1][5] = 0;
            }
            _ => unreachable!(),
        }
        assert!(
            !bound_account_step(before, 0, 1, after, 100).satisfied(),
            "checked arithmetic refusal{bad}"
        );
    }
}

#[test]
fn conservation_keeps_carry_above_u64_and_rejects_field_aliases() {
    let cases = [
        [exact_account(u64::MAX, u64::MAX, 0, 0, 0, 0); 2],
        [exact_account(u64::MAX, 0, u64::MAX, 0, 0, 0); 2],
    ];
    for accounts in cases {
        let mut row = Row::new();
        let input = input_accounts(&mut row, accounts).unwrap();
        conserved(&mut row, input);
        assert!(row.satisfied());
        let mut bad = accounts;
        bad[0][4] ^= 1;
        let mut row = Row::new();
        let input = input_accounts(&mut row, bad).unwrap();
        conserved(&mut row, input);
        assert!(!row.satisfied());
    }
    let modulus = 0xffff_ffff_0000_0001;
    let accounts = [
        exact_account(0, 0, modulus, 0, 0, 0),
        exact_account(0, 0, 0, 0, 0, 0),
    ];
    let mut row = Row::new();
    let input = input_accounts(&mut row, accounts).unwrap();
    conserved(&mut row, input);
    assert!(
        !row.satisfied(),
        "a full Goldilocks modulus cannot alias conservation to zero"
    );
}

#[test]
fn canonical_per_victim_account_stages_match_without_replayed_expected_rules() {
    let cases = cases();
    let mut observed = 0;
    for line in include_str!("../../tests/fixtures/arena_final_death_account_stages.txt").lines() {
        let words = line.split_whitespace().collect::<Vec<_>>();
        assert_eq!(words.len(), 38);
        let tick: usize = words[1].parse().unwrap();
        let (_, _, s) = cases.iter().find(|c| c.0 == words[0]).unwrap();
        let expected = words[2..]
            .iter()
            .map(|n| n.parse::<u32>().unwrap())
            .collect::<Vec<_>>();
        let claim = if tick == 1 {
            s.final_death.clone()
        } else {
            super::super::tests::death_claim(&s.transition.boundaries[1], s.combat[0].contacts[1])
        };
        assert_eq!(
            claim
                .accounts
                .into_iter()
                .flatten()
                .flatten()
                .collect::<Vec<_>>(),
            expected,
            "original apply_death with original batch parity: {} tick{tick}",
            words[0]
        );
        observed += 1;
    }
    assert_eq!(observed, 266);
}

#[test]
fn private_death_economy_and_completion_scratch_cannot_be_forged() {
    let (_, r, s) = cases()
        .into_iter()
        .find(|c| c.0 == "death-map0-mutual-1-2")
        .unwrap();
    let relation = relation(&r, &s).unwrap();
    let mut rows = Vec::new();
    let mut accounts = s.transition.boundaries[3].accounts;
    for victim in 0..2 {
        let award = u64::from(s.final_death.awards[victim][0])
            | (u64::from(s.final_death.awards[victim][1]) << 32);
        rows.push(bound_account_step(
            accounts,
            victim,
            1,
            s.final_death.accounts[victim],
            award,
        ));
        accounts = s.final_death.accounts[victim];
    }
    let mut mutations = 0;
    for row in rows
        .iter()
        .chain(std::iter::once(relation.rows.last().unwrap()))
    {
        assert!(row.satisfied());
        let trace = row
            .air
            .witness(&[], &row.fixed)
            .into_iter()
            .map(field)
            .collect::<Vec<_>>();
        let fixed = row.fixed.iter().copied().map(field).collect::<Vec<_>>();
        for column in 0..trace.len() {
            let mut bad = trace.clone();
            bad[column] = bad[column].add(F::ONE);
            assert!(
                row.air
                    .residues(&bad, &bad, &fixed)
                    .iter()
                    .any(|v| *v != F::ZERO),
                "private death column{column}"
            );
            mutations += 1;
        }
    }
    eprintln!("death/account/terminal private-column mutations rejected={mutations}");
}

#[test]
fn victim_history_retention_and_terminal_results_are_not_survival_rules() {
    let cases = cases();
    let (_, r, s) = cases
        .iter()
        .find(|c| c.0 == "death-history-target-removal-surviving-target-retained")
        .unwrap();
    let history = &s.transition.boundaries[4].history;
    assert!(!history.is_empty());
    assert!(
        history
            .iter()
            .all(|h| s.final_death.lethal[h[2] as usize] == 0)
    );
    assert!(
        history
            .iter()
            .any(|h| s.final_death.lethal[h[1] as usize] != 0)
    );
    let mut bad = s.clone();
    bad.transition.boundaries[4].history.clear();
    assert!(
        rows_reject(r, &bad),
        "dead attacker's history against survivor remains"
    );
    let mut bad = s.clone();
    bad.transition.boundaries[4].history.push([302, 0, 1, 1]);
    assert!(rows_reject(r, &bad));
    for name in [
        "death-exhausted-victim-wins-most-kills",
        "death-clock-victim-wins-most-kills",
    ] {
        let (_, _, s) = cases.iter().find(|c| c.0 == name).unwrap();
        let after = &s.transition.boundaries[4];
        assert_eq!(after.globals[10], 1);
        assert_eq!(after.globals[19], 2);
        assert_eq!(after.players[after.globals[20] as usize][ALIVE], 0);
    }
    let (_, _, draw) = cases
        .iter()
        .find(|c| c.0 == "death-clock-complete-tie-draw")
        .unwrap();
    assert_eq!(&draw.transition.boundaries[4].globals[19..], &[3, 0]);
}
