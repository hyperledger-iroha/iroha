"""Expose Torii test helpers in both modes and the checkout only in source mode."""

from __future__ import annotations

import os
import sys
from pathlib import Path

_TESTS_ROOT = str(Path(__file__).resolve().parent)
_PACKAGE_ROOT = str(Path(__file__).resolve().parents[2])
if os.environ.get("IROHA_PYTHON_TEST_INSTALLED_PACKAGE") != "1" and _PACKAGE_ROOT not in sys.path:
    sys.path.insert(0, _PACKAGE_ROOT)
if _TESTS_ROOT not in sys.path:
    sys.path.insert(0, _TESTS_ROOT)
