from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path


def test_validation_fee_exports_match_current_governance_types() -> None:
    from iroha_torii_client import governance_proposals

    import iroha_python
    from iroha_python import client

    for module in (iroha_python, client):
        for name in (
            "GovernanceValidationFeeChargingMode",
            "GovernanceValidationFeePayoutBinding",
            "GovernanceValidationFeeRewardCustody",
            "GovernanceValidationFeePolicy",
            "GovernanceProposalValidationFeePayoutLifecycle",
            "GovernanceProposalValidationFeePolicy",
        ):
            assert name in module.__all__
            assert getattr(module, name) is getattr(governance_proposals, name)

        retired = "GovernanceValidationFeePayoutRecipient"
        assert retired not in module.__all__
        assert not hasattr(module, retired)


def test_privacy_wallet_worker_contract_is_a_base_export() -> None:
    import iroha_python
    from iroha_python import privacy_wallet_worker

    for name in privacy_wallet_worker.__all__:
        assert name in iroha_python.__all__
        assert getattr(iroha_python, name) is getattr(privacy_wallet_worker, name)

    for retired in (
        "PrivacyBootleLanternPresentationActionBuildResultV1",
        "PrivacyJindoActionBuildResultV1",
        "PrivacyVeRangeActionBuildResultV1",
        "PrivacyVegaActionPreparationV1",
        "PrivacyVegaActionBuildResultV1",
        "PrivacyZkAceTransferActionBuildResultV1",
        "PrivacyZkAmsBatchAdmissionActionBuildResultV1",
        "PrivacyZkAmsProvisionAccountActionBuildResultV1",
    ):
        assert retired not in iroha_python.__all__
        assert not hasattr(iroha_python, retired)


def test_retired_offline_payment_surfaces_are_not_base_exports() -> None:
    import iroha_python
    from iroha_python import client

    for module in (iroha_python, client):
        for retired in ("Kagemusha", "KagemushaReadinessV1", "Kagemusha" + "V1"):
            assert retired not in module.__all__
            assert not hasattr(module, retired)
    for retired in (
        "OfflineActiveTransferVerifier",
        "OfflineActiveTopUpShieldVerifier",
        "OfflineActiveUnshieldVerifier",
        "OfflineActiveRecursiveStepEqVerifier",
        "OfflineActiveRecursiveStepEpVerifier",
        "OfflineReadiness",
        "OfflineReadinessBlocker",
    ):
        assert retired not in iroha_python.__all__
        assert not hasattr(iroha_python, retired)


def test_package_import_fails_directly_when_native_crypto_is_unavailable() -> None:
    root = Path(__file__).resolve().parents[3]
    script = """
import os
import sys
import types

if os.environ.get("IROHA_PYTHON_TEST_INSTALLED_PACKAGE") == "1":
    if not sys.flags.isolated or "PYTHONPATH" in os.environ:
        raise AssertionError("installed import must stay isolated from checkout sources")

stub = types.ModuleType("iroha_python.crypto")

def fail_crypto_import(name):
    raise RuntimeError("forced crypto import failure")

stub.__getattr__ = fail_crypto_import
sys.modules["iroha_python.crypto"] = stub

try:
    import iroha_python
except RuntimeError as exc:
    if sys.flags.optimize != 0:
        raise AssertionError("native-import subprocess unexpectedly enabled optimization")
    if str(exc) != "forced crypto import failure":
        raise AssertionError("package import wrapped or replaced the native crypto error")
    if exc.__cause__ is not None:
        raise AssertionError("package import added a compatibility error wrapper")
else:
    raise AssertionError("package import unexpectedly accepted missing native crypto")
"""
    env = os.environ.copy()
    command = [sys.executable, "-B"]
    if env.get("IROHA_PYTHON_TEST_INSTALLED_PACKAGE") != "1":
        env["PYTHONPATH"] = os.pathsep.join(
            [
                str(root / "python" / "iroha_python" / "src"),
                str(root / "python" / "iroha_native" / "src"),
                str(root / "python" / "norito_py" / "src"),
                str(root / "python"),
                env.get("PYTHONPATH", ""),
            ]
        )
    else:
        env.pop("PYTHONPATH", None)
        command.append("-I")
    env.pop("PYTHONOPTIMIZE", None)

    subprocess.run(
        [*command, "-c", script],
        check=True,
        cwd=root,
        env=env,
    )
