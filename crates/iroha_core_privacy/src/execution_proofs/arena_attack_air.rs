//! Arithmetic for the complete per-player attack-initiation phase.
//!
//! The incoming state is the boundary *after* movement, timer/reload updates and
//! abilities. This component constrains every attack-related outgoing field and
//! whether a shot is initiated, including the weapon bound to charge progress.
//! It does not authenticate that boundary or the controls, select a hit, apply
//! damage, create projectiles, or prove a complete tick. TODO: compose these
//! equations with the ordered full World relation before registering any profile.

use super::{
    checked_integer_air::{CheckedIntegerAirErrorV1, bounded_input_v1},
    integer_air::{IntegerAirV1, Value},
};

// Frozen arena-core first-release-7 catalog projection. These are compiled
// constants, never witness-selected weapon parameters. The reference fixture
// checks this projection against the separately owned canonical catalog.
const MELEE: [i64; 18] = [1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0, 0];
const MAGAZINE: [i64; 18] = [0, 24, 0, 32, 0, 5, 0, 5, 0, 36, 0, 22, 0, 22, 3, 3, 18, 16];
const RELOAD_TIME: [i64; 18] = [
    0, 96, 0, 102, 0, 138, 0, 144, 0, 120, 0, 93, 0, 132, 168, 168, 114, 138,
];
const CHARGE_TIME: [i64; 18] = [0, 0, 0, 0, 0, 12, 18, 0, 0, 0, 0, 0, 0, 0, 24, 15, 0, 0];
const STAMINA_COST: [i64; 18] = [25, 0, 25, 0, 15, 0, 35, 0, 20, 0, 15, 0, 35, 0, 0, 0, 0, 0];
const COOLDOWN: [i64; 18] = [
    36, 12, 32, 6, 24, 42, 48, 48, 30, 12, 22, 10, 44, 5, 58, 66, 20, 10,
];

const ALIVE: usize = 0;
const STANCE: usize = 1;
const CLASS: usize = 2;
const WEAPON: usize = 3;
const BUTTONS: usize = 4;
const AMMO: usize = 5;
const RELOAD: usize = 6;
const GUARDING: usize = 7;
const ATTACK_COOLDOWN: usize = 8;
const CHARGE: usize = 9;
const CHARGE_WEAPON: usize = 10;
const STAMINA: usize = 11;
const PROTECTION: usize = 12;
const STATE_COUNT: usize = 13;
const OUTPUT_COUNT: usize = 9;
const NEXT_AMMO: usize = 0;
const NEXT_RELOAD: usize = 1;
const NEXT_COOLDOWN: usize = 2;
const NEXT_CHARGE: usize = 3;
const NEXT_CHARGE_WEAPON: usize = 4;
const NEXT_STAMINA: usize = 5;
const NEXT_PROTECTION: usize = 6;
const FIRED: usize = 7;
const SHOT_WEAPON: usize = 8;
const NONE: Value = Value::constant(255);

struct ArenaAttackAirV1 {
    air: IntegerAirV1,
    outputs: [Value; OUTPUT_COUNT],
}

fn all(air: &mut IntegerAirV1, values: &[Value]) -> Value {
    values
        .iter()
        .copied()
        .fold(Value::constant(1), |left, right| air.and(left, right))
}

