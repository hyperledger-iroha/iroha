from pathlib import Path


SCRIPT_PATH = Path(__file__).resolve().parents[1] / "run_10k_localnet.sh"


def test_run_10k_forwards_queue_guard_defaults():
    source = SCRIPT_PATH.read_text(encoding="utf-8")
    assert "QUEUE_SOFT_LIMIT=50000" in source
    assert "QUEUE_HARD_LIMIT=120000" in source
    assert "QUEUE_WAIT_TIMEOUT=60" in source
    assert '--queue-soft-limit "$QUEUE_SOFT_LIMIT"' in source
    assert '--queue-hard-limit "$QUEUE_HARD_LIMIT"' in source
    assert '--queue-wait-timeout "$QUEUE_WAIT_TIMEOUT"' in source


def test_run_10k_usage_documents_queue_guard_options():
    source = SCRIPT_PATH.read_text(encoding="utf-8")
    assert "--queue-soft-limit <N>" in source
    assert "--queue-hard-limit <N>" in source
    assert "--queue-wait-timeout <SEC>" in source


def test_run_10k_tracks_relocated_api_and_stops_after_failed_load(tmp_path):
    import os
    import shutil
    import subprocess
    import sys

    scripts = tmp_path / "scripts"
    scripts.mkdir()
    shutil.copy2(SCRIPT_PATH, scripts / SCRIPT_PATH.name)
    launcher = scripts / "deploy_localnet.sh"
    launcher.write_text(r'''#!/bin/sh
set -eu
while [ "$1" != --out-dir ]; do shift; done
mkdir "$2"
echo 'torii_url = "http://127.0.0.1:40233/"' > "$2/client.toml"
printf '#!/bin/sh\ntouch stopped\n' > "$2/stop.sh"
chmod 700 "$2/stop.sh"
''')
    launcher.chmod(0o700)
    (scripts / "tx_load.py").write_text(
        "import sys\n"
        "assert sys.argv[sys.argv.index('--base-api-port') + 1] == '40233'\n"
        "sys.exit(73)\n"
    )
    result = subprocess.run(
        ["bash", str(scripts / SCRIPT_PATH.name), "--mode", "permissioned",
         "--out-base", str(tmp_path / "network"), "--target-dir", str(tmp_path / "target")],
        env={**os.environ, "PYTHON_BIN": sys.executable, "IROHA_DIR": str(tmp_path)},
        capture_output=True, text=True, timeout=20,
    )
    assert result.returncode == 73, result.stderr
    assert (tmp_path / "network-permissioned/stopped").exists()
