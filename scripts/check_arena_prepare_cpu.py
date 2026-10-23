#!/usr/bin/env python3
"""Run the unregistered preparation relation's standalone actual-source CPU tests.

Prerequisites: Rust 1.93.1 and compatible cached zeroize/thiserror/sha2/norito rlibs from
this workspace. Pass each with --extern name=/absolute/path. No Cargo dependency
build, prover, registry change or network operation is performed. The fresh output
directory retains commands, source/dependency hashes, raw logs and the result.
This harness extracts the actual native base-field implementation, but does not
compile the whole privacy crate or qualify a native proof/layout.
"""
from __future__ import annotations
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import time
import platform

MODULES = ("integer_air", "checked_integer_air", "arena_aim_air", "arena_attack_air", "arena_geometry_air", "arena_staged_hit_air", "arena_prepare_air")
ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "crates/iroha_core_privacy/src"


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def field_body(source: str) -> str:
    start = "/// Canonical Goldilocks field element."
    end = "/// Quartic extension of Goldilocks defined"
    if source.count(start) != 1 or source.count(end) != 1:
        raise ValueError("native field extraction markers changed")
    return source[source.index(start):source.index(end)]


def verify_reference(fixtures: Path, observer: Path, capture: Path) -> dict:
    """Reject stale/tampered observations before compiling the CPU candidate."""
    meta = json.loads((fixtures / "arena_prepare_reference.json").read_text())
    if not isinstance(meta, dict) or meta.get("schema") != "iroha.arena.prepare-reference.v1":
        raise ValueError("unsupported canonical observation metadata")
    bindings = {
        "fixture_sha256": fixtures / "arena_prepare_reference.txt",
        "maps_fixture_sha256": fixtures / "arena_prepare_maps.txt",
        "motion_fixture_sha256": fixtures / "arena_prepare_motion_reference.txt",
        "observer_source_sha256": observer,
        "capture_script_sha256": capture,
    }
    for key, path in bindings.items():
        if meta.get(key) != digest(path):
            raise ValueError(f"observation hash mismatch: {key}")
    lines = (fixtures / "arena_prepare_reference.txt").read_text().splitlines()
    names = [line.split()[0] for line in lines]
    rejected = [name for name in names if name.startswith("reject-")]
    if (len(names) != len(set(names)) or meta.get("cases") != len(names)
            or meta.get("rejected_cases") != rejected
            or meta.get("supported_cases") != len(names)-len(rejected)
            or meta.get("motion_cases") != len((fixtures / "arena_prepare_motion_reference.txt").read_text().splitlines())):
        raise ValueError("observation case inventory mismatch")
    return meta


def verify_carbine_reference(fixtures: Path, observer: Path, capture: Path, base_capture: Path) -> dict:
    """Bind the separately captured full World outputs and unchanged canonical maps."""
    meta = json.loads((fixtures / "arena_carbine_reference.json").read_text())
    if not isinstance(meta, dict) or meta.get("schema") != "iroha.arena.carbine-reference.v1":
        raise ValueError("unsupported carbine observation metadata")
    for key, path in {
        "fixture_sha256": fixtures / "arena_carbine_reference.txt",
        "maps_fixture_sha256": fixtures / "arena_prepare_maps.txt",
        "observer_source_sha256": observer,
        "capture_script_sha256": capture,
        "capture_base_sha256": base_capture,
    }.items():
        if meta.get(key) != digest(path):
            raise ValueError(f"carbine observation hash mismatch: {key}")
    names = [line.split()[0] for line in (fixtures / "arena_carbine_reference.txt").read_text().splitlines()]
    rejected = [n for n in names if n.startswith("reject-")]
    if (len(names) != len(set(names)) or meta.get("cases") != len(names)
            or meta.get("rejected_cases") != rejected
            or meta.get("supported_cases") != len(names)-len(rejected)):
        raise ValueError("carbine observation inventory mismatch")
    return meta


