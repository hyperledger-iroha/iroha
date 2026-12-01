"""Authenticate one official archive and verify every auxiliary nextest receipt."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import zipfile


def require(value, message):
    if not value:
        raise ValueError(message)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def fetch(name, identifier, digest, member, out):
    api = f"repos/hyperledger-iroha/iroha/actions/artifacts/{identifier}"
    meta = json.loads(subprocess.check_output(["gh", "api", api]))
    require(meta["id"] == int(identifier) and meta["name"] == name and not meta["expired"]
            and meta["digest"] == "sha256:" + digest and meta["workflow_run"]["id"] == int(os.environ["ORIGINAL_RUN"])
            and meta["workflow_run"]["head_sha"] == os.environ["ORIGINAL_HEAD"], "wrong original artifact")
    package = Path(os.environ["RUNNER_TEMP"]) / (member + ".zip")
    with package.open("xb") as handle:
        subprocess.run(["gh", "api", api + "/zip"], stdout=handle, check=True)
    require(sha(package) == digest, "original ZIP digest mismatch")
    with zipfile.ZipFile(package) as archive:
        require(archive.namelist() == [member], "unexpected official archive members")
        with archive.open(member) as src, out.open("xb") as dst:
            shutil.copyfileobj(src, dst)
    package.unlink()
    print(f"Authenticated original run {meta['workflow_run']['id']} {name} {identifier}: {digest}", flush=True)


def main():
    root = Path("privacy-ci-input")
    root.mkdir(exist_ok=True)
    mode = sys.argv[1]
    if mode == "archive":
        fetch("execution-nextest-archive", os.environ["BINARIES_ID"], os.environ["BINARIES_SHA"],
              "other.tar.zst", root / "other.tar.zst")
        return
    tool = Path(__file__).resolve().parents[2] / "ci/privacy_test_partitions.py"
    require(sha(tool) == "833f52ee1283613f349aec268bb98814e26c64efa65fa186a1660e7a7d7e2d81", "wrong verifier preimage")
    api = runpy.run_path(str(tool)); privacy = api["PRIVACY"]
    fetch("privacy-coverage-complete", os.environ["COMPLETE_ID"], os.environ["COMPLETE_SHA"],
          "complete.json", root / "complete.json")
    complete = json.loads((root / "complete.json").read_bytes())
    packages = set(os.environ["EXECUTION_PACKAGES"].split(","))
    require({s["package-name"] for s in complete["rust-suites"].values()} == packages, "unexpected source package graph")
    cases = api["selected_tests"](complete, packages, partition=False)
    expected = {test for test in cases if test[0] != privacy}
    workers = [row for row in api["workers_for"](cases) if isinstance(row["index"], str)]
    require(expected and workers, "auxiliary selection is empty")
    if mode == "plan":
        with open(os.environ["GITHUB_OUTPUT"], "a") as out:
            print("matrix=" + json.dumps({"include": workers}), file=out)
        print(f"{len(expected)} original auxiliary tests in {len(workers)} workers", flush=True)
        return
    require(mode == "verify", "unknown verification mode")
    receipts = Path("privacy-receipts")
    require({p.name for p in receipts.iterdir()} == {f"partition-{row['index']}.json" for row in workers},
            "missing or extra worker receipt")
    declared = api["suite_cases"](complete, packages - {privacy})
    seen = set()
    for row in workers:
        name = row["index"]
        receipt = json.loads((receipts / f"partition-{name}.json").read_bytes())
        selected = api["selected_tests"](receipt, packages - {privacy}, partition=True)
        require(api["suite_cases"](receipt, packages - {privacy}) == declared, "changed binary, ignored, or runnable declaration")
        require(not selected & seen, "duplicate execution across workers")
        seen.update(selected)
        print(f"{name}: {len(selected)} runnable cases with the complete original declarations", flush=True)
    require(seen == expected, "missing or unexpected runnable test")
    print(f"All {len(seen)} archived auxiliary tests completed exactly once.", flush=True)


if __name__ == "__main__":
    main()
