"""Offline command and failure checks for the localnet training script."""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest


SCRIPT = Path(__file__).resolve().parents[1] / "training_script_2.sh"
SOURCE = SCRIPT.read_text(encoding="utf-8")
# Exercise the actual submit functions, excluding all bootstrap, process and network code.
FUNCTIONS = SOURCE[SOURCE.index("retry_cmd() {") : SOURCE.index("generate_client_configs() {")]
FAKE_CLI = r'''
import json, os, sys
from pathlib import Path

root = Path(__file__).parent
args = sys.argv[1:]
scenario = (root / "scenario").read_text()
payload = sys.stdin.read() if "set" in args or "propose" in args else ""
assert payload == payload.strip()
with (root / "calls").open("a") as out:
    print(json.dumps([args, payload]), file=out)
assert args[:2] == ["--machine", "--config"]
assert not any(name in os.environ for name in ("TORII_URL", "CHAIN", "NETWORK_ID"))
assert not any(name.startswith("ACCOUNT_") for name in os.environ)
assert not any(name.lower() in {"http_proxy", "https_proxy", "all_proxy"} for name in os.environ)
assert os.environ["NO_PROXY"] == os.environ["no_proxy"] == "*"
if "convert" in args:
    assert args[3:6] == ["tools", "address", "convert"]
    assert args[-2:] == ["--format", "i105"]
    print("address-" + args[6])
elif "mint" in args and scenario == "ambiguous-mint":
    sys.exit(1)
elif "multisig" in args and "register" in args:
    print("multisig account id: group")
    if scenario == "conflict":
        print("multisig account already exists with a different signatory policy", file=sys.stderr)
        sys.exit(1)
elif "set" in args:
    (root / "marker").write_text(payload)
    print(json.dumps([{"value": json.loads(payload)}]))
    if scenario == "emit-error":
        sys.exit(1)
elif "propose" in args:
    print("effective ttl 120000")
    if scenario != "missing-id":
        print("proposal_id: " + "a"*64)
    if scenario == "duplicate-id":
        print("proposal_id: " + "b"*64)
    print("instructions_hash: " + "c"*63 + "1")
    if scenario == "ambiguous-proposal":
        sys.exit(1)
elif "approve" in args and scenario == "ambiguous-approval":
    sys.exit(1)
elif "meta" in args and "get" in args:
    print('"congratulations"' if scenario == "stale-marker" else (root / "marker").read_text())
'''


def invoke(tmp_path: Path, scenario: str, reuse: bool = False) -> list[tuple[list[str], str]]:
    cli = tmp_path / "mock iroha"
    cli.write_text(f"#!{sys.executable}\n" + FAKE_CLI)
    cli.chmod(0o700)
    (tmp_path / "scenario").write_text(scenario)
    for name in ("sender", "recipient", "sig1", "sig2", "sig3"):
        url = "http://127.0.0.1:29080/"
        if scenario == "wrong-endpoint" and name == "sig3":
            url = "https://external.invalid/"
        (tmp_path / f"{name}.toml").write_text(
            f'torii_url = "{url}"\n[account]\npublic_key = "{name}"\n'
        )
    env = {
        "PATH": os.environ["PATH"],
        "IROHA_BIN": str(cli),
        "TORII_URL": "https://external.invalid/",
        "ACCOUNT_PUBLIC_KEY": "other",
        "ACCOUNT_PRIVATE_KEY_FILE": "other",
        "CHAIN": "other",
        "NETWORK_ID": "other",
        "HTTP_PROXY": "https://external.invalid/",
        "https_proxy": "https://external.invalid/",
        "ALL_PROXY": "https://external.invalid/",
    }
    result = subprocess.run(
        [
            "bash",
            "-euo",
            "pipefail",
            "-c",
            FUNCTIONS + r'''
run=1
PEER_STATUS_URLS=("http://127.0.0.1:29080/status")
TRAINING_ASSET_DEFINITION_ID=training
sleep() { :; }
wait_for_height() { :; }
height_traffic_start=$SECONDS
if run_training_transactions sender.toml . "$1"; then
  [[ "$asset_ok" == true && "$multisig_ok" == true ]]
else
  exit 1
fi
''',
            "training",
            str(reuse).lower(),
        ],
        cwd=tmp_path,
        env=env,
        text=True,
        capture_output=True,
        timeout=30,
    )
    assert result.returncode == (0 if scenario == "complete" else 1), result.stderr
    return [json.loads(line) for line in (tmp_path / "calls").read_text().splitlines()]


