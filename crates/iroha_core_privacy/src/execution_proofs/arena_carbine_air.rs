//! Test-only complete-boundary Arc-carbine/Katana-fallback composition on canonical maps.
//!
//! TODO: compose remaining weapons/World branches and retained Core authority,
//! then qualify the separate native research adapter. This relation is not a proof verifier,
//! registered profile, complete match or settlement path.
use super::super::arena_staged_hit_air::{
    ArenaHitOutputV1, ArenaHitPlayerV1, ArenaHitSnapshotV1, StagedArenaHitAirV1,
};
use super::*;

#[path = "arena_final_death_air.rs"]
mod final_death;
use final_death::DeathClaim;

const GATHER_FIELDS: [usize; 7] = [
    AMMO,
    RELOAD,
    ATTACK_CD,
    CHARGE,
    CHARGE_WEAPON,
    STA,
    PROTECTION,
];
const GATHER_BOUNDS: [(i64, i64); 9] = [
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

#[derive(Clone)]
struct CombatClaim {
    gather: [[i64; 9]; 2],
    hits: [ArenaHitOutputV1; 2],
    // Every player field after each ordered primary contact; no detached projection.
    contacts: [[[i64; P]; 2]; 2],
    dealt: [i64; 2],
}
#[derive(Clone)]
struct CarbineStatement {
    transition: Statement,
    combat: [CombatClaim; 2],
    final_death: DeathClaim,
}
struct RayRelation {
    graph: StagedArenaHitAirV1,
    snapshot: ArenaHitSnapshotV1,
    expected: ArenaHitOutputV1,
}
struct CarbineRelation {
    rows: Vec<Row>,
    rays: Vec<RayRelation>,
}

/// Emitted weapon, not the requested button, owns ray geometry. A refused or
/// absent attack has weapon 255 and retains the fixed virtual carbine ray used
/// by the original composition. That ray remains constrained but cannot deal
/// damage. In particular a stamina/cooldown refusal is never a Katana emission.
/// In-range forged pairs also receive deterministic virtual geometry, then fail
/// the gather equations. Keeping them in the arithmetic domain preserves actual
/// native verification negatives instead of turning them into builder refusals.
fn ray_profile(gather: [i64; 9]) -> Result<(bool, i64)> {
    match (gather[7], gather[8]) {
        (1, 0) => Ok((true, 2300)),
        (0..=1, 0..=255) => Ok((false, 45000)),
        _ => Err("emission/weapon field outside bounded domain"),
    }
}
impl RayRelation {
    fn satisfied(&self, trace: &[Vec<F>]) -> bool {
        trace.len() == self.graph.minimum_rows()
            && trace.iter().enumerate().all(|(i, row)| {
                let next = &trace[(i + 1) % trace.len()];
                self.graph
                    .fixed_row(&self.snapshot, self.expected, i, trace.len())
                    .and_then(|fixed| self.graph.residues(row, next, &fixed))
                    .is_ok_and(|residues| residues.iter().all(|r| *r == F::ZERO))
            })
    }
}
impl CarbineRelation {
    fn satisfied(&self) -> bool {
        self.rows.iter().all(Row::satisfied)
            && self.rays.iter().all(|ray| {
                ray.graph
                    .witness(&ray.snapshot, ray.graph.minimum_rows())
                    .is_ok_and(|(trace, _)| ray.satisfied(&trace))
            })
    }
}

/// Both snapshots use preparation positions. Protection is the one gather field
/// whose slot-ordered mutation affects a later ray: only slots <= attacker have
/// already gathered. All canonical walls are reconstructed, never supplied.
fn ray_snapshot(
    prepared: &Boundary,
    gather: &[[i64; 9]; 2],
    map: &Map,
    attacker: usize,
) -> Result<ArenaHitSnapshotV1> {
    let (melee, range_mm) = ray_profile(gather[attacker])?;
    Ok(ArenaHitSnapshotV1 {
        team_mode: false,
        melee,
        allies: false,
        range_mm,
        yaw: prepared.players[attacker][YAW] as u16,
        pitch: prepared.players[attacker][PITCH] as i16,
        players: (0..2)
            .map(|slot| {
                let p = prepared.players[slot];
                ArenaHitPlayerV1 {
                    position: [p[X], p[Y], p[Z]],
                    team: p[0] as u8,
                    alive: p[ALIVE] != 0,
                    protection: if slot <= attacker {
                        gather[slot][6]
                    } else {
                        p[PROTECTION]
                    } as u16,
                }
            })
            .collect(),
        walls: map
            .walls
            .iter()
            .map(|w| ([w[0], w[1], w[2]], [w[3], w[4], w[5]]))
            .collect(),
        entities: vec![],
    })
}

/// Carbine or Katana contact: mark -> directional parry/guard -> bounded health.
/// A parried Katana also saturates the attacker's cooldown by 30 ticks. Both
/// attacks were already gathered, so this cannot cancel the other pending hit.
/// Ward, stance/riposte and healing remain outside this contact domain.
/// Final-tick death/allocation processing is owned by the subsequent stage.
fn contact(
    before: [[i64; P]; 2],
    attacker: usize,
    emission: i64,
    weapon: i64,
    hit: ArenaHitOutputV1,
    facing: [i64; 2],
) -> Result<(Row, [Value; 5])> {
    let mut row = Row::new();
    let victim = 1 - attacker;
    let p = before[victim];
    let fire = row.input(emission, 0, 1)?;
    let weapon = row.input(weapon, 0, 255)?;
    let melee = zero(&mut row.air, weapon);
    let kind = row.input(i64::from(hit.kind), 0, 3)?;
    let player_delta = row.air.sub_constant(kind, 3);
    let player = zero(&mut row.air, player_delta);
    let active = row.air.and(fire, player);
    let marked = row.input(p[MARK], 0, 65535)?;
    let unmarked = zero(&mut row.air, marked);
    let base = row
        .air
        .select(melee, Value::constant(60), Value::constant(22));
    let marked_amount = row
        .air
        .select(melee, Value::constant(75), Value::constant(27));
    let amount = row.air.select(unmarked, base, marked_amount);
    let fx = row.input(facing[0], -32767, 32767)?;
    let fy = row.input(facing[1], -32767, 32767)?;
    let dx = row.input(before[attacker][X] - p[X], -48000, 48000)?;
    let dy = row.input(before[attacker][Y] - p[Y], -48000, 48000)?;
    let dotx = row.air.mul(fx, dx);
    let doty = row.air.mul(fy, dy);
    let dot = row.air.add(dotx, doty);
    let frontal = row.air.less(Value::constant(0), dot);
    let guard = row.input(p[GUARD], 0, 1)?;
    let defense = all(&mut row.air, &[active, frontal, guard]);
    let guard_ticks = row.input(p[GUARD_TICKS], 0, 65535)?;
    let early = row.air.less(guard_ticks, Value::constant(9));
    let stamina = row.input(p[STA], 0, 100)?;
    let poor = row.air.less(stamina, Value::constant(20));
    let enough = row.air.not(poor);
    let parry = all(&mut row.air, &[defense, early, enough]);
    let not_parry = row.air.not(parry);
    let poor_half = row.air.less(stamina, Value::constant(10));
    let enough_half = row.air.not(poor_half);
    let half = all(&mut row.air, &[defense, not_parry, enough_half]);
    let rounded = row.air.add_constant(amount, 1);
    let reduced = row.air.divide(rounded, 2);
    let amount = row.air.select(half, reduced, amount);
    let amount = row.air.select(parry, Value::constant(0), amount);
    let health = row.input(p[HP], 1, 150)?;
    let dealt = row.air.minimum(amount, health);
    let dealt = row.air.select(active, dealt, Value::constant(0));
    let health = row.air.sub(health, dealt);
    let cost = row
        .air
        .select(half, Value::constant(10), Value::constant(0));
    let cost = row.air.select(parry, Value::constant(20), cost);
    let stamina = row.air.sub(stamina, cost);
    let cooldown = row.input(p[ABILITY_CD], 0, 65535)?;
    // The admitted Arc-carbine loadout is class zero, so every parry is Samurai.
    let refund = row.air.sub_constant(cooldown, 120);
    let refund = row.air.maximum(refund, Value::constant(0));
    let cooldown = row.air.select(parry, refund, cooldown);
    let striker = row.input(before[attacker][ATTACK_CD], 0, 65535)?;
    let delayed = row.air.add_constant(striker, 30);
    let delayed = row.air.minimum(delayed, Value::constant(65535));
    let stagger = row.air.and(parry, melee);
    let striker = row.air.select(stagger, delayed, striker);
    Ok((row, [health, stamina, cooldown, dealt, striker]))
}

fn relation(request: &Request, statement: &CarbineStatement) -> Result<CarbineRelation> {
    let s = &statement.transition;
    // Do not silently widen the original component's domain or its proof claim.
    for b in std::iter::once(&request.incoming).chain(s.boundaries.iter()) {
        if b.players
            .iter()
            .any(|p| p[CLASS] != 0 || p[WEAPON] != 1 || p[STANCE] != 0)
        {
            return Err("carbine requires class-zero Arc carbine and no stance");
        }
    }
    let mut rows = preparation_relation_domain(request, s, true)?;
    let maps = compiled_maps();
    let map = &maps[request.identity.map as usize];
    let mut rays = Vec::new();
    for tick in 0..2 {
        let prepared = &s.boundaries[2 * tick + 1];
        let after = &s.boundaries[2 * tick + 2];
        let c = &statement.combat[tick];
        let mut gathered = prepared.clone();
        // Gather both before any damage, even when the first shot hits.
        for slot in 0..2 {
            let (mut row, output) = gather(prepared.players[slot], s.claims[tick][slot].decoded)?;
            for i in 0..9 {
                row.output(
                    output[i],
                    c.gather[slot][i],
                    GATHER_BOUNDS[i].0,
                    GATHER_BOUNDS[i].1,
                )?;
            }
            rows.push(row);
            for (i, field) in GATHER_FIELDS.into_iter().enumerate() {
                gathered.players[slot][field] = c.gather[slot][i];
            }
            let h = c.hits[slot];
            if h.kind > 3
                || h.kind == 2
                || (h.kind == 3 && h.identity != (1 - slot) as u32)
                || (h.kind != 3 && h.identity != 0)
                || (h.kind == 0 && h.fraction_q20 != 0)
            {
                return Err("noncanonical carbine ray result");
            }
            rays.push(RayRelation {
                graph: StagedArenaHitAirV1::compile(2, map.walls.len(), 0, slot)?,
                snapshot: ray_snapshot(prepared, &c.gather, map, slot)?,
                expected: h,
            });
        }
        // Gathering can clear protection before the canonical hazard phase.
        no_hazard(&gathered, map, &mut rows)?;
        let mut current = gathered.players;
        let mut expected_history = prepared.history.clone();
        for attacker in 0..2 {
            let victim = 1 - attacker;
            let trig = s.claims[tick][victim].trig;
            let (mut row, output) = contact(
                current,
                attacker,
                c.gather[attacker][7],
                c.gather[attacker][8],
                c.hits[attacker],
                [trig[0], trig[1]],
            )?;
            for (i, field) in [HP, STA, ABILITY_CD].into_iter().enumerate() {
                row.output(
                    output[i],
                    c.contacts[attacker][victim][field],
                    if tick == 1 && field == HP {
                        0
                    } else {
                        PLAYER_BOUNDS[field].0
                    },
                    PLAYER_BOUNDS[field].1,
                )?;
            }
            row.output(output[3], c.dealt[attacker], 0, 75)?;
            row.output(
                output[4],
                c.contacts[attacker][attacker][ATTACK_CD],
                0,
                65535,
            )?;
            rows.push(row);
            for slot in 0..2 {
                for field in 0..P {
                    if !(slot == victim && [HP, STA, ABILITY_CD].contains(&field)
                        || slot == attacker && field == ATTACK_CD)
                    {
                        eq(
                            &mut rows,
                            current[slot][field],
                            c.contacts[attacker][slot][field],
                        )?;
                    }
                }
            }
            current = c.contacts[attacker];
            if c.dealt[attacker] > 0 {
                expected_history.push([
                    prepared.globals[TICK] as u32,
                    attacker as u32,
                    victim as u32,
                    c.dealt[attacker] as u32,
                ]);
            }
        }
        if tick == 1 {
            final_death::complete(
                prepared,
                current,
                &expected_history,
                &statement.final_death,
                after,
                &mut rows,
            )?;
            continue;
        }
        if expected_history.len() > HISTORY_CAP || expected_history.len() != after.history.len() {
            return Err("carbine history capacity or append count mismatch");
        }
        for (expected, actual) in expected_history.iter().zip(&after.history) {
            eq_slice(&mut rows, &expected.map(i64::from), &actual.map(i64::from))?;
        }
        for slot in 0..2 {
            eq_slice(&mut rows, &current[slot], &after.players[slot])?;
        }
    }
    Ok(CarbineRelation { rows, rays })
}

#[cfg(test)]
#[path = "arena_carbine_air_tests.rs"]
mod tests;

#[path = "arena_carbine_stark_schedule.rs"]
mod schedule;
// Actual-native experiments remain unavailable to the standalone CPU runner.
#[cfg(feature = "test-utils")]
#[path = "arena_carbine_stark_research.rs"]
mod native;
