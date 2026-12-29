"""HTTP pipeline receipt and status contracts shared by SDK and CLI mock consumers."""

from __future__ import annotations

import importlib.util
import json
import subprocess
import sys
import unittest
from http.client import HTTPConnection
from pathlib import Path
from unittest.mock import patch
from urllib.parse import urlencode, urlparse

if __name__ == "__main__":
    # Isolated unittest runs have no pytest collector to add the helper directory.
    sys.path.insert(0, str(Path(__file__).resolve().parent))

from client_test_support import torii_package_root  # noqa: E402

# The standalone mock has no native dependencies; load it without importing the
# SDK package and its unrelated native-backed identity implementation.
MODULE_PATH = torii_package_root() / "mock.py"
MODULE_SPEC = importlib.util.spec_from_file_location(
    "iroha_torii_client_mock_pipeline_test_module", MODULE_PATH
)
assert MODULE_SPEC is not None and MODULE_SPEC.loader is not None
MOCK = importlib.util.module_from_spec(MODULE_SPEC)
sys.modules[MODULE_SPEC.name] = MOCK
MODULE_SPEC.loader.exec_module(MOCK)

STATUS_PATH = "/v1/pipeline/transactions/status"
HASHES = ("11" * 32, "33" * 32)


def _status_path(hash_value: str, scope: str | None) -> str:
    params = {"hash": hash_value}
    if scope is not None:
        params["scope"] = scope
    return f"{STATUS_PATH}?{urlencode(params)}"


def _assert_absence(response, hash_value: str, scope: str | None) -> None:
    body = response.read()
    assert response.status == 404
    assert response.headers.get_all("Content-Type") == ["application/json"]
    assert len(body) <= 4096
    envelope = json.loads(body)
    assert envelope["code"] == "pipeline_transaction_status_not_found"
    assert isinstance(envelope["message"], str) and envelope["message"]
    assert envelope["details"] == {
        "pipeline_transaction_status_not_found": {
            "hash": hash_value,
            "scope": scope or "global",
        }
    }


def test_pipeline_handshake_advertises_the_mock_signing_curve_and_policy() -> None:
    state = MOCK._MockState()
    response = state.handle_request("GET", "/v1/node/capabilities", {}, b"", {})
    assert response.status == 200
    crypto = json.loads(response.body)["crypto"]
    assert crypto["sm"]["allowed_signing"] == ["ed25519"]
    assert crypto["sm"]["acceleration"] == {
        "scalar": True, "neon_sm3": False, "neon_sm4": False, "policy": "scalar-only"
    }
    assert crypto["curves"]["registry_version"] == 1
    assert crypto["curves"]["allowed_curve_ids"] == [1]
    assert crypto["curves"]["allowed_curve_bitmap"] == [1 << 1]


def test_minimal_submission_has_matching_marked_identity_headers() -> None:
    state = MOCK._MockState()
    identities = set()
    for _ in range(2):
        response = state.handle_request(
            "POST", "/v1/pipeline/transactions", {}, b"signed", {"Prefer": "return=minimal"}
        )
        assert response.status == 202
        assert response.body == b""
        assert response.headers["Preference-Applied"] == "return=minimal"
        identity = response.headers["x-iroha-entrypoint-hash"]
        assert response.headers["x-iroha-signed-transaction-hash"] == identity
        assert len(identity) == 64 and int(identity, 16) & 1
        identities.add(identity)
    assert len(identities) == 2


def test_configured_submission_uses_the_sdk_fixture_identity_once() -> None:
    fixture_path = Path(__file__).resolve().parents[3] / "fixtures/sdk/transaction_submission_receipt_v1.json"
    fixture = json.loads(fixture_path.read_text(encoding="utf-8"))
    identity = fixture["signed_transaction_hash_hex"]
    state = MOCK._MockState()
    configured = state.handle_request(
        "POST", "/__mock__/pipeline/config", {}, json.dumps({"hash": identity}).encode(), {}
    )
    assert configured.status == 200
    submitted = state.handle_request(
        "POST", "/v1/pipeline/transactions", {},
        bytes.fromhex(fixture["signed_transaction_versioned_hex"]), {},
    )
    assert submitted.status == 202
    assert submitted.headers["x-iroha-entrypoint-hash"] == identity
    assert submitted.headers["x-iroha-signed-transaction-hash"] == identity
    payload = json.loads(submitted.body)["payload"]
    for field in ("entrypoint_hash", "signed_transaction_hash"):
        assert payload[field] == fixture["receipt"]["payload"][field]
    following = state.handle_request("POST", "/v1/pipeline/transactions", {}, b"other", {})
    assert following.headers["x-iroha-signed-transaction-hash"] != identity


def test_default_submission_reaches_applied_and_preserves_request_scope() -> None:
    state = MOCK._MockState()
    response = state.handle_request("POST", "/v1/pipeline/transactions", {}, b"signed", {})
    identity = response.headers["x-iroha-entrypoint-hash"]
    for expected in ("Queued", "Approved", "Committed", "Applied", "Applied"):
        observation = state.handle_request(
            "GET", STATUS_PATH, {"hash": [identity], "scope": ["global"]}, b"", {}
        )
        payload = json.loads(observation.body)
        assert payload["status"]["kind"] == expected
        assert payload["scope"] == "global"
        if expected == "Applied":
            assert payload["resolved_from"] == "state"
            assert payload["status"]["block_height"] == 1
    local = state.handle_request(
        "GET", STATUS_PATH, {"hash": [identity], "scope": ["local"]}, b"", {}
    )
    assert json.loads(local.body)["scope"] == "local"


