"""Measure the signed IVM List ownership experiment on the authenticated frozen workload."""

import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys

TRIAL = "4d1d427d72255566ddfa620a92ec4ad0500435d1"
STOCK = "455a2a0f930668ea618b154848b1896118b25a52"
TREE = "ceacc18763e5ffe8b5b52f017eb2d0b222ed0685"
BASE = "fc09b635df385d0488067f09baaa92a8d16fa124"
FILES = {
    "crates/ivm/src/cache_memory.rs",
    "crates/ivm/src/host/syscall_context.rs",
    "crates/ivm/src/list.rs",
    "crates/ivm/src/memory.rs",
    "crates/ivm/src/memory/read_log.rs",
    "crates/ivm/src/memory/write_log.rs",
    "crates/ivm/src/memory/write_log/storage.rs",
}
NAMES = (
    "kotodama_list_get_64",
    "kotodama_list_try_set_64",
    "kotodama_list_try_push_pop_64",
    "kotodama_list_contains_64",
)


def require(valid, message):
    if not valid:
        raise ValueError(message)


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def save(path, data):
    with path.open("x") as stream:
        json.dump(data, stream, sort_keys=True, indent=2)
        stream.write("\n")


def main(mode):
    ws = Path(os.environ["GITHUB_WORKSPACE"]).resolve()
    root = ws / "candidate"
    base = ws / "baseline"
    report = ws / "report"
    bundle = Path(os.environ["RUNNER_TEMP"]) / "signed-ivm-list"
    criterion = Path(os.environ["CRITERION_HOME"])
    boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    os.chdir(root)
    p = runpy.run_path("scripts/check_kotodama_perf.py")
    t = runpy.run_path("scripts/kotodama_candidate_benches.py")
    paths = p["BENCHMARK_SOURCE_PATHS"]
    candidate_sources = [root / name for name in paths]
    p["validate_revision_inventories"]([base / name for name in paths], candidate_sources)
    p["validate_baseline_provenance"](baseline_root=base, candidate_sources=candidate_sources)
    p["validate_candidate_provenance"](root, TRIAL)
    require(git("rev-parse", "HEAD^") == STOCK and git("rev-parse", "HEAD^{tree}") == TREE,
            "unexpected experiment source or parent")
    require(set(git("diff", "--name-only", STOCK, TRIAL).splitlines()) == FILES, "experiment changed other files")
    require("\ngpgsig " in git("cat-file", "-p", TRIAL), "source has no signature")
    require(p["BASELINE_SHA"] == BASE and set(NAMES) <= set(p["REPRESENTATIVE_BENCHMARKS"]),
            "unexpected benchmark inventory or reference")
    if mode == "prepare":
        report.mkdir()
        target = Path(os.environ["CARGO_TARGET_DIR"])
        require(not criterion.exists() and not target.exists() and not bundle.exists(), "dirty benchmark input")
        checksum = t["prepare"]("ivm", bundle, TRIAL)
        receipt = t["load"](bundle / "manifest.json")
        require(receipt["source"] == t["source_identity"](root, TRIAL), "different producer source")
        require(not criterion.exists(), "candidate build already produced samples")
        shutil.copyfile(bundle / "manifest.json", report / "trial-manifest.json")
        save(report / "provenance.json", {"trial": TRIAL, "parent": STOCK, "tree": TREE, "baseline": BASE,
             "boot_id": boot, "run": os.environ["GITHUB_RUN_ID"], "manifest_sha256": checksum,
             "source_sha256": {path: t["sha"](root / path) for path in sorted(FILES)}})
        target.rename(ws / "prepared-kotodama-candidate")
    elif mode == "base-receipt":
        os.chdir(base)
        records = [json.loads(line) for line in (report / "frozen-build.jsonl").read_bytes().splitlines()]
        art = t["artifact"](records, base, ws / "target-kotodama-baseline", "ivm", "bench_kotodama", [], False)
        save(report / "frozen-artifact.json", art)
    elif mode == "clear":
        art = t["load"](report / "frozen-artifact.json")
        exe = Path(art["executable"])
        require(t["sha"](exe) == art["executable_sha256"] and t["sha"](exe.with_suffix(".d")) == art["dep_info_sha256"],
                "frozen executable changed")
        p["read_criterion_base"](criterion, NAMES)
        require(all(not (criterion / row / "candidate").exists() for row in NAMES), "stale candidate evidence")
        for current in criterion.glob("*/new"):
            shutil.rmtree(current)
        require(not any(criterion.rglob("new")), "stale current evidence")
    elif mode == "candidate":
        provenance = t["load"](report / "provenance.json")
        require(provenance["boot_id"] == boot and provenance["run"] == os.environ["GITHUB_RUN_ID"],
                "candidate build and measurement VM differ")
        result = t["measure"]("ivm", bundle, TRIAL, provenance["manifest_sha256"])
        save(report / "trial-measurement.json", result)
    elif mode == "compare":
        original = p["read_criterion_base"](criterion, NAMES)
        measured = p["read_current_samples"](criterion, NAMES)
        for row in NAMES:
            for filename in ("estimates.json", "sample.json"):
                require((criterion / row / "new" / filename).read_bytes() == (criterion / row / "candidate" / filename).read_bytes(),
                        f"current and saved measurements differ for {row}/{filename}")
            for slot in ("base", "new", "candidate"):
                shutil.copytree(criterion / row / slot, report / "criterion" / row / slot)
        comparisons = p["compare_samples"](original, measured)
        print(p["render"](comparisons), flush=True)
        save(report / "comparison.json", {"trial": TRIAL, "frozen": BASE, "boot_id": boot,
             "threshold": p["MAX_REGRESSION"], "rows": [vars(c) | {"change": c.change} for c in comparisons]})
        p["enforce"](comparisons, p["MAX_REGRESSION"])
    else:
        raise ValueError(mode)


if __name__ == "__main__":
    main(sys.argv[1])
