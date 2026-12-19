"""End-to-end check for ci/check_android_fixtures.sh."""

from __future__ import annotations

import base64
import json
import os
import shutil
import subprocess
import uuid
from pathlib import Path

from norito_fixture_builders import canonical_frame, encode_field, signed_transaction
from norito_fixture_frame import (
    SIGNED_TRANSACTION_SCHEMA,
    TRANSACTION_PAYLOAD_SCHEMA,
    iroha_hash_hex,
    signed_transaction_entrypoint_hash_hex,
)

REPO_ROOT = Path(__file__).resolve().parents[2]

TEST_NETWORK_ID = (
    "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
)


def _transaction_payload(suffix: bytes = b"") -> bytes:
    identity = bytes.fromhex(TEST_NETWORK_ID[5:69])
    domain = (0).to_bytes(4, "little") + encode_field(identity)
    return encode_field(domain) + suffix


def _write_fixture_set(base: Path) -> tuple[Path, Path, Path]:
    resources = base / "resources"
    resources.mkdir(parents=True, exist_ok=True)

    payload_bare = _transaction_payload(b"alpha-fixture")
    signed_bare = signed_transaction(payload_bare, b"alpha-signed")
    payload_bytes = canonical_frame(payload_bare, TRANSACTION_PAYLOAD_SCHEMA)
    signed_bytes = canonical_frame(signed_bare, SIGNED_TRANSACTION_SCHEMA)
    (resources / "alpha.norito").write_bytes(payload_bytes)

    payloads_path = base / "transaction_payloads.json"
    creation_time_ms = 1_735_000_000_111
    network_id = TEST_NETWORK_ID
    authority = "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"
    time_to_live_ms = 5000
    nonce = 42
    payloads_path.write_text(
        json.dumps(
            [
                {
                    "name": "alpha",
                    "payload_base64": base64.b64encode(payload_bytes).decode(),
                    "payload_hash": iroha_hash_hex(payload_bytes),
                    "signed_base64": base64.b64encode(signed_bytes).decode(),
                    "signed_hash": signed_transaction_entrypoint_hash_hex(
                        signed_bare
                    ),
                    "creation_time_ms": creation_time_ms,
                    "network_id": network_id,
                    "authority": authority,
                    "time_to_live_ms": time_to_live_ms,
                    "nonce": nonce,
                    "payload": {
                        "authority": authority,
                        "network_id": network_id,
                        "creation_time_ms": creation_time_ms,
                        "executable": {"Instructions": []},
                        "fee_payment": {
                            "payer": "authority",
                            "value": {"charge_limits": [], "gas_limit": None},
                        },
                        "metadata": {},
                        "nonce": nonce,
                        "time_to_live_ms": time_to_live_ms,
                    },
                }
            ],
            indent=2,
        ),
        encoding="utf-8",
    )

    manifest_path = base / "transaction_fixtures.manifest.json"
    manifest_path.write_text(
        json.dumps(
            {
                "fixtures": [
                    {
                        "name": "alpha",
                        "encoded_file": "alpha.norito",
                        "payload_base64": base64.b64encode(payload_bytes).decode(),
                        "payload_hash": iroha_hash_hex(payload_bytes),
                        "encoded_len": len(payload_bytes),
                        "signed_base64": base64.b64encode(signed_bytes).decode(),
                        "signed_hash": signed_transaction_entrypoint_hash_hex(signed_bare),
                        "signed_len": len(signed_bytes),
                        "creation_time_ms": creation_time_ms,
                        "network_id": network_id,
                        "authority": authority,
                        "time_to_live_ms": time_to_live_ms,
                        "nonce": nonce,
                    }
                ]
            },
            indent=2,
        ),
        encoding="utf-8",
    )

    return resources, payloads_path, manifest_path


def test_ci_wrapper_emits_summary_with_custom_destination() -> None:
    scratch = REPO_ROOT / "target-codex" / f"android-parity-ci-{uuid.uuid4().hex}"
    scratch.mkdir(parents=True, exist_ok=True)
    resources, payloads_path, manifest_path = _write_fixture_set(scratch)
    summary_path = scratch / "summary.json"

    env = os.environ.copy()
    env.update(
        {
            "ANDROID_FIXTURE_RESOURCES": str(resources),
            "ANDROID_FIXTURE_PAYLOADS": str(payloads_path),
            "ANDROID_FIXTURE_MANIFEST": str(manifest_path),
            "ANDROID_PARITY_SUMMARY": str(summary_path),
        }
    )

    try:
        result = subprocess.run(
            ["bash", "ci/check_android_fixtures.sh"],
            cwd=REPO_ROOT,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        assert result.returncode == 0, f"{result.stdout}\n{result.stderr}"
        assert summary_path.exists(), "parity summary was not written"

        summary = json.loads(summary_path.read_text(encoding="utf-8"))
        assert summary["result"]["status"] == "ok"
        artifacts = summary["artifacts"]
        assert artifacts["payloads"]["path"] == str(payloads_path.resolve())
        assert artifacts["encoded"]["file_count"] == 1
        assert artifacts["manifest"]["fixture_count"] == 1
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