def verify_melee_reference(fixtures: Path, observer: Path, supplement: Path, capture: Path, base_capture: Path) -> dict:
    """Bind independent complete World and original gather/contact observations."""
    meta = json.loads((fixtures / "arena_melee_reference.json").read_text())
    if not isinstance(meta, dict) or meta.get("schema") != "iroha.arena.melee-reference.v1":
        raise ValueError("unsupported melee observation metadata")
    for key, path in {
        "fixture_sha256": fixtures / "arena_melee_reference.txt",
        "intermediates_sha256": fixtures / "arena_melee_intermediates.txt",
        "maps_fixture_sha256": fixtures / "arena_prepare_maps.txt",
        "observer_source_sha256": observer,
        "supplement_source_sha256": supplement,
        "capture_script_sha256": capture,
        "capture_base_sha256": base_capture,
    }.items():
        if meta.get(key) != digest(path):
            raise ValueError(f"melee observation hash mismatch: {key}")
    names = [line.split()[0] for line in (fixtures / "arena_melee_reference.txt").read_text().splitlines()]
    supported = [n for n in names if not n.startswith("reject-")]
    rejected = [n for n in names if n.startswith("reject-")]
    if (len(names) != len(set(names)) or meta.get("cases") != len(names)
            or meta.get("rejected_cases") != rejected or meta.get("supported_cases") != len(supported)):
        raise ValueError("melee observation inventory mismatch")
    phases = [line.split() for line in (fixtures / "arena_melee_intermediates.txt").read_text().splitlines()]
    if (any(len(words) != 130 for words in phases)
            or [(words[0], int(words[1])) for words in phases] != [(n, t) for n in supported for t in range(2)]):
        raise ValueError("melee phase inventory mismatch")
    for words in phases:
        # Parse every independent field, including inert weapon 255 and both
        # ordered full-player contact boundaries. Rust compares their values.
        for value in words[2:]:
            int(value)
    original = json.loads((fixtures / "arena_carbine_reference.json").read_text())
    if meta.get("canonical_sources") != original.get("canonical_sources") or len(meta.get("canonical_sources", {})) != 12:
        raise ValueError("melee canonical source inventory mismatch")
    return meta