impl ArenaAttackAirV1 {
    fn compile() -> Result<Self, CheckedIntegerAirErrorV1> {
        let mut air = IntegerAirV1::default();
        let bounds = [
            (0, 1),
            (0, 65535),
            (0, 5),
            (0, 17),
            (0, 127),
            (0, 65535),
            (0, 65535),
            (0, 1),
            (0, 65535),
            (0, 65535),
            (0, 255),
            (0, 100),
            (0, 65535),
        ];
        let mut state = [Value::constant(0); STATE_COUNT];
        for (at, (low, high)) in bounds.into_iter().enumerate() {
            state[at] = bounded_input_v1(&mut air, low, high)?;
        }
        let valid_charge_weapon = air.less(state[CHARGE_WEAPON], Value::constant(18));
        let no_charge_weapon = air.less(Value::constant(254), state[CHARGE_WEAPON]);
        let canonical_charge_weapon = air.or(valid_charge_weapon, no_charge_weapon);
        air.equate(canonical_charge_weapon, Value::constant(1));

        // Decompose the canonical seven-bit control word. Every remainder is
        // range constrained by divmod; unsupported high control bits fail above.
        let mut bits = [Value::constant(0); 7];
        let mut rest = state[BUTTONS];
        for bit in &mut bits {
            (rest, *bit) = air.divmod_unsigned(rest, 2);
        }
        let [fire, melee, block, _, _, reload_button, _] = bits;
        let requested = air.or(fire, melee);
        let no_request = air.not(requested);
        let stance = air.less(Value::constant(0), state[STANCE]);
        let no_stance = air.not(stance);
        let active = air.and(state[ALIVE], no_stance);
        let equipped = air.lookup_columns(state[WEAPON], &[&MAGAZINE, &RELOAD_TIME]);
        let has_magazine = air.less(Value::constant(0), equipped[0]);
        let not_full = air.less(state[AMMO], equipped[0]);
        let not_reloading = air.less(state[RELOAD], Value::constant(1));
        let no_block = air.not(block);
        let no_melee = air.not(melee);
        let manual_reload = all(
            &mut air,
            &[
                active,
                reload_button,
                no_block,
                no_melee,
                has_magazine,
                not_full,
                not_reloading,
            ],
        );
        let mut reload = air.select(manual_reload, equipped[1], state[RELOAD]);
        let reloading = air.less(Value::constant(0), reload);
        let blocked = air.or(reloading, state[GUARDING]);
        let blocked = air.or(blocked, no_request);
        let clear = air.or(stance, blocked);
        let clear = air.and(state[ALIVE], clear);
        let unblocked = air.not(blocked);
        let cooled = air.less(state[ATTACK_COOLDOWN], Value::constant(1));
        let eligible = all(&mut air, &[active, unblocked, cooled]);

        let class_melee = air.mul_constant(state[CLASS], 2);
        let selected_weapon = air.select(melee, class_melee, state[WEAPON]);
        let spec = air.lookup_columns(
            selected_weapon,
            &[&MELEE, &RELOAD_TIME, &CHARGE_TIME, &STAMINA_COST, &COOLDOWN],
        );
        let different_before = air.less(state[CHARGE_WEAPON], selected_weapon);
        let different_after = air.less(selected_weapon, state[CHARGE_WEAPON]);
        let different = air.or(different_before, different_after);
        let replace_charge = air.and(eligible, different);
        let mut charge = air.select(replace_charge, Value::constant(0), state[CHARGE]);
        let charge_weapon = air.select(eligible, selected_weapon, state[CHARGE_WEAPON]);
        let nonmelee = air.not(spec[0]);
        let empty = air.less(state[AMMO], Value::constant(1));
        let starved = all(&mut air, &[eligible, nonmelee, empty]);
        reload = air.select(starved, spec[1], reload);
        let has_ammo = air.not(starved);
        let insufficient_stamina = air.less(state[STAMINA], spec[3]);
        let enough_stamina = air.not(insufficient_stamina);
        let attempt = all(&mut air, &[eligible, has_ammo, enough_stamina]);
        let needs_charge = air.less(charge, spec[2]);
        let charging = air.and(attempt, needs_charge);
        let charged = air.not(needs_charge);
        let fired = air.and(attempt, charged);
        let increment = air.add_constant(charge, 1);
        charge = air.select(charging, increment, charge);
        let reset_charge = air.or(clear, starved);
        let reset_charge = air.or(reset_charge, fired);
        charge = air.select(reset_charge, Value::constant(0), charge);
        let charge_weapon = air.select(reset_charge, NONE, charge_weapon);
        let spent_ammo = air.and(fired, nonmelee);
        let decremented = air.sub_constant(state[AMMO], 1);
        let ammo = air.select(spent_ammo, decremented, state[AMMO]);
        let spent_stamina = air.sub(state[STAMINA], spec[3]);
        let stamina = air.select(fired, spent_stamina, state[STAMINA]);
        let cooldown = air.select(fired, spec[4], state[ATTACK_COOLDOWN]);
        let protection = air.select(fired, Value::constant(0), state[PROTECTION]);
        let weapon = air.select(fired, selected_weapon, NONE);
        let outputs = [
            ammo,
            reload,
            cooldown,
            charge,
            charge_weapon,
            stamina,
            protection,
            fired,
            weapon,
        ];
        for (at, output) in outputs.iter().copied().enumerate() {
            let high = match at {
                NEXT_CHARGE_WEAPON | SHOT_WEAPON => 255,
                NEXT_STAMINA => 100,
                FIRED => 1,
                _ => 65535,
            };
            let claim = bounded_input_v1(&mut air, 0, high)?;
            air.equate(claim, output);
        }
        Ok(Self { air, outputs })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        execution_proofs::integer_air::{Source, field},
        privacy_engines::transparent_stark::GoldilocksFieldV1 as F,
    };

