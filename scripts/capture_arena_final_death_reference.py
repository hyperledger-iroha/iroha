#!/usr/bin/env python3
"""Capture canonical final-tick lethal boundaries, original death batches and errors.

Requires an explicit Arena checkout, Rust 1.93.1 and a compatible cached sha2 rlib.
Copies the twelve already captured canonical files and appends access wrappers;
their original computational bodies remain byte-identical. Uses no Cargo, native
proofs, network or signals. Output must be a new directory. --update-fixtures
installs only the five new final-death observations in this worktree.
Run through the owned natural-EOF collector and observational disk/time guard.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import shutil
import subprocess

import capture_arena_prepare_reference as base

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "crates/iroha_core_privacy/tests/fixtures"
TICK_WRAPPER = r'''
pub(super) fn observe_prepare(w: &mut World, inputs: &[Input]) {
    w.prepare_players(inputs);
}
pub(super) fn observe_final_death_phases(
    w: &mut World, inputs: &[Input],
) -> Result<(Vec<World>, Vec<Option<usize>>, Vec<Vec<economy::Account>>), Error> {
    w.activate_abilities(inputs);
    let mut effects = PendingEffects::default();
    w.gather_attacks(inputs, &mut effects);
    let gathered = w.clone();
    w.advance_projectiles(&mut effects);
    w.entity_phase(&mut effects.damage);
    w.hazard_phase(&mut effects.damage);
    let PendingEffects { mut damage, entity_hits, healing } = effects;
    assert!(entity_hits.is_empty() && healing.is_empty());
    assert!(damage.len() <= 2);
    let sources = damage.iter().map(|hit| match hit.source {
        Source::Player(slot) => slot,
        _ => panic!("out-of-domain non-player damage"),
    }).collect::<Vec<_>>();
    assert!(sources.iter().all(|&slot| slot < 2));
    assert!(sources.windows(2).all(|pair| pair[0] < pair[1]));
    let mut phases = vec![gathered.clone()];
    for attacker in 0..2 {
        let mut prefix_world = gathered.clone();
        let mut prefix = damage.iter().copied().filter(|hit| {
            matches!(hit.source, Source::Player(slot) if slot <= attacker)
        }).collect::<Vec<_>>();
        prefix_world.resolve_damage(&mut prefix);
        phases.push(prefix_world);
    }
    w.resolve_healing(healing);
    let deaths = w.resolve_damage(&mut damage);
    let killers = deaths.killers.clone();
    assert_eq!(w.state_bytes(), phases[2].state_bytes());
    assert_eq!(w.events, phases[2].events);
    w.apply_entity_hits(&entity_hits);
    assert_eq!(w.config.mode, super::Mode::FreeForAll);
    assert_eq!(w.players.len(), 2);
    let mut stage_accounts = w.accounts.clone();
    let mut account_stages = Vec::new();
    let mut stage_awards = Vec::new();
    for (victim, &killer) in killers.iter().enumerate() {
        if w.players[victim].alive && w.players[victim].health <= 0 {
            assert_eq!(killer, Some(1 - victim));
            // Two-slot FFA has no third enemy distinct from victim and killer,
            // and no team pool. Assert the original history cannot supply one.
            assert!(!w.damage_history.iter().any(|h| h.victim == victim
                && Some(h.attacker) != killer && w.enemy(h.attacker, victim)));
            stage_awards.push((victim, killer, economy::apply_death(
                &mut stage_accounts, victim, killer, &[], &[], false,
            )?));
        }
        account_stages.push(stage_accounts.clone());
    }
    w.resolve_deaths(deaths)?;
    assert_eq!(stage_accounts, w.accounts);
    let original_awards = w.events.iter().filter_map(|event| match event {
        Event::Death { victim, killer, awards } => Some((*victim, *killer, awards.clone())),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(stage_awards, original_awards);
    phases.push(w.clone());
    w.complete_tick();
    phases.push(w.clone());
    Ok((phases, killers, account_stages))
}
'''
WORLD_WRAPPER = r'''
impl World {
    pub fn observed_prepare(&mut self, inputs: &[Input]) {
        tick::observe_prepare(self, inputs);
    }
    pub fn observed_final_death_phases(
        &self, inputs: &[Input],
    ) -> Result<(Vec<World>, Vec<Option<usize>>, Vec<Vec<crate::economy::Account>>), crate::Error> {
        tick::observe_final_death_phases(&mut self.clone(), inputs)
    }
}
'''


def limbs(value):
    """Encode an unsigned canonical account quantity as two little-endian limbs."""
    if not 0 <= value <= (1 << 64) - 1:
        raise ValueError("account quantity exceeds u64")
    return [value & 0xffffffff, value >> 32]


def account(initial=1000, paid=0, earnings=0, kills=0, deaths=None):
    """Construct a conserved-corpus account using exact prior tranche debits."""
    return (limbs(initial) + limbs(initial - (initial // 10) * paid)
            + limbs(earnings) + [kills, paid if deaths is None else deaths, paid])


def boundary(map_id=0):
    """Build a two-alive-player, unprotected, stationary canonical input boundary."""
    b = base.boundary(map_id, 301)
    for slot, p in enumerate(b[1]):
        p[3:9] = [slot * 1000, 0, 0, 0, slot * 32768, 0]
        p[9:22] = [125, 100, 1, 0, 0, 177, 0, 255, 24, 0, 0, 0, 0]
        p[25:27] = [0, 0]
    b[2][:] = [account(), account()]
    return b


def controls(final=(1, 0), first=(0, 0)):
    """Encode two stationary input ticks with players facing one another."""
    return [[base.ctl(button, 0, 0, slot * 32768, 0)
             for slot, button in enumerate(buttons)] for buttons in (first, final)]


def build_cases(maps_text):
    """Describe inputs only; all expected transitions are original World outputs."""
    cases, errors, supplied = [], [], []

    def add(name, b, cs, boundary_supplied=False):
        cases.append((name, b, cs))
        if boundary_supplied:
            supplied.append(name)

    for map_id in range(4):
        for button, label, damage in ((1, "carbine", 22), (2, "katana", 60)):
            for attacker in range(2):
                for health in (damage - 1, damage, damage + 1, 1):
                    b = boundary(map_id)
                    b[1][1 - attacker][9] = health
                    final = [0, 0]
                    final[attacker] = button
                    add(f"death-map{map_id}-{label}-slot{attacker}-hp{health}", b, controls(final))
        for left, right in ((1, 1), (2, 2), (1, 2), (2, 1)):
            b = boundary(map_id)
            b[1][0][9] = 22 if right == 1 else 60
            b[1][1][9] = 22 if left == 1 else 60
            add(f"death-map{map_id}-mutual-{left}-{right}", b, controls((left, right)))

    for button, label, damage, marked in ((1, "carbine", 22, 27), (2, "katana", 60, 75)):
        for mark in (1, 2, 3, 65535):
            b = boundary()
            b[1][1][9] = marked
            b[1][1][26] = mark
            add(f"death-{label}-mark-{mark}", b, controls((button, 0)))
        for mark in (0, 3):
            amount = (damage if mark == 0 else marked)
            for delta in (-1, 0, 1):
                b = boundary()
                b[1][1][9] = (amount + 1) // 2 + delta
                b[1][1][20] = 10
                b[1][1][26] = mark
                add(f"death-{label}-halfguard-mark{mark}-delta{delta}", b,
                    controls((button, 4), (0, 4)))
        for guard_ticks in (0, 6, 7):
            b = boundary()
            b[1][1][9] = 1
            b[1][1][20] = guard_ticks
            add(f"death-{label}-parry-boundary-{guard_ticks}", b,
                controls((button, 4), (0, 4)))

    b = boundary()
    b[1][0][9] = 60
    add("death-first-nonlethal-carbine-final-other-katana", b, controls((0, 2), (1, 0)))
    b = boundary()
    b[1][1][9] = 22
    b[1][1][13] = 200
    b[1][1][15:17] = [123, 1]
    add("death-clears-retained-charge", b, controls((1, 1), (0, 1)))
    b = boundary()
    b[1][1][9] = 22
    b[1][1][18] = 90
    b[1][1][17] = 3
    add("death-clears-active-reload", b, controls())
    b = boundary()
    b[1][1][9] = 27
    b[1][1][26] = 65535
    add("death-clears-mark", b, controls())
    b = boundary()
    b[1][1][9] = 22
    b[3][:] = [[1, 0, 1, 5], [2, 1, 0, 7], [301, 0, 1, 11], [301, 1, 0, 13]]
    add("death-history-target-removal-surviving-target-retained", b, controls())

    for victim in range(2):
        for paid in (0, 8, 9):
            b = boundary()
            b[1][victim][9] = 22
            b[2][victim] = account(paid=paid)
            b[2][1 - victim] = account(earnings=100 * paid)
            final = [0, 0]
            final[1 - victim] = 1
            add(f"death-paid-{paid}-victim{victim}", b, controls(final))
    for left, right in ((0, 0), (9, 0), (9, 9)):
        b = boundary()
        b[1][0][9] = b[1][1][9] = 22
        b[2][:] = [account(paid=left, earnings=100 * right), account(paid=right, earnings=100 * left)]
        add(f"death-mutual-paid-{left}-{right}", b, controls((1, 1)))
    b = boundary()
    b[0][3:6] = [0, 0, 1]
    b[1][1][9] = 22
    b[2][:] = [account(0), account(0)]
    add("death-offline-zero-tranche", b, controls())

    for initial, paid, label in ((10 * ((1 << 32) - 1), 1, "limb-borrow-and-credit-carry"),
                                  (((1 << 64) - 1) // 10 * 10, 9, "upper-u64-exact-tenth")):
        b = boundary()
        b[1][1][9] = 22
        b[2][:] = [account(initial, earnings=(initial // 10) * paid), account(initial, paid=paid)]
        add(f"death-{label}", b, controls())
    for initial in (1, 9, 1003):
        b = boundary()
        b[1][1][9] = 22
        b[2][:] = [account(initial), account(initial)]
        add(f"death-boundary-supplied-initial-{initial}", b, controls(), True)
    b = boundary()
    b[1][1][9] = 22
    b[2][:] = [account(1003, earnings=900), account(1003, paid=9)]
    add("death-boundary-supplied-odd-tenth-residual", b, controls(), True)

    for label, kills, deaths in (("unique-kills", (0, 0), (0, 0)),
                                  ("kills-tied-fewer-deaths", (0, 1), (0, 0)),
                                  ("complete-tie-draw", (0, 1), (1, 0)),
                                  ("victim-wins-most-kills", (0, 10), (0, 0))):
        b = boundary()
        b[0][2] = b[0][6] + 2
        b[1][1][9] = 22
        for slot in range(2):
            b[2][slot][6:8] = [kills[slot], deaths[slot]]
        add(f"death-clock-{label}", b, controls())
    b = boundary()
    b[1][1][9] = 22
    b[2][:] = [account(earnings=900), account(paid=9, kills=10)]
    add("death-exhausted-victim-wins-most-kills", b, controls())
    b = boundary()
    b[0][2] = b[0][6] + 2
    b[1][1][9] = 22
    b[2][:] = [account(earnings=900), account(paid=9)]
    add("death-clock-and-exhaustion-same-tick", b, controls())

    b = boundary()
    b[1][1][9] = 22
    add("reject-death-in-first-tick", b, controls((0, 0), (1, 0)))
    b = boundary()
    b[1][1][11:13] = [0, 10]
    b[1][1][9] = 0
    add("reject-dead-preparation", b, controls((0, 0)))
    b = boundary()
    b[1][1][11:13] = [0, 1]
    b[1][1][9] = 0
    add("reject-respawn-in-first-preparation", b, controls((0, 0)))
    b = boundary()
    b[1][0][25] = 8
    add("reject-active-stance", b, controls((0, 0)))
    b = boundary()
    b[1][0][14] = 0
    add("reject-ability-request", b, controls((0, 0), (16, 0)))
    b = boundary()
    b[1][0][2] = 0
    add("reject-noncarbine-equipped", b, controls((0, 0)))
    b = boundary()
    b[1][0][1:3] = [1, 3]
    b[1][0][9] = 100
    add("reject-nonzero-class", b, controls((0, 0)))

    for field, label in ((6, "kills-overflow"), (7, "deaths-overflow")):
        b = boundary()
        b[1][1][9] = 22
        b[2][0 if field == 6 else 1][field] = 0xffffffff
        errors.append((f"error-{label}", b, controls()))
    b = boundary()
    b[1][1][9] = 22
    b[2][1] = account(paid=9)
    b[2][0] = limbs((1 << 64) - 1 - 949) + limbs(1) + limbs((1 << 64) - 1 - 50) + [0, 0, 0]
    errors.append(("error-earnings-u64-overflow", b, controls()))
    b = boundary()
    b[1][1][9] = 22
    b[2][1] = account(paid=9)
    b[2][1][2:4] = limbs(99)
    b[2][0] = account(earnings=901)
    errors.append(("error-insufficient-reserve-tranche", b, controls()))
    b = boundary()
    b[1][1][9] = 22
    b[2][1][8] = 10
    errors.append(("error-already-ten-paid-deaths", b, controls()))
    b = boundary()
    b[0][2] = b[0][6] + 1
    errors.append(("error-first-tick-terminal", b, controls((0, 0))))
    if len({name for name, _, _ in cases + errors}) != len(cases) + len(errors):
        raise ValueError("duplicate case name")
    return cases, errors, supplied


def encode_inputs(cases):
    """Write the existing full-boundary observer input layout without expectations."""
    return "".join(name + " " + " ".join(map(str, sum(sum(cs, []), []) + base.flat(b))) + "\n"
                   for name, b, cs in cases)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arena-root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--sha2-rlib", type=Path, required=True)
    parser.add_argument("--toolchain", default="1.93.1")
    parser.add_argument("--update-fixtures", action="store_true")
    args = parser.parse_args()
    arena = args.arena_root.resolve()
    source = arena / "crates/arena-core/src"
    dependency = args.sha2_rlib.resolve()
    if not dependency.is_file():
        parser.error("sha2 rlib is missing")
    if shutil.disk_usage(ROOT).free < 30 * 1024**3:
        parser.error("disk reserve below 30 GiB before standalone observer launch")
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    canonical = out / "canonical"
    canonical.mkdir()
    hashes = {name: base.digest(source / name) for name in base.SOURCES}
    previous = json.loads((FIXTURES / "arena_melee_reference.json").read_text())
    if hashes != previous["canonical_sources"]:
        raise ValueError("canonical source differs from the frozen melee oracle")
    revision = subprocess.check_output(["git", "-C", str(arena), "rev-parse", "HEAD"], text=True).strip()
    for name in base.SOURCES:
        target = canonical / name
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / name, target)
        committed = subprocess.check_output(["git", "-C", str(arena), "show", revision + ":crates/arena-core/src/" + name])
        if committed != target.read_bytes():
            raise ValueError("canonical source is not committed: " + name)
    with (canonical / "simulation/tick.rs").open("a") as stream:
        stream.write(TICK_WRAPPER)
    with (canonical / "simulation.rs").open("a") as stream:
        stream.write(WORLD_WRAPPER)
    lib = (canonical / "lib.rs").read_text()
    marker = "pub const ABI_VERSION:"
    if lib.count(marker) != 1:
        raise ValueError("canonical constants marker changed")
    observer = ROOT / "scripts/arena_prepare_observer.rs"
    supplement = ROOT / "scripts/arena_final_death_observer.rs"
    driver = observer.read_text().replace("//!", "//")
    if driver.count("fn main() {") != 1:
        raise ValueError("observer main marker changed")
    driver = driver.replace("fn main() {", "fn preparation_observer_main() {")
    main_source = canonical / "main.rs"
    main_source.write_text("pub mod catalog; pub mod economy; pub mod math; pub mod maps; pub mod simulation;\n"
                           + lib[lib.index(marker):] + driver + supplement.read_text().replace("//!", "//"))
    command = ["rustc", f"+{args.toolchain}", "--edition=2024", "-C", "opt-level=1",
               "-C", "debug-assertions=yes", "-C", "overflow-checks=yes", str(main_source),
               "-L", f"dependency={dependency.parent}", "--extern", f"sha2={dependency}",
               "-o", str(canonical / "observe")]
    (out / "command.json").write_text(json.dumps(command, indent=2) + "\n")
    with (out / "compile.log").open("wb") as log:
        subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
    maps = subprocess.run([str(canonical / "observe"), "--maps"], capture_output=True, text=True, check=True).stdout
    if maps.encode() != (FIXTURES / "arena_prepare_maps.txt").read_bytes():
        raise ValueError("canonical maps differ")
    cases, error_cases, supplied = build_cases(maps)
    inputs = encode_inputs(cases)
    (out / "inputs.txt").write_text(inputs)
    result = subprocess.run([str(canonical / "observe")], input=inputs, text=True, capture_output=True)
    (out / "observer-stdout.log").write_text(result.stdout)
    (out / "observer-stderr.log").write_text(result.stderr)
    result.check_returncode()
    supported = [name for name, _, _ in cases if not name.startswith("reject-")]
    if [line.split()[0] for line in result.stdout.splitlines()] != [name for name, _, _ in cases]:
        raise ValueError("incomplete boundary capture")
    phase_lines = [line for line in result.stderr.splitlines() if not line.startswith("account-stage ")]
    account_lines = [line.removeprefix("account-stage ") for line in result.stderr.splitlines() if line.startswith("account-stage ")]
    if [(line.split()[0], int(line.split()[1])) for line in phase_lines] != [(name, tick) for name in supported for tick in range(2)]:
        raise ValueError("phase inventory differs")
    if any(len(line.split()) != 158 for line in phase_lines):
        raise ValueError("phase field inventory differs")
    if [(line.split()[0], int(line.split()[1])) for line in account_lines] != [(name, tick) for name in supported for tick in range(2)]:
        raise ValueError("account-stage inventory differs")
    if any(len(line.split()) != 38 for line in account_lines):
        raise ValueError("account-stage field inventory differs")
    error_inputs = encode_inputs(error_cases)
    (out / "error-inputs.txt").write_text(error_inputs)
    error_result = subprocess.run([str(canonical / "observe"), "--errors"], input=error_inputs, text=True, capture_output=True)
    (out / "errors-stdout.log").write_text(error_result.stdout)
    (out / "errors-stderr.log").write_text(error_result.stderr)
    error_result.check_returncode()
    observed_errors = [line.split(" ", 2) for line in error_result.stdout.splitlines()]
    if [row[0] for row in observed_errors] != [name for name, _, _ in error_cases]:
        raise ValueError("error inventory differs")
    if hashes != {name: base.digest(source / name) for name in base.SOURCES}:
        raise ValueError("canonical source changed during capture")
    for name in base.SOURCES:
        if not (canonical / name).read_bytes().startswith((source / name).read_bytes()):
            raise ValueError("canonical body changed: " + name)
    fixture = out / "arena_final_death_reference.txt"
    fixture.write_text(result.stdout)
    phases = out / "arena_final_death_intermediates.txt"
    phases.write_text("\n".join(phase_lines) + "\n")
    account_stages = out / "arena_final_death_account_stages.txt"
    account_stages.write_text("\n".join(account_lines) + "\n")
    errors_path = out / "arena_final_death_errors.json"
    errors_path.write_text(json.dumps({
        "schema": "iroha.arena.final-death-errors.v1",
        "scope": "Boundary-supplied original World::step errors; not admission-derived successful cases.",
        "cases": [{"name": row[0], "tick_index": int(row[1]), "error_debug": row[2],
                   "input": error_inputs.splitlines()[index]} for index, row in enumerate(observed_errors)],
    }, indent=2) + "\n")
    metadata = {
        "schema": "iroha.arena.final-death-reference.v1", "arena_revision": revision,
        "canonical_sources": hashes, "canonical_sources_match_previous_revision": previous["arena_revision"],
        "cases": len(cases), "supported_cases": len(supported), "supported_case_names": supported,
        "rejected_cases": [name for name, _, _ in cases if name.startswith("reject-")],
        "boundary_supplied_not_admission_derived": supplied,
        "boundary_scope": "All cases start from supplied conserved accounts; zero/odd tranches are explicitly boundary-supplied, not asserted admission-derived. No authenticated prior-history or admission qualification is claimed.",
        "error_cases": len(error_cases), "fixture_sha256": base.digest(fixture),
        "intermediates_sha256": base.digest(phases), "errors_sha256": base.digest(errors_path),
        "account_stages_sha256": base.digest(account_stages),
        "maps_fixture_sha256": base.digest(FIXTURES / "arena_prepare_maps.txt"),
        "observer_source_sha256": base.digest(observer), "supplement_source_sha256": base.digest(supplement),
        "capture_script_sha256": base.digest(Path(__file__)), "capture_base_sha256": base.digest(Path(base.__file__)),
        "observer_main_sha256": base.digest(main_source), "observer_binary_sha256": base.digest(canonical / "observe"),
        "sha2_rlib_sha256": base.digest(dependency), "command": command,
        "transforms": ["Append access wrappers only; original twelve canonical file bodies byte unchanged.",
                       "Driver invokes untouched World::step for five boundaries.",
                       "Intermediate observer invokes original whole gather/damage/deaths/completion batch, retaining PendingDeaths.",
                       "Ordered contacts use original resolve_damage on cloned gathered states with damage prefixes; death uses the original whole batch once.",
                       "Account stages use original economy::apply_death on cloned accounts, asserting empty two-slot FFA assist/team pools and matching final whole-batch accounts/awards.",
                       "Every supported completion state byte and event is compared with untouched World::step."],
        "intermediate_tokens": 158,
        "intermediate_layout": "name tick; gather[2][9]; ordered contact players[2][2][27]; dealt[2]; killer_by_victim[2] (255 none); lethal_by_victim[2]; sole_other_slot_award_by_victim[2][2 u32 limbs]; postdeath_accounts[2][9]; ordered_death_victims[2] (255 padding)",
        "account_stage_tokens": 38,
        "account_stage_layout": "name tick; accounts_after_victim_slot[2][2][9], including unchanged stage for a nonlethal victim",
        "scope": "Independent canonical CPU observations only; no native proof, Core authority, settlement, admission or full-match qualification.",
    }
    (out / "arena_final_death_reference.json").write_text(json.dumps(metadata, indent=2) + "\n")
    if args.update_fixtures:
        for name in ("arena_final_death_reference.txt", "arena_final_death_reference.json",
                     "arena_final_death_intermediates.txt", "arena_final_death_errors.json",
                     "arena_final_death_account_stages.txt"):
            shutil.copyfile(out / name, FIXTURES / name)
    print(json.dumps({"cases": len(cases), "supported": len(supported), "errors": len(error_cases), "output": str(out)}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
