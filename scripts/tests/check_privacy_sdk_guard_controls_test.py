#!/usr/bin/env python3
"""The privacy SDK guard refuses unknown modes and passes a control only for its own reason."""

from __future__ import annotations

import dataclasses
from pathlib import Path
import subprocess
import sys
import types
import unittest


ROOT = Path(__file__).resolve().parents[2]
GUARD = ROOT / "ci/check_privacy_sdk_guard.sh"
WORKFLOW = ROOT / ".github/workflows/pr_privacy_sdk_guard.yml"
COMMAND = "          ci/check_privacy_sdk_guard.sh "


def load_guard() -> types.ModuleType:
    """Load the checker embedded in the shell script without running a mode."""
    body = GUARD.read_text(encoding="utf-8")
    body = body.split("<<'PY'\n", 1)[1].split("\nPY\n", 1)[0]
    module = types.ModuleType("privacy_sdk_guard_controls")
    arguments = sys.argv
    sys.modules[module.__name__] = module
    try:
        sys.argv = [str(GUARD), str(ROOT), ""]
        source = body[: body.index("\nif mode:")]
        exec(compile(source, str(GUARD), "exec"), module.__dict__)
    finally:
        sys.argv = arguments
        del sys.modules[module.__name__]
    return module


class PrivacySdkGuardControlTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.guard = load_guard()
        cls.guard.check()

    def run_changed(self, name: str, **changes: object) -> str:
        """Run one control with changed fields and return why it failed."""
        controls = self.guard.NEGATIVE_CONTROLS
        original = controls[name]
        controls[name] = dataclasses.replace(original, **changes)
        try:
            with self.assertRaises(self.guard.GuardFailure) as raised:
                self.guard.run_negative_control(name)
        finally:
            controls[name] = original
        return str(raised.exception)

    def test_python_install_requires_both_dependencies_and_no_source_override(self) -> None:
        path = "ci/check_privacy_python_sdk.sh"
        gate = (ROOT / path).read_text(encoding="utf-8")
        for changed in (
            gate.replace('"${ROOT_DIR}/python/norito_py"', ""),
            gate.replace('"${ROOT_DIR}/python/iroha_torii_client"', ""),
            gate + '\nexport PYTHONPATH="${ROOT_DIR}/python"\n',
        ):
            with self.subTest():
                self.assertNotEqual(gate, changed)
                with self.assertRaisesRegex(
                    self.guard.GuardFailure, "must import the installed wheel"
                ):
                    self.guard.check({path: changed})

    def test_unknown_modes_are_refused_by_name(self) -> None:
        for mode in (
            "--negative-control-invented-coverage",
            "--negative-control-js-privacy-abi-drifts",
            "--negative-control-",
            "--skip",
        ):
            with self.subTest(mode=mode):
                self.assertNotIn(mode, self.guard.NEGATIVE_CONTROLS)
                result = subprocess.run(
                    ["bash", str(GUARD), mode],
                    env={
                        "PATH": "/usr/bin:/bin",
                        "PRIVACY_SDK_GUARD_PYTHON_BIN": sys.executable,
                        "PYTHONDONTWRITEBYTECODE": "1",
                    },
                    capture_output=True,
                    text=True,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(
                    result.stderr.strip(), f"unknown privacy SDK guard mode: {mode}"
                )
                self.assertEqual(result.stdout, "")

    def test_workflow_runs_every_dispatched_control(self) -> None:
        listed = [
            line.removeprefix(COMMAND)
            for line in WORKFLOW.read_text(encoding="utf-8").splitlines()
            if line.startswith(COMMAND + "--")
        ]
        self.assertEqual(listed, list(self.guard.NEGATIVE_CONTROLS))
        self.assertEqual(len(listed), self.guard.NEGATIVE_CONTROL_COUNT)

    def test_every_control_is_rejected_for_its_own_reason(self) -> None:
        for name, control in self.guard.NEGATIVE_CONTROLS.items():
            with self.subTest(control=name):
                self.assertTrue(control.errors)
                self.guard.run_negative_control(name)

    def test_control_fails_when_the_guard_rejects_it_for_another_reason(self) -> None:
        name = "--negative-control-js-privacy-abi-drift"
        other = self.guard.NEGATIVE_CONTROLS["--negative-control-js-protocol-id-drift"]
        self.assertIn(
            "rejected for another reason",
            self.run_changed(name, path=other.path, mutate=other.mutate),
        )
        self.assertIn(
            "rejected for another reason",
            self.run_changed(name, errors=()),
        )

    def test_control_fails_when_its_mutation_is_absent_or_undetected(self) -> None:
        name = "--negative-control-js-privacy-abi-drift"
        self.assertIn(
            "changed nothing", self.run_changed(name, mutate=lambda source: source)
        )
        self.assertIn(
            "was not detected",
            self.run_changed(name, mutate=lambda source: source + "\n// comment\n"),
        )


if __name__ == "__main__":
    unittest.main()
