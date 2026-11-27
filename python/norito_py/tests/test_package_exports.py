# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""The codec can start independently of the optional protocol adapters."""

import os
from pathlib import Path
import subprocess
import sys
import textwrap
import unittest

import norito


class PackageExportsTests(unittest.TestCase):
    def test_core_import_and_introspection_leave_protocol_modules_unloaded(self):
        # Start with an empty module cache using the same distribution as this test.
        script = textwrap.dedent("""
            import sys
            import norito
            from norito import SchemaDescriptor, decode, encode, u64

            schema = SchemaDescriptor.type_name("norito::tests::integer")
            assert decode(encode(42, schema, u64()), u64(), schema=schema) == 42
            names = {"aos", "columnar", "heuristics", "streaming", "telemetry_analysis"}
            assert set(norito.__all__) | names <= set(dir(norito))
            assert all(f"norito.{name}" not in sys.modules for name in names)
            assert not hasattr(norito, "missing_protocol_adapter")
            from norito import FeedbackHintFrame
            assert FeedbackHintFrame is norito.streaming.FeedbackHintFrame
            assert "norito.columnar" not in sys.modules
            assert "norito.telemetry_analysis" not in sys.modules
        """)
        env = dict(os.environ, PYTHONPATH=str(Path(norito.__file__).resolve().parents[1]))
        subprocess.run([sys.executable, "-B", "-c", script], env=env, check=True)

    def test_star_import_and_submodules_retain_their_owner_objects(self):
        from importlib import import_module

        namespace = {}
        exec("from norito import *", {}, namespace)
        self.assertEqual(list(namespace), norito.__all__)
        for name in ("aos", "columnar", "heuristics", "streaming", "telemetry_analysis"):
            self.assertIs(getattr(norito, name), import_module(f"norito.{name}"))
        for name, module in (
            ("EnumCode", norito.columnar),
            ("FeedbackHintFrame", norito.streaming),
            ("TelemetryAnalyzer", norito.telemetry_analysis),
        ):
            self.assertIs(namespace[name], getattr(module, name))
            self.assertIs(getattr(norito, name), namespace[name])
