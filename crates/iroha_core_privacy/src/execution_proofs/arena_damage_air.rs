//! Research AIR for one Arena damage application, with no registered proof profile.
//!
//! This preserves the recovered bounded damage/parry slice. Current complete combat
//! additionally requires charged guard penetration and every ordered effect.
//! The caller still must prove that this damage application exists, the attacker and
//! victim selection/order, weapon damage, canonical yaw-derived direction, positions,
//! prior state, and all later death/allocation transitions. A passing residue check
//! here is not a FPS proof and never authorizes custody. See `README.md` for scope.

use super::{
    checked_integer_air::{
        CheckedBooleanV1, CheckedIntegerAirErrorV1, boolean_input_v1, bounded_input_v1,
        constrain_boolean_v1, select_v1,
    },
    integer_air::{IntegerAirV1, Value},
};

const HEALTH: usize = 0;
const STAMINA: usize = 1;
const DAMAGE: usize = 2;
const GUARDING: usize = 3;
const GUARD_TICKS: usize = 4;
const ATTACKER: usize = 5;
const VICTIM: usize = 6;
const FACING_X: usize = 7;
const FACING_Y: usize = 8;
const ATTACKER_X: usize = 9;
const ATTACKER_Y: usize = 10;
const VICTIM_X: usize = 11;
const VICTIM_Y: usize = 12;
const NEXT_HEALTH: usize = 13;
const NEXT_STAMINA: usize = 14;
const DEALT: usize = 15;
const LETHAL: usize = 16;
pub(super) const INPUT_COUNT: usize = 17;

/// Fixed closed research relation; there is no caller-selected equation or profile ID.
pub(super) struct ArenaDamageAirV1 {
    pub(super) air: IntegerAirV1,
    pub(super) inputs: [Value; INPUT_COUNT],
    facing_dot: Value,
    parried: Value,
    halved: Value,
}

fn boolean_and(air: &mut IntegerAirV1, a: Value, b: Value) -> CheckedBooleanV1 {
    let value = air.and(a, b);
    constrain_boolean_v1(air, value)
}

