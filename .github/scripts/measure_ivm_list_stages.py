"""Build all source-selected release graphs on one VM and compare their real List operations."""

import hashlib
import json
import math
import os
from pathlib import Path
import random
import runpy
import shutil
from statistics import median
import subprocess
import sys

BASE = "fc09b635df385d0488067f09baaa92a8d16fa124"
COMBINED = "4c52a0214cf19c88732fb8406b61316212fba2cc"
GENERIC = "c4057b22f89297c6c6e7a79833a76b9d6cfb27d4"
SOURCES = {"frozen": BASE, "combined": COMBINED, "generic": GENERIC}
NAMES = ["kotodama_list_get_64", "kotodama_list_try_set_64", "kotodama_list_try_push_pop_64", "kotodama_list_contains_64"]
WS = Path(os.environ["GITHUB_WORKSPACE"]).resolve()
REPORT = WS / "report"
SCRIPTS = WS / "diagnostic/.github/scripts"
PROBES = Path(os.environ["RUNNER_TEMP"]) / "list-stage-products"


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def save(name, record):
    with (REPORT / name).open("x") as stream:
        json.dump(record, stream, sort_keys=True, indent=2)
        stream.write("\n")


def read(name):
    return json.loads((REPORT / name).read_bytes())


def git(root, *args):
    return subprocess.check_output(["git", "-C", root, *args], text=True).strip()


def require(value, message):
    if not value:
        raise ValueError(message)


def build_environment(revision):
    target = WS / ("target-kotodama-baseline" if revision == "frozen" else "target-kotodama-perf")
    criterion = WS / ("criterion-" + revision)
    env = {**os.environ, "CARGO_TARGET_DIR": str(target), "CRITERION_HOME": str(criterion)}
    if revision == "frozen":
        env.update(KOTODAMA_BASELINE_ROOT=str(WS / "baseline"), RUSTC_WRAPPER=str(WS / "candidate/scripts/kotodama_baseline_rustc.py"))
    return target, criterion, env


def rust_library(records, root, target, name):
    manifests = [r for r in records if r["reason"] == "compiler-artifact" and r["manifest_path"] == str(root / "crates" / name / "Cargo.toml") and r["target"]["name"] == name and r["target"]["src_path"] == str(root / "crates" / name / "src/lib.rs")]
    paths = [Path(f) for r in manifests for f in r["filenames"] if f.endswith(".rlib")]
    require(len(paths) == 1 and paths[0].resolve(strict=True).parent == target / "release/deps", f"expected actual {name} release rlib, found {paths}")
    return paths[0]


def probe_environment(target, paths):
    directories = [str(target / "release/deps"), subprocess.check_output(["rustc", "--print", "target-libdir"], text=True).strip()]
    for value in paths:
        directory = value.split("=", 1)[-1]
        if Path(directory).is_dir():
            directories.append(directory)
    if os.environ.get("LD_LIBRARY_PATH"):
        directories.append(os.environ["LD_LIBRARY_PATH"])
    return {**os.environ, "LD_LIBRARY_PATH": ":".join(directories)}


