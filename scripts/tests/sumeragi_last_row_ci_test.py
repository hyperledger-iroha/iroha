"""Exercise the nightly signed-row receipt and its handoff to the proof job."""

import hashlib
import json
import os
from pathlib import Path
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "ci/sumeragi_last_row.sh"
SELECTOR = "rs16_last_row::observer_recovers_on_the_last_required_signed_row"
LARGE_HOLD = "rs16_last_row::production_committee_recovers_on_the_last_required_signed_row"
SMALL_LOSS = "rs16_validator_loss::four_voters_recover_signed_rows_after_exact_quorum_finality"
LARGE_LOSS = "rs16_validator_loss::production_committee_recovers_signed_rows_after_exact_quorum_finality"
ATTEMPT = "sumeragi-last-row-96-1"


def executable(path, text):
    path.write_text(text)
    path.chmod(0o755)


@pytest.fixture
def checkout(tmp_path):
    root = tmp_path / "checkout"
    runner = tmp_path / "runner"
    bin_dir = tmp_path / "bin"
    root.mkdir()
    runner.mkdir()
    bin_dir.mkdir()
    (root / "integration_tests").mkdir()
    (root / "formal/lean").mkdir(parents=True)
    formal = root / "scripts/formal"
    formal.mkdir(parents=True)
    for check in "availability weight workspace encoder return scalar avx2 neon kernel field driver".split():
        (formal / f"sumeragi_{check}_refinement.py").write_text("")
    (formal / "sumeragi_contract.py").write_text("")
    (formal / "sumeragi_daemon_replay.py").write_text(
        "import sys\nfrom pathlib import Path\n"
        "assert sys.argv[1] == '--transcript'\n"
        "assert 'RS16_LAST_ROW recovered' in Path(sys.argv[2]).read_text()\n"
        "assert [Path(p).name for p in sys.argv[3:]] == [f'hold-{n}.log' for n in range(7,32,3)]\n"
    )
    executable(bin_dir / "git", """#!/bin/sh
case "$*" in
  'rev-parse --verify HEAD') echo "${FAKE_HEAD:-$GITHUB_SHA}" ;;
  'status --porcelain --untracked-files=normal') echo "${FAKE_CHANGES:-}" ;;
  *) exit 2 ;;
esac
""")
    executable(bin_dir / "lean", "#!/bin/sh\necho fixture-lean\n")
    executable(bin_dir / "lake", '#!/bin/sh\ntest "$*" != "${FAIL_LAKE:-}"\n')
    for binary in ("iroha3d", "iroha"):
        executable(bin_dir / binary, "#!/bin/sh\nexit 0\n")
    executable(bin_dir / "sumeragi", f"""#!/bin/sh
set -eu
n=${{IROHA_RS16_QUALIFICATION_COMMITTEE:-4}}
case "$1" in
  '{SELECTOR}'|'{SMALL_LOSS}') test "$n" = 4 ;;
  '{LARGE_HOLD}'|'{LARGE_LOSS}')
    test "$n" -gt 4
    case " $* " in *' --ignored '*) ;; *) exit 3 ;; esac ;;
  *) exit 2 ;;
esac
test "$(basename "$PWD")" = integration_tests
test "$0" = "$RUNNER_TEMP/{ATTEMPT}/sumeragi"
test "$TEST_NETWORK_BIN_IROHAD" = "$RUNNER_TEMP/{ATTEMPT}/iroha3d"
test "$TEST_NETWORK_BIN_IROHA" = "$RUNNER_TEMP/{ATTEMPT}/iroha"
if [ "${{CHECK_CONTROLS:-}}" = 1 ]; then
    test "${{IROHA_TEST_NETWORK_START_ATTEMPTS:-}}" = 1
    test -z "${{IROHA_TEST_NETWORK_BASE_SEED+set}}"
    test -z "${{RUST_TEST_NOCAPTURE+set}}"
fi
case " $* " in
  *' --list '*)
    # Simulate another build replacing Cargo's warm executable after discovery.
    printf '#!/bin/sh\nexit 99\n' > "$FAKE_BIN/sumeragi"
    echo "$1: test"
    ;;
  *)
    echo "${{RUNNING-running 1 test}}"
    printf '%s\\n' "${{TERMINAL-test $1 ... ok}}"
    echo 'successes:'
    echo "---- $1 stdout ----"
    if [ "$1" = '{SMALL_LOSS}' ] || [ "$1" = '{LARGE_LOSS}' ]; then
      f=$(((n-1)/3))
      q=$((n-f))
      if [ "${{WRONG_QUORUM:-}}" = "$n" ]; then q=$((q+1)); fi
      if [ "${{ALTER_LOSS_AT:-}}" = "$n" ]; then
        printf '%s\\n' "$LOSS_PHASES"
      else
        elapsed=0
        for phase in submitted survivors_applied certified survivors_verified; do
          echo "RS16_VOTER_LOSS_PHASE committee=$n phase=$phase elapsed_ms=$elapsed"
          elapsed=$((elapsed+1))
        done
      fi
      echo "RS16_VOTER_LOSS committee=$n stopped=$f exact_signers=$q height=2"
      echo "RS16_TRANSPORT_HOLD_CLEAN_EXITS $((n+f))"
    else
    echo "RS16_LAST_ROW certified committee=$n block=123"
    if [ -n "${{FOREIGN_HOLD_PHASE:-}}" ]; then echo "$FOREIGN_HOLD_PHASE"; fi
    echo 'RS16_LAST_ROW held block=123'
    echo 'RS16_DA_EXPECTED block=123'
    echo 'RS16_DA_AUDIT 0 {{}}'
    if [ "${{EARLY_EXITS:-}}" = 1 ]; then echo 'RS16_TRANSPORT_HOLD_CLEAN_EXITS 6'; fi
    if [ -z "${{OMIT_RELEASE:-}}" ]; then echo 'RS16_LAST_ROW recovered block=123'; fi
    for count in ${{CLEAN_EXITS-$((n+2))}}; do echo "RS16_TRANSPORT_HOLD_CLEAN_EXITS $count"; done
    fi
    echo 'successes:'
    if [ "${{EXTRA_SUCCESS:-}}" = before ]; then echo "    another_test"; fi
    echo "    $1"
    if [ "${{EXTRA_SUCCESS:-}}" = after ]; then echo "    another_test"; fi
    echo "test result: ok. 1 passed; 0 failed; 0 ignored; ${{MEASURED:-0}} measured; 104 filtered out; finished in 81.03s"
    ;;
esac
""")
    executable(bin_dir / "cargo", """#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
root = Path.cwd()
if sys.argv[1:] == ['build', '--locked', '--release', '-p', 'irohad', '--bin', 'iroha3d',
                    '-p', 'iroha_cli', '--bin', 'iroha', '--message-format=json-render-diagnostics']:
    targets = [(name, 'bin', f'crates/{pkg}/bins', f'src/bin/{name}.rs')
               for name, pkg in [('iroha3d', 'irohad'), ('iroha', 'iroha_cli')]]
else:
    assert sys.argv[1:] == ['test', '--locked', '-p', 'integration_tests', '--test', 'sumeragi',
                            '--no-run', '--message-format=json-render-diagnostics']
    targets = [('sumeragi', 'test', 'integration_tests', 'tests/sumeragi.rs')]
for name, kind, package, src in targets:
    exe = str(Path(os.environ['FAKE_BIN']) / name)
    event = dict(reason='compiler-artifact', manifest_path=str(root / package / 'Cargo.toml'),
                 target=dict(name=name, kind=[kind], src_path=str(root / package / src)),
                 profile=dict(test=kind=='test'), executable=exe, filenames=[exe])
    if name == 'sumeragi' and os.getenv('BAD_ARTIFACT') == 'foreign-source':
        event['target']['src_path'] += '.other'
    if name == 'sumeragi' and os.getenv('BAD_ARTIFACT') == 'ambiguous':
        print(json.dumps(event))
    print(json.dumps(event))
print(json.dumps(dict(reason='build-finished', success=True)))
""")
    env = dict(os.environ, GITHUB_SHA="c" * 40, GITHUB_RUN_ID="96", GITHUB_RUN_ATTEMPT="1",
               RUNNER_TEMP=str(runner), FAKE_BIN=str(bin_dir), PATH=f"{bin_dir}:{os.environ['PATH']}")

    def run(phase, **changes):
        return subprocess.run(["bash", str(SCRIPT), phase], cwd=root, env={**env, **changes},
                              capture_output=True, text=True)

    return run, root / "artifacts" / ATTEMPT, runner / ATTEMPT


