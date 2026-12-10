"""Expose local test helpers and this source tree's package with the importlib collection mode.

Many tests import ``iroha_torii_client`` directly; putting the package root on the
path here makes each of them load the same way whether it runs alone or in a suite.
"""

from __future__ import annotations

import sys
from pathlib import Path

_TESTS_ROOT = str(Path(__file__).resolve().parent)
_PACKAGE_ROOT = str(Path(__file__).resolve().parents[2])
for _root in (_PACKAGE_ROOT, _TESTS_ROOT):
    if _root not in sys.path:
        sys.path.insert(0, _root)
