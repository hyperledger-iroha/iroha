"""Expose helpers in both modes and keep installed Torii imports inside the private venv."""

from __future__ import annotations

import os
import sys
import sysconfig
from importlib.machinery import PathFinder, SourceFileLoader
from pathlib import Path

_TESTS_ROOT = str(Path(__file__).resolve().parent)
_PACKAGE_ROOT = str(Path(__file__).resolve().parents[2])
_MODE = os.environ.get("IROHA_PYTHON_TEST_INSTALLED_PACKAGE")
if _MODE not in {None, "1"}:
    raise RuntimeError("IROHA_PYTHON_TEST_INSTALLED_PACKAGE must be unset or 1")

if _MODE is None and _PACKAGE_ROOT not in sys.path:
    sys.path.insert(0, _PACKAGE_ROOT)
if _TESTS_ROOT not in sys.path:
    sys.path.insert(0, _TESTS_ROOT)

if _MODE == "1":
    # The SDK conftest may already have loaded this wheel. Standalone Torii
    # runs must select the same private owner before executing its initializer.
    _name = "iroha_torii_client"
    _spec = PathFinder.find_spec(_name)
    _venv = Path(sys.prefix).resolve(strict=True)
    _allowed = {
        root / _name / "__init__.py"
        for kind in ("purelib", "platlib")
        if (root := Path(sysconfig.get_path(kind)).resolve(strict=True)).is_relative_to(_venv)
    }
    if (
        sys.prefix == sys.base_prefix
        or _spec is None
        or type(_spec.loader) is not SourceFileLoader
        or not isinstance(_spec.origin, str)
        or Path(_spec.origin) not in _allowed
        or Path(_spec.origin).resolve(strict=True) != Path(_spec.origin)
        or (_name in sys.modules and getattr(sys.modules[_name], "__file__", None) != _spec.origin)
    ):
        raise RuntimeError("installed Torii tests require the private iroha_torii_client wheel")