    // Direct branch implementation of the canonical attack phase, independent
    // of the graph construction and its witness generator.
    fn reference(s: &[i64; STATE_COUNT]) -> [i64; OUTPUT_COUNT] {
        let mut out = [
            s[AMMO],
            s[RELOAD],
            s[ATTACK_COOLDOWN],
            s[CHARGE],
            s[CHARGE_WEAPON],
            s[STAMINA],
            s[PROTECTION],
            0,
            255,
        ];
        if s[ALIVE] == 0 {
            return out;
        }
        let clear = |out: &mut [i64; OUTPUT_COUNT]| {
            out[NEXT_CHARGE] = 0;
            out[NEXT_CHARGE_WEAPON] = 255;
        };
        if s[STANCE] > 0 {
            clear(&mut out);
            return out;
        }
        let equipped = s[WEAPON] as usize;
        let buttons = s[BUTTONS];
        if buttons & 32 != 0
            && buttons & 6 == 0
            && MAGAZINE[equipped] > 0
            && s[AMMO] < MAGAZINE[equipped]
            && s[RELOAD] == 0
        {
            out[NEXT_RELOAD] = RELOAD_TIME[equipped];
        }
        if out[NEXT_RELOAD] > 0 || s[GUARDING] != 0 || buttons & 3 == 0 {
            clear(&mut out);
            return out;
        }
        if s[ATTACK_COOLDOWN] != 0 {
            return out;
        }
        let weapon = if buttons & 2 != 0 {
            s[CLASS] * 2
        } else {
            s[WEAPON]
        } as usize;
        if out[NEXT_CHARGE_WEAPON] != weapon as i64 {
            out[NEXT_CHARGE] = 0;
            out[NEXT_CHARGE_WEAPON] = weapon as i64;
        }
        if MELEE[weapon] == 0 && out[NEXT_AMMO] == 0 {
            out[NEXT_RELOAD] = RELOAD_TIME[weapon];
            clear(&mut out);
            return out;
        }
        if out[NEXT_STAMINA] < STAMINA_COST[weapon] {
            return out;
        }
        if out[NEXT_CHARGE] < CHARGE_TIME[weapon] {
            out[NEXT_CHARGE] += 1;
            return out;
        }
        clear(&mut out);
        out[NEXT_STAMINA] -= STAMINA_COST[weapon];
        if MELEE[weapon] == 0 {
            out[NEXT_AMMO] -= 1;
        }
        out[NEXT_COOLDOWN] = COOLDOWN[weapon];
        out[NEXT_PROTECTION] = 0;
        out[FIRED] = 1;
        out[SHOT_WEAPON] = weapon as i64;
        out
    }

    fn fixture(weapon: usize) -> [i64; STATE_COUNT] {
        [
            1,
            0,
            (weapon / 2).min(5) as i64,
            weapon as i64,
            1,
            MAGAZINE[weapon],
            0,
            0,
            0,
            CHARGE_TIME[weapon],
            weapon as i64,
            100,
            60,
        ]
    }

    fn row(
        graph: &ArenaAttackAirV1,
        state: &[i64; STATE_COUNT],
        claim: &[i64; OUTPUT_COUNT],
    ) -> Vec<F> {
        let mut inputs = state.to_vec();
        inputs.extend_from_slice(claim);
        graph
            .air
            .witness(&inputs, &[])
            .into_iter()
            .map(field)
            .collect()
    }
    fn accepts(graph: &ArenaAttackAirV1, values: &[F]) -> bool {
        graph
            .air
            .residues(values, values, &[])
            .iter()
            .all(|v| *v == F::ZERO)
    }

    #[test]
    fn captured_canonical_kernel_prefix_matches_all_arithmetic_boundaries() {
        use sha2::{Digest, Sha256};

        let fixture = include_str!("../../tests/fixtures/arena_attack_reference.txt");
        assert_eq!(
            format!("{:x}", Sha256::digest(fixture.as_bytes())),
            "7f1c9e93701e2e05b72a174ba49e7e0aa3be03612f9f76d61fda938cf890bb1a"
        );
        let graph = ArenaAttackAirV1::compile().unwrap();
        let mut count = 0;
        for (line, values) in fixture.lines().enumerate() {
            let values: Vec<i64> = values
                .split_whitespace()
                .map(|value| value.parse().expect("canonical reference integer"))
                .collect();
            assert_eq!(values.len(), STATE_COUNT + OUTPUT_COUNT);
            let state: [i64; STATE_COUNT] = values[..STATE_COUNT].try_into().unwrap();
            let output: [i64; OUTPUT_COUNT] = values[STATE_COUNT..].try_into().unwrap();
            assert_eq!(reference(&state), output, "direct reference line {line}");
            assert!(
                accepts(&graph, &row(&graph, &state, &output)),
                "captured canonical phase line {line}"
            );
            count += 1;
        }
        assert_eq!(count, 5328);
    }