def test_workflow_receipt_joins_exact_programs_and_trace(checkout):
    run, receipt, programs = checkout
    for step in ("build-daemons", "run", "committees"):
        result = run(step)
        assert result.returncode == 0, result.stderr
    for line in (receipt / "binaries.sha256").read_text().splitlines():
        digest, program = line.split()
        assert digest == hashlib.sha256((programs / program).read_bytes()).hexdigest()
        assert json.loads((receipt / f"{program}.cargo.json").read_text())["target"]["name"] == program
    assert len((receipt / "binaries.sha256").read_text().splitlines()) == 3
    # Retrying just the proof must consume the original producer's successful attempt.
    result = run("prove", GITHUB_RUN_ATTEMPT="2", RS16_TEST_ATTEMPT="1")
    assert result.returncode == 0, result.stderr
    log = (receipt / "proof.log").read_text()
    assert "lake env leanchecker Sumeragi.Availability" in log
    assert f"--transcript {receipt}/libtest.log" in log
    final = receipt / "committees/hold-31.log"
    original = final.read_bytes()
    final.write_bytes(original + b"changed after upload\n")
    assert run("prove", RS16_TEST_ATTEMPT="1").returncode != 0
    final.write_bytes(original)
    (receipt / "libtest.log").write_text("changed after upload\n")
    assert run("prove", RS16_TEST_ATTEMPT="1").returncode != 0