def diagnose_build(revision):
    candidate = WS / "candidate"
    base = WS / "baseline"
    root = base if revision == "frozen" else candidate
    expected = SOURCES[revision]
    if revision == "frozen":
        REPORT.mkdir()
        PROBES.mkdir()
        require(git(candidate, "rev-parse", "HEAD") == GENERIC and git(candidate, "rev-parse", "HEAD^") == COMBINED, "wrong trial lineage")
        require(git(candidate, "diff", "--name-only", COMBINED, GENERIC) == "crates/ivm/src/list.rs", "unexpected generic trial delta")
        prior = git(candidate, "show", COMBINED + ":crates/ivm/src/list.rs")
        require(prior.count("dyn crate::host::SyscallContext") == 13 and prior.replace("dyn crate::host::SyscallContext", "(impl crate::host::SyscallContext + ?Sized)") == git(candidate, "show", GENERIC + ":crates/ivm/src/list.rs"), "unexpected trial source change")
        save("boot.json", {"id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(), "runner": os.environ["RUNNER_NAME"], "image": os.environ["ImageVersion"], "rustc": subprocess.check_output(["rustc", "-vV"], text=True), "cargo": subprocess.check_output(["cargo", "-vV"], text=True)})
    else:
        subprocess.run(["git", "-C", root, "checkout", "--quiet", "--detach", expected], check=True)
    os.chdir(candidate)
    owner = runpy.run_path("scripts/check_kotodama_perf.py")
    transfer = runpy.run_path("scripts/kotodama_candidate_benches.py")
    paths = owner["BENCHMARK_SOURCE_PATHS"]
    cs, bs = [candidate / p for p in paths], [base / p for p in paths]
    owner["validate_revision_inventories"](bs, cs)
    owner["validate_baseline_provenance"](baseline_root=base, candidate_sources=cs)
    owner["validate_candidate_provenance"](candidate, git(candidate, "rev-parse", "HEAD"))
    require(git(root, "rev-parse", "HEAD") == expected and not git(root, "status", "--porcelain", "--untracked-files=all"), "source changed before compilation")
    target, criterion, env = build_environment(revision)
    require(not criterion.exists(), "dirty Criterion data")
    command = ["cargo", "bench", "--locked", "--jobs", "1", "-p", "ivm", "--bench", "bench_kotodama"]
    with (REPORT / (revision + "-build.jsonl")).open("xb") as fp:
        subprocess.run([*command, "--no-run", "--message-format=json-render-diagnostics"], cwd=root, env=env, stdout=fp, check=True)
    records = [json.loads(line) for line in (REPORT / (revision + "-build.jsonl")).read_bytes().splitlines()]
    art = transfer["artifact"](records, root, target, "ivm", "bench_kotodama", [], False)
    libs = {n: rust_library(records, root, target, n) for n in (["ivm"] if revision == "frozen" else ["ivm", "iroha_allocation"])}
    paths = sorted({item for r in records if r["reason"] == "build-script-executed" for item in r.get("linked_paths", [])})
    runtime = probe_environment(target, paths)
    products = {}
    for mode in (["concrete"] if revision == "frozen" else ["concrete", "erased", "scall"]):
        src = SCRIPTS / ("measure_ivm_list_scall.rs" if mode == "scall" else "measure_ivm_list_stages.rs")
        exe = PROBES / (revision + "-" + mode)
        args = ["rustc", "--edition=2024", "-C", "opt-level=3", "-C", "debuginfo=0", "--crate-name", "ivm_list_stage_probe", str(src), "-L", "dependency=" + str(target / "release/deps")]
        if revision == "frozen":
            args += ["--cfg", "frozen"]
        if mode == "erased":
            args += ["--cfg", "erased"]
        for name, lib in libs.items():
            args.extend(["--extern", name + "=" + str(lib)])
        for path in paths:
            args.extend(["-L", path])
        args.extend(["-o", str(exe)])
        subprocess.run(args, cwd=root, env=runtime, check=True)
        products[mode] = {"sha256": sha(exe), "source_sha256": sha(src), "argv": args, "loader": transfer["linked_files"](exe, runtime)}
    manifest = {"source": expected, "tree": git(root, "rev-parse", "HEAD^{tree}"), "lock_sha256": sha(root / "Cargo.lock"), "artifact": art, "products": products, "libraries": {n: {"path": str(f), "sha256": sha(f)} for n, f in libs.items()}, "link_paths": paths, "boot_id": read("boot.json")["id"]}
    save(revision + "-source.json", manifest)
    slot = "base" if revision == "frozen" else "candidate"
    subprocess.run([*command, "--", "--save-baseline", slot], cwd=root, env=env, check=True)
    exe = Path(art["executable"])
    require(sha(exe) == art["executable_sha256"] and sha(exe.with_suffix(".d")) == art["dep_info_sha256"], "registered executable changed")
    for name in NAMES:
        saved = criterion / name / slot
        current = criterion / name / "new"
        for filename in ("estimates.json", "sample.json"):
            require((current / filename).read_bytes() == (saved / filename).read_bytes(), "registered slot mismatch")
        shutil.copytree(saved, REPORT / "criterion" / revision / name)
    require(git(root, "rev-parse", "HEAD") == expected and not git(root, "status", "--porcelain", "--untracked-files=all"), "source changed during benchmark")


def compare():
    boot = read("boot.json")["id"]
    require(boot == Path("/proc/sys/kernel/random/boot_id").read_text().strip(), "measurement VM changed")
    os.chdir(WS / "candidate")
    transfer = runpy.run_path("scripts/kotodama_candidate_benches.py")
    owner = runpy.run_path("scripts/check_kotodama_perf.py")
    compiled = {}
    controls = {}
    results = {}
    for revision in SOURCES:
        record = read(revision + "-source.json")
        require(record["source"] == SOURCES[revision] and record["boot_id"] == boot, "wrong stage source")
        target, _, _ = build_environment(revision)
        env = probe_environment(target, record["link_paths"])
        for mode, info in record["products"].items():
            exe = PROBES / (revision + "-" + mode)
            require(sha(exe) == info["sha256"] and transfer["linked_files"](exe, env) == info["loader"], "stage executable or loader changed")
            if mode == "scall":
                for cap in (0, 7, 15, 23, 31, 39, 47, 2048):
                    controls[f"{revision}:scall:{cap}"] = subprocess.check_output([exe, str(cap)], text=True, env=env)
                continue
            for budget in (["local"] if revision == "frozen" else ["local", "funded"]):
                identity = f"{revision}:{mode}:{budget}"
                compiled[identity] = (exe, env, budget)
                controls[identity] = subprocess.check_output([exe, "controls", budget, "append"], text=True, env=env)
                if budget == "funded":
                    controls[identity + ":tight"] = subprocess.check_output([exe, "tight", budget, "append"], text=True, env=env)
    save("controls.json", controls)
    oracle = controls["frozen:concrete:local"].splitlines()[0]
    require(all(controls[k].splitlines()[0] == oracle for k in compiled), "ordered reads, writes, gas or root changed")
    for mode in ("concrete", "erased"):
        for budget in ("local", "funded"):
            require(controls[f"combined:{mode}:{budget}"] == controls[f"generic:{mode}:{budget}"], "allocation receipt changed")
        require(controls[f"combined:{mode}:funded:tight"] == controls[f"generic:{mode}:funded:tight"], "original finite-pool refusal changed")
    for cap in (0, 7, 15, 23, 31, 39, 47, 2048):
        require(controls[f"combined:scall:{cap}"] == controls[f"generic:scall:{cap}"], "SCALL trace, gas, charge or refusal changed")
    raw = REPORT / "paired-stages.jsonl"
    rng = random.Random(5688468)
    for task in ("get", "set", "pushpop", "header", "missing", "triple", "load", "memory_load", "store", "memory_store", "raw_get_trace", "raw_set_trace", "raw_pushpop_trace", "contains", "geometry", "vec"):
        for shape in (["append", "reuse"] if task in ("get", "set", "pushpop", "store", "raw_pushpop_trace") else ["append"]):
            values = {}
            for round_id in range(8):
                order = list(compiled)
                rng.shuffle(order)
                for identity in order:
                    exe, env, budget = compiled[identity]
                    if identity.endswith(":erased:funded") or (":erased:" in identity and task not in {"get", "set", "header", "missing", "contains", "pushpop"}):
                        continue
                    result = subprocess.check_output([exe, task, budget, shape], text=True, env=env).split()
                    require(len(result) == 3 and int(result[0]) > 0, "empty stage result")
                    cpu, wall = map(float, result[1:])
                    require(all(math.isfinite(v) and v > 0 for v in (cpu, wall)), "invalid timing")
                    values.setdefault(identity, []).append(cpu)
                    with raw.open("a") as fp:
                        fp.write(json.dumps(dict(stage=task, shape=shape, round=round_id, source=identity, count=int(result[0]), cpu_ns=cpu, wall_ns=wall), sort_keys=True) + "\n")
            results[task + ":" + shape] = {k: median(v) for k, v in values.items()}
            print(task, shape, results[task + ":" + shape], flush=True)
    save("stage-medians.json", results)
    table = {}
    for revision in SOURCES:
        table[revision] = {}
        for name in NAMES:
            root = REPORT / "criterion" / revision / name
            sample = json.loads((root / "sample.json").read_bytes())
            actual = median(t/i for t, i in zip(sample["times"], sample["iters"], strict=True))
            trusted = owner["read_criterion_median"](root / "estimates.json")
            require(math.isclose(actual, trusted, rel_tol=1e-12), "raw samples differ from original estimator")
            table[revision][name] = trusted
    comparisons = {k: owner["compare_samples"](table["frozen"], table[k]) for k in ("combined", "generic")}
    save("registered-comparison.json", {k: [vars(r) | {"change":r.change} for r in values] for k, values in comparisons.items()})
    for revision, rows in comparisons.items():
        print(revision, owner["render"](rows), flush=True)
    owner["enforce"](comparisons["generic"], owner["MAX_REGRESSION"])


if __name__ == "__main__":
    if sys.argv[1] == "compare":
        compare()
    else:
        diagnose_build(sys.argv[1])