@pytest.mark.parametrize("reuse", [False, True])
def test_local_training_authorities_and_exact_proposal(tmp_path: Path, reuse: bool) -> None:
    assert '--asset-definition-id "$TRAINING_ASSET_DEFINITION_ID"' in SOURCE
    calls = invoke(tmp_path, "complete", reuse)
    writes = []
    for args, _ in calls:
        if "convert" in args or "get" in args or "--emit-instructions" in args:
            assert "--fee-payer" not in args
        else:
            assert args[3:7] == ["--output-format", "text", "--fee-payer", "authority"]
            writes.append((Path(args[2]).stem, args[7:]))
    assert [name for name, _ in writes] == ["sender"] * (6 if reuse else 10) + [
        "sig1", "sig2", "sig3"
    ]
    registrations = [args for _, args in writes if args[:2] == ["account", "register"]]
    assert len(registrations) == (0 if reuse else 4)
    assert [args for _, args in writes if "--definition-alias" in args] == [
        ["ledger", "asset", "transfer", "--definition-alias", "xor#universal",
         "--account", "address-sender", "--to", f"address-sig{i}", "--quantity", "100"]
        for i in range(1, 4)
    ]
    assert writes[-4][1] == [
        "ledger", "multisig", "register", "--signatories", "sig1", "sig2", "sig3",
        "--weights", "1", "1", "1", "--quorum", "3", "--transaction-ttl", "2m",
    ]
    proposal = writes[-3][1]
    assert proposal[:-1] == ["ledger", "multisig", "propose", "--account", "group", "--proposal-nonce"]
    nonce = proposal[-1]
    assert len(nonce) == 64 and nonce == nonce.lower() and int(nonce, 16) > 0
    assert [json.loads(payload) for args, payload in calls if "propose" in args] == [
        [{"value": f"congratulations-{nonce}"}]
    ]
    for _, args in writes[-2:]:
        assert args == [
            "ledger", "multisig", "approve", "--account", "group",
            "--proposal-id", "a" * 64, "--instructions-hash", "c" * 63 + "1",
        ]


@pytest.mark.parametrize(
    ("scenario", "last", "count"),
    [
        ("wrong-endpoint", "convert", 4),
        ("ambiguous-mint", "mint", 1),
        ("conflict", "register", 1),
        ("emit-error", "set", 1),
        ("missing-id", "propose", 1),
        ("duplicate-id", "propose", 1),
        ("ambiguous-proposal", "propose", 1),
        ("ambiguous-approval", "approve", 1),
        ("stale-marker", "get", 15),
    ],
)
def test_training_stops_without_resubmitting(tmp_path: Path, scenario: str, last: str, count: int) -> None:
    calls = invoke(tmp_path, scenario, reuse=True)
    assert last in calls[-1][0]
    assert sum(last in args for args, _ in calls) == count


def test_existing_training_directories_must_be_private(tmp_path: Path) -> None:
    clients = tmp_path / "clients"
    args = [
        "bash",
        "-euo",
        "pipefail",
        "-c",
        FUNCTIONS + '\ncheck_training_directories "$1" "$1/clients"',
        "training",
        str(tmp_path),
    ]
    tmp_path.chmod(0o700)
    subprocess.run(args, check=True)
    clients.mkdir(mode=0o700)
    subprocess.run(args, check=True)
    clients.chmod(0o755)
    result = subprocess.run(args, capture_output=True, text=True)
    assert result.returncode != 0 and "owner-only" in result.stderr
    assert clients.stat().st_mode & 0o777 == 0o755


@pytest.mark.parametrize(
    ("reply", "exit_code", "expected"),
    [
        ('{"blocks":2,"queue_size":1}', 0, "2 1 0 0"),
        ('{"blocks":2}', 28, None),
        ('{"blocks":true}', 0, None),
        ('{"blocks":0}', 0, None),
        ('{"blocks":-1}', 0, None),
        ('{"height":2}', 0, None),
        ('{}', 0, None),
    ],
)
def test_training_readiness_requires_completed_positive_status(
    reply: str, exit_code: int, expected: str | None
) -> None:
    code = SOURCE[SOURCE.index("fetch_status_fields() {") : SOURCE.index("peer_status_snapshot() {")]
    probe = r"""
curl() {
  printf '%s\n' "$@" >&2
  printf '%s' "$REPLY"
  return "$CURL_EXIT"
}
fetch_status_fields http://127.0.0.1:29080/status 2
"""
    result = subprocess.run(
        ["bash", "-euo", "pipefail", "-c", code + probe],
        env={**os.environ, "REPLY": reply, "CURL_EXIT": str(exit_code)},
        capture_output=True, text=True,
    )
    if expected is None:
        assert result.returncode != 0 and not result.stdout
    else:
        assert result.returncode == 0 and result.stdout.strip() == expected
    args = result.stderr.splitlines()
    assert args[args.index("--max-time") + 1] == "2"


def test_training_status_does_not_start_requests_after_deadline() -> None:
    code = SOURCE[SOURCE.index("fetch_status_fields() {") : SOURCE.index("dump_peer_status_snapshot() {")]
    probe = r"""
curl() { echo "unexpected request" >&2; return 1; }
PEER_STATUS_NAMES=(peer0 peer1)
PEER_STATUS_URLS=(http://127.0.0.1:29080/status http://127.0.0.1:29081/status)
peer_status_snapshot "$SECONDS"
"""
    result = subprocess.run(
        ["bash", "-euo", "pipefail", "-c", code + probe],
        capture_output=True, text=True,
    )
    assert result.returncode != 0
    assert len(result.stdout.splitlines()) == 2
    assert all("|UNREACHABLE|" in row for row in result.stdout.splitlines())
    assert "unexpected request" not in result.stderr