@pytest.mark.parametrize("failure", ["wrong-revision", "dirty-checkout", "foreign-source",
                                     "ambiguous", "replaced-daemon", "missing-phase", "failed-kernel"])
def test_unqualified_run_fails(checkout, failure):
    run, _, programs = checkout
    if failure in ("wrong-revision", "dirty-checkout"):
        change = {"FAKE_HEAD": "d" * 40} if failure == "wrong-revision" else {"FAKE_CHANGES": " M Cargo.lock"}
        assert run("build-daemons", **change).returncode != 0
        return
    assert run("build-daemons").returncode == 0
    if failure == "replaced-daemon":
        (programs / "iroha3d").chmod(0o755)
        (programs / "iroha3d").write_text("#!/bin/sh\nexit 5\n")
    if failure == "failed-kernel":
        assert run("run").returncode == 0
        assert run("committees").returncode == 0
        assert run("prove", RS16_TEST_ATTEMPT="1", FAIL_LAKE="env leanchecker Sumeragi.Availability").returncode != 0
        return
    assert run("run", BAD_ARTIFACT=failure, OMIT_RELEASE="1" if failure == "missing-phase" else "").returncode != 0


@pytest.mark.parametrize(("counts", "early"), [
    ("", "0"), ("5", "0"), ("6 6", "0"), ("6 5", "0"), ("", "1"),
])
def test_receipt_requires_one_clean_exit_per_boot_after_recovery(checkout, counts, early):
    run, receipt, _ = checkout
    assert run("build-daemons").returncode == 0
    result = run("run", CLEAN_EXITS=counts, EARLY_EXITS=early)
    assert result.returncode != 0
    assert not (receipt / "inputs.sha256").exists()


@pytest.mark.parametrize("changes", [
    {"RUNNING": ""},
    {"RUNNING": "running 1 test\nrunning 1 test"},
    {"RUNNING": "running 2 tests"},
    {"TERMINAL": ""},
    {"TERMINAL": "ok"},
    {"TERMINAL": "test foreign ... ok"},
    {"TERMINAL": f"test {SELECTOR} ... FAILED"},
    {"TERMINAL": f"test {SELECTOR} ... ignored, missing fixture"},
    {"TERMINAL": f"test {SELECTOR} ... DEBUG startup"},
    {"TERMINAL": f"test {SELECTOR} ... DEBUG startup\nFAILED\nok"},
    {"TERMINAL": f"test {SELECTOR} ... ok\nok"},
    {"TERMINAL": f"test {SELECTOR} ... ok\ntest {SELECTOR} ... ok"},
    {"TERMINAL": f"test {SELECTOR} ... DEBUG startup\ntest foreign ... ok"},
    {"MEASURED": "1"},
    {"EXTRA_SUCCESS": "before"},
    {"EXTRA_SUCCESS": "after"},
    {"FOREIGN_HOLD_PHASE": "RS16_VOTER_LOSS_PHASE committee=4 phase=submitted elapsed_ms=1"},
])
def test_daemon_markers_cannot_replace_a_single_successful_terminal(checkout, changes):
    run, receipt, _ = checkout
    assert run("build-daemons").returncode == 0
    assert run("run", **changes).returncode != 0
    assert not (receipt / "inputs.sha256").exists()


