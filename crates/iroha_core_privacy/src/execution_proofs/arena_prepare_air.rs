//! Unregistered CPU relation candidate for two living-player, no-emission FFA ticks.
//!
//! Controls are exact eight-byte canonical reference inputs. Every supported World
//! field is public and constrained through preparation, no-emission attack gathering,
//! and tick completion. Existing ordered damage history is retained/expired exactly.
//! A test-utils native schedule candidate is kept in the nested research module.
//! TODO: qualify it and authenticate Core-selected controls before claiming
//! admitted execution. New damage/history,
//! abilities, entities, projectiles, respawns, hazards and terminal ticks are rejected.

use super::{
    arena_aim_air::{quarter_turn_v1, sine_v1},
    arena_attack_air::attack_transition_v1,
    checked_integer_air::divmod_unsigned_bounded_v1,
    integer_air::{IntegerAirV1, Source, Value, field},
};
use crate::privacy_engines::transparent_stark::GoldilocksFieldV1 as F;

const P: usize = 27;
const G: usize = 21;
const HISTORY_CAP: usize = 32;
const SPEED: [i64; 6] = [80, 100, 75, 65, 75, 80];
const HEALTH: [i64; 6] = [125, 100, 100, 150, 125, 110];
const MAGAZINE: [i64; 18] = [0, 24, 0, 32, 0, 5, 0, 5, 0, 36, 0, 22, 0, 22, 3, 3, 18, 16];
// Player fields in exhaustive canonical-observer order.
const CLASS: usize = 1;
const WEAPON: usize = 2;
const X: usize = 3;
const Y: usize = 4;
const Z: usize = 5;
const VZ: usize = 6;
const YAW: usize = 7;
const PITCH: usize = 8;
const HP: usize = 9;
const STA: usize = 10;
const ALIVE: usize = 11;
const RESPAWN: usize = 12;
const ATTACK_CD: usize = 13;
const ABILITY_CD: usize = 14;
const CHARGE: usize = 15;
const CHARGE_WEAPON: usize = 16;
const AMMO: usize = 17;
const RELOAD: usize = 18;
const GUARD: usize = 19;
const GUARD_TICKS: usize = 20;
const PROTECTION: usize = 21;
const SPECIAL: usize = 22;
const PENDING_CLASS: usize = 23;
const PENDING_WEAPON: usize = 24;
const STANCE: usize = 25;
const MARK: usize = 26;
// Globals: mode,map,max_ticks,base_bond(lo,hi),offline,tick,projectile_count,
// entity_count,next_entity_id,terminal,score(2),control_owner,control_progress,
// overtime,payload_progress,payload_checkpoints,payload_idle,winner_tag,value.
const TICK: usize = 6;
const U32_MAX: i64 = u32::MAX as i64;
const PLAYER_BOUNDS: [(i64, i64); P] = [
    (0, 1),
    (0, 5),
    (0, 17),
    (-24000, 24000),
    (-24000, 24000),
    (0, 24000),
    (-500, 180),
    (0, 65535),
    (-16384, 16384),
    (1, 150),
    (0, 100),
    (1, 1),
    (0, U32_MAX),
    (0, 65535),
    (0, 65535),
    (0, 65535),
    (0, 255),
    (0, 65535),
    (0, 65535),
    (0, 1),
    (0, 65535),
    (0, 65535),
    (0, 255),
    (0, 255),
    (0, 255),
    (0, 65535),
    (0, 65535),
];
const GLOBAL_BOUNDS: [(i64, i64); G] = [
    (0, 0),
    (0, 3),
    (2, 36000),
    (0, U32_MAX),
    (0, U32_MAX),
    (0, 1),
    (0, 35999),
    (0, 0),
    (0, 0),
    (1, U32_MAX),
    (0, 0),
    (0, U32_MAX),
    (0, U32_MAX),
    (0, 255),
    (-480, 480),
    (0, 1),
    (0, 200000),
    (0, 3),
    (0, 65535),
    (0, 0),
    (0, 0),
];

type Result<T> = std::result::Result<T, &'static str>;