    #[test]
    fn all_weapons_and_control_words_match_separate_branch_reference() {
        let graph = ArenaAttackAirV1::compile().unwrap();
        for weapon in 0..18 {
            for buttons in 0..128 {
                let mut state = fixture(weapon);
                state[BUTTONS] = buttons;
                assert!(
                    accepts(&graph, &row(&graph, &state, &reference(&state))),
                    "weapon={weapon}, buttons={buttons}"
                );
            }
        }
    }

    #[test]
    fn attack_boundaries_cover_preserved_and_cancelled_charge() {
        let graph = ArenaAttackAirV1::compile().unwrap();
        for weapon in 0..18 {
            for (at, values) in [
                (ALIVE, vec![0]),
                (STANCE, vec![1, 65535]),
                (AMMO, vec![0, 1, 65535]),
                (RELOAD, vec![1, 65535]),
                (GUARDING, vec![1]),
                (ATTACK_COOLDOWN, vec![1, 65535]),
                (
                    CHARGE,
                    vec![0, CHARGE_TIME[weapon].saturating_sub(1).max(0), 65535],
                ),
                (CHARGE_WEAPON, vec![0, 6, 14, 255]),
                (
                    STAMINA,
                    vec![0, (STAMINA_COST[weapon] - 1).max(0), STAMINA_COST[weapon]],
                ),
            ] {
                for value in values {
                    for buttons in [1, 2, 3, 5, 32, 33, 34, 37] {
                        let mut state = fixture(weapon);
                        state[at] = value;
                        state[BUTTONS] = buttons;
                        assert!(
                            accepts(&graph, &row(&graph, &state, &reference(&state))),
                            "weapon={weapon}, at={at}, value={value}, buttons={buttons}"
                        );
                    }
                }
            }
        }
        // Switching away from a fully charged Kanabo cannot precharge Plasma.
        let mut switched = fixture(14);
        switched[CHARGE] = 18;
        switched[CHARGE_WEAPON] = 6;
        let expected = reference(&switched);
        assert_eq!(expected[FIRED], 0);
        assert_eq!(expected[NEXT_CHARGE], 1);
        assert_eq!(expected[NEXT_CHARGE_WEAPON], 14);
        assert!(accepts(&graph, &row(&graph, &switched, &expected)));
    }

    #[test]
    fn forged_shots_and_each_outgoing_field_are_rejected() {
        let graph = ArenaAttackAirV1::compile().unwrap();
        for weapon in 0..18 {
            for (at, value) in [
                (ALIVE, 1),
                (ALIVE, 0),
                (STANCE, 1),
                (AMMO, 0),
                (RELOAD, 1),
                (GUARDING, 1),
                (ATTACK_COOLDOWN, 1),
                (CHARGE, 0),
                (CHARGE_WEAPON, 255),
                (STAMINA, 0),
            ] {
                let mut state = fixture(weapon);
                state[at] = value;
                let expected = reference(&state);
                for changed in 0..OUTPUT_COUNT {
                    let mut forged = expected;
                    forged[changed] = if forged[changed] == 0 {
                        1
                    } else {
                        forged[changed] - 1
                    };
                    assert!(
                        !accepts(&graph, &row(&graph, &state, &forged)),
                        "weapon={weapon}, at={at}, changed={changed}"
                    );
                }
            }
        }
        let state = fixture(14);
        let witness = row(&graph, &state, &reference(&state));
        for output in graph.outputs {
            let Source::Column(at) = output.source else {
                panic!("output column")
            };
            let mut forged = witness.clone();
            forged[at] = forged[at].add(F::ONE);
            assert!(!accepts(&graph, &forged));
        }
    }

    #[test]
    fn noncanonical_controls_and_state_are_rejected() {
        let graph = ArenaAttackAirV1::compile().unwrap();
        let state = fixture(1);
        let expected = reference(&state);
        for (at, value) in [
            (ALIVE, 2),
            (STANCE, -1),
            (CLASS, 6),
            (WEAPON, 18),
            (BUTTONS, 128),
            (BUTTONS, -1),
            (AMMO, -1),
            (RELOAD, 65536),
            (GUARDING, 2),
            (ATTACK_COOLDOWN, -1),
            (CHARGE, 65536),
            (CHARGE_WEAPON, 18),
            (CHARGE_WEAPON, 254),
            (STAMINA, 101),
            (PROTECTION, -1),
        ] {
            let mut forged = state;
            forged[at] = value;
            assert!(
                !accepts(&graph, &row(&graph, &forged, &expected)),
                "at={at}, value={value}"
            );
        }
    }
}