def test_logger_split_terminal_remains_bound_to_the_original_boot(checkout):
    run, _, _ = checkout
    assert run("build-daemons").returncode == 0
    result = run("run", CHECK_CONTROLS="1", IROHA_TEST_NETWORK_START_ATTEMPTS="3",
                 IROHA_TEST_NETWORK_BASE_SEED="override", RUST_TEST_NOCAPTURE="1",
                 TERMINAL=f"test {SELECTOR} ... DEBUG startup\n"
                          f"test {SELECTOR} has been running for over 60 seconds\nok")
    assert result.returncode == 0, result.stderr


def test_nightly_uses_producer_attempt_for_the_proof_job():
    workflow = (ROOT / ".github/workflows/nightly_sumeragi_soak.yml").read_text()
    producer, consumer = workflow.split("\n  rs16_proof:\n")
    assert 'bash ci/sumeragi_last_row.sh build-daemons' in producer
    assert 'bash ci/sumeragi_last_row.sh run' in producer
    assert 'last_row_attempt: ${{ steps.rs16_last_row.outputs.attempt }}' in producer
    assert 'needs: lane_soak' in consumer
    assert 'RS16_TEST_ATTEMPT: ${{ needs.lane_soak.outputs.last_row_attempt }}' in consumer
    assert 'name: sumeragi-last-row-${{ github.run_id }}-${{ env.RS16_TEST_ATTEMPT }}' in consumer
    assert 'bash ci/install_pinned_lean.sh' in consumer and 'bash ci/sumeragi_last_row.sh prove' in consumer


@pytest.mark.parametrize("change", [
    "equal-times", "absent", "reordered", "repeated", "wrong-size", "backwards", "malformed", "foreign",
])
def test_voter_loss_requires_the_original_survivor_phases(checkout, change):
    run, receipt, _ = checkout
    for phase in ("build-daemons", "run"):
        assert run(phase).returncode == 0
    records = [
        f"RS16_VOTER_LOSS_PHASE committee=13 phase={phase} elapsed_ms={elapsed}"
        for phase, elapsed in zip(
            ("submitted", "survivors_applied", "certified", "survivors_verified"), (1, 2, 2, 3), strict=True
        )
    ]
    if change == "absent":
        records.clear()
    elif change == "reordered":
        records[1], records[2] = records[2], records[1]
    elif change == "repeated":
        records.insert(1, records[0])
    elif change == "wrong-size":
        records[2] = records[2].replace("committee=13", "committee=16")
    elif change in ("backwards", "malformed"):
        records[2] = records[2].replace("elapsed_ms=2", "elapsed_ms=1" if change == "backwards" else "elapsed_ms=-1")
    elif change == "foreign":
        records.append("RS16_DA_EXPECTED height=3")
    result = run("committees", ALTER_LOSS_AT="13", LOSS_PHASES="\n".join(records))
    assert (result.returncode == 0) == (change == "equal-times"), result.stderr
    assert (receipt / "committees.sha256").exists() == (change == "equal-times")
    assert (receipt / "committees/loss-31.log").exists()


@pytest.mark.parametrize("changes", [{}, {"WRONG_QUORUM": "13"}, {"CLEAN_EXITS": "6"}])
def test_committee_recovery_covers_every_size_and_checks_each_exit(checkout, changes):
    run, receipt, _ = checkout
    for phase in ("build-daemons", "run"):
        result = run(phase)
        assert result.returncode == 0, result.stderr
    result = run("committees", **changes)
    assert (result.returncode == 0) == (not changes), result.stderr
    if not changes:
        cases = {f"loss-{n}" for n in range(4, 32, 3)} | {f"hold-{n}" for n in range(7, 32, 3)}
        matrix = receipt / "committees"
        assert {p.stem for p in matrix.glob("*.log")} == cases
        for case in cases:
            kind, n = case.split("-")
            selector = LARGE_HOLD if kind == "hold" else SMALL_LOSS if n == "4" else LARGE_LOSS
            assert (matrix / f"{case}.txt").read_text() == f"{selector}: test\n"
        assert "bash ci/sumeragi_last_row.sh committees" in (
            ROOT / ".github/workflows/nightly_sumeragi_soak.yml"
        ).read_text()
