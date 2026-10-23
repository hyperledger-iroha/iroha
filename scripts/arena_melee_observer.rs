//! Supplement for the append-only canonical melee capture driver.
//! All values below are observations of original phase methods, not equations.
fn observe_melee_phases(name: &str, tick: usize, prepared: &World, inputs: &[Input]) {
    if name.starts_with("reject-") {
        return;
    }
    let phases = prepared.observed_melee_phases(inputs);
    let mut out = Vec::new();
    for slot in 0..2 {
        let p = &phases[0].players[slot];
        let shot = phases[0].events.iter().find_map(|e| match e {
            simulation::Event::Shot { slot: who, weapon } if *who == slot => Some(*weapon),
            _ => None,
        });
        out.extend([
            i64::from(p.ammo),
            i64::from(p.reload_ticks),
            i64::from(p.attack_cooldown),
            i64::from(p.charge),
            i64::from(p.charge_weapon),
            i64::from(p.stamina),
            i64::from(p.spawn_protection),
            i64::from(shot.is_some()),
            i64::from(shot.unwrap_or(255)),
        ]);
    }
    for phase in &phases[1..] {
        // The existing exhaustive World observer owns the 27-player-field layout.
        out.extend_from_slice(&snapshot(phase)[21..21 + 2 * 27]);
    }
    for attacker in 0..2 {
        let dealt: i64 = phases[attacker + 1]
            .events
            .iter()
            .filter_map(|e| match e {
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
    eprintln!(
        "{name} {tick} {}",
        out.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    );
}