/// All future-affecting fields of the supported World shape; omitted vectors
/// have explicit zero lengths in globals and cannot carry hidden contents.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Boundary {
    globals: [i64; G],
    players: [[i64; P]; 2],
    // initial, remaining, earnings as exact little-endian u32 limbs, then
    // kills/deaths/paid_deaths. Full u64 balances never alias in Goldilocks.
    accounts: [[u32; 9]; 2],
    history: Vec<[u32; 4]>, // tick, attacker, victim, actual damage; order matters
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    network: Vec<u8>,
    session: [u8; 32],
    epoch: u64,
    start_tick: u32,
    roster: [[u8; 32]; 2], // caller-bound roster identity, not an admission proof
    map: u8,
    map_digest: [u8; 32],
}

#[derive(Clone, Debug)]
struct Map {
    digest: [u8; 32],
    bounds: [i64; 4],       // min_x,min_y,max_x,max_y
    walls: Vec<[i64; 6]>,   // min xyz,max xyz, canonical order
    hazards: Vec<[i64; 7]>, // box and positive period
}

/// Immutable geometry captured from the canonical map source. It is not a
/// statement operand: a caller cannot rebind a digest to alternate walls.
fn compiled_maps() -> Vec<Map> {
    include_str!("../../tests/fixtures/arena_prepare_maps.txt")
        .lines()
        .enumerate()
        .map(|(index, line)| {
            let mut words = line
                .split_whitespace()
                .map(|s| s.parse::<i64>().expect("compiled map integer"));
            assert_eq!(words.next(), Some(index as i64));
            let bounds = std::array::from_fn(|_| words.next().expect("map bounds"));
            let digest = std::array::from_fn(|_| {
                u8::try_from(words.next().expect("map digest")).expect("digest byte")
            });
            let n = usize::try_from(words.next().expect("wall count")).expect("wall count domain");
            let walls = (0..n)
                .map(|_| std::array::from_fn(|_| words.next().expect("wall")))
                .collect();
            let n =
                usize::try_from(words.next().expect("hazard count")).expect("hazard count domain");
            let hazards = (0..n)
                .map(|_| std::array::from_fn(|_| words.next().expect("hazard")))
                .collect();
            assert!(words.next().is_none());
            Map {
                digest,
                bounds,
                walls,
                hazards,
            }
        })
        .collect()
}

/// Caller-selected public statement context. This is neither retained Core
/// commit/reveal authority nor a consensus-admission receipt.
#[derive(Clone)]
struct Request {
    identity: Identity,
    incoming: Boundary,
    controls: [[[u8; 8]; 2]; 2],
}

#[derive(Clone, Debug)]
struct PlayerClaim {
    decoded: [i64; 5], // buttons, move_x, move_y, yaw, pitch
    trig: [i64; 4],    // forward cosine/sine, right cosine/sine
    scalar: [i64; P],
    delta: [i64; 2],
    // Both axes scan every actual wall; no witness chooses a wall subset.
    blocked: [Vec<i64>; 2],
    after_x: i64,
}

#[derive(Clone, Debug)]
struct Statement {
    identity: Identity,
    controls: [[[u8; 8]; 2]; 2], // tick then permanent slot
    // Initial, prepared tick0, completed tick0, prepared tick1, completed tick1.
    boundaries: [Boundary; 5],
    claims: [[PlayerClaim; 2]; 2],
}

