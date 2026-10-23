//! Append-only final-death observation driver for copied canonical Arena code.
//! Expected values come from original phase methods and untouched World::step.

fn observe_final_death_phases(
    name: &str,
    tick: usize,
    prepared: &World,
    inputs: &[Input],
    completed: &World,
) {
    let (phases, killers, account_stages) = prepared.observed_final_death_phases(inputs).unwrap();
    assert_eq!(phases.len(), 5);
    assert_eq!(
        phases[4].state_bytes(),
        completed.state_bytes(),
        "{name} tick {tick}"
    );
    assert_eq!(
        phases[4].events, completed.events,
        "{name} tick {tick} events"
    );
    let mut out = Vec::new();
    for slot in 0..2 {
        let p = &phases[0].players[slot];
        let shots = phases[0]
            .events
            .iter()
            .filter_map(|event| match event {
                simulation::Event::Shot { slot: who, weapon } if *who == slot => Some(*weapon),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(shots.len() <= 1);
        out.extend([
            i64::from(p.ammo),
            i64::from(p.reload_ticks),
            i64::from(p.attack_cooldown),
            i64::from(p.charge),
            i64::from(p.charge_weapon),
            i64::from(p.stamina),
            i64::from(p.spawn_protection),
            i64::from(!shots.is_empty()),
            i64::from(shots.first().copied().unwrap_or(255)),
        ]);
    }
    for phase in &phases[1..=2] {
        out.extend_from_slice(&snapshot(phase)[21..75]);
    }
    for attacker in 0..2 {
        let dealt: i64 = phases[2]
            .events
            .iter()
            .filter_map(|event| match event {
                simulation::Event::Damage {
                    attacker: who,
                    amount,
                    ..
                } if *who == attacker => Some(i64::from(*amount)),
                _ => None,
            })
            .sum();
        out.push(dealt);
    }
    out.extend(
        killers
            .iter()
            .map(|killer| killer.map_or(255, |slot| slot as i64)),
    );
    let deaths = phases[3]
        .events
        .iter()
        .filter_map(|event| match event {
            simulation::Event::Death {
                victim,
                killer,
                awards,
            } => Some((*victim, *killer, awards)),
            _ => None,
        })
        .collect::<Vec<_>>();
    for victim in 0..2 {
        out.push(i64::from(deaths.iter().any(|(who, _, _)| *who == victim)));
    }
    for victim in 0..2 {
        let death = deaths.iter().find(|(who, _, _)| *who == victim);
        let amount = death.map_or(0, |(_, killer, awards)| {
            assert_eq!(*killer, killers[victim]);
            assert!(awards.len() <= 1);
            assert!(awards.iter().all(|a| a.slot == 1 - victim));
            awards.first().map_or(0, |a| a.amount)
        });
        out.extend([amount as u32 as i64, (amount >> 32) as i64]);
    }
    out.extend_from_slice(&snapshot(&phases[3])[75..93]);
    assert!(deaths.len() <= 2);
    assert!(deaths.windows(2).all(|pair| pair[0].0 < pair[1].0));
    out.extend((0..2).map(|i| deaths.get(i).map_or(255, |(victim, _, _)| *victim as i64)));
    assert_eq!(out.len(), 156);
    eprintln!(
        "{name} {tick} {}",
        out.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    );
    let mut stages = Vec::new();
    for accounts in &account_stages {
        for a in accounts {
            for value in [a.initial, a.remaining, a.earnings] {
                stages.extend([value as u32 as i64, (value >> 32) as i64]);
            }
            stages.extend([
                i64::from(a.kills),
                i64::from(a.deaths),
                i64::from(a.paid_deaths),
            ]);
        }
    }
    assert_eq!(stages.len(), 36);
    eprintln!(
        "account-stage {name} {tick} {}",
        stages
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    );
}

fn main() {
    if std::env::args().any(|arg| arg == "--maps" || arg == "--slabs") {
        preparation_observer_main();
        return;
    }
    let errors = std::env::args().any(|arg| arg == "--errors");
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let mut it = line.split_whitespace();
        let name = it.next().unwrap();
        let controls = take::<32>(&mut it);
        let mut world = read_world(&mut it);
        assert!(it.next().is_none());
        assert!(
            economy::conserved(&world.accounts),
            "{name} input conservation"
        );
        let mut values = controls.to_vec();
        values.extend(snapshot(&world));
        let mut observed_error = false;
        for tick in 0..2 {
            let inputs = std::array::from_fn::<_, 2, _>(|slot| {
                Input::decode(std::array::from_fn(|i| {
                    controls[tick * 16 + slot * 8 + i] as u8
                }))
                .unwrap()
            });
            let mut prepared = world.clone();
            prepared.observed_prepare(&inputs);
            values.extend(snapshot(&prepared));
            let result = world.step(&inputs);
            if errors {
                if let Err(error) = result {
                    println!("{name} {tick} {error:?}");
                    observed_error = true;
                    break;
                }
            } else {
                result.unwrap_or_else(|error| panic!("{name} tick {tick}: {error:?}"));
                if !name.starts_with("reject-") {
                    assert!(
                        prepared.players.iter().all(|p| p.alive && p.health > 0),
                        "{name} preparation"
                    );
                    if tick == 0 {
                        assert!(
                            !world.terminal
                                && world.players.iter().all(|p| p.alive && p.health > 0),
                            "{name} first tick"
                        );
                    }
                    observe_final_death_phases(name, tick, &prepared, &inputs, &world);
                }
            }
            values.extend(snapshot(&world));
        }
        if errors {
            assert!(
                observed_error,
                "{name} expected an original World::step error"
            );
        } else {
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
}
