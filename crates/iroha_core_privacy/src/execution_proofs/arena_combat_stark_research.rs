//! Test-only composition over two FFA players after prepare/abilities.
//!
//! The open arena has no solids or projectiles and at most one already-present
//! ward per owner. Both attacks/rays are gathered before ordered damage and
//! appended stance ripostes. Public intermediate claims are each constrained,
//! not trusted simulation results. This is not a full tick, admitted controls,
//! authenticated World state, death/allocation processing or a registered profile.

use super::{
    arena_aim_air::{quarter_turn_v1, sine_v1},
    arena_attack_air::attack_transition_v1,
    arena_staged_hit_air::{
        self as hit, ArenaHitOutputV1, ArenaHitPlayerV1, ArenaHitSnapshotV1, StagedArenaHitAirV1,
    },
    integer_air::{IntegerAirV1, PackedIntegerAirV1, Source, Value, field},
};
use crate::privacy_engines::transparent_stark::GoldilocksFieldV1 as F;

const KIND: [i64; 18] = [0, 1, 0, 1, 0, 1, 0, 2, 0, 1, 0, 1, 0, 1, 1, 2, 2, 1];
const DAMAGE: [i64; 18] = [
    60, 22, 40, 12, 35, 65, 80, 65, 45, 20, 30, 18, 50, 10, 85, 85, 28, 15,
];
const RANGE: [i64; 18] = [
    2300, 45000, 3000, 26000, 1800, 70000, 2100, 40000, 2000, 38000, 1700, 38000, 3400, 19000,
    55000, 50000, 22000, 42000,
];
const ATTACK_BOUNDS: [(i64, i64); 13] = [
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
const ATTACK_OUTPUT_BOUNDS: [(i64, i64); 9] = [
    (0, 65535),
    (0, 65535),
    (0, 65535),
    (0, 65535),
    (0, 255),
    (0, 100),
    (0, 65535),
    (0, 1),
    (0, 255),
];
// Per original slot: health, stamina, ability cooldown, attack cooldown,
// stance ticks, batch-local negated flag, alive (death processing is later).
const STATE_BOUNDS: [(i64, i64); 7] = [
    (0, 150),
    (0, 100),
    (0, 65535),
    (0, 65535),
    (0, 65535),
    (0, 1),
    (0, 1),
];
const DATA: usize = 64;
const OUT: usize = 128;
const ATTACK: usize = 2 * hit::STAGES;
const SIN: usize = ATTACK + 1;
const COS: usize = SIN + 1;
const CONTACT_ONE: usize = COS + 1;
const CONTACT_ZERO: usize = CONTACT_ONE + 1;
const FINISH: usize = CONTACT_ZERO + 1;
const PAD: usize = FINISH + 1;
const STAGES: usize = PAD + 1;
const SELECTORS: usize = 160;
const FIXED: usize = SELECTORS + STAGES;
const ROWS: usize = 8192;

#[derive(Clone, Debug)]
struct Player {
    attack: [i64; 13],
    position: [i64; 3],
    yaw: u16,
    pitch: i16,
    health: i64,
    ability_cooldown: u16,
    guard_ticks: u16,
    marked_ticks: u16,
}
#[derive(Clone, Copy, Debug)]
struct Ward {
    active: bool,
    position: [i64; 2],
    radius: i64,
}
#[derive(Clone, Debug)]
struct Statement {
    players: [Player; 2],
    wards: [Ward; 2],
    attack: [[i64; 9]; 2],
    // Exact yaw-only facing used by directional defense, separately constrained.
    facing: [[i64; 2]; 2],
    hits: [ArenaHitOutputV1; 2],
    // Four fixed ordered slots: primary 0, primary 1, riposte 0, riposte 1.
    // First 14 values are state; then riposte request and damage dealt.
    contacts: [[i64; 16]; 4],
    final_state: [i64; 14],
}

fn v(index: usize, low: i64, high: i64) -> Value {
    Value::fixed(index, low, high)
}
fn all(air: &mut IntegerAirV1, xs: &[Value]) -> Value {
    xs.iter()
        .copied()
        .fold(Value::constant(1), |a, b| air.and(a, b))
}
fn read(value: Value, row: &[i64], fixed: &[i64]) -> i64 {
    match value.source {
        Source::Column(i) => row[i],
        Source::Fixed(i) => fixed[i],
        Source::Constant(x) => x,
        Source::Next(_) => panic!("local program"),
    }
}
fn bind(air: &mut IntegerAirV1, values: &[Value], bounds: &[(i64, i64)]) {
    for (i, (value, (low, high))) in values.iter().zip(bounds).enumerate() {
        air.equate(*value, v(OUT + i, *low, *high));
    }
}
fn attack_program() -> (IntegerAirV1, Vec<Value>) {
    let mut air = IntegerAirV1::default();
    let inputs = std::array::from_fn(|i| v(DATA + i, ATTACK_BOUNDS[i].0, ATTACK_BOUNDS[i].1));
    let output = attack_transition_v1(&mut air, &inputs);
    bind(&mut air, &output, &ATTACK_OUTPUT_BOUNDS);
    (air, output.to_vec())
}
fn facing_program(cosine: bool) -> (IntegerAirV1, Vec<Value>) {
    let mut air = IntegerAirV1::default();
    let yaw = v(DATA, 0, 65535);
    let angle = if cosine {
        quarter_turn_v1(&mut air, yaw)
    } else {
        yaw
    };
    let output = sine_v1(&mut air, angle);
    bind(&mut air, &[output], &[(-32767, 32767)]);
    (air, vec![output])
}
fn contact_program(victim: usize) -> (IntegerAirV1, Vec<Value>) {
    let mut air = IntegerAirV1::default();
    let mut output: Vec<Value> = (0..14)
        .map(|i| v(DATA + i, STATE_BOUNDS[i % 7].0, STATE_BOUNDS[i % 7].1))
        .collect();
    let s = output.clone();
    let p = victim * 7;
    let a = (1 - victim) * 7;
    let zero = Value::constant(0);
    let alive = air.less(zero, s[p]);
    let active = air.and(v(DATA + 14, 0, 1), alive);
    let base = v(DATA + 15, 0, 90);
    let mark = air.less(zero, v(DATA + 22, 0, 65535));
    let bonus = air.divide(base, 4);
    let marked = air.add(base, bonus);
    let amount = air.select(mark, marked, base);
    let dx = v(DATA + 25, -48000, 48000);
    let dy = v(DATA + 26, -48000, 48000);
    let fx = air.mul(v(DATA + 23, -32767, 32767), dx);
    let fy = air.mul(v(DATA + 24, -32767, 32767), dy);
    let dot = air.add(fx, fy);
    let frontal = air.less(zero, dot);
    let no_penetration = air.not(v(DATA + 17, 0, 1));
    let defense = all(&mut air, &[active, frontal, no_penetration]);
    let stance = air.less(zero, s[p + 4]);
    let stance_negated = all(&mut air, &[defense, v(DATA + 16, 0, 1), stance]);
    let no_stance_negation = air.not(stance_negated);
    let guarding = all(&mut air, &[defense, no_stance_negation, v(DATA + 20, 0, 1)]);
    let early = air.less(v(DATA + 21, 0, 65535), Value::constant(9));
    let poor = air.less(s[p + 1], Value::constant(20));
    let enough = air.not(poor);
    let parry = all(&mut air, &[guarding, early, enough]);
    let no_parry = air.not(parry);
    let poor_half = air.less(s[p + 1], Value::constant(10));
    let enough_half = air.not(poor_half);
    let half = all(&mut air, &[guarding, no_parry, enough_half]);
    let rounded = air.add_constant(amount, 1);
    let half_damage = air.divide(rounded, 2);
    let remaining = air.select(half, half_damage, amount);
    let negated = air.or(stance_negated, parry);
    let remaining = air.select(negated, zero, remaining);
    let wx = v(DATA + 28, -48000, 48000);
    let wy = v(DATA + 29, -48000, 48000);
    let wx2 = air.mul(wx, wx);
    let wy2 = air.mul(wy, wy);
    let distance = air.add(wx2, wy2);
    let radius = v(DATA + 30, 0, 24000);
    let radius2 = air.mul(radius, radius);
    let outside = air.less(radius2, distance);
    let inside = air.not(outside);
    let ward = air.and(v(DATA + 27, 0, 1), inside);
    let ward_product = air.mul_constant(remaining, 35);
    let ward_reduction = air.divide(ward_product, 100);
    let ward_amount = air.sub(remaining, ward_reduction);
    let remaining = air.select(ward, ward_amount, remaining);
    let dealt = air.minimum(remaining, s[p]);
    let dealt = air.select(active, dealt, zero);
    output[p] = air.sub(s[p], dealt);
    let half_cost = air.select(half, Value::constant(10), zero);
    let cost = air.select(parry, Value::constant(20), half_cost);
    output[p + 1] = air.sub(s[p + 1], cost);
    let samurai = air.less(v(DATA + 19, 0, 5), Value::constant(1));
    let refund = air.and(parry, samurai);
    let reduced = air.sub_constant(s[p + 2], 120);
    let saturated = air.maximum(reduced, zero);
    output[p + 2] = air.select(refund, saturated, s[p + 2]);
    let stagger = all(&mut air, &[parry, v(DATA + 16, 0, 1), v(DATA + 18, 0, 1)]);
    let delayed = air.add_constant(s[a + 3], 30);
    let saturated = air.minimum(delayed, Value::constant(65535));
    output[a + 3] = air.select(stagger, saturated, s[a + 3]);
    output[p + 5] = air.or(s[p + 5], stance_negated);
    let first = air.not(s[p + 5]);
    let target_living = air.less(zero, s[a]);
    let dx2 = air.mul(dx, dx);
    let dy2 = air.mul(dy, dy);
    let range2 = air.add(dx2, dy2);
    let far = air.less(Value::constant(9_000_000), range2);
    let close = air.not(far);
    // No solids exist in this component's admitted geometry, hence no hidden
    // host-selected visibility predicate is accepted for the riposte.
    let riposte = all(
        &mut air,
        &[stance_negated, first, target_living, s[a + 6], close],
    );
    output.push(riposte);
    output.push(dealt);
    let mut bounds: Vec<_> = (0..14).map(|i| STATE_BOUNDS[i % 7]).collect();
    bounds.extend([(0, 1), (0, 150)]);
    bind(&mut air, &output, &bounds);
    (air, output)
}
fn finish_program() -> (IntegerAirV1, Vec<Value>) {
    let mut air = IntegerAirV1::default();
    let mut output: Vec<_> = (0..14)
        .map(|i| v(DATA + i, STATE_BOUNDS[i % 7].0, STATE_BOUNDS[i % 7].1))
        .collect();
    for p in [0, 7] {
        output[p + 4] = air.select(output[p + 5], Value::constant(0), output[p + 4]);
    }
    let bounds: Vec<_> = (0..14).map(|i| STATE_BOUNDS[i % 7]).collect();
    bind(&mut air, &output, &bounds);
    (air, output)
}

impl Statement {
    fn attack_fixed(&self, slot: usize) -> Vec<i64> {
        let mut f = vec![0; FIXED];
        f[DATA..DATA + 13].copy_from_slice(&self.players[slot].attack);
        f[OUT..OUT + 9].copy_from_slice(&self.attack[slot]);
        f
    }
    fn facing_fixed(&self, slot: usize, cosine: bool) -> Vec<i64> {
        let mut f = vec![0; FIXED];
        f[DATA] = i64::from(self.players[slot].yaw);
        f[OUT] = self.facing[slot][usize::from(!cosine)];
        f
    }
    fn gathered(&self) -> [i64; 14] {
        let mut s = [0; 14];
        for slot in 0..2 {
            let p = &self.players[slot];
            let o = &self.attack[slot];
            s[slot * 7..slot * 7 + 7].copy_from_slice(&[
                p.health,
                o[5],
                i64::from(p.ability_cooldown),
                o[2],
                p.attack[1],
                0,
                p.attack[0],
            ]);
        }
        s
    }
    fn snapshot(&self, slot: usize) -> ArenaHitSnapshotV1 {
        let weapon = self.attack[slot][8] as usize;
        ArenaHitSnapshotV1 {
            team_mode: false,
            melee: KIND[weapon] == 0,
            allies: false,
            range_mm: RANGE[weapon],
            yaw: self.players[slot].yaw,
            pitch: self.players[slot].pitch,
            players: (0..2)
                .map(|i| ArenaHitPlayerV1 {
                    position: self.players[i].position,
                    team: i as u8,
                    alive: self.players[i].attack[0] != 0,
                    protection: if i <= slot {
                        self.attack[i][6]
                    } else {
                        self.players[i].attack[12]
                    } as u16,
                })
                .collect(),
            walls: vec![],
            entities: vec![],
        }
    }
    fn contact_fixed(&self, index: usize) -> Vec<i64> {
        let mut f = vec![0; FIXED];
        let before = if index == 0 {
            self.gathered()
        } else {
            self.contacts[index - 1][..14].try_into().unwrap()
        };
        f[DATA..DATA + 14].copy_from_slice(&before);
        let primary = index < 2;
        let source = if primary { index } else { 3 - index };
        let victim = 1 - source;
        let p = &self.players[victim];
        let weapon = if primary && self.attack[source][7] != 0 {
            self.attack[source][8] as usize
        } else {
            0
        };
        let active = if primary {
            i64::from(self.attack[source][7] != 0 && self.hits[source].kind == 3)
        } else {
            self.contacts[index - 2][14]
        };
        let w = self.wards[victim];
        f[DATA + 14..DATA + 31].copy_from_slice(&[
            active,
            if primary { DAMAGE[weapon] } else { 90 },
            i64::from(primary),
            i64::from(primary && weapon == 14),
            i64::from(primary && KIND[weapon] == 0),
            p.attack[2],
            p.attack[7],
            i64::from(p.guard_ticks),
            i64::from(p.marked_ticks),
            self.facing[victim][0],
            self.facing[victim][1],
            self.players[source].position[0] - p.position[0],
            self.players[source].position[1] - p.position[1],
            i64::from(w.active),
            w.position[0] - p.position[0],
            w.position[1] - p.position[1],
            w.radius,
        ]);
        f[OUT..OUT + 16].copy_from_slice(&self.contacts[index]);
        f
    }
    fn finish_fixed(&self) -> Vec<i64> {
        let mut f = vec![0; FIXED];
        f[DATA..DATA + 14].copy_from_slice(&self.contacts[3][..14]);
        f[OUT..OUT + 14].copy_from_slice(&self.final_state);
        f
    }
    fn validate(&self) -> Result<(), String> {
        let check = |xs: &[i64], bs: &[(i64, i64)]| {
            xs.iter()
                .zip(bs)
                .all(|(x, (lo, hi))| (lo..=hi).contains(&x))
        };
        for slot in 0..2 {
            let p = &self.players[slot];
            let o = &self.attack[slot];
            let w = self.wards[slot];
            if !check(&p.attack, &ATTACK_BOUNDS)
                || !check(o, &ATTACK_OUTPUT_BOUNDS)
                || !(p.attack[10] < 18 || p.attack[10] == 255)
                || !(0..=150).contains(&p.health)
                || (p.attack[0] != 0) != (p.health > 0)
                || !p.position.iter().all(|x| (-24000..=24000).contains(x))
                || !(-16384..=16384).contains(&p.pitch)
                || !w.position.iter().all(|x| (-24000..=24000).contains(x))
                || !(0..=24000).contains(&w.radius)
                || !self.facing[slot]
                    .iter()
                    .all(|x| (-32767..=32767).contains(x))
                || !(0..=(1 << 20)).contains(&self.hits[slot].fraction_q20)
                || (self.hits[slot].kind == 0 && self.hits[slot] != no_hit())
            {
                return Err("noncanonical combat boundary".into());
            }
            if o[7] == 0 {
                if o[8] != 255 || self.hits[slot] != no_hit() {
                    return Err("inactive attack carries a hit".into());
                }
            } else {
                if o[8] >= 18 || KIND[o[8] as usize] == 2 {
                    return Err("this component admits only rays".into());
                }
                if !matches!(self.hits[slot].kind, 0 | 3)
                    || (self.hits[slot].kind == 3 && self.hits[slot].identity != 1 - slot as u32)
                {
                    return Err("open two-player ray has a foreign contact".into());
                }
            }
        }
        let bounds: Vec<_> = (0..14).map(|i| STATE_BOUNDS[i % 7]).collect();
        for step in &self.contacts {
            if !check(&step[..14], &bounds)
                || !(0..=1).contains(&step[14])
                || !(0..=150).contains(&step[15])
            {
                return Err("noncanonical contact claim".into());
            }
        }
        if !check(&self.final_state, &bounds) {
            return Err("noncanonical final claim".into());
        }
        Ok(())
    }
    fn values(&self) -> Vec<i64> {
        let mut xs = vec![];
        for slot in 0..2 {
            let p = &self.players[slot];
            let w = self.wards[slot];
            let h = self.hits[slot];
            xs.extend(p.attack);
            xs.extend(p.position);
            xs.extend([
                i64::from(p.yaw),
                i64::from(p.pitch),
                p.health,
                i64::from(p.ability_cooldown),
                i64::from(p.guard_ticks),
                i64::from(p.marked_ticks),
            ]);
            xs.extend([i64::from(w.active), w.position[0], w.position[1], w.radius]);
            xs.extend(self.attack[slot]);
            xs.extend(self.facing[slot]);
            xs.extend([i64::from(h.kind), i64::from(h.identity), h.fraction_q20]);
        }
        for contact in self.contacts {
            xs.extend(contact);
        }
        xs.extend(self.final_state);
        xs
    }
}
fn no_hit() -> ArenaHitOutputV1 {
    ArenaHitOutputV1 {
        kind: 0,
        identity: 0,
        fraction_q20: 0,
    }
}
fn evaluate(program: (IntegerAirV1, Vec<Value>), fixed: &[i64]) -> Vec<i64> {
    let (air, outputs) = program;
    let row = air.witness(&[], fixed);
    outputs.into_iter().map(|v| read(v, &row, fixed)).collect()
}
fn derive(players: [Player; 2], wards: [Ward; 2]) -> Result<Statement, String> {
    let mut s = Statement {
        players,
        wards,
        attack: [[0; 9]; 2],
        facing: [[0; 2]; 2],
        hits: [no_hit(); 2],
        contacts: [[0; 16]; 4],
        final_state: [0; 14],
    };
    for slot in 0..2 {
        s.attack[slot] = evaluate(attack_program(), &s.attack_fixed(slot))
            .try_into()
            .unwrap();
        for cosine in [false, true] {
            s.facing[slot][usize::from(!cosine)] =
                evaluate(facing_program(cosine), &s.facing_fixed(slot, cosine))[0];
        }
        if s.attack[slot][7] != 0 {
            let snapshot = s.snapshot(slot);
            let graph = StagedArenaHitAirV1::compile(2, 0, 0, slot).map_err(str::to_owned)?;
            s.hits[slot] = graph
                .witness(&snapshot, graph.minimum_rows())
                .map_err(str::to_owned)?
                .1;
        }
    }
    for index in 0..4 {
        let victim = if index < 2 { 1 - index } else { index - 2 };
        s.contacts[index] = evaluate(contact_program(victim), &s.contact_fixed(index))
            .try_into()
            .unwrap();
    }
    s.final_state = evaluate(finish_program(), &s.finish_fixed())
        .try_into()
        .unwrap();
    s.validate()?;
    Ok(s)
}

struct Compiled {
    packed: PackedIntegerAirV1,
    hit_inputs: Vec<[Value; hit::CARRY]>,
    hit_outputs: Vec<[Value; hit::CARRY]>,
    fixed: Vec<Vec<i64>>,
    schedule: Vec<usize>,
}
impl Compiled {
    fn new(s: &Statement) -> Result<Self, String> {
        s.validate()?;
        let mut programs = vec![];
        let mut inputs = vec![];
        let mut outputs = vec![];
        for slot in 0..2 {
            for stage in 0..hit::STAGES {
                let (program, input, output) = hit::stage_program(stage, slot);
                programs.push(program);
                inputs.push(input);
                outputs.push(output);
            }
        }
        programs.extend([
            attack_program().0,
            facing_program(false).0,
            facing_program(true).0,
            contact_program(1).0,
            contact_program(0).0,
            finish_program().0,
            IntegerAirV1::default(),
        ]);
        let mut c = Self {
            packed: PackedIntegerAirV1::new(programs),
            hit_inputs: inputs,
            hit_outputs: outputs,
            fixed: vec![],
            schedule: vec![],
        };
        for slot in 0..2 {
            c.push(SIN, s.facing_fixed(slot, false));
            c.push(COS, s.facing_fixed(slot, true));
        }
        for slot in 0..2 {
            c.push(ATTACK, s.attack_fixed(slot));
            if s.attack[slot][7] != 0 {
                let snapshot = s.snapshot(slot);
                let graph = StagedArenaHitAirV1::compile(2, 0, 0, slot).map_err(str::to_owned)?;
                for row in 0..graph.minimum_rows() {
                    let child =
                        graph.fixed_values(&snapshot, s.hits[slot], row, graph.minimum_rows());
                    let stage = graph.schedule().get(row).map_or(hit::STAGES - 1, |x| x.0);
                    let mut f = vec![0; FIXED];
                    f[..child.len()].copy_from_slice(&child);
                    c.push(slot * hit::STAGES + stage, f);
                }
            }
        }
        for index in 0..4 {
            c.push(
                if matches!(index, 0 | 3) {
                    CONTACT_ONE
                } else {
                    CONTACT_ZERO
                },
                s.contact_fixed(index),
            );
        }
        c.push(FINISH, s.finish_fixed());
        while c.schedule.len() < ROWS {
            c.push(PAD, vec![0; FIXED]);
        }
        Ok(c)
    }
    fn push(&mut self, stage: usize, mut fixed: Vec<i64>) {
        fixed[SELECTORS + stage] = 1;
        self.schedule.push(stage);
        self.fixed.push(fixed);
    }
    fn width(&self) -> usize {
        hit::CARRY + self.packed.width()
    }
    fn constraint_count(&self) -> usize {
        self.packed.constraint_count()
            + hit::CARRY * (2 * hit::STAGES + 3)
            + 3
            + self.packed.width()
    }
    fn witness(&self) -> Vec<Vec<F>> {
        let mut trace = Vec::with_capacity(ROWS);
        let mut carry = [0; hit::CARRY];
        for row in 0..ROWS {
            let stage = self.schedule[row];
            let fixed = &self.fixed[row];
            if fixed[hit::FIRST] != 0 {
                carry = [0; hit::CARRY];
                carry[25] = (1 << 20) + 1;
            }
            if stage >= ATTACK {
                carry = [0; hit::CARRY];
            }
            let bank = self
                .packed
                .witness(stage, if stage < ATTACK { &carry } else { &[] }, fixed);
            let mut values = carry.iter().copied().map(field).collect::<Vec<_>>();
            values.extend(bank.iter().copied().map(field));
            trace.push(values);
            if stage < ATTACK {
                for i in 0..hit::CARRY {
                    carry[i] =
                        self.packed
                            .read_integer(stage, self.hit_outputs[stage][i], &bank, fixed);
                }
            }
        }
        trace
    }
    fn residues(&self, current: &[F], next: &[F], fixed: &[F]) -> Vec<F> {
        let bank = &current[hit::CARRY..];
        let gates = &fixed[SELECTORS..];
        let mut out = self.packed.residues(bank, fixed, gates);
        let normal = gates[ATTACK..].iter().fold(F::ZERO, |a, b| a.add(*b));
        for i in 0..hit::CARRY {
            let mut expected = F::ZERO;
            for stage in 0..ATTACK {
                let input = self
                    .packed
                    .read(stage, self.hit_inputs[stage][i], bank, fixed);
                out.push(gates[stage].mul(input.sub(current[i])));
                let output = self
                    .packed
                    .read(stage, self.hit_outputs[stage][i], bank, fixed);
                expected = expected.add(gates[stage].mul(output));
            }
            out.push(fixed[hit::TRANSITION].mul(next[i].sub(expected)));
            out.push(fixed[hit::FIRST].mul(current[i].sub(if i == 25 {
                field((1 << 20) + 1)
            } else {
                F::ZERO
            })));
            out.push(normal.mul(current[i]));
        }
        for (i, claim) in [26, 27, 28]
            .into_iter()
            .zip(&fixed[hit::FIXED - 3..hit::FIXED])
        {
            out.push(fixed[hit::FINAL].mul(current[i].sub(*claim)));
        }
        for value in bank {
            out.push(gates[PAD].mul(*value));
        }
        out
    }
}

use super::stark::{
    aggregate_stark::{
        AggregateProofLayoutV1, AggregateStarkDomainsV1, AggregateStarkParametersV1,
        AggregateTraceGroupLayoutV1, maximum_encoded_proof_with_deep_bytes_v1,
    },
    proof_managed_note_stark::{
        NOTE_COPY_AUX_WIDTH_V1, NOTE_COPY_FIXED_WIDTH_V1, NOTE_COPY_WIDTH_V1, NoteCopyCellPolicyV1,
        NoteCopyChallengesV1, NoteCopyScheduleV1, ProofManagedNoteStarkAdapterV1,
        ProofManagedNoteStarkErrorV1 as Error, ProofManagedNoteStarkProtocolV1,
        prove_proof_managed_note_stark_v1, verify_proof_managed_note_stark_v1,
    },
    transparent_stark::{
        GoldilocksDigest384V1, TransparentStarkDigestContextV1, TransparentTranscriptV1,
        goldilocks_digest384_frame_v1,
    },
};
use sha2::{Digest, Sha256};

const TRACE_LOG: u8 = 13;
const TRACE_SIZE: usize = 1 << TRACE_LOG;
const MAX_PROOF_BYTES: usize = 4 * 1024 * 1024;
const CONTEXT: TransparentStarkDigestContextV1 =
    TransparentStarkDigestContextV1::execution_v1(b"arena-composed-contact-research-v1");
const DESCRIPTOR: &[u8] = b"unregistered-arena-two-player-open-ffa-contact-v1:post-prepare-and-ability-boundary:two-fixed-slots:owner-wards:ray-only:gather-both-before-damage:ordered-primary-and-riposte:mark-defense-ward:refund-stagger:trace=8192:degree=4:queries=136:lde=8:no-admitted-controls:no-full-world:no-deaths:no-allocations:no-registration";
const DOMAINS: AggregateStarkDomainsV1 = AggregateStarkDomainsV1 {
    digest_context: CONTEXT,
    base_leaf: b"arena-composed-contact-base-leaf-v1",
    base_node: b"arena-composed-contact-base-node-v1",
    aux_leaf: b"arena-composed-contact-aux-leaf-v1",
    aux_node: b"arena-composed-contact-aux-node-v1",
    composition_leaf: b"arena-composed-contact-composition-leaf-v1",
    composition_node: b"arena-composed-contact-composition-node-v1",
    fri_leaf: b"arena-composed-contact-fri-leaf-v1",
    fri_node: b"arena-composed-contact-fri-node-v1",
    layout_label: b"arena-composed-contact-layout-v1",
    base_root_label: b"arena-composed-contact-base-root-v1",
    aux_root_label: b"arena-composed-contact-aux-root-v1",
    composition_root_label: b"arena-composed-contact-composition-root-v1",
    fri_root_label: b"arena-composed-contact-fri-root-v1",
    fri_beta_label: b"arena-composed-contact-fri-beta-v1",
    query_seed: b"arena-composed-contact-query-seed-v1",
};

struct Adapter {
    statement: Statement,
    compiled: Compiled,
}
impl Adapter {
    fn new(statement: &Statement) -> Result<Self, String> {
        Ok(Self {
            statement: statement.clone(),
            compiled: Compiled::new(statement)?,
        })
    }
    fn maximum_wire_bytes(&self) -> Result<usize, String> {
        let protocol = self.protocol_v1();
        protocol.validate().map_err(|e| e.to_string())?;
        let layout = AggregateProofLayoutV1::new(
            protocol.parameters,
            vec![AggregateTraceGroupLayoutV1 {
                native_trace_log2: TRACE_LOG,
                segment_instances: 1,
                base_width: self.base_width_v1(),
                aux_width: NOTE_COPY_AUX_WIDTH_V1,
            }],
        )
        .map_err(|e| e.to_string())?;
        maximum_encoded_proof_with_deep_bytes_v1(protocol.parameters, &layout)
            .map_err(|e| e.to_string())
    }
    fn columns(&self) -> Vec<Vec<F>> {
        let rows = self.compiled.witness();
        let mut columns = vec![vec![F::ZERO; ROWS]; self.base_width_v1()];
        for (r, row) in rows.into_iter().enumerate() {
            for (column, value) in columns[NOTE_COPY_WIDTH_V1..].iter_mut().zip(row) {
                column[r] = value;
            }
        }
        columns
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Instant};

    fn player(slot: usize) -> Player {
        Player {
            attack: [1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 100, 0],
            position: [slot as i64 * 1800, 0, 0],
            yaw: if slot == 0 { 0 } else { 32768 },
            pitch: 0,
            health: 150,
            ability_cooldown: 240,
            guard_ticks: 0,
            marked_ticks: 0,
        }
    }
    fn wards() -> [Ward; 2] {
        [
            Ward {
                active: false,
                position: [0, 0],
                radius: 2000,
            },
            Ward {
                active: false,
                position: [1800, 0],
                radius: 2000,
            },
        ]
    }
    fn fixture(name: &str) -> Statement {
        let mut players = [player(0), player(1)];
        let mut ward = wards();
        match name {
            "parry" => {
                players[1].attack[7] = 1;
                players[1].guard_ticks = 8;
            }
            "marked-ward" => {
                players[1].attack[7] = 1;
                players[1].guard_ticks = 9;
                players[1].marked_ticks = 1;
                ward[1].active = true;
            }
            "simultaneous" => {
                players[0].health = 60;
                players[1].health = 60;
            }
            "stance" => {
                players[1].attack[1] = 2;
            }
            "plasma" => {
                players[0].attack[3] = 14;
                players[0].attack[5] = 3;
                players[0].attack[9] = 24;
                players[0].attack[10] = 14;
                players[1].attack[7] = 1;
                players[1].guard_ticks = 8;
                ward[1].active = true;
            }
            _ => panic!("fixture"),
        }
        derive(players, ward).unwrap()
    }
    fn accepts(s: &Statement, trace: &[Vec<F>]) -> bool {
        let Ok(graph) = Compiled::new(s) else {
            return false;
        };
        (0..ROWS).all(|r| {
            let fixed: Vec<_> = graph.fixed[r].iter().copied().map(field).collect();
            let residues = graph.residues(&trace[r], &trace[(r + 1) % ROWS], &fixed);
            assert_eq!(residues.len(), graph.constraint_count());
            residues.iter().all(|x| *x == F::ZERO)
        })
    }
    #[test]
    fn captured_canonical_gather_and_damage_observations_match() {
        let fixture = include_str!("../../tests/fixtures/arena_combat_reference.txt");
        assert_eq!(
            format!("{:x}", Sha256::digest(fixture.as_bytes())),
            "d93054f16a148544b0a4d5d043667b005c6bd2303cb6436010f092dad782a423"
        );
        let mut count = 0;
        for (line, row) in fixture.lines().enumerate() {
            let xs: Vec<i64> = row.split_whitespace().map(|x| x.parse().unwrap()).collect();
            assert_eq!(xs.len(), 84);
            let players = std::array::from_fn(|slot| {
                let v = &xs[22 * slot..22 * slot + 22];
                Player {
                    attack: v[..13].try_into().unwrap(),
                    position: v[13..16].try_into().unwrap(),
                    yaw: u16::try_from(v[16]).unwrap(),
                    pitch: i16::try_from(v[17]).unwrap(),
                    health: v[18],
                    ability_cooldown: u16::try_from(v[19]).unwrap(),
                    guard_ticks: u16::try_from(v[20]).unwrap(),
                    marked_ticks: u16::try_from(v[21]).unwrap(),
                }
            });
            let wards = std::array::from_fn(|slot| {
                let v = &xs[44 + 4 * slot..48 + 4 * slot];
                Ward {
                    active: v[0] != 0,
                    position: [v[1], v[2]],
                    radius: v[3],
                }
            });
            let s = derive(players, wards).unwrap();
            let mut observed = Vec::new();
            for attack in s.attack {
                observed.extend(attack);
            }
            for hit in s.hits {
                observed.push(i64::from(hit.kind == 3));
            }
            for slot in 0..2 {
                for field in [0, 1, 2, 3, 4, 6] {
                    observed.push(s.final_state[slot * 7 + field]);
                }
            }
            assert_eq!(observed, &xs[52..], "canonical observation {line}");
            count += 1;
        }
        assert_eq!(count, 211);
    }
    #[test]
    fn noncanonical_hit_claims_are_rejected_before_trace_construction() {
        let s = fixture("parry");
        for fraction in [-1, (1 << 20) + 1, i64::MIN, i64::MAX] {
            let mut changed = s.clone();
            changed.hits[0].fraction_q20 = fraction;
            assert!(Adapter::new(&changed).is_err());
        }
        for hit in [
            ArenaHitOutputV1 {
                kind: 0,
                identity: 1,
                fraction_q20: 0,
            },
            ArenaHitOutputV1 {
                kind: 0,
                identity: 0,
                fraction_q20: 1,
            },
            ArenaHitOutputV1 {
                kind: 3,
                identity: 0,
                fraction_q20: 0,
            },
        ] {
            let mut changed = s.clone();
            changed.hits[0] = hit;
            assert!(Adapter::new(&changed).is_err());
        }
    }
    #[test]
    fn composed_arithmetic_preserves_current_defense_and_gather_order() {
        let p = fixture("parry");
        assert_eq!(&p.final_state[..4], &[150, 75, 240, 66]);
        assert_eq!(&p.final_state[7..11], &[150, 80, 120, 0]);
        let w = fixture("marked-ward");
        // 60 -> mark 75 -> late guard 38 -> ward 25; costs ten stamina.
        assert_eq!(&w.final_state[7..11], &[125, 90, 240, 0]);
        let both = fixture("simultaneous");
        assert_eq!(both.contacts[0][7], 0);
        assert_eq!(
            both.contacts[1][0], 0,
            "already-gathered dead attacker still hits"
        );
        assert_eq!((both.final_state[0], both.final_state[7]), (0, 0));
        let stance = fixture("stance");
        assert_eq!(stance.contacts[0][14], 1);
        assert_eq!(stance.contacts[2][15], 90);
        assert_eq!(
            (
                stance.final_state[0],
                stance.final_state[7],
                stance.final_state[11]
            ),
            (60, 150, 0)
        );
        let plasma = fixture("plasma");
        assert_eq!(
            &plasma.final_state[7..11],
            &[94, 100, 240, 0],
            "penetration bypasses parry before ward"
        );
        for s in [p, w, both, stance, plasma] {
            let graph = Compiled::new(&s).unwrap();
            let trace = graph.witness();
            assert!(accepts(&s, &trace));
        }
    }
    #[test]
    fn forged_contact_state_and_schedule_cannot_satisfy_the_composition() {
        for name in ["parry", "marked-ward", "simultaneous", "stance", "plasma"] {
            let s = fixture(name);
            let graph = Compiled::new(&s).unwrap();
            let trace = graph.witness();
            // Every public contact output, including preserved fields, is constrained.
            for contact in 0..4 {
                for field in 0..16 {
                    let mut changed = s.clone();
                    changed.contacts[contact][field] ^= 1;
                    assert!(
                        !accepts(&changed, &trace),
                        "{name}: contact={contact} field={field}"
                    );
                }
            }
            let mut reordered = s.clone();
            reordered.contacts.swap(0, 1);
            if reordered.contacts != s.contacts {
                assert!(!accepts(&reordered, &trace));
            }
            for field in [0, 1, 2, 3, 4, 7, 8, 9, 10, 11] {
                let mut changed = s.clone();
                changed.final_state[field] ^= 1;
                assert!(!accepts(&changed, &trace), "{name}: final field={field}");
            }
            let mut forged = trace.clone();
            let first_attack = graph
                .schedule
                .iter()
                .position(|stage| *stage == ATTACK)
                .unwrap();
            let first_contact = graph
                .schedule
                .iter()
                .position(|stage| *stage == CONTACT_ONE)
                .unwrap();
            forged.swap(first_attack, first_contact);
            assert!(
                !accepts(&s, &forged),
                "witness cannot move contact before gather"
            );
        }
    }
    #[test]
    fn native_layout_fits_the_unchanged_component_proof_cap() {
        let adapter = Adapter::new(&fixture("stance")).unwrap();
        let bytes = adapter.maximum_wire_bytes().unwrap();
        println!(
            "composed columns={} constraints={} fixed={} wire_bound={bytes}",
            adapter.compiled.width(),
            adapter.compiled.constraint_count(),
            FIXED
        );
        assert!(bytes <= MAX_PROOF_BYTES);
    }
    #[test]
    #[ignore = "explicit native composed-proof experiment; retains proofs and timings"]
    fn actual_composed_proofs_reject_forged_contact_state_and_order() {
        let directory = std::path::PathBuf::from(format!(
            "target/qualification/composed-contact/native-proofs-{}",
            std::process::id()
        ));
        fs::create_dir_all(directory.parent().unwrap()).unwrap();
        fs::create_dir(&directory).unwrap();
        fs::write(
            directory.join("source.sha256"),
            hex::encode(source_digest()),
        )
        .unwrap();
        for name in ["parry", "marked-ward", "simultaneous", "stance", "plasma"] {
            let s = fixture(name);
            let start = Instant::now();
            let proof = prove(&s).unwrap();
            let proving = start.elapsed();
            fs::write(directory.join(format!("{name}.proof")), &proof).unwrap();
            let start = Instant::now();
            verify(&s, &proof).unwrap();
            let verification = start.elapsed();
            let mut mutations = vec![];
            let mut changed = s.clone();
            changed.players[0].attack[4] ^= 1;
            mutations.push(changed);
            let mut changed = s.clone();
            changed.wards[1].radius += 1;
            mutations.push(changed);
            let mut changed = s.clone();
            changed.contacts.swap(0, 1);
            if changed.contacts != s.contacts {
                mutations.push(changed);
            }
            for (contact, field) in [(0, 8), (0, 9), (0, 3), (0, 14), (1, 0), (2, 15)] {
                let mut changed = s.clone();
                changed.contacts[contact][field] ^= 1;
                mutations.push(changed);
            }
            for changed in &mutations {
                assert!(verify(changed, &proof).is_err(), "{name}: forged statement");
            }
            let mut corrupted = proof.clone();
            let last = corrupted.len() - 1;
            corrupted[last] ^= 1;
            assert!(verify(&s, &corrupted).is_err());
            assert!(verify(&s, &proof[..proof.len() - 1]).is_err());
            let log = format!(
                "case={name}\nproof_bytes={}\nproof_sha256={:x}\nproving_seconds={:.6}\nverification_seconds={:.6}\nstatement_mutations_rejected={}\ncorrupt_and_truncated_rejected=2\n",
                proof.len(),
                Sha256::digest(&proof),
                proving.as_secs_f64(),
                verification.as_secs_f64(),
                mutations.len()
            );
            fs::write(directory.join(format!("{name}.txt")), &log).unwrap();
            println!("{log}");
        }
        // Recompute all following claims after one false transition. This
        // prevents mere disagreement between adjacent public claims from
        // being the only rejection reason: the false transition itself must
        // fail the actual native prover's constraint check.
        for (name, field, value) in [
            ("parry", 8, 100),       // no parry stamina cost
            ("parry", 9, 240),       // omitted Samurai cooldown refund
            ("parry", 3, 36),        // omitted melee stagger
            ("marked-ward", 7, 112), // ward reduction omitted after late guard
            ("stance", 14, 0),       // earned riposte suppressed
            ("simultaneous", 0, 0),  // victim order reversed
        ] {
            let mut changed = fixture(name);
            assert_ne!(changed.contacts[0][field], value);
            changed.contacts[0][field] = value;
            for index in 1..4 {
                let victim = if matches!(index, 0 | 3) { 1 } else { 0 };
                changed.contacts[index] =
                    evaluate(contact_program(victim), &changed.contact_fixed(index))
                        .try_into()
                        .unwrap();
            }
            changed.final_state = evaluate(finish_program(), &changed.finish_fixed())
                .try_into()
                .unwrap();
            let adapter = Adapter::new(&changed).unwrap();
            let result = prove_proof_managed_note_stark_v1(&adapter, &adapter.columns());
            assert_eq!(
                result.as_ref().unwrap_err(),
                &Error::Constraint,
                "{name}: false contact field {field}"
            );
            fs::write(
                directory.join(format!("invalid-{name}-{field}.txt")),
                format!("native_prover_rejected={:?}\n", result.unwrap_err()),
            )
            .unwrap();
        }
        let adapter = Adapter::new(&fixture("parry")).unwrap();
        let mut columns = adapter.columns();
        let attack = adapter
            .compiled
            .schedule
            .iter()
            .position(|s| *s == ATTACK)
            .unwrap();
        let contact = adapter
            .compiled
            .schedule
            .iter()
            .position(|s| *s == CONTACT_ONE)
            .unwrap();
        for column in &mut columns {
            column.swap(attack, contact);
        }
        let result = prove_proof_managed_note_stark_v1(&adapter, &columns);
        assert_eq!(
            result.as_ref().unwrap_err(),
            &Error::Constraint,
            "native prover must reject contact before gather"
        );
        fs::write(
            directory.join("invalid-witness-order.txt"),
            format!("native_prover_rejected={:?}\n", result.unwrap_err()),
        )
        .unwrap();
    }
}
fn source_digest() -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"iroha:unregistered-arena-composed-contact-source:v1\0");
    let sources: &[&[u8]] = &[
        include_bytes!("arena_combat_stark_research.rs"),
        include_bytes!("arena_attack_air.rs"),
        include_bytes!("arena_staged_hit_air.rs"),
        include_bytes!("arena_aim_air.rs"),
        include_bytes!("arena_geometry_air.rs"),
        include_bytes!("checked_integer_air.rs"),
        include_bytes!("integer_air.rs"),
        include_bytes!("stark/mod.rs"),
        include_bytes!("stark/transparent_stark.rs"),
        include_bytes!("stark/aggregate_stark.rs"),
        include_bytes!("stark/proof_managed_note_stark.rs"),
        include_bytes!("stark/proof_managed_note_stark_execution_fixed.rs"),
        include_bytes!("../privacy_engines/transparent_stark.rs"),
    ];
    for bytes in sources {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    hash.finalize().into()
}
fn prove(s: &Statement) -> Result<Vec<u8>, String> {
    let adapter = Adapter::new(s)?;
    if adapter.maximum_wire_bytes()? > MAX_PROOF_BYTES {
        return Err("composed component exceeds unchanged proof cap".into());
    }
    prove_proof_managed_note_stark_v1(&adapter, &adapter.columns()).map_err(|e| e.to_string())
}
fn verify(s: &Statement, proof: &[u8]) -> Result<(), String> {
    let adapter = Adapter::new(s)?;
    if proof.len() > MAX_PROOF_BYTES || adapter.maximum_wire_bytes()? > MAX_PROOF_BYTES {
        return Err("composed component exceeds unchanged proof cap".into());
    }
    verify_proof_managed_note_stark_v1(&adapter, proof).map_err(|e| e.to_string())
}