struct Row {
    air: IntegerAirV1,
    fixed: Vec<i64>,
}
impl Row {
    fn new() -> Self {
        Self {
            air: IntegerAirV1::default(),
            fixed: vec![],
        }
    }
    fn input(&mut self, x: i64, low: i64, high: i64) -> Result<Value> {
        if !(low..=high).contains(&x) {
            return Err("public operand outside exact domain");
        }
        let v = Value::fixed(self.fixed.len(), low, high);
        self.fixed.push(x);
        Ok(v)
    }
    fn output(&mut self, value: Value, expected: i64, low: i64, high: i64) -> Result<()> {
        let claim = self.input(expected, low, high)?;
        self.air.equate(value, claim);
        Ok(())
    }
    fn value(&self, value: Value, row: &[i64]) -> i64 {
        match value.source {
            Source::Column(i) => row[i],
            Source::Fixed(i) => self.fixed[i],
            Source::Constant(x) => x,
            Source::Next(_) => unreachable!("single microcycle"),
        }
    }
    fn evaluate(&self, values: &[Value]) -> Vec<i64> {
        let row = self.air.witness(&[], &self.fixed);
        values.iter().map(|v| self.value(*v, &row)).collect()
    }
    fn satisfied(&self) -> bool {
        let witness = self
            .air
            .witness(&[], &self.fixed)
            .into_iter()
            .map(field)
            .collect::<Vec<_>>();
        let fixed = self.fixed.iter().copied().map(field).collect::<Vec<_>>();
        self.air
            .residues(&witness, &witness, &fixed)
            .iter()
            .all(|x| *x == F::ZERO)
    }
}
fn eq(rows: &mut Vec<Row>, a: i64, b: i64) -> Result<()> {
    let mut row = Row::new();
    let left = row.input(a, -(1_i64 << 32), 1_i64 << 32)?;
    row.output(left, b, -(1_i64 << 32), 1_i64 << 32)?;
    rows.push(row);
    Ok(())
}
fn eq_slice(rows: &mut Vec<Row>, a: &[i64], b: &[i64]) -> Result<()> {
    if a.len() != b.len() {
        return Err("boundary vector length mismatch");
    }
    for (&a, &b) in a.iter().zip(b) {
        eq(rows, a, b)?;
    }
    Ok(())
}
fn eq_boundary(rows: &mut Vec<Row>, expected: &Boundary, claimed: &Boundary) -> Result<()> {
    eq_slice(rows, &expected.globals, &claimed.globals)?;
    for slot in 0..2 {
        eq_slice(rows, &expected.players[slot], &claimed.players[slot])?;
        eq_slice(
            rows,
            &expected.accounts[slot].map(i64::from),
            &claimed.accounts[slot].map(i64::from),
        )?;
    }
    if expected.history.len() != claimed.history.len() {
        return Err("incoming history length mismatch");
    }
    for (a, b) in expected.history.iter().zip(&claimed.history) {
        eq_slice(rows, &a.map(i64::from), &b.map(i64::from))?;
    }
    Ok(())
}
fn all(air: &mut IntegerAirV1, values: &[Value]) -> Value {
    values
        .iter()
        .copied()
        .fold(Value::constant(1), |a, b| air.and(a, b))
}
fn zero(air: &mut IntegerAirV1, v: Value) -> Value {
    let abs = air.absolute(v);
    air.less(abs, Value::constant(1))
}
fn signed(row: &mut Row, low: Value, high: Option<Value>) -> Value {
    let raw = if let Some(h) = high {
        let h = row.air.mul_constant(h, 256);
        row.air.add(low, h)
    } else {
        low
    };
    let midpoint = if high.is_some() { 32768 } else { 128 };
    let negative = row.air.less(Value::constant(midpoint - 1), raw);
    let lower = row.air.sub_constant(raw, midpoint * 2);
    row.air.select(negative, lower, raw)
}
fn decode(bytes: [u8; 8]) -> Result<(Row, [Value; 5])> {
    let mut row = Row::new();
    let mut b = [Value::constant(0); 8];
    for i in 0..8 {
        b[i] = row.input(i64::from(bytes[i]), 0, 255)?;
    }
    // Canonical seven bits; high byte and unsupported ability/loadout bits must vanish.
    row.air.equate(b[1], Value::constant(0));
    let mut bits = [Value::constant(0); 7];
    let mut rest = b[0];
    for bit in &mut bits {
        (rest, *bit) = row.air.divmod_unsigned(rest, 2);
    }
    row.air.equate(rest, Value::constant(0));
    row.air.equate(bits[4], Value::constant(0));
    row.air.equate(bits[6], Value::constant(0));
    let mx = signed(&mut row, b[2], None);
    let my = signed(&mut row, b[3], None);
    let hi = row.air.mul_constant(b[5], 256);
    let yaw = row.air.add(b[4], hi);
    let pitch = signed(&mut row, b[6], Some(b[7]));
    // Output bounds exclude -128 axes and invalid signed pitch representations.
    Ok((row, [b[0], mx, my, yaw, pitch]))
}
fn scalar(before: [i64; P], control: [i64; 5]) -> Result<(Row, [Value; P])> {
    let mut row = Row::new();
    let mut p = [Value::constant(0); P];
    for i in 0..P {
        p[i] = row.input(before[i], PLAYER_BOUNDS[i].0, PLAYER_BOUNDS[i].1)?;
    }
    let buttons = row.input(control[0], 0, 127)?;
    let mut rest = buttons;
    let mut bits = [Value::constant(0); 7];
    for b in &mut bits {
        (rest, *b) = row.air.divmod_unsigned(rest, 2);
    }
    let [_, melee, block, jump, _, _, _] = bits;
    p[YAW] = row.input(control[3], 0, 65535)?;
    p[PITCH] = row.input(control[4], -16384, 16384)?;
    for i in [ATTACK_CD, ABILITY_CD, PROTECTION, STANCE, MARK] {
        let dec = row.air.sub_constant(p[i], 1);
        p[i] = row.air.maximum(dec, Value::constant(0));
    }
    let old_stance = row.input(before[STANCE], 0, 65535)?;
    let was_stance = row.air.less(Value::constant(0), old_stance);
    let no_stance = zero(&mut row.air, p[STANCE]);
    let expired = row.air.and(was_stance, no_stance);
    let whiff = row.air.maximum(p[ATTACK_CD], Value::constant(30));
    p[ATTACK_CD] = row.air.select(expired, whiff, p[ATTACK_CD]);
    let interrupt = row.air.or(block, melee);
    let not_interrupt = row.air.not(interrupt);
    let had_reload = row.air.less(Value::constant(0), p[RELOAD]);
    let dec = row.air.sub_constant(p[RELOAD], 1);
    let dec = row.air.maximum(dec, Value::constant(0));
    p[RELOAD] = row.air.select(interrupt, Value::constant(0), dec);
    let ended = zero(&mut row.air, dec);
    let complete = all(&mut row.air, &[not_interrupt, had_reload, ended]);
    let mag = row.air.lookup(p[WEAPON], &MAGAZINE);
    p[AMMO] = row.air.select(complete, mag, p[AMMO]);
    let has_stamina = row.air.less(Value::constant(0), p[STA]);
    p[GUARD] = all(&mut row.air, &[no_stance, block, has_stamina]);
    let gt = row.air.add_constant(p[GUARD_TICKS], 1);
    let gt = row.air.minimum(gt, Value::constant(65535));
    p[GUARD_TICKS] = row.air.select(p[GUARD], gt, Value::constant(0));
    let spent = row.air.sub_constant(p[STA], 1);
    let spent = row.air.maximum(spent, Value::constant(0));
    let restored = row.air.add_constant(p[STA], 1);
    let restored = row.air.minimum(restored, Value::constant(100));
    p[STA] = row.air.select(p[GUARD], spent, restored);
    let grounded = zero(&mut row.air, p[Z]);
    let jumping = all(&mut row.air, &[no_stance, jump, grounded]);
    let velocity = row.air.select(jumping, Value::constant(180), p[VZ]);
    let gravity = row.air.sub_constant(velocity, 8);
    p[VZ] = row.air.maximum(gravity, Value::constant(-500));
    Ok((row, p))
}
fn trig(angle: i64, quarters: usize) -> Result<(Row, Value)> {
    let mut row = Row::new();
    let mut v = row.input(angle, 0, 65535)?;
    for _ in 0..quarters {
        v = quarter_turn_v1(&mut row.air, v);
    }
    let v = sine_v1(&mut row.air, v);
    Ok((row, v))
}
fn movement(p: [i64; P], controls: [i64; 5], trig: [i64; 4]) -> Result<(Row, [Value; 2])> {
    let mut row = Row::new();
    let mut t = [Value::constant(0); 4];
    for i in 0..4 {
        t[i] = row.input(trig[i], -32767, 32767)?;
    }
    let stance = row.input(p[STANCE], 0, 65535)?;
    let active = zero(&mut row.air, stance);
    let x = row.input(controls[1], -127, 127)?;
    let y = row.input(controls[2], -127, 127)?;
    let x = row.air.select(active, x, Value::constant(0));
    let y = row.air.select(active, y, Value::constant(0));
    let ax = row.air.absolute(x);
    let ay = row.air.absolute(y);
    let sum = row.air.add(ax, ay);
    let norm = row.air.maximum(sum, Value::constant(127));
    let denominator = row.air.mul_constant(norm, 32767);
    let class = row.input(p[CLASS], 0, 5)?;
    let speed = row.air.lookup(class, &SPEED);
    let half = row.air.divide(speed, 2);
    let guard = row.input(p[GUARD], 0, 1)?;
    let speed = row.air.select(guard, half, speed);
    let mut out = [Value::constant(0); 2];
    for axis in 0..2 {
        let f = row.air.mul(t[axis], x);
        let r = row.air.mul(t[2 + axis], y);
        let n = row.air.add(f, r);
        let n = row.air.mul(n, speed);
        let negative = row.air.less(n, Value::constant(0));
        let abs = row.air.absolute(n);
        let (q, _) = divmod_unsigned_bounded_v1(&mut row.air, abs, denominator, 100)
            .map_err(|_| "motion division domain")?;
        let neg = row.air.mul_constant(q, -1);
        out[axis] = row.air.select(negative, neg, q);
    }
    Ok((row, out))
}
fn gather(q: [i64; P], control: [i64; 5]) -> Result<(Row, [Value; 9])> {
    let mut row = Row::new();
    let inputs = [
        q[ALIVE],
        q[STANCE],
        q[CLASS],
        q[WEAPON],
        control[0],
        q[AMMO],
        q[RELOAD],
        q[GUARD],
        q[ATTACK_CD],
        q[CHARGE],
        q[CHARGE_WEAPON],
        q[STA],
        q[PROTECTION],
    ];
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
    let mut input = [Value::constant(0); 13];
    for i in 0..13 {
        input[i] = row.input(inputs[i], bounds[i].0, bounds[i].1)?;
    }

    let out = attack_transition_v1(&mut row.air, &input);
    Ok((row, out))
}
fn wall_hit(from: [i64; 3], to: [i64; 3], wall: [i64; 6]) -> Result<(Row, Value)> {
    let mut row = Row::new();
    let mut inside = vec![];
    // Horizontal movement is axis-aligned and <=100 integer mm. A nonzero
    // slab distance cannot round across 0/1 in Q20 (2^20 / |delta| > 1), so
    // closed interval overlap is exactly canonical contains OR intersect.
    for axis in 0..3 {
        let a = row.input(from[axis], -24000, 25700)?;
        let b = row.input(to[axis], -24000, 25700)?;
        let low = row.air.minimum(a, b);
        let high = row.air.maximum(a, b);
        let expand = if axis == 2 { 850 } else { 350 };
        // Verifier-selected immutable map geometry is a fixed operand, so all
        // walls share one arithmetic program without a caller-selected subset.
        let min = row.input(wall[axis] - expand, -25700, 25700)?;
        let max = row.input(wall[axis + 3] + expand, -25700, 25700)?;
        let before = row.air.less(high, min);
        let after = row.air.less(max, low);
        let outside = row.air.or(before, after);
        inside.push(row.air.not(outside));
    }
    let hit = all(&mut row.air, &inside);
    Ok((row, hit))
}
fn axis_choice(old: i64, desired: i64, bounds: [i64; 2], hits: &[i64]) -> Result<(Row, Value)> {
    let mut row = Row::new();
    let old = row.input(old, -24000, 24000)?;
    let desired = row.input(desired, -24100, 24100)?;
    let candidate = row.air.clamp(desired, bounds[0] + 350, bounds[1] - 350);
    let mut blocked = Value::constant(0);
    for &hit in hits {
        let hit = row.input(hit, 0, 1)?;
        blocked = row.air.or(blocked, hit);
    }
    let out = row.air.select(blocked, old, candidate);
    Ok((row, out))
}
fn history(before: &Boundary, after: &Boundary, rows: &mut Vec<Row>) -> Result<()> {
    let mut index = 0;
    for entry in &before.history {
        let mut row = Row::new();
        let now = row.input(before.globals[TICK], 0, 35999)?;
        let at = row.input(i64::from(entry[0]), 0, 35999)?;
        let age = row.air.sub(now, at);
        let age = row.air.maximum(age, Value::constant(0));
        let keep = row.air.less(age, Value::constant(301));
        let retained = before.globals[TICK].saturating_sub(i64::from(entry[0])) <= 300;
        row.output(keep, i64::from(retained), 0, 1)?;
        rows.push(row);
        if retained {
            let actual = after.history.get(index).ok_or("retained history omitted")?;
            eq_slice(rows, &entry.map(i64::from), &actual.map(i64::from))?;
            index += 1;
        }
    }
    if index != after.history.len() {
        return Err("extra or reordered history");
    }
    Ok(())
}
impl Boundary {
    fn validate(&self, map: &Map) -> Result<()> {
        self.validate_phase(map, false)
    }
    fn validate_phase(&self, map: &Map, final_death: bool) -> Result<()> {
        for (index, (x, (lo, hi))) in self.globals.iter().zip(GLOBAL_BOUNDS).enumerate() {
            let hi = if final_death {
                match index {
                    TICK => 36000,
                    10 => 1,
                    19 => 3,
                    20 => 1,
                    _ => hi,
                }
            } else {
                hi
            };
            if !(lo..=hi).contains(x) {
                return Err("unsupported World branch or global bounds");
            }
        }
        if (if final_death {
            self.globals[2] < self.globals[TICK]
        } else {
            self.globals[2] <= self.globals[TICK]
        }) || !matches!(self.globals[13], 0 | 1 | 255)
        {
            return Err("terminal/objective boundary");
        }
        if self.history.len() > HISTORY_CAP {
            return Err("history capacity exceeded");
        }
        let mut previous = 0;
        for record in &self.history {
            if record[0] < previous
                || i64::from(record[0]) > self.globals[TICK]
                || record[1] > 1
                || record[2] > 1
                || record[1] == record[2]
                || record[3] == 0
                || record[3] > 150
            {
                return Err("noncanonical ordered damage history");
            }
            previous = record[0];
        }
        for p in &self.players {
            for (field, (x, (lo, hi))) in p.iter().zip(PLAYER_BOUNDS).enumerate() {
                let lo = if final_death && (field == HP || field == ALIVE) {
                    0
                } else {
                    lo
                };
                if !(lo..=hi).contains(x) {
                    return Err("unsupported player branch or domain");
                }
            }
            let class = p[CLASS];
            let weapon = p[WEAPON];
            if p[HP] > HEALTH[class as usize]
                || p[RESPAWN] != if final_death && p[ALIVE] == 0 { 480 } else { 0 }
                || (final_death && (p[HP] == 0) != (p[ALIVE] == 0))
                || p[PENDING_CLASS] != 255
                || p[PENDING_WEAPON] != 255
                || !(p[SPECIAL] == 255 || p[SPECIAL] == 12 + class)
                || !(weapon == class * 2
                    || weapon == class * 2 + 1
                    || (weapon == p[SPECIAL] && p[SPECIAL] != 255))
                || !(p[CHARGE_WEAPON] < 18 || p[CHARGE_WEAPON] == 255)
                || p[X] < map.bounds[0] + 350
                || p[X] > map.bounds[2] - 350
                || p[Y] < map.bounds[1] + 350
                || p[Y] > map.bounds[3] - 350
            {
                return Err("unsupported loadout or player boundary");
            }
        }
        // Online nonterminal FFA requires two remaining original reserves.
        if !final_death
            && self.globals[5] == 0
            && self
                .accounts
                .iter()
                .any(|a| (a[0] != 0 || a[1] != 0) && (a[2] == 0 && a[3] == 0))
        {
            return Err("exhausted online player");
        }
        Ok(())
    }
}
fn identity_values(i: &Identity) -> Result<Vec<i64>> {
    if i.network.is_empty()
        || i.network.len() > 64
        || i.roster[0] == i.roster[1]
        || i.start_tick >= 35999
    {
        return Err("identity bounds");
    }
    let mut out = vec![i.network.len() as i64];
    out.extend(i.network.iter().copied().map(i64::from));
    out.extend(i.session.map(i64::from));
    out.extend([
        i.epoch as u32 as i64,
        (i.epoch >> 32) as i64,
        i64::from(i.start_tick),
        i64::from(i.map),
    ]);
    for slot in i.roster {
        out.extend(slot.map(i64::from));
    }
    out.extend(i.map_digest.map(i64::from));
    Ok(out)
}
fn no_hazard(boundary: &Boundary, map: &Map, rows: &mut Vec<Row>) -> Result<()> {
    for p in boundary.players {
        for h in &map.hazards {
            let mut row = Row::new();
            let tick = row.input(boundary.globals[TICK], 0, 35999)?;
            let (_, r) = row.air.divmod_unsigned(tick, h[6]);
            let pulse = zero(&mut row.air, r);
            let protection = row.input(p[PROTECTION], 0, 65535)?;
            let exposed = zero(&mut row.air, protection);
            let mut in_box = vec![pulse, exposed];
            for axis in 0..3 {
                let v = row.input(p[X + axis], -24000, 24000)?;
                let lower = row.air.less(v, Value::constant(h[axis]));
                let upper = row.air.less(Value::constant(h[3 + axis]), v);
                let outside = row.air.or(lower, upper);
                in_box.push(row.air.not(outside));
            }
            let active = all(&mut row.air, &in_box);
            row.air.equate(active, Value::constant(0));
            rows.push(row);
        }
    }
    Ok(())
}
/// Fixed CPU constraint rows. This is not a cryptographic verification API.
fn preparation_relation(request: &Request, statement: &Statement) -> Result<Vec<Row>> {
    preparation_relation_domain(request, statement, false)
}
// Only the carbine composition owns the new final death/completion stages.
// The original no-emission relation keeps its unchanged strict boundaries.
fn preparation_relation_domain(
    request: &Request,
    statement: &Statement,
    final_death: bool,
) -> Result<Vec<Row>> {
    let expected = &request.identity;
    let maps = compiled_maps();
    let mut rows = vec![];
    for tick in 0..2 {
        for slot in 0..2 {
            eq_slice(
                &mut rows,
                &request.controls[tick][slot].map(i64::from),
                &statement.controls[tick][slot].map(i64::from),
            )?;
        }
    }
    eq_slice(
        &mut rows,
        &identity_values(expected)?,
        &identity_values(&statement.identity)?,
    )?;
    let map = maps
        .get(usize::from(expected.map))
        .ok_or("unknown compiled map")?;
    eq_slice(
        &mut rows,
        &expected.map_digest.map(i64::from),
        &map.digest.map(i64::from),
    )?;
    request.incoming.validate(map)?;
    eq_boundary(&mut rows, &request.incoming, &statement.boundaries[0])?;
    for (index, boundary) in statement.boundaries.iter().enumerate() {
        boundary.validate_phase(map, final_death && index == 4)?;
        eq(&mut rows, boundary.globals[1], i64::from(expected.map))?;
    }
    eq(
        &mut rows,
        statement.boundaries[0].globals[TICK],
        i64::from(expected.start_tick),
    )?;
    if statement.boundaries[0].globals[2] < i64::from(expected.start_tick) + 2
        || (!final_death
            && statement.boundaries[0].globals[2] == i64::from(expected.start_tick) + 2)
    {
        return Err("terminal tick excluded");
    }
    for tick in 0..2 {
        let before = &statement.boundaries[2 * tick];
        let prepared = &statement.boundaries[2 * tick + 1];
        let after = &statement.boundaries[2 * tick + 2];
        eq_slice(&mut rows, &before.globals, &prepared.globals)?;
        for i in 0..G {
            if final_death && tick == 1 && [10, 19, 20].contains(&i) {
                continue;
            }
            eq(
                &mut rows,
                prepared.globals[i] + i64::from(i == TICK),
                after.globals[i],
            )?;
        }
        for slot in 0..2 {
            eq_slice(
                &mut rows,
                &before.accounts[slot].map(i64::from),
                &prepared.accounts[slot].map(i64::from),
            )?;
            if !final_death || tick == 0 {
                eq_slice(
                    &mut rows,
                    &prepared.accounts[slot].map(i64::from),
                    &after.accounts[slot].map(i64::from),
                )?;
            }
            let c = &statement.claims[tick][slot];
            let p = before.players[slot];
            let q = prepared.players[slot];
            let (mut row, values) = decode(statement.controls[tick][slot])?;
            for (i, (lo, hi)) in [
                (0, 127),
                (-127, 127),
                (-127, 127),
                (0, 65535),
                (-16384, 16384),
            ]
            .into_iter()
            .enumerate()
            {
                row.output(values[i], c.decoded[i], lo, hi)?;
            }
            rows.push(row);
            let (mut row, values) = scalar(p, c.decoded)?;
            for i in 0..P {
                row.output(
                    values[i],
                    c.scalar[i],
                    PLAYER_BOUNDS[i].0,
                    PLAYER_BOUNDS[i].1,
                )?;
            }
            rows.push(row);
            for (i, quarters) in [1, 0, 2, 1].into_iter().enumerate() {
                let (mut row, v) = trig(c.decoded[3], quarters)?;
                row.output(v, c.trig[i], -32767, 32767)?;
                rows.push(row);
            }
            let (mut row, values) = movement(c.scalar, c.decoded, c.trig)?;
            for i in 0..2 {
                row.output(values[i], c.delta[i], -100, 100)?;
            }
            rows.push(row);
            for axis in 0..2 {
                if c.blocked[axis].len() != map.walls.len() {
                    return Err("wall schedule omitted or extended");
                }
                let from = [if axis == 0 { p[X] } else { c.after_x }, p[Y], p[Z] + 850];
                let mut to = from;
                let b = [map.bounds[axis], map.bounds[axis + 2]];
                to[axis] = (p[X + axis] + c.delta[axis]).clamp(b[0] + 350, b[1] - 350);
                for (wall, &hit) in map.walls.iter().zip(&c.blocked[axis]) {
                    let (mut row, v) = wall_hit(from, to, *wall)?;
                    row.output(v, hit, 0, 1)?;
                    rows.push(row);
                }
                let (mut row, v) = axis_choice(
                    p[X + axis],
                    p[X + axis] + c.delta[axis],
                    b,
                    &c.blocked[axis],
                )?;
                row.output(v, if axis == 0 { c.after_x } else { q[Y] }, -24000, 24000)?;
                rows.push(row);
            }
            eq(&mut rows, c.after_x, q[X])?;
            let mut row = Row::new();
            let z = row.input(p[Z], 0, 24000)?;
            let vz = row.input(c.scalar[VZ], -500, 180)?;
            let z = row.air.add(z, vz);
            let z = row.air.maximum(z, Value::constant(0));
            row.output(z, q[Z], 0, 24000)?;
            let grounded = zero(&mut row.air, z);
            let velocity = row.air.select(grounded, Value::constant(0), vz);
            row.output(velocity, q[VZ], -500, 180)?;
            rows.push(row);
            for i in 0..P {
                if ![X, Y, Z, VZ].contains(&i) {
                    eq(&mut rows, c.scalar[i], q[i])?;
                }
            }
        }
        history(before, prepared, &mut rows)?;
        no_hazard(prepared, map, &mut rows)?;
    }
    Ok(rows)
}

