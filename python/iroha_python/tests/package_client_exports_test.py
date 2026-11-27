"""Check the SDK facade in fresh interpreters, before any Torii client is imported."""

import os
import subprocess
import sys
from pathlib import Path


def _run_fresh(script: str) -> None:
    roots: list[Path] = []
    if os.environ.get("IROHA_PYTHON_TEST_INSTALLED_PACKAGE") != "1":
        python = Path(__file__).resolve().parents[2]
        roots = [
            python / "iroha_python/src", python / "iroha_native/src",
            python / "norito_py/src", python,
        ]
    subprocess.run(
        [sys.executable, "-I", "-B", "-c", "import sys\nsys.path[:0] = sys.argv[1:]\n" + script, *roots],
        check=True,
    )


def test_proof_import_keeps_client_discoverable_without_loading_it() -> None:
    _run_fresh("""
import iroha_python as sdk
from iroha_python.sorafs import SorafsAliasPolicy, alias_proof_fixture, evaluate_alias_proof

proof = alias_proof_fixture(generated_at_unix=1000, expires_at_unix=2000)
evaluation = evaluate_alias_proof(proof["proof_b64"], policy=SorafsAliasPolicy.defaults(), now_secs=1001)
assert evaluation.servable
assert {"ToriiClient", "NoritoRpcClient", "IsoSubmissionRecord", "client", "norito_rpc"} <= set(dir(sdk))
assert not hasattr(sdk, "GovernanceValidationFeePayoutRecipient")
assert not {"iroha_python.client", "iroha_python.norito_rpc"} & sys.modules.keys()
""")


def test_client_and_rpc_exports_resolve_to_their_declared_owners() -> None:
    _run_fresh("""
import ast
import importlib
from pathlib import Path
import iroha_python as sdk

tree = ast.parse(Path(sdk.__file__).read_bytes())
groups = [node for node in ast.walk(tree) if isinstance(node, ast.ImportFrom)
          and node.level == 1 and node.module in {"client", "norito_rpc"}]
assert {node.module for node in groups} == {"client", "norito_rpc"}
before = set(dir(sdk))
for node in groups:
    owner = importlib.import_module(f"iroha_python.{node.module}")
    assert getattr(sdk, node.module) is owner
    for alias in node.names:
        name = alias.asname or alias.name
        assert name in before
        assert getattr(sdk, name) is getattr(owner, alias.name)
        assert vars(sdk)[name] is getattr(owner, alias.name)

exported = {}
exec("from iroha_python import *", exported)
del exported["__builtins__"]
assert list(exported) == sdk.__all__
assert "IsoSubmissionRecord" not in exported
assert sdk.IsoSubmissionRecord is sdk.client.IsoSubmissionRecord
assert sdk.torii_client_iso20022 is sys.modules["iroha_python.torii_client_iso20022"]
assert all(exported[name] is getattr(sdk, name) for name in exported)

del sdk.ToriiClient
assert not hasattr(sdk, "ToriiClient") and "ToriiClient" not in dir(sdk)
sdk.NoritoRpcClient = object()
importlib.reload(sdk)
assert sdk.ToriiClient is sdk.client.ToriiClient
assert sdk.NoritoRpcClient is sdk.norito_rpc.NoritoRpcClient

del sdk.client
assert "client" not in dir(sdk)
assert not hasattr(sdk, "client")
""")


def test_concurrent_first_reads_share_the_original_binding() -> None:
    _run_fresh("""
from concurrent.futures import ThreadPoolExecutor
from threading import Event
import iroha_python as sdk

dispatched = Event()
resume = Event()
hook = sdk.__getattr__.__code__

def pause_after_dispatch(frame, event, arg):
    if event == "call" and frame.f_code is hook and frame.f_locals["name"] == "ToriiClient":
        dispatched.set()
        assert resume.wait(30)
    return None

def first_reader():
    sys.settrace(pause_after_dispatch)
    try:
        return sdk.ToriiClient
    finally:
        sys.settrace(None)

with ThreadPoolExecutor(max_workers=1) as pool:
    first = pool.submit(first_reader)
    try:
        assert dispatched.wait(30)
        second = sdk.ToriiClient
    finally:
        resume.set()
    assert first.result(timeout=30) is second is sdk.client.ToriiClient
""")


def test_native_alias_check_loads_typed_torii_exports_only_on_access() -> None:
    _run_fresh("""
import importlib
import iroha_python as sdk
from iroha_python.sorafs import SorafsAliasPolicy, alias_proof_fixture, evaluate_alias_proof

proof = alias_proof_fixture(generated_at_unix=1000, expires_at_unix=2000)
assert evaluate_alias_proof(proof["proof_b64"], policy=SorafsAliasPolicy.defaults(), now_secs=1001).servable
assert not any(m == "iroha_torii_client" or m.startswith("iroha_torii_client.") for m in sys.modules)
assert {"F", "AccountsCollection", "ToriiConflictError"} <= set(dir(sdk))
for name, owner in (("F", "list_query"), ("AccountsCollection", "collection"), ("ToriiConflictError", "errors")):
    actual = getattr(sdk, name)
    assert actual is getattr(importlib.import_module("iroha_torii_client." + owner), name)
    assert vars(sdk)[name] is actual
""")
