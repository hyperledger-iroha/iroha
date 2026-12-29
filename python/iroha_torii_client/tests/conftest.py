"""Expose helpers in both modes and keep installed Torii imports inside the private venv."""

from __future__ import annotations

import os
import sys
from pathlib import Path

_TESTS_ROOT = Path(__file__).resolve().parent
if str(_TESTS_ROOT) not in sys.path:
    sys.path.insert(0, str(_TESTS_ROOT))

import client_test_support as _support  # noqa: E402

if Path(_support.__file__) != _TESTS_ROOT / "client_test_support.py":
    raise RuntimeError("Torii tests require their own test helpers")

# Standalone mock tests use the same owner check without loading conftest.
_package_root = str(_support.torii_package_root().parent)
if "IROHA_PYTHON_TEST_INSTALLED_PACKAGE" not in os.environ and _package_root not in sys.path:
    sys.path.insert(0, _package_root)
