#!/usr/bin/env python3
"""Capture the canonical Arena attack prefix without changing its checkout.

Requires an explicit arena repository, Rust compiler and new output directory.
No environment variables, Cargo dependency downloads or production proof paths
are used. Copies the exact catalog and the original gather_attacks prefix into
an isolated Rust observation harness. Only ray/effect work after attack-related
state mutation is replaced by recording the selected weapon. The source seal
records that boundary and refuses source drift during compilation/execution.
This produces arithmetic fixtures, never authenticated input or proof evidence.
"""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess


def digest(data):
    return hashlib.sha256(data).hexdigest()


DRIVER = r"""
#![allow(dead_code, unused_variables)]
#[path = "catalog.rs"] mod catalog;
use catalog::AttackKind;
__CONTROLS__
struct Input { buttons:u32 }
struct PendingEffects { damage:(), entity_hits:(), healing:() }
struct Player {
    alive:bool, stance_ticks:u16, class:u8, weapon:u8, ammo:u16,
    reload_ticks:u16, guarding:bool, attack_cooldown:u16, charge:u16,
    charge_weapon:u8, stamina:i32, spawn_protection:u16,
}
struct World { players:Vec<Player>, shots:Vec<u8> }
impl World {
__ORIGINAL_PREFIX__
            self.shots.push(weapon);
        }
    }
}
fn capture(s:[i64;13]) {
    let p=Player {
        alive:s[0]!=0, stance_ticks:s[1] as u16, class:s[2] as u8, weapon:s[3] as u8,
        ammo:s[5] as u16, reload_ticks:s[6] as u16, guarding:s[7]!=0,
        attack_cooldown:s[8] as u16, charge:s[9] as u16, charge_weapon:s[10] as u8,
        stamina:s[11] as i32, spawn_protection:s[12] as u16,
    };
    let mut w=World { players:vec![p], shots:vec![] };
    w.gather_attacks(&[Input{buttons:s[4] as u32}],
        &mut PendingEffects{damage:(),entity_hits:(),healing:()});
    let p=&w.players[0];
    let after=[i64::from(p.ammo),i64::from(p.reload_ticks),i64::from(p.attack_cooldown),
        i64::from(p.charge),i64::from(p.charge_weapon),i64::from(p.stamina),
        i64::from(p.spawn_protection),w.shots.len() as i64,
        i64::from(w.shots.first().copied().unwrap_or(255))];
    println!("{}",s.into_iter().chain(after).map(|v|v.to_string()).collect::<Vec<_>>().join(" "));
}
fn main() {
    for weapon in 0..18 {
        let spec=catalog::WEAPONS[weapon];
        let state=[1,0,(weapon/2).min(5) as i64,weapon as i64,1,i64::from(spec.magazine),
            0,0,0,i64::from(spec.charge_ticks),weapon as i64,100,60];
        for buttons in 0..128 { let mut s=state; s[4]=buttons; capture(s); }
        for (at,values) in [
            (0,vec![0]),(1,vec![1,65535]),(5,vec![0,1,65535]),
            (6,vec![1,65535]),(7,vec![1]),(8,vec![1,65535]),
            (9,vec![0,i64::from(spec.charge_ticks.saturating_sub(1)),65535]),
            (10,vec![0,6,14,255]),
            (11,vec![0,i64::from((spec.stamina-1).max(0)),i64::from(spec.stamina)]),
        ] {
            for value in values {
                for buttons in [1,2,3,5,32,33,34,37] {
                    let mut s=state; s[at]=value; s[4]=buttons; capture(s);
                }
            }
        }
    }
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arena-root", type=Path, required=True)
    parser.add_argument("--rustc", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    root = args.arena_root.resolve(strict=True)
    compiler = args.rustc.resolve(strict=True)
    sources = {
        name: (root / "crates/arena-core/src" / name).read_bytes()
        for name in ["catalog.rs", "simulation/tick.rs", "simulation.rs", "lib.rs"]
    }
    tick = sources["simulation/tick.rs"].decode()
    start_marker = "    fn gather_attacks("
    stop_marker = "            let from = self.players[slot]"
    if tick.count(start_marker) != 1 or tick.count(stop_marker) != 1:
        raise ValueError("canonical attack-prefix observation markers changed")
    start, stop = tick.index(start_marker), tick.index(stop_marker)
    next_phase = tick.index("    fn advance_projectiles(", start)
    if not start < stop < next_phase:
        raise ValueError("canonical phase observation boundary changed")
    prefix = tick[start:stop]
    controls = []
    for name in ["FIRE", "MELEE", "BLOCK", "RELOAD"]:
        matches = re.findall(rf"^pub const {name}: u32 = \d+;$", sources["simulation.rs"].decode(), re.MULTILINE)
        if len(matches) != 1:
            raise ValueError(f"canonical control definition changed: {name}")
        controls.append(matches[0])
    driver = DRIVER.replace("__ORIGINAL_PREFIX__", prefix).replace("__CONTROLS__", "\n".join(controls)).encode()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    (output / "catalog.rs").write_bytes(sources["catalog.rs"])
    (output / "driver.rs").write_bytes(driver)
    command = [str(compiler), "--edition=2024", str(output / "driver.rs"), "-o", str(output / "observe")]
    with (output / "compile.log").open("w") as log:
        subprocess.run(command, stdout=log, stderr=subprocess.STDOUT, check=True)
    with (output / "arena_attack_reference.txt").open("wb") as fixture:
        subprocess.run([str(output / "observe")], stdout=fixture, check=True)
    for name, original in sources.items():
        if (root / "crates/arena-core/src" / name).read_bytes() != original:
            raise RuntimeError("canonical source changed during reference capture")
    fixture = (output / "arena_attack_reference.txt").read_bytes()
    if not fixture or any(len(line.split()) != 22 for line in fixture.splitlines()):
        raise ValueError("reference observation shape changed")
    metadata = {
        "schema": "iroha.arena.attack-prefix-reference.v1",
        "scope": "Original gather_attacks prefix only; no World authentication or cryptographic proof",
        "arena_revision": subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip(),
        "canonical_sources": {name: digest(data) for name, data in sources.items()},
        "observation_boundary": stop_marker.strip(),
        "original_prefix_sha256": digest(prefix.encode()),
        "generator_sha256": digest(Path(__file__).read_bytes()),
        "driver_sha256": digest(driver),
        "compiler": subprocess.check_output([str(compiler), "--version", "--verbose"], text=True),
        "compiler_sha256": digest(compiler.read_bytes()),
        "binary_sha256": digest((output / "observe").read_bytes()),
        "fixture_sha256": digest(fixture),
        "cases": len(fixture.splitlines()),
    }
    (output / "arena_attack_reference.json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(json.dumps({"cases": metadata["cases"], "fixture_sha256": metadata["fixture_sha256"]}))


if __name__ == "__main__":
    main()
