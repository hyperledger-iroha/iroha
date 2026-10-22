//! Append-only observer for the canonical preparation fixture capture.
//! It is appended after the original reference modules/constants, not built alone.
use economy::Account;
use math::Vec3;
use simulation::{Config, DamageRecord, Input, Mode, Participant, Player, Winner, World};
use std::io::{self, BufRead};
fn word(it: &mut std::str::SplitWhitespace<'_>) -> i64 {
    it.next().unwrap().parse().unwrap()
}
fn take<const N: usize>(it: &mut std::str::SplitWhitespace<'_>) -> [i64; N] {
    std::array::from_fn(|_| word(it))
}
fn read_world(it: &mut std::str::SplitWhitespace<'_>) -> World {
    let g = take::<21>(it);
    let pp = [take::<27>(it), take::<27>(it)];
    let aa = [take::<9>(it), take::<9>(it)];
    let count = word(it);
    let history = (0..count).map(|_| take::<4>(it)).collect::<Vec<_>>();
    let mut w = World::new(
        Config {
            mode: Mode::FreeForAll,
            map: g[1] as u8,
            max_ticks: g[2] as u32,
            base_bond: g[3] as u64 | ((g[4] as u64) << 32),
            offline: g[5] != 0,
        },
        &[
            Participant {
                team: 0,
                class: 0,
                weapon: 0,
                bond: (g[3] as u64) | ((g[4] as u64) << 32),
                special_entitled: false,
            },
            Participant {
                team: 1,
                class: 0,
                weapon: 0,
                bond: (g[3] as u64) | ((g[4] as u64) << 32),
                special_entitled: false,
            },
        ],
    )
    .unwrap();
    for s in 0..2 {
        let p = pp[s];
        w.players[s] = Player {
            team: p[0] as u8,
            class: p[1] as u8,
            weapon: p[2] as u8,
            position: Vec3::new(p[3] as i32, p[4] as i32, p[5] as i32),
            velocity_z: p[6] as i32,
            yaw: p[7] as u16,
            pitch: p[8] as i16,
            health: p[9] as i32,
            stamina: p[10] as i32,
            alive: p[11] != 0,
            respawn_ticks: p[12] as u32,
            attack_cooldown: p[13] as u16,
            ability_cooldown: p[14] as u16,
            charge: p[15] as u16,
            charge_weapon: p[16] as u8,
            ammo: p[17] as u16,
            reload_ticks: p[18] as u16,
            guarding: p[19] != 0,
            guard_ticks: p[20] as u16,
            spawn_protection: p[21] as u16,
            admitted_special: (p[22] != 255).then_some(p[22] as u8),
            pending_loadout: (p[23] != 255).then_some((p[23] as u8, p[24] as u8)),
            stance_ticks: p[25] as u16,
            marked_ticks: p[26] as u16,
        };
        let a = aa[s];
        w.accounts[s] = Account {
            initial: a[0] as u64 | ((a[1] as u64) << 32),
            remaining: a[2] as u64 | ((a[3] as u64) << 32),
            earnings: a[4] as u64 | ((a[5] as u64) << 32),
            kills: a[6] as u32,
            deaths: a[7] as u32,
            paid_deaths: a[8] as u32,
        };
    }
    w.tick = g[6] as u32;
    w.next_entity_id = g[9] as u32;
    w.terminal = g[10] != 0;
    w.score = [g[11] as u32, g[12] as u32];
    w.control_owner = (g[13] != 255).then_some(g[13] as u8);
    w.control_progress = g[14] as i32;
    w.overtime = g[15] != 0;
    w.payload_progress = g[16] as i32;
    w.payload_checkpoints = g[17] as u8;
    w.payload_idle = g[18] as u16;
    w.damage_history = history
        .iter()
        .map(|h| DamageRecord {
            tick: h[0] as u32,
            attacker: h[1] as usize,
            victim: h[2] as usize,
            damage: h[3] as u32,
        })
        .collect();
    w
}
fn snapshot(w: &World) -> Vec<i64> {
    let World {
        config,
        tick,
        players,
        accounts,
        projectiles,
        entities,
        removed_entities: _,
        events: _,
        next_entity_id,
        damage_history,
        terminal,
        score,
        control_owner,
        control_progress,
        overtime,
        payload_progress,
        payload_checkpoints,
        payload_idle,
        winner,
    } = w;
    let Config {
        mode,
        map,
        max_ticks,
        base_bond,
        offline,
    } = config;
    let (wt, wv) = match winner {
        None => (0, 0),
        Some(Winner::Team(t)) => (1, i64::from(*t)),
        Some(Winner::Slot(s)) => (2, *s as i64),
        Some(Winner::Draw) => (3, 0),
    };
    let mut out = vec![
        *mode as i64,
        i64::from(*map),
        i64::from(*max_ticks),
        *base_bond as u32 as i64,
        (*base_bond >> 32) as i64,
        i64::from(*offline),
        i64::from(*tick),
        projectiles.len() as i64,
        entities.len() as i64,
        i64::from(*next_entity_id),
        i64::from(*terminal),
        i64::from(score[0]),
        i64::from(score[1]),
        i64::from(control_owner.unwrap_or(255)),
        i64::from(*control_progress),
        i64::from(*overtime),
        i64::from(*payload_progress),
        i64::from(*payload_checkpoints),
        i64::from(*payload_idle),
        wt,
        wv,
    ];
    assert!(projectiles.is_empty() && entities.is_empty());
    for p in players {
        let Player {
            team,
            class,
            weapon,
            position,
            velocity_z,
            yaw,
            pitch,
            health,
            stamina,
            alive,
            respawn_ticks,
            attack_cooldown,
            ability_cooldown,
            charge,
            charge_weapon,
            ammo,
            reload_ticks,
            guarding,
            guard_ticks,
            spawn_protection,
            admitted_special,
            pending_loadout,
            stance_ticks,
            marked_ticks,
        } = p;
        let Vec3 { x, y, z } = position;
        let (pc, pw) = pending_loadout.unwrap_or((255, 255));
        out.extend([
            i64::from(*team),
            i64::from(*class),
            i64::from(*weapon),
            i64::from(*x),
            i64::from(*y),
            i64::from(*z),
            i64::from(*velocity_z),
            i64::from(*yaw),
            i64::from(*pitch),
            i64::from(*health),
            i64::from(*stamina),
            i64::from(*alive),
            i64::from(*respawn_ticks),
            i64::from(*attack_cooldown),
            i64::from(*ability_cooldown),
            i64::from(*charge),
            i64::from(*charge_weapon),
            i64::from(*ammo),
            i64::from(*reload_ticks),
            i64::from(*guarding),
            i64::from(*guard_ticks),
            i64::from(*spawn_protection),
            i64::from(admitted_special.unwrap_or(255)),
            i64::from(pc),
            i64::from(pw),
            i64::from(*stance_ticks),
            i64::from(*marked_ticks),
        ]);
    }
    for a in accounts {
        let Account {
            initial,
            remaining,
            earnings,
            kills,
            deaths,
            paid_deaths,
        } = a;
        for n in [initial, remaining, earnings] {
            out.extend([*n as u32 as i64, (*n >> 32) as i64]);
        }
        out.extend([
            i64::from(*kills),
            i64::from(*deaths),
            i64::from(*paid_deaths),
        ]);
    }
    out.push(damage_history.len() as i64);
    for h in damage_history {
        let DamageRecord {
            tick,
            attacker,
            victim,
            damage,
        } = h;
        out.extend([
            i64::from(*tick),
            *attacker as i64,
            *victim as i64,
            i64::from(*damage),
        ]);
    }
    out
}
// Independently observe the reference Q20 slab operation on actual map walls.
fn observe_slabs() {
    for arena in &maps::ARENAS {
        for (index, wall) in arena.walls.iter().enumerate().skip(4).take(4) {
            let expanded = wall.aabb.expanded(350, 850);
            for axis in 0..2 {
                for offset in [-101, -1, 0, 1, 101] {
                    for delta in [-100, -1, 0, 1, 100] {
                        for height_offset in [-1, 0, 1] {
                            let mut from = Vec3::new(
                                (expanded.min.x + expanded.max.x) / 2,
                                (expanded.min.y + expanded.max.y) / 2,
                                expanded.max.z + height_offset,
                            );
                            if axis == 0 {
                                from.x = expanded.min.x + offset;
                            } else {
                                from.y = expanded.min.y + offset;
                            }
                            let mut to = from;
                            if axis == 0 {
                                to.x += delta;
                            } else {
                                to.y += delta;
                            }
                            let hit =
                                expanded.contains(to) || expanded.intersect(from, to).is_some();
                            println!(
                                "{} {} {} {} {} {} {} {} {}",
                                arena.id,
                                index,
                                from.x,
                                from.y,
                                from.z,
                                to.x,
                                to.y,
                                to.z,
                                u8::from(hit)
                            );
                        }
                    }
                }
            }
        }
    }
}
fn main() {
    if std::env::args().any(|a| a == "--slabs") {
        observe_slabs();
        return;
    }
    if std::env::args().any(|a| a == "--maps") {
        for a in &maps::ARENAS {
            let b = a.bounds;
            let mut v = vec![
                i64::from(a.id),
                b.min_x as i64,
                b.min_y as i64,
                b.max_x as i64,
                b.max_y as i64,
            ];
            v.extend(a.map_digest().map(i64::from));
            v.push(a.walls.len() as i64);
            for w in a.walls {
                let b = w.aabb;
                v.extend([
                    b.min.x as i64,
                    b.min.y as i64,
                    b.min.z as i64,
                    b.max.x as i64,
                    b.max.y as i64,
                    b.max.z as i64,
                ]);
            }
            v.push(a.hazards.len() as i64);
            for h in a.hazards {
                let b = h.volume;
                v.extend([
                    b.min.x as i64,
                    b.min.y as i64,
                    b.min.z as i64,
                    b.max.x as i64,
                    b.max.y as i64,
                    b.max.z as i64,
                    h.period as i64,
                ]);
            }
            println!(
                "{}",
                v.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        return;
    }
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut it = line.split_whitespace();
        let name = it.next().unwrap();
        let controls = take::<32>(&mut it);
        let mut w = read_world(&mut it);
        assert!(it.next().is_none());
        let mut values = controls.to_vec();
        values.extend(snapshot(&w));
        for t in 0..2 {
            let inputs = std::array::from_fn::<_, 2, _>(|s| {
                Input::decode(std::array::from_fn(|i| controls[t * 16 + s * 8 + i] as u8)).unwrap()
            });
            let mut prep = w.clone();
            prep.observed_prepare(&inputs);
            values.extend(snapshot(&prep));
            w.step(&inputs).unwrap();
            values.extend(snapshot(&w));
        }
        println!(
            "{name} {}",
            values
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
}
