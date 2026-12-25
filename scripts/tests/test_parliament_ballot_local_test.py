"""Check the Cargo command of the local Parliament ballot suite with an inert wrapper.

The script runs from a temporary copy whose `scripts/cargo_fast.sh` only records its
arguments, so no compiler starts and nothing here qualifies the ballot crate.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "test_parliament_ballot_local.sh"
QUICK_TESTS = [
    "registration::tests::an_honest_registration_verifies_through_the_typed_inputs",
    "wallet::prepare::tests::a_wallet_ballot_goes_through_admission_execution_corpus_and_closure",
    "board::tests::the_ledger_verifies_registrations_and_keeps_seats_and_commitments_unique",
    "board::tests::the_seal_lists_exactly_the_seated_credentials",
    "board::tests::ballots_execute_against_the_board_from_opening_to_closure",
    "replay::tests::an_honest_interval_verifies_independently",
    "entrypoint_tests::genuine_ballot_entrypoint_roundtrips_proposal_and_each_permitted_output",
    "entrypoint_tests::identical_genuine_ballots_keep_verified_duplicate_results_in_canonical_block",
    "--exact",
]
RECORDER = """#!/usr/bin/env bash
set -euo pipefail
python3 - "$@" <<'PY'
import json, os, sys
record = {"argv": sys.argv[1:], "cwd": os.getcwd(), "jobs": os.environ.get("CARGO_BUILD_JOBS")}
with open(os.environ["RECORD"], "w", encoding="utf-8") as output:
    json.dump(record, output)
PY
exit 23
"""


def cargo_command(jobs: str, tests: list[str]) -> list[str]:
    return [
        "--target-slot", "parliament-development", "--jobs", jobs, "--stable-local-metadata",
        "--", "test", "--profile", "local-release", "-p", "iroha_parliament_ballot", "--lib",
        "--", "--nocapture", "--test-threads=1", *tests,
    ]


@pytest.fixture
def run(tmp_path: Path):
    scripts = tmp_path / "repo" / "scripts"
    scripts.mkdir(parents=True)
    shutil.copy2(SCRIPT, scripts / SCRIPT.name)
    wrapper = scripts / "cargo_fast.sh"
    wrapper.write_text(RECORDER, encoding="utf-8")
    wrapper.chmod(0o755)
    record = tmp_path / "record.json"

    def invoke(*args: str, jobs: str | None = None):
        record.unlink(missing_ok=True)
        env = {name: value for name, value in os.environ.items() if name != "CARGO_BUILD_JOBS"}
        env["RECORD"] = str(record)
        if jobs is not None:
            env["CARGO_BUILD_JOBS"] = jobs
        result = subprocess.run(
            ["bash", str(scripts / SCRIPT.name), *args],
            cwd=tmp_path, env=env, check=False, capture_output=True, text=True,
        )
        recorded = json.loads(record.read_text(encoding="utf-8")) if record.exists() else None
        return result, recorded

    invoke.root = scripts.parent
    return invoke


def test_without_a_limit_the_suite_keeps_four_jobs(run) -> None:
    result, recorded = run()
    assert result.returncode == 23, result.stderr
    assert recorded["argv"] == cargo_command("4", QUICK_TESTS)
    assert Path(recorded["cwd"]).resolve() == run.root.resolve()
    assert recorded["jobs"] is None


@pytest.mark.parametrize("jobs", ["1", "2", "12"])
@pytest.mark.parametrize("mode,tests", [((), QUICK_TESTS), (("--full",), [])])
def test_an_inherited_job_count_reaches_the_wrapper_as_an_explicit_option(
    run, jobs: str, mode: tuple[str, ...], tests: list[str]
) -> None:
    result, recorded = run(*mode, jobs=jobs)
    # The wrapper's exit status is the script's own: it replaces the shell.
    assert result.returncode == 23, result.stderr
    assert recorded["argv"] == cargo_command(jobs, tests)
    assert recorded["jobs"] == jobs


@pytest.mark.parametrize(
    "jobs", ["", "0", "00", "01", "-1", "+1", "1.5", "two", " 1", "1 ", "1 2", "1\n", "0x2"]
)
def test_a_job_count_that_is_not_a_positive_integer_is_refused_before_cargo(run, jobs: str) -> None:
    for mode in ((), ("--full",)):
        result, recorded = run(*mode, jobs=jobs)
        assert result.returncode == 2
        assert recorded is None
        assert result.stdout == ""
        assert result.stderr == (
            f"error: CARGO_BUILD_JOBS must be a positive integer, got '{jobs}'\n"
        )


def test_usage_names_the_job_count_and_starts_nothing(run) -> None:
    for jobs in (None, "not a number"):
        result, recorded = run("--help", jobs=jobs)
        assert result.returncode == 0
        assert recorded is None
        assert "Cargo runs four jobs unless CARGO_BUILD_JOBS is set" in result.stdout
        assert "positive integer" in result.stdout


def test_an_unknown_option_is_refused_whatever_the_job_count(run) -> None:
    for jobs in (None, "1"):
        result, recorded = run("--fast", jobs=jobs)
        assert result.returncode == 2
        assert recorded is None
        assert result.stderr == "Usage: scripts/test_parliament_ballot_local.sh [--full]\n"