impl ProofManagedNoteStarkAdapterV1 for Adapter {
    type ProfileChallenges = ();
    fn protocol_v1(&self) -> ProofManagedNoteStarkProtocolV1 {
        ProofManagedNoteStarkProtocolV1 {
            parameters: AggregateStarkParametersV1 {
                proof_magic: *b"ACC1",
                proof_version: 1,
                security_lanes: 1,
                query_count: 136,
                blowup_log2: 3,
                terminal_log2: 10,
                terminal_degree_bound: 143,
                composition_degree_chunks: 4,
                minimum_trace_log2: TRACE_LOG,
                maximum_trace_log2: TRACE_LOG,
                maximum_trace_groups: 1,
                maximum_segment_instances: 1,
                maximum_base_columns_per_instance: self.base_width_v1(),
                maximum_aux_columns_per_instance: NOTE_COPY_AUX_WIDTH_V1,
                maximum_proof_bytes: MAX_PROOF_BYTES,
            },
            domains: DOMAINS,
            maximum_constraint_degree: 4,
            profile_binding_label: b"arena-composed-contact-profile-binding-v1",
            profile_descriptor: DESCRIPTOR,
            relation_layout_domain: b"arena-composed-contact-relation-layout-v1",
        }
    }
    fn public_input_digest_v1(&self) -> Result<GoldilocksDigest384V1, Error> {
        let values: Vec<u8> = self
            .statement
            .values()
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        goldilocks_digest384_frame_v1(
            CONTEXT,
            b"arena-composed-contact-public-statement-v1",
            b"statement",
            0,
            0,
            0,
            &[&source_digest(), &values],
        )
        .map_err(|_| Error::InvalidProfile)
    }
    fn trace_log2_v1(&self) -> u8 {
        TRACE_LOG
    }
    fn base_width_v1(&self) -> usize {
        NOTE_COPY_WIDTH_V1 + self.compiled.width()
    }
    fn profile_aux_width_v1(&self) -> usize {
        0
    }
    fn profile_fixed_width_v1(&self) -> usize {
        FIXED
    }
    fn profile_constraint_count_v1(&self) -> usize {
        self.compiled.constraint_count()
    }
    fn copy_schedule_v1(&self) -> Result<NoteCopyScheduleV1, Error> {
        Ok(NoteCopyScheduleV1 {
            policies: vec![[NoteCopyCellPolicyV1::Inactive; NOTE_COPY_WIDTH_V1]; TRACE_SIZE],
            sigma: (0..TRACE_SIZE)
                .map(|row| {
                    std::array::from_fn(|column| (row * NOTE_COPY_WIDTH_V1 + column + 1) as u32)
                })
                .collect(),
        })
    }
    fn profile_fixed_columns_v1(&self) -> Result<Vec<Vec<F>>, Error> {
        let mut columns = vec![Vec::with_capacity(TRACE_SIZE); FIXED];
        for row in 0..TRACE_SIZE {
            let values = self.compiled.fixed[row].iter().copied().map(field);
            for (column, value) in columns.iter_mut().zip(values) {
                column.push(value);
            }
        }
        Ok(columns)
    }
    fn derive_profile_challenges_v1(
        &self,
        _: &mut TransparentTranscriptV1,
        _: NoteCopyChallengesV1,
    ) -> Result<(), Error> {
        Ok(())
    }
    fn build_profile_aux_columns_v1(
        &self,
        _: &[Vec<F>],
        _: &[Vec<F>],
        _: &[Vec<F>],
        _: NoteCopyChallengesV1,
        _: &(),
    ) -> Result<Vec<Vec<F>>, Error> {
        Ok(vec![])
    }
    fn profile_constraint_residues_v1(
        &self,
        current: &[F],
        next: &[F],
        _: &[F],
        _: &[F],
        fixed: &[F],
        _: NoteCopyChallengesV1,
        _: &(),
    ) -> Result<Vec<F>, Error> {
        Ok(self.compiled.residues(
            &current[NOTE_COPY_WIDTH_V1..],
            &next[NOTE_COPY_WIDTH_V1..],
            &fixed[NOTE_COPY_FIXED_WIDTH_V1..],
        ))
    }
}
