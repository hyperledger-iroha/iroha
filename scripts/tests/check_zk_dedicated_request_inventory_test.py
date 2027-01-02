"""Mutation controls for the single X509 original-attachment request handler."""
from __future__ import annotations

import copy
import importlib.util
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("dedicated_request_inventory", ROOT / "scripts/check_zk_operation_inventory.py")
assert SPEC is not None and SPEC.loader is not None
CHECKER = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = CHECKER
SPEC.loader.exec_module(CHECKER)
INVENTORY = CHECKER.load()
SOURCE = CHECKER.Tree()
OWNER = "crates/iroha_core/src/smartcontracts/isi/privacy/x509_submission.rs"
GENERIC = "crates/iroha_core/src/smartcontracts/isi/privacy.rs"
BINDING = "binding.require_original_execution(request, proof, authority, state_transaction)?;"
ADMISSION = "    resolve_admitted_privacy_protocol_v1(\n"
LIMITATION = "PrivacyRoleLimitationV1::ZkX509JointSecurityReductionIncomplete"
REFUSAL = "must end in its typed refusal and accept nothing"


def check(overrides=None, inventory=None):
    inventory = copy.deepcopy(INVENTORY if inventory is None else inventory)
    tree = CHECKER.Tree(SOURCE.root, {**SOURCE.overrides, **(overrides or {})})
    checker = CHECKER.Checker(inventory, tree)
    checker.check_dedicated_requests(inventory["exact12"]["single_route"], inventory["exact12"]["roles"]["list"])
    return checker.errors


def test_current_dedicated_request_has_one_checked_refusing_handler():
    assert check() == []


@pytest.mark.parametrize("path,needle,replacement,reason", (
    (GENERIC, "if envelope.protocol_id == PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1 {", "if false {", "generic preparation must reject"),
    (OWNER, BINDING, "let _ = " + BINDING.replace("?;", ";"), "must reject a foreign original binding"),
    (OWNER, ADMISSION, "    unchecked_protocol_v1(\n", "selected implementation and policy admission must reject"),
    (OWNER, BINDING, BINDING + "\n    if proof.is_empty() {\n        return Ok(());\n    }", REFUSAL),
    (OWNER, "    Err(\n        state_transaction.attempt_error", "    let _: Result<(), Error> = Err(\n        state_transaction.attempt_error", REFUSAL),
    (OWNER, LIMITATION, "PrivacyRoleLimitationV1::VegaFigure9RelationIncomplete", REFUSAL),
))
def test_each_handler_boundary_is_required(path, needle, replacement, reason):
    source = SOURCE.read(path)
    assert source is not None and needle in source
    changed = source.replace(needle, replacement)
    if replacement.startswith("    let _: Result"):
        changed = changed.replace("        )),\n    )\n}", "        )),\n    );\n    Ok(())\n}")
    errors = check({path: changed})
    assert any(reason in error for error in errors), errors


def test_comment_and_unrelated_owner_cannot_satisfy_original_binding_guard():
    source = SOURCE.read(OWNER)
    assert source is not None and source.count(BINDING) == 1
    source = source.replace(BINDING, "// " + BINDING)
    source += "\nfn unrelated() { " + BINDING + " }\n"
    errors = check({OWNER: source})
    assert sum("must reject a foreign original binding" in error for error in errors) == 1


def test_duplicate_role_foreign_owner_or_native_verifier_is_rejected():
    inventory = copy.deepcopy(INVENTORY)
    requests = inventory["exact12"]["single_route"]["dedicated_requests"]
    requests.append(copy.deepcopy(requests[0]))
    assert any("must be unique" in error for error in check(inventory=inventory))
    inventory = copy.deepcopy(INVENTORY)
    inventory["exact12"]["single_route"]["dedicated_requests"][0]["path"] = GENERIC
    assert any("must name its actual owner" in error for error in check(inventory=inventory))
    inventory = copy.deepcopy(INVENTORY)
    row = next(row for row in inventory["exact12"]["roles"]["list"] if row["role"] == "ZkX509CertificatePresentation")
    row["native_verifiers"] = [{"name": "verify_v1", "engine_scope": "crates/"}]
    assert any("has no native verifier to dispatch" in error for error in check(inventory=inventory))


def test_the_request_handler_cannot_apply_a_verified_effect():
    source = SOURCE.read(OWNER)
    assert source is not None
    changed = source + "\nfn apply(effects: VerifiedPrivacyEffectsV1) { let _ = effects.into_ledger(); }\n"
    tree = CHECKER.Tree(SOURCE.root, {**SOURCE.overrides, OWNER: changed})
    checker = CHECKER.Checker(copy.deepcopy(INVENTORY), tree)
    checker.check_exact12_single_route()
    assert any(OWNER in error and "into_ledger" in error for error in checker.errors), checker.errors
