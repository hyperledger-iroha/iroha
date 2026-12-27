"""Native-free scheduled PoR wire checks with a recording signer and HTTP transport.

Run the SDK's request methods and operator POST policy in isolation. These tests
cover the bytes presented for signing. Cryptography and CAR proof admission
require separate native checks.
"""

from __future__ import annotations

import ast
import base64
import binascii
import json
import runpy
from dataclasses import dataclass
from pathlib import Path
from types import MethodType, SimpleNamespace
from typing import Mapping
from unittest.mock import Mock

import pytest
import requests

SOURCE = Path(__file__).resolve().parents[1] / "src" / "iroha_python"


@pytest.fixture(scope="module")
def wire_methods():
    """Load the actual PoR methods without importing the native account owner."""
    path = SOURCE / "client.py"
    tree = ast.parse(path.read_text(encoding="utf-8"))
    definitions = {
        node.name: node for node in tree.body if isinstance(node, (ast.FunctionDef, ast.ClassDef))
    }
    targets = {"record_sorafs_por_proof", "record_sorafs_por_verdict"}
    methods = [
        node
        for node in definitions["ToriiClient"].body
        if isinstance(node, ast.FunctionDef) and node.name in targets
    ]
    assert {node.name for node in methods} == targets
    body = [
        definitions["_normalize_base64_payload"],
        definitions["SorafsPorSubmissionResponse"],
        definitions["SorafsPorVerdictResponse"],
        *methods,
    ]
    scope = {
        "__name__": __name__,
        "base64": base64,
        "binascii": binascii,
        "dataclass": dataclass,
        "json": json,
        "Mapping": Mapping,
    }
    exec(compile(ast.Module(body=body, type_ignores=[]), str(path), "exec"), scope)
    operator = runpy.run_path(str(SOURCE / "torii_client_iso20022.py"))
    return {
        "_operator_post": operator["ToriiClientIsoOperatorContextMixin"]._operator_post,
        **{name: scope[name] for name in targets},
    }


@pytest.fixture
def client(wire_methods):
    with requests.Session() as session:
        context = SimpleNamespace(network_id=object(), key_pair=object())
        client = SimpleNamespace(
            _session=session,
            _base_url="https://example.test",
            operator_signing_context=context,
            build_operator_signature_headers=Mock(
                return_value={"x-iroha-operator-signature": "test"}
            ),
            _request=Mock(return_value=object()),
            _expect_status=Mock(),
            _maybe_json=Mock(return_value={"status": "accepted"}),
        )
        for name, method in wire_methods.items():
            setattr(client, name, MethodType(method, client))
        yield client


@pytest.mark.parametrize("encoded", [False, True])
def test_operator_signs_exact_body_sent_once_for_each_route(client, encoded):
    proof, rows, verdict = b"\x00\xffproof", b'{"leaf":0}\n{"leaf":1}', b"\x01verdict"
    proof_b64, rows_b64, verdict_b64 = [
        base64.b64encode(value).decode("ascii") for value in (proof, rows, verdict)
    ]
    proof_args = (
        {"proof_b64": proof_b64, "witnesses": rows_b64}
        if encoded
        else {"proof": memoryview(proof), "witnesses": bytearray(rows)}
    )
    verdict_args = {"verdict_b64": verdict_b64} if encoded else {"verdict": verdict}
    assert client.record_sorafs_por_proof(**proof_args, timeout=3).status == "accepted"
    assert client.record_sorafs_por_verdict(**verdict_args, timeout=3).status == "accepted"
    assert client._request.call_count == client.build_operator_signature_headers.call_count == 2
    context = client.operator_signing_context
    for index, (kind, expected) in enumerate(
        [
            ("proof", {"proof_b64": proof_b64, "witnesses_b64": rows_b64}),
            ("verdict", {"verdict_b64": verdict_b64}),
        ]
    ):
        request = client._request.call_args_list[index]
        path = f"/v1/sorafs/capacity/por-{kind}"
        assert request.args == ("POST", path)
        body = request.kwargs["data"]
        assert type(body) is bytes and json.loads(body) == expected
        assert client.build_operator_signature_headers.call_args_list[index].kwargs == {
            "network_id": context.network_id,
            "method": "POST",
            "path": path,
            "body": body,
            "key_pair": context.key_pair,
        }
        assert request.kwargs["headers"]["x-iroha-operator-signature"] == "test"
        assert request.kwargs["headers"]["Content-Type"] == "application/json"
        assert request.kwargs["timeout"] == 3
        assert request.kwargs["allow_retry"] is False
        assert request.kwargs["allow_redirects"] is False


def test_missing_or_malformed_witnesses_never_reach_signer(client):
    with pytest.raises(TypeError, match="witnesses"):
        client.record_sorafs_por_proof(proof=b"signed")
    for malformed in (None, b"", "", "not-base64%%"):
        with pytest.raises(ValueError, match="witnesses"):
            client.record_sorafs_por_proof(proof=b"signed", witnesses=malformed)
    client.build_operator_signature_headers.assert_not_called()
    client._request.assert_not_called()


def test_missing_operator_or_retrying_adapter_fails_before_signing(client):
    client._session.mount("https://", requests.adapters.HTTPAdapter(max_retries=1))
    with pytest.raises(ValueError, match="retries"):
        client.record_sorafs_por_proof(proof=b"signed", witnesses=b"row")
    client.operator_signing_context = None
    with pytest.raises(ValueError, match="operator_signing_context"):
        client.record_sorafs_por_verdict(verdict=b"audited")
    client.build_operator_signature_headers.assert_not_called()
    client._request.assert_not_called()


def test_operator_signature_cannot_be_supplied_by_session_headers(client):
    client._session.headers["X-Iroha-Operator-Signature"] = "precomputed"
    with pytest.raises(ValueError, match="generated operator signing"):
        client.record_sorafs_por_proof(proof=b"signed", witnesses=b"row")
    client.build_operator_signature_headers.assert_not_called()
    client._request.assert_not_called()
