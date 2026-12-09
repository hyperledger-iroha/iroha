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
test "$1" = '{SELECTOR}'
test "$(basename "$PWD")" = integration_tests
test "$0" = "$RUNNER_TEMP/{ATTEMPT}/sumeragi"
test "$TEST_NETWORK_BIN_IROHAD" = "$RUNNER_TEMP/{ATTEMPT}/iroha3d"
test "$TEST_NETWORK_BIN_IROHA" = "$RUNNER_TEMP/{ATTEMPT}/iroha"
case " $* " in
  *' --list '*)
    # Simulate another build replacing Cargo's warm executable after discovery.
    printf '#!/bin/sh\nexit 99\n' > "$FAKE_BIN/sumeragi"
    echo '{SELECTOR}: test'
    ;;
  *)
    echo '---- {SELECTOR} stdout ----'
    echo 'RS16_LAST_ROW certified block=123'
    echo 'RS16_LAST_ROW held block=123'
    if [ -z "${{OMIT_RELEASE:-}}" ]; then echo 'RS16_LAST_ROW recovered block=123'; fi
    echo '    {SELECTOR}'
    echo 'test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out'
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
    for step in ("build-daemons", "run"):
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
        assert run("prove", RS16_TEST_ATTEMPT="1", FAIL_LAKE="env leanchecker Sumeragi.Availability").returncode != 0
        return
    assert run("run", BAD_ARTIFACT=failure, OMIT_RELEASE="1" if failure == "missing-phase" else "").returncode != 0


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