impl ArenaDamageAirV1 {
    pub(super) fn compile() -> Result<Self, CheckedIntegerAirErrorV1> {
        let mut air = IntegerAirV1::default();
        let bounds = [
            (0, 150),
            (0, 100),
            (0, 85),
            (0, 1),
            (0, 65535),
            (0, 11),
            (0, 11),
            (-32767, 32767),
            (-32767, 32767),
            (-24000, 24000),
            (-24000, 24000),
            (-24000, 24000),
            (-24000, 24000),
            (0, 150),
            (0, 100),
            (0, 85),
            (0, 1),
        ];
        let mut inputs = [Value::constant(0); INPUT_COUNT];
        for (index, (low, high)) in bounds.into_iter().enumerate() {
            inputs[index] = if index == GUARDING || index == LETHAL {
                boolean_input_v1(&mut air).value()
            } else {
                bounded_input_v1(&mut air, low, high)?
            };
        }
        let dx = air.sub(inputs[ATTACKER_X], inputs[VICTIM_X]);
        let dy = air.sub(inputs[ATTACKER_Y], inputs[VICTIM_Y]);
        let facing_dx = air.mul(inputs[FACING_X], dx);
        let facing_dy = air.mul(inputs[FACING_Y], dy);
        let facing_dot = air.add(facing_dx, facing_dy);
        let facing = air.less(Value::constant(0), facing_dot);
        let alive = air.less(Value::constant(0), inputs[HEALTH]);
        let before = air.less(inputs[ATTACKER], inputs[VICTIM]);
        let after = air.less(inputs[VICTIM], inputs[ATTACKER]);
        let different = air.or(before, after);
        let guard = boolean_and(&mut air, inputs[GUARDING], different);
        let guard = boolean_and(&mut air, guard.value(), facing);
        let guard = boolean_and(&mut air, guard.value(), alive);
        let early = air.less(inputs[GUARD_TICKS], Value::constant(9));
        let below_twenty = air.less(inputs[STAMINA], Value::constant(20));
        let enough_for_parry = air.not(below_twenty);
        let parry = boolean_and(&mut air, guard.value(), early);
        let parry = boolean_and(&mut air, parry.value(), enough_for_parry);
        let no_parry = air.not(parry.value());
        let below_ten = air.less(inputs[STAMINA], Value::constant(10));
        let enough_for_half = air.not(below_ten);
        let half = boolean_and(&mut air, guard.value(), no_parry);
        let half = boolean_and(&mut air, half.value(), enough_for_half);
        let rounded_damage = air.add_constant(inputs[DAMAGE], 1);
        let half_damage = air.divide(rounded_damage, 2);
        let ordinary_damage = select_v1(&mut air, half, half_damage, inputs[DAMAGE])?;
        let effective_damage = select_v1(&mut air, parry, Value::constant(0), ordinary_damage)?;
        let dealt = air.minimum(effective_damage, inputs[HEALTH]);
        air.equate(inputs[DEALT], dealt);
        let next_health = air.sub(inputs[HEALTH], dealt);
        air.equate(inputs[NEXT_HEALTH], next_health);
        let half_cost = select_v1(&mut air, half, Value::constant(10), Value::constant(0))?;
        let stamina_cost = select_v1(&mut air, parry, Value::constant(20), half_cost)?;
        let next_stamina = air.sub(inputs[STAMINA], stamina_cost);
        air.equate(inputs[NEXT_STAMINA], next_stamina);
        let zero_health = air.less(inputs[NEXT_HEALTH], Value::constant(1));
        let lethal = boolean_and(&mut air, alive, zero_health);
        air.equate(inputs[LETHAL], lethal.value());
        Ok(Self {
            air,
            inputs,
            facing_dot,
            parried: parry.value(),
            halved: half.value(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        execution_proofs::integer_air::{Source, field},
        privacy_engines::transparent_stark::GoldilocksFieldV1 as F,
    };

    fn column(value: Value) -> usize {
        let Source::Column(index) = value.source else {
            panic!("expected witness column")
        };
        index
    }
    fn accepts(air: &ArenaDamageAirV1, inputs: &[i64; INPUT_COUNT]) -> bool {
        let row = air
            .air
            .witness(inputs, &[])
            .into_iter()
            .map(field)
            .collect::<Vec<_>>();
        air.air
            .residues(&row, &row, &[])
            .iter()
            .all(|residue| *residue == F::ZERO)
    }
    fn input(health: i64, stamina: i64, damage: i64, guard_ticks: i64) -> [i64; INPUT_COUNT] {
        [
            health,
            stamina,
            damage,
            1,
            guard_ticks,
            0,
            1,
            32767,
            0,
            1000,
            0,
            0,
            0,
            health,
            stamina,
            0,
            0,
        ]
    }
    fn outcome(
        mut row: [i64; INPUT_COUNT],
        health: i64,
        stamina: i64,
        dealt: i64,
        lethal: i64,
    ) -> [i64; INPUT_COUNT] {
        row[NEXT_HEALTH] = health;
        row[NEXT_STAMINA] = stamina;
        row[DEALT] = dealt;
        row[LETHAL] = lethal;
        row
    }

    #[test]
    fn damage_parry_thresholds_and_overkill_follow_reference_rules() {
        let air = ArenaDamageAirV1::compile().unwrap();
        let mut cases = vec![
            outcome(input(50, 20, 85, 8), 50, 0, 0, 0),
            outcome(input(50, 20, 85, 9), 7, 10, 43, 0),
            outcome(input(50, 19, 85, 8), 7, 9, 43, 0),
            outcome(input(50, 10, 84, 8), 8, 0, 42, 0),
            outcome(input(50, 9, 85, 8), 0, 9, 50, 1),
            outcome(input(1, 10, 1, 65535), 0, 0, 1, 1),
            outcome(input(0, 20, 85, 0), 0, 20, 0, 0),
            // The reference consumes defensive stamina for a zero-damage event too.
            outcome(input(50, 20, 0, 0), 50, 0, 0, 0),
        ];
        for (index, value) in [
            (GUARDING, 0),
            (ATTACKER, 1),
            (FACING_X, -32767),
            (FACING_X, 0),
        ] {
            let mut row = outcome(input(50, 100, 85, 1), 0, 100, 50, 1);
            row[index] = value;
            cases.push(row);
        }
        // Dot-product y component matters independently; positive x alone does not authorize parry.
        let mut row = outcome(input(50, 100, 85, 1), 0, 100, 50, 1);
        row[FACING_Y] = -32767;
        row[ATTACKER_Y] = 1001;
        cases.push(row);
        for row in cases {
            assert!(accepts(&air, &row), "reference boundary {row:?}");
        }
    }

    #[test]
    fn forged_lethal_stamina_damage_and_facing_witnesses_are_rejected() {
        let air = ArenaDamageAirV1::compile().unwrap();
        let legal = outcome(input(50, 20, 85, 8), 50, 0, 0, 0);
        assert!(accepts(&air, &legal));
        for (index, forged) in [
            (LETHAL, 1),
            (NEXT_HEALTH, 0),
            (NEXT_STAMINA, 20),
            (DEALT, 50),
            (FACING_X, -32767),
            (ATTACKER, 1),
            (GUARDING, 0),
            (GUARD_TICKS, 9),
            (STAMINA, 19),
        ] {
            let mut bad = legal;
            bad[index] = forged;
            assert!(!accepts(&air, &bad), "forged input/claim {index}={forged}");
        }
        let witness = air
            .air
            .witness(&legal, &[])
            .into_iter()
            .map(field)
            .collect::<Vec<_>>();
        for value in [
            air.inputs[LETHAL],
            air.inputs[NEXT_STAMINA],
            air.inputs[DEALT],
            air.facing_dot,
            air.parried,
            air.halved,
        ] {
            let mut forged = witness.clone();
            forged[column(value)] = forged[column(value)].add(F::ONE);
            assert!(
                air.air
                    .residues(&forged, &forged, &[])
                    .iter()
                    .any(|r| *r != F::ZERO),
                "changed polynomial witness column {}",
                column(value)
            );
        }
    }

    #[test]
    fn range_and_boolean_equations_reject_outside_domain_assignments() {
        let air = ArenaDamageAirV1::compile().unwrap();
        let legal = outcome(input(50, 20, 85, 8), 50, 0, 0, 0);
        for (index, invalid) in [
            (HEALTH, 151),
            (HEALTH, -1),
            (STAMINA, 101),
            (DAMAGE, 86),
            (GUARDING, 2),
            (LETHAL, 2),
            (GUARD_TICKS, 65536),
            (ATTACKER, 12),
            (FACING_X, 32768),
            (FACING_X, -32768),
            (ATTACKER_X, 24001),
            (VICTIM_Y, -24001),
        ] {
            let mut bad = legal;
            bad[index] = invalid;
            assert!(
                !accepts(&air, &bad),
                "out-of-domain input {index}={invalid}"
            );
        }
    }
}
