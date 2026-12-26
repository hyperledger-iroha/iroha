"""Native-free checks that iroha_python sends and reserves ``X-Iroha-Public-Key``.

The header itself is built by ``iroha_torii_client.build_canonical_request_headers``
(``canonical_public_key_header_test.py`` there). These checks read the iroha_python
sources: each canonical call passes the key from the same auth object as its signer,
the fee quote passes the key pair's public key, and every list that reserves
``X-Iroha-Account`` reserves the key header too. The ISO 20022 refusal is executed
from its stdlib-only module.
"""

from __future__ import annotations

import ast
import importlib.util
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest

SOURCE = Path(__file__).resolve().parents[1] / "src" / "iroha_python"


def _tree(filename: str) -> ast.Module:
    return ast.parse((SOURCE / filename).read_text(encoding="utf-8"))


def _frozenset_literal(filename: str, name: str) -> frozenset[str]:
    for node in _tree(filename).body:
        if (
            isinstance(node, ast.Assign)
            and any(isinstance(target, ast.Name) and target.id == name for target in node.targets)
            and isinstance(node.value, ast.Call)
            and isinstance(node.value.func, ast.Name)
            and node.value.func.id == "frozenset"
        ):
            return frozenset(ast.literal_eval(node.value.args[0]))
    raise AssertionError(f"{filename} defines no frozenset {name}")


def _calls(tree: ast.AST, callee: str) -> list[ast.Call]:
    return [
        node
        for node in ast.walk(tree)
        if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id == callee
    ]


def _keyword_attribute(call: ast.Call, keyword: str) -> tuple[str, str]:
    for item in call.keywords:
        if item.arg == keyword:
            value = item.value
            assert isinstance(value, ast.Attribute) and isinstance(value.value, ast.Name), keyword
            return value.value.id, value.attr
    raise AssertionError(f"call on line {call.lineno} passes no {keyword}")


@pytest.mark.parametrize(
    ("filename", "name"),
    [
        ("client.py", "_SORAFS_REPUTATION_CANONICAL_AUTH_HEADERS"),
        ("connect_transport.py", "_FORBIDDEN_AUTH_HEADERS"),
        ("torii_client_iso20022.py", "_RETIRED_ISO_AUTH_HEADERS"),
    ],
)
def test_lists_reserving_the_account_header_reserve_the_key_header(filename: str, name: str) -> None:
    reserved = _frozenset_literal(filename, name)
    assert "x-iroha-account" in reserved
    assert "x-iroha-public-key" in reserved


def test_a_reputation_witness_request_refuses_a_key_header() -> None:
    function = next(
        node
        for node in _tree("client.py").body
        if isinstance(node, ast.FunctionDef) and node.name == "_sorafs_reputation_request_auth"
    )
    proof_fields = [
        ast.literal_eval(node.iter)
        for node in ast.walk(function)
        if isinstance(node, ast.comprehension) and isinstance(node.iter, ast.Tuple)
    ]
    assert proof_fields == [
        ("x-iroha-signature", "x-iroha-timestamp-ms", "x-iroha-nonce", "x-iroha-public-key")
    ]


def test_canonical_calls_take_the_key_from_the_signers_auth_object() -> None:
    calls = _calls(_tree("client.py"), "build_canonical_request_headers")
    assert len(calls) == 3
    for call in calls:
        owner, attribute = _keyword_attribute(call, "signer")
        assert attribute == "signer"
        assert _keyword_attribute(call, "public_key") == (owner, "public_key")


def test_the_fee_quote_names_the_key_pairs_public_key() -> None:
    calls = _calls(_tree("tx.py"), "ToriiCanonicalRequestAuth")
    assert len(calls) == 1
    owner, attribute = _keyword_attribute(calls[0], "signer")
    assert attribute == "sign"
    assert _keyword_attribute(calls[0], "public_key") == (owner, "public_key")


def test_iso_operator_requests_refuse_a_caller_supplied_key(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    name = "_iroha_python_iso20022_public_key_test"
    spec = importlib.util.spec_from_file_location(name, SOURCE / "torii_client_iso20022.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    # Its dataclasses resolve their module through sys.modules.
    monkeypatch.setitem(sys.modules, name, module)
    spec.loader.exec_module(module)
    client = SimpleNamespace(_default_headers={}, _session=SimpleNamespace(headers={}, auth=None))
    for header in ("X-Iroha-Account", "X-Iroha-Public-Key"):
        with pytest.raises(ValueError, match=f"header {header} is not accepted"):
            module._reject_retired_auth(client, "iso request", {header: "value"})
