#!/usr/bin/env python3
"""Run the five-kind compiler in an exported tree and retain its private evidence."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import five_kind_evidence as evidence

sys.path.insert(0, str(evidence.CHECKOUT / evidence.EXPERIMENT / "fixtures"))
import compile_five_kind as compiler


def write(path, value):
    with path.open("x", encoding="utf-8") as stream:
        json.dump(value, stream, indent=2, sort_keys=True)
        stream.write("\n")


def check_source(repo, revision, branch):
    if not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError("supply the full source commit")
    source = evidence.check_revision(repo, revision, branch)
    if source["outcome"] != "verified":
        raise ValueError(f"revision check failed: {source['detail']}")
    comparison = evidence.compare_tree(repo, revision, evidence.CHECKOUT)
    for key in ("missing_paths", "extra_paths", "differing_paths"):
        if comparison[key]:
            raise ValueError(f"export differs from {revision}: {key} {comparison[key][:5]}")
    return {"sourceCommit": revision, "sourceTree": source["tree"]}


def inventory(root):
    if root.is_symlink() or not root.is_dir():
        raise ValueError(f"expected a fixture directory at {root}")
    files = {}
    for path in sorted(root.rglob("*")):
        if path.is_symlink() or not (path.is_file() or path.is_dir()):
            raise ValueError(f"unexpected fixture entry {path}")
        if path.is_file():
            files[path.relative_to(root).as_posix()] = {
                "bytes": path.stat().st_size, "sha256": evidence.sha256_file(path)}
    return files


def seal_inputs(run, inputs, source, seed_stage):
    # Record the files *before* compilation. The evidence adapter re-reads
    # them after compilation, including the complete wallet directory.
    receipt = run / "receipt.json"
    files, directories = {}, {}
    for key, group in evidence.RECEIPT_GROUPS.items():
        if Path(inputs[key]) != run / group:
            raise ValueError(f"unexpected compiler input for {group}")
        files[group] = inventory(run / group)
        directories[key] = {"directory": inputs[key], "files": len(files[group]),
                            "completeFileManifest": str(receipt), "originalSubtree": group}
    write(receipt, {**source, "files": files})
    record, _ = evidence.originals_receipt(receipt)
    if record["outcome"] != "verified":
        raise ValueError(f"invalid fixture receipt: {record['problems']}")
    seed = evidence.INPUTS[3]
    seeds = inventory(Path(inputs[seed]))
    if set(seeds) != set(evidence.SEED_FILES):
        raise ValueError("expected the two completed ArchiveSent programs")
    directories[seed] = {"directory": inputs[seed], "files": seeds, "source": seed_stage}
    return {"inputs": inputs, "verifiedInputDirectories": directories,
            "originalCompilerLane": source["sourceTree"],
            "originalInputManifestSha256": evidence.sha256_file(receipt)}


def run_result(final, source):
    bundle = final / "program-bundle.norito"
    rounds = evidence.round_paths(final)
    if rounds[-1].samefile(bundle) or bundle.read_bytes() != rounds[-1].read_bytes():
        raise ValueError("expected a separate byte-identical final bundle")
    return {"commit": source["sourceCommit"], "tree": source["sourceTree"],
            "rounds": [{"file": p.name, "sha256": evidence.sha256_file(p)} for p in rounds],
            "final": str(bundle), "size": bundle.stat().st_size,
            "sha256": evidence.sha256_file(bundle),
            "independentProfileSha256": evidence.sha256_file(final.parent / "independent-profile.json")}


def build_image(crate, log, env):
    # Cargo names the executable it built. Never select a binary by mtime
    # or by globbing the contents of a reused target directory.
    manifest = crate / "Cargo.toml"
    target = crate / "target"
    cmd = [str(compiler.REPO / "scripts/cargo_fast.sh"), "--", "test",
           "--manifest-path", str(manifest), "--target-dir", str(target),
           "--release", "--locked", "--offline", "--lib", "--no-run",
           "--message-format=json-render-diagnostics"]
    with log.open("xb") as stream:
        subprocess.run(cmd, cwd=compiler.REPO, env=env, stdout=stream,
                       stderr=subprocess.STDOUT, check=True)
    images = []
    with log.open(encoding="utf-8") as stream:
        for line in stream:
            if not line.startswith("{"):
                continue
            event = json.loads(line)
            if (event.get("reason") == "compiler-artifact" and event.get("executable")
                    and event.get("profile", {}).get("test")
                    and event.get("manifest_path") == str(manifest)):
                images.append(Path(event["executable"]))
    if (len(images) != 1 or not images[0].is_file() or images[0].is_symlink()
            or not images[0].resolve().is_relative_to(target.resolve())):
        raise ValueError(f"expected exactly one test executable in {log}")
    return images[0], evidence.sha256_file(images[0])


class Stages:
    def __init__(self, run, source, images):
        self.run, self.source, self.images = run, source, images
        self.records = {}

    def __call__(self, crate, name, env):
        stage = name.removeprefix(compiler.COMPILER)
        image, digest = self.images[crate]
        if evidence.sha256_file(image) != digest:
            raise ValueError(f"compiler image changed before {stage}")
        label = {evidence.COMPILE_TEST: "five", evidence.REDERIVE_TEST: "rederive"}.get(
            stage, stage.split("::")[-1])
        log = self.run / (label + ".log")
        print(f"Running {name} (log {log})", flush=True)
        # Use Cargo's normal test working directory. The host test also
        # invokes this same image for three independent child launches.
        with log.open("xb") as stream:
            result = subprocess.run([str(image), name, "--exact", "--ignored", "--nocapture"],
                                    cwd=crate, env=env, stdout=stream, stderr=subprocess.STDOUT)
        last = b""
        with log.open("rb") as stream:
            for line in stream:
                if line.startswith(b"test result:"):
                    last = line
        passed = (result.returncode == 0 and last.startswith(b"test result: ok. 1 passed; 0 failed;")
                  and evidence.sha256_file(image) == digest)
        record = {**self.source, "stage": stage, "imageSha256": digest,
                  "output": env.get(compiler.TEST_OUTPUT) or env[compiler.INPUTS[1]],
                  "exitCode": result.returncode, "passed": passed,
                  "env": {k: v for k, v in env.items() if k.startswith("KAGEMUSHA_SPARTAN_")}}
        write(log.with_suffix(".json"), record)
        if not passed:
            raise ValueError(f"expected one passing test with unchanged image for {name}")
        self.records[stage] = record


def adapter_args(repo, revision, branch, run):
    return ["build", "--repo", str(repo), "--revision", revision, "--branch", branch,
            "--build-tree", str(evidence.CHECKOUT), "--final", str(run / "final"),
            "--independent-profile", str(run / "independent-profile.json"),
            "--compiler-log", str(run / "five.log"), "--compiler-log", str(run / "rederive.log"),
            "--run-record", str(run / "five.json"), "--run-record", str(run / "rederive.json"),
            "--originals-receipt", str(run / "receipt.json"),
            "--input-record", str(run / "five-kind-inputs.json"),
            "--run-result", str(run / "run-result.json"), "--output", str(run / "evidence.json")]


def capture(repo, revision, branch, output):
    # Use only fresh software inputs. Never inherit an old wallet, proof
    # measurement override, test selector or child-launch environment.
    # native_device_fixture::install otherwise reads an unrelated World
    # selection from KAGEMUSHA_SPARTAN_QUALIFICATION_WORLD_INSTALL during fixture issuance.
    overrides = ("KAGEMUSHA_SPARTAN_", "KAGEMUSHA_SPARTAN_QUALIFICATION_", "ZKS_")
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(overrides) and k != "KAGEMUSHA_SPARTAN_EXISTING_FIXTURE_MANIFEST"}
    env["CARGO_NET_OFFLINE"] = "true"
    source = check_source(repo, revision, branch)
    env["VERGEN_GIT_SHA"] = source["sourceCommit"]
    crates = (compiler.EXP, compiler.EXP / "device/runtime")
    for crate in crates:
        subprocess.run(["cargo", "metadata", "--manifest-path", str(crate / "Cargo.toml"),
                        "--format-version", "1", "--locked", "--offline"], cwd=compiler.REPO,
                       env=env, stdout=subprocess.DEVNULL, check=True)
    if output is None:
        print("Source export and both locked dependency graphs checked. No compilation performed.")
        return
    run = output.parent.resolve(strict=True) / output.name
    if run.is_relative_to(evidence.CHECKOUT):
        raise ValueError("keep the private run directory outside the build tree")
    run.mkdir(mode=0o700)
    print(f"Keeping private software fixture and diagnostics at {run}", flush=True)
    images = {crate: build_image(crate, run / f"build-{crate.name}.log", env) for crate in crates}
    stages = Stages(run, source, images)
    chosen = compiler.demo_paths(run, env, None, run=stages)
    inputs = seal_inputs(run, chosen, source, stages.records[evidence.SEED_STAGE])
    final = run / "final"
    stages(compiler.EXP, compiler.COMPILER + evidence.COMPILE_TEST,
           {**env, **chosen, compiler.TEST_OUTPUT: str(final)})
    compiler.check_final(final)
    compiler.recheck_fixed_point(final, env, run=stages)
    result = run_result(final, source)
    write(run / "run-result.json", result)
    write(run / "five-kind-inputs.json", {**inputs, "registeredProgramSha256": result["sha256"]})
    if evidence.main(adapter_args(repo, revision, branch, run)) != 0:
        raise ValueError("the evidence adapter refused the captured run")
    if evidence.main(["verify", str(run / "evidence.json")]) != 0:
        raise ValueError("independent rebuild of the evidence record failed")
    print("Captured one compiler run. Evaluate the release gate separately.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True, type=Path, help="original Iroha git repository")
    parser.add_argument("--revision", required=True, help="full commit of this exported tree")
    parser.add_argument("--branch", default="optimizations")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="only check sources and locked metadata")
    mode.add_argument("--output", type=Path, help="new private run directory outside this export")
    args = parser.parse_args()
    os.umask(0o077)
    try:
        capture(args.repo.resolve(), args.revision, args.branch, args.output)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