/// Original no-emission completion; the shared prefix also feeds the separate
/// carbine candidate. Its previous evidence remains bound to the old source.
fn relation(request: &Request, statement: &Statement) -> Result<Vec<Row>> {
    let mut rows = preparation_relation(request, statement)?;
    for tick in 0..2 {
        let prepared = &statement.boundaries[2 * tick + 1];
        let after = &statement.boundaries[2 * tick + 2];
        for slot in 0..2 {
            let q = prepared.players[slot];
            let c = &statement.claims[tick][slot];
            let (mut row, out) = gather(q, c.decoded)?;
            row.air.equate(out[7], Value::constant(0));
            row.air.equate(out[8], Value::constant(255));
            let changed = [
                AMMO,
                RELOAD,
                ATTACK_CD,
                CHARGE,
                CHARGE_WEAPON,
                STA,
                PROTECTION,
            ];
            for (i, field) in changed.iter().copied().enumerate() {
                row.output(
                    out[i],
                    after.players[slot][field],
                    PLAYER_BOUNDS[field].0,
                    PLAYER_BOUNDS[field].1,
                )?;
            }
            rows.push(row);
            for i in 0..P {
                if !changed.contains(&i) {
                    eq(&mut rows, q[i], after.players[slot][i])?;
                }
            }
        }
        if prepared.history.len() != after.history.len() {
            return Err("new or omitted damage history is unsupported");
        }
        for (a, b) in prepared.history.iter().zip(&after.history) {
            eq_slice(&mut rows, &a.map(i64::from), &b.map(i64::from))?;
        }
    }
    Ok(rows)
}

// Source-only complete-boundary composition, with no exported or registered API.
#[path = "arena_carbine_air.rs"]
mod carbine;

#[cfg(test)]
#[path = "arena_prepare_air_tests.rs"]
mod tests;

// Native experiments require the actual privacy crate. The standalone CPU
// checker deliberately compiles without test-utils and cannot invoke a prover.
#[cfg(feature = "test-utils")]
#[path = "arena_prepare_stark_research.rs"]
mod native;
