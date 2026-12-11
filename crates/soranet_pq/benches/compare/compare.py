"""Build and compare two revisions of the soranet_pq public one-shot verifier."""

import argparse
import csv
import hashlib
import json
import os
import platform
import statistics
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
CODEGEN = ["--edition=2024", "-Copt-level=3", "-Ccodegen-units=1", "-Cembed-bitcode=no"]
SUITES = (44, 65, 87)
SIZES = (64, 128, 201)
QUARTETS = "verifications_per_window,run,suite,quartet,order,w0_cpu_us,w1_cpu_us,w2_cpu_us,w3_cpu_us,message_bytes"
PAIRED = "verifications_per_pass,run,suite,pass,order,baseline_cpu_us,candidate_cpu_us"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def metadata(directory):
    return json.loads((directory / "image.json").read_text())


def save(path, data):
    path.write_text(json.dumps(data, indent=2) + "\n")


def read(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def corpus_hashes(directory):
    expected = json.loads((HERE / "corpus-sha256.json").read_text())
    hashes = {name: digest(directory / name) for name in expected}
    if hashes != expected:
        raise ValueError("generated corpus differs from the historical M3 Max inputs")
    return hashes


def build(args):
    source = args.checkout.resolve()
    output = args.output.resolve()
    rust = ["rustup", "run", args.toolchain]
    version = read(*rust, "rustc", "-Vv")
    host = next(v.removeprefix("host: ") for v in version.splitlines() if v.startswith("host: "))
    output.mkdir(parents=True)
    target = output / "target"
    status = read("git", "status", "--porcelain", cwd=source)
    env = dict(os.environ, CARGO_PROFILE_RELEASE_CODEGEN_UNITS="1", CARGO_ENCODED_RUSTFLAGS="")
    subprocess.run([*rust, "cargo", "build", "--locked", "--release", "--lib", "--jobs", "1",
                    "--target", host, "--target-dir", target, "-p", "soranet_pq"],
                   cwd=source, env=env, check=True)
    release = target / host / "release"
    library = release / "libsoranet_pq.rlib"
    compiler = [*rust, "rustc", *CODEGEN, "--target", host,
                "--extern", f"soranet_pq={library}", "-L", f"dependency={release / 'deps'}"]
    suffix = ".dylib" if sys.platform == "darwin" else ".so"
    image = output / ("verifier" + suffix)
    subprocess.run([*compiler, "--crate-type=cdylib", "--crate-name", "comparison_shim",
                    HERE / "shim.rs", "-o", image], check=True)
    record = {
        "commit": read("git", "rev-parse", "HEAD", cwd=source), "source_status_at_build": status,
        "lock_sha256": digest(source / "Cargo.lock"), "rustc": version, "host": host,
        "cargo": read(*rust, "cargo", "-V"), "codegen": CODEGEN, "profile": "release",
        "cargo_codegen_units": 1, "cargo_encoded_rustflags": "", "features": "crate defaults",
        "shim_sha256": digest(HERE / "shim.rs"), "rlib_sha256": digest(library),
        "image": image.name, "image_sha256": digest(image),
    }
    if args.prepare:
        obj = output / "native.o"
        subprocess.run(["cc", "-O2", "-c", HERE / "native.c", "-o", obj], check=True)
        linker = [f"-Clink-arg={obj}"]
        if sys.platform.startswith("linux"):
            linker.append("-Clink-arg=-ldl")
        driver = output / "driver"
        subprocess.run([*compiler, *linker, HERE / "driver.rs", "-o", driver], check=True)
        subprocess.run([driver, "generate", output / "corpus"], check=True)
        record.update(driver_sha256=digest(driver), corpus_sha256=corpus_hashes(output / "corpus"))
    save(output / "image.json", record)


def measure(args):
    output = args.output.resolve()
    control = args.control.resolve()
    candidate = args.candidate.resolve()
    fixtures = (args.driver_from or control).resolve()
    a, b, prepared = (metadata(path) for path in (control, candidate, fixtures))
    for key in ("rustc", "host", "codegen", "profile", "cargo_codegen_units",
                "cargo_encoded_rustflags", "shim_sha256"):
        if a[key] != b[key]:
            raise ValueError(f"images differ in {key}")
    images = [control / a["image"], candidate / b["image"]]
    for image, record in zip(images, (a, b)):
        if digest(image) != record["image_sha256"]:
            raise ValueError(f"image checksum mismatch: {image}")
    driver, corpus = fixtures / "driver", fixtures / "corpus"
    if digest(driver) != prepared["driver_sha256"] or corpus_hashes(corpus) != prepared["corpus_sha256"]:
        raise ValueError("driver or corpus checksum mismatch")
    output.mkdir(parents=True)
    save(output / "measurement.json", dict(control=a, candidate=b, driver=prepared["driver_sha256"],
                                           system=platform.platform(), machine=platform.machine(),
                                           processor=platform.processor()))
    summary = {}
    for mode, header in (("quartets", QUARTETS), ("paired", PAIRED)):
        path = output / (mode + ".csv")
        with path.open("w") as f:
            f.write(header + "\n")
            for run in range(1, 8):
                shift = run % len(SIZES)
                sizes = SIZES[shift:] + SIZES[:shift] if mode == "quartets" else (128,)
                for size in sizes:
                    raw = read(driver, mode, corpus, *images, str(run), str(size))
                    rows = raw.splitlines()
                    if len(rows) != (15 if mode == "quartets" else 27):
                        raise ValueError(f"incomplete {mode} run {run}, size {size}")
                    f.write(raw + "\n")
        with path.open() as f:
            rows = list(csv.DictReader(f))
        if mode == "quartets":
            for size in SIZES:
                for suite in SUITES:
                    by_run = {run: [] for run in range(1, 8)}
                    control_times, candidate_times = [], []
                    for row in rows:
                        if (int(row["suite"]), int(row["message_bytes"])) != (suite, size):
                            continue
                        windows = [float(row[f"w{i}_cpu_us"]) for i in range(4)]
                        a_us, b_us = [statistics.mean(t for label, t in zip(row["order"], windows)
                                                     if label == arm) for arm in "AB"]
                        by_run[int(row["run"])].append(100 * (1 - b_us / a_us))
                        control_times.append(a_us)
                        candidate_times.append(b_us)
                    reductions = [x for gains in by_run.values() for x in gains]
                    run_medians = [statistics.median(gains) for gains in by_run.values()]
                    summary[f"quartets-{size}-{suite}"] = dict(
                        control_cpu_us=statistics.median(control_times),
                        candidate_cpu_us=statistics.median(candidate_times),
                        median_paired_reduction_pct=statistics.median(reductions),
                        faster_runs=sum(x > 0 for x in run_medians),
                        run_median_reductions_pct=run_medians)
        else:
            for suite in SUITES:
                medians = []
                for run in range(1, 8):
                    group = [r for r in rows if (int(r["suite"]), int(r["run"])) == (suite, run)]
                    medians.append([statistics.median(float(r[col]) for r in group)
                                    for col in ("baseline_cpu_us", "candidate_cpu_us")])
                before, after = map(statistics.median, zip(*medians))
                summary[f"paired-128-{suite}"] = dict(control_cpu_us=before, candidate_cpu_us=after,
                                                     reduction_pct=100 * (1 - after / before))
    save(output / "summary.json", summary)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    sub = cli.add_subparsers(dest="command", required=True)
    image = sub.add_parser("image", help="build one checkout into a new output directory")
    image.add_argument("checkout", type=Path)
    image.add_argument("output", type=Path)
    image.add_argument("--toolchain", required=True)
    image.add_argument("--prepare", action="store_true", help="also build the driver and valid corpus")
    time = sub.add_parser("measure", help="compare two built images in a new results directory")
    time.add_argument("control", type=Path)
    time.add_argument("candidate", type=Path)
    time.add_argument("output", type=Path)
    time.add_argument("--driver-from", type=Path, help="use a third image's prepared driver and corpus")
    args = cli.parse_args()
    if not (sys.platform == "darwin" or sys.platform.startswith("linux")):
        cli.error("this thread-CPU benchmark supports macOS and Linux")
    if args.command == "image":
        build(args)
    else:
        measure(args)