def verify_final_death_reference(fixtures: Path, observer: Path, supplement: Path, capture: Path, base_capture: Path) -> dict:
    """Bind original full batches, per-victim accounts and checked-error records."""
    meta = json.loads((fixtures / "arena_final_death_reference.json").read_text())
    if not isinstance(meta, dict) or meta.get("schema") != "iroha.arena.final-death-reference.v1":
        raise ValueError("unsupported final-death observation metadata")
    for key, path in {
        "fixture_sha256": fixtures / "arena_final_death_reference.txt",
        "intermediates_sha256": fixtures / "arena_final_death_intermediates.txt",
        "account_stages_sha256": fixtures / "arena_final_death_account_stages.txt",
        "errors_sha256": fixtures / "arena_final_death_errors.json",
        "maps_fixture_sha256": fixtures / "arena_prepare_maps.txt",
        "observer_source_sha256": observer, "supplement_source_sha256": supplement,
        "capture_script_sha256": capture, "capture_base_sha256": base_capture,
    }.items():
        if meta.get(key) != digest(path):
            raise ValueError(f"final-death observation hash mismatch: {key}")
    names = [line.split()[0] for line in (fixtures / "arena_final_death_reference.txt").read_text().splitlines()]
    supported = [n for n in names if not n.startswith("reject-")]
    rejected = [n for n in names if n.startswith("reject-")]
    if (len(names) != len(set(names)) or meta.get("cases") != len(names)
            or meta.get("supported_cases") != len(supported) or meta.get("supported_case_names") != supported
            or meta.get("rejected_cases") != rejected):
        raise ValueError("final-death observation inventory mismatch")
    for filename, width, key in [("arena_final_death_intermediates.txt", 158, "intermediate_tokens"),
                                 ("arena_final_death_account_stages.txt", 38, "account_stage_tokens")]:
        phases = [line.split() for line in (fixtures / filename).read_text().splitlines()]
        if (meta.get(key) != width or any(len(words) != width for words in phases)
                or [(w[0], int(w[1])) for w in phases] != [(n, t) for n in supported for t in range(2)]):
            raise ValueError("final-death phase inventory mismatch")
        for words in phases:
            for value in words[2:]:
                int(value)
    errors = json.loads((fixtures / "arena_final_death_errors.json").read_text())
    if not isinstance(errors, dict) or errors.get("schema") != "iroha.arena.final-death-errors.v1":
        raise ValueError("unsupported final-death errors metadata")
    records = errors.get("cases", [])
    if not records or meta.get("error_cases") != len(records):
        raise ValueError("final-death errors inventory mismatch")
    error_names = []
    for row in records:
        if (not isinstance(row, dict) or not isinstance(row.get("name"), str)
                or not row["name"].startswith("error-") or row.get("tick_index") not in [0,1]
                or not isinstance(row.get("error_debug"), str) or not row["error_debug"]
                or not isinstance(row.get("input"), str) or not row["input"].split()
                or row["input"].split()[0] != row["name"]):
            raise ValueError("final-death errors inventory mismatch")
        error_names.append(row["name"])
    if len(set(error_names)) != len(error_names) or set(error_names) & set(names):
        raise ValueError("final-death errors inventory mismatch")
    original = json.loads((fixtures / "arena_carbine_reference.json").read_text())
    if meta.get("canonical_sources") != original.get("canonical_sources") or len(meta.get("canonical_sources", {})) != 12:
        raise ValueError("final-death canonical source inventory mismatch")
    return meta


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="New artifact directory; never overwritten")
    parser.add_argument("--dependency-dir", type=Path, default=ROOT / "target/debug/deps")
    parser.add_argument("--extern", action="append", required=True, help="Cached dependency name=/absolute/path, for zeroize, thiserror, sha2 and norito")
    parser.add_argument("--toolchain", default="1.93.1")
    args = parser.parse_args()
    external = {}
    for entry in args.extern:
        if "=" not in entry:
            parser.error("extern requires name=/absolute/path")
        name, path = entry.split("=", 1)
        if name in external or not Path(path).is_absolute() or not Path(path).is_file():
            parser.error("externs must be distinct names and existing absolute paths")
        external[name] = Path(path)
    if set(external) != {"zeroize", "thiserror", "sha2", "norito"}:
        parser.error("exactly zeroize, thiserror, sha2 and norito are required")
    fixtures = SRC.parent / "tests/fixtures"
    observer = ROOT / "scripts/arena_prepare_observer.rs"
    capture = ROOT / "scripts/capture_arena_prepare_reference.py"
    reference = verify_reference(fixtures, observer, capture)
    carbine_capture = ROOT / "scripts/capture_arena_carbine_reference.py"
    carbine = verify_carbine_reference(fixtures, observer, carbine_capture, capture)
    melee_capture = ROOT / "scripts/capture_arena_melee_reference.py"
    melee_observer = ROOT / "scripts/arena_melee_observer.rs"
    melee = verify_melee_reference(fixtures, observer, melee_observer, melee_capture, capture)
    death_capture = ROOT / "scripts/capture_arena_final_death_reference.py"
    death_observer = ROOT / "scripts/arena_final_death_observer.rs"
    death = verify_final_death_reference(fixtures, observer, death_observer, death_capture, capture)
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    files = [Path(__file__).resolve(), SRC / "privacy_engines/transparent_stark.rs"]
    files += [observer, capture, carbine_capture, melee_capture, melee_observer, death_capture, death_observer, SRC / "execution_proofs/mod.rs"]
    files += [SRC / f"execution_proofs/{name}.rs" for name in MODULES]
    files += [SRC / "execution_proofs" / name for name in ("arena_prepare_air_tests.rs", "arena_carbine_air.rs", "arena_carbine_air_tests.rs", "arena_carbine_stark_schedule.rs", "arena_carbine_stark_schedule_tests.rs", "arena_final_death_air.rs", "arena_final_death_air_tests.rs")]
    fixtures = SRC.parent / "tests/fixtures"
    files += [fixtures / name for name in ("arena_prepare_maps.txt", "arena_prepare_motion_reference.txt", "arena_prepare_reference.txt", "arena_prepare_reference.json", "arena_carbine_reference.txt", "arena_carbine_reference.json", "arena_melee_reference.txt", "arena_melee_intermediates.txt", "arena_melee_reference.json", "arena_staged_hit_reference.json", "arena_final_death_reference.txt", "arena_final_death_reference.json", "arena_final_death_intermediates.txt", "arena_final_death_account_stages.txt", "arena_final_death_errors.json")]
    hashes = {str(p.relative_to(ROOT)): digest(p) for p in files}
    field = out / "field.rs"
    field.write_text("use zeroize::Zeroize;\npub const GOLDILOCKS_MODULUS_V1:u64=0xffff_ffff_0000_0001;\nconst GOLDILOCKS_EPSILON_V1:u64=0xffff_ffff;\n" + field_body(files[1].read_text()))
    harness = out / "harness.rs"
    harness.write_text(f'mod privacy_engines {{ #[path="{field}"] pub mod transparent_stark; }}\nmod execution_proofs {{\n' + ''.join(f'#[path="{SRC}/execution_proofs/{name}.rs"] mod {name};\n' for name in MODULES) + '}\n')
    command = ["rustc", f"+{args.toolchain}", "--edition=2024", "--test", "-C", "opt-level=1", "-C", "debug-assertions=yes", "-C", "overflow-checks=yes", str(harness), "-L", f"dependency={args.dependency_dir.resolve()}"]
    for name, path in external.items():
        command += ["--extern", f"{name}={path}"]
    command += ["-o", str(out / "test")]
    result = {"schema": "iroha.arena.prepare-cpu.v1", "scope": "standalone actual-source CPU constraints, not whole-crate compilation, native proof or Core authority", "source_sha256": hashes, "dependencies_sha256": {str(p): digest(p) for p in external.values()}, "compile_command": command, "native_proof_run": False}
    result["reference_fixture_sha256"] = reference["fixture_sha256"]
    result["carbine_fixture_sha256"] = carbine["fixture_sha256"]
    result["melee_fixture_sha256"] = melee["fixture_sha256"]
    result["melee_intermediates_sha256"] = melee["intermediates_sha256"]
    result["final_death_fixture_sha256"] = death["fixture_sha256"]
    result["final_death_intermediates_sha256"] = death["intermediates_sha256"]
    result["final_death_account_stages_sha256"] = death["account_stages_sha256"]
    result["final_death_errors_sha256"] = death["errors_sha256"]
    result["python_version"] = platform.python_version()
    started = time.monotonic()
    with (out / "compile.log").open("wb") as log:
        # Never signal rustc on an observation timeout. The caller owns resource
        # monitoring and collects this process to natural exit.
        compiled = subprocess.run(command, stdout=log, stderr=subprocess.STDOUT)
    result["compile_exit"] = compiled.returncode
    if compiled.returncode == 0:
        result["binary_sha256"] = digest(out / "test")
        test = [str(out / "test"), "--nocapture", "--test-threads=2"]
        result["test_command"] = test
        with (out / "tests.log").open("wb") as log:
            completed = subprocess.run(test, stdout=log, stderr=subprocess.STDOUT)
        result["test_exit"] = completed.returncode
    result["elapsed_seconds"] = time.monotonic() - started
    result["sources_unchanged"] = hashes == {str(p.relative_to(ROOT)): digest(p) for p in files}
    result["passed"] = compiled.returncode == 0 and result.get("test_exit") == 0 and result["sources_unchanged"]
    (out / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"passed": result["passed"], "output": str(out), "elapsed_seconds": result["elapsed_seconds"]}))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