class MockRequestTests(unittest.TestCase):
    def test_malformed_json_keeps_route_specific_errors(self) -> None:
        state = MOCK._MockState()
        for path, context in (
            ("/__mock__/pipeline/config", "JSON"),
            ("/__mock__/accounts/config", "account config"),
            ("/__mock__/gov/config", "governance config"),
            ("/__mock__/sumeragi/config", "sumeragi config"),
            ("/v1/contracts/call", "contract call payload"),
            ("/v1/gov/proposals/deploy-contract", "propose-deploy payload"),
            ("/v1/gov/protected-namespaces", "protected-namespaces payload"),
            ("/v1/gov/ballots/plain", "plain ballot payload"),
            ("/v1/gov/ballots/zk-v1", "zk-v1 ballot payload"),
        ):
            with self.subTest(path=path):
                with self.assertRaises(ValueError) as error:
                    state.handle_request("POST", path, {}, b"{", {})
                cause = error.exception.__cause__
                self.assertIsInstance(cause, json.JSONDecodeError)
                self.assertEqual(str(error.exception), f"invalid {context}: {cause}")

    def test_sumeragi_config_only_replaces_status_with_an_object(self) -> None:
        state = MOCK._MockState()
        state._sumeragi_config(b'{"status":{"height":5}}')
        state._sumeragi_config(b"")
        state._sumeragi_config(b'{"status":null}')
        with self.assertRaisesRegex(ValueError, "^sumeragi config must be an object$"):
            state._sumeragi_config(b"[]")
        with self.assertRaisesRegex(ValueError, "^status must be an object$"):
            state._sumeragi_config(b'{"status":[]}')
        self.assertEqual(state.sumeragi_status, {"height": 5})


class MockPipelineTests(unittest.TestCase):
    def test_stdio_mock_terminates_after_signal(self) -> None:
        process = subprocess.Popen(
            [sys.executable, str(MODULE_PATH), "--stdio"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        try:
            assert process.stdout is not None
            self.assertTrue(json.loads(process.stdout.readline())["base_url"].startswith("http://"))
        finally:
            process.terminate()
            process.communicate(timeout=3)
        self.assertEqual(process.returncode, 0)

    def test_local_mock_bind_never_uses_reverse_dns(self) -> None:
        with patch("socket.getfqdn", side_effect=AssertionError("reverse DNS was used")):
            server = MOCK.ToriiMockServer()
        self.addCleanup(server._server.server_close)
        self.assertTrue(server.base_url.startswith("http://127.0.0.1:"))

    def setUp(self) -> None:
        server = MOCK.ToriiMockServer().start()
        self.addCleanup(server.stop)
        parsed = urlparse(server.base_url)
        self.connection = HTTPConnection(parsed.hostname, parsed.port, timeout=5)
        self.addCleanup(self.connection.close)

    def test_generated_receipts_use_marked_hash_literals_and_poll_by_hex(self) -> None:
        for digit, checksum in [("1", "C50E"), ("3", "E54C")]:
            hash_hex = "0" * 63 + digit
            self.connection.request("POST", "/v1/pipeline/transactions", body=b"signed-transaction")
            response = self.connection.getresponse()
            self.assertEqual(response.status, 202)
            payload = json.loads(response.read())["payload"]
            self.assertEqual(payload["entrypoint_hash"], f"hash:{hash_hex}#{checksum}")
            self.assertEqual(payload["signed_transaction_hash"], payload["entrypoint_hash"])

            self.connection.request("GET", _status_path(hash_hex, "global"))
            status = self.connection.getresponse()
            self.assertEqual(status.status, 200)
            self.assertEqual(json.loads(status.read())["hash"], hash_hex)

    def test_missing_status_returns_exact_scoped_json_absence(self) -> None:
        for hash_value in HASHES:
            for scope in [None, "global", "local"]:
                with self.subTest(hash=hash_value, scope=scope):
                    self.connection.request("GET", _status_path(hash_value, scope))
                    _assert_absence(self.connection.getresponse(), hash_value, scope)

    def test_exhausted_status_sequence_returns_exact_scoped_json_absence(self) -> None:
        hash_value = HASHES[0]
        for scope in [None, "global", "local"]:
            with self.subTest(scope=scope):
                self.connection.request(
                    "POST",
                    "/__mock__/pipeline/config",
                    body=json.dumps({
                        "hash": hash_value,
                        "repeat_last": False,
                        "statuses": [{"kind": "Queued", "scope": scope or "global"}],
                    }),
                    headers={"Content-Type": "application/json"},
                )
                configured = self.connection.getresponse()
                configured.read()
                self.assertEqual(configured.status, 200)

                # The configured result is returned once and retained for one final poll.
                for _ in range(2):
                    self.connection.request("GET", _status_path(hash_value, scope))
                    response = self.connection.getresponse()
                    self.assertEqual(response.status, 200)
                    self.assertEqual(json.loads(response.read())["status"]["kind"], "Queued")

                self.connection.request("GET", _status_path(hash_value, scope))
                _assert_absence(self.connection.getresponse(), hash_value, scope)

    def test_invalid_status_selector_is_rejected(self) -> None:
        for params in [{}, {"hash": HASHES[0], "scope": "invalid"}]:
            with self.subTest(params=params):
                self.connection.request("GET", f"{STATUS_PATH}?{urlencode(params)}")
                response = self.connection.getresponse()
                response.read()
                self.assertEqual(response.status, 400)


if __name__ == "__main__":
    unittest.main()
