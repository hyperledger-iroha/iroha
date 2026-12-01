#!/usr/bin/env python3
"""Report the frozen benchmark crates' Rust 1.99.1 compatibility warnings."""

import os
from pathlib import Path
import subprocess
import sys

WARNINGS = {
    ("iroha_telemetry_derive", "proc-macro"): "-Wsemicolon-in-expressions-from-non-local-macros",
    ("iroha_version_derive", "proc-macro"): "-Wsemicolon-in-expressions-from-non-local-macros",
    ("iroha_core", "lib"): "-Wsemicolon-in-expressions-from-non-local-macros",
    ("iroha_data_model", "lib"): "-Wambiguous-import-visibilities",
}


def compiler_args(rustc: str, args: list[str]) -> list[str]:
    """Restore one warning only for its original baseline crate and compiler."""
    options = list(zip(args, args[1:]))
    for (name, crate_type), warning in WARNINGS.items():
        if ("--crate-name", name) in options and ("--crate-type", crate_type) in options:
            break
    else:
        return args

    root = Path(os.environ["KOTODAMA_BASELINE_ROOT"]).resolve(strict=True)
    relative = Path("crates", name)
    package = root / relative
    if Path(os.environ["CARGO_MANIFEST_DIR"]).resolve() != package:
        return args
    sources = [Path(arg).resolve() for arg in args if arg.endswith(".rs")]
    if sources != [package / "src/lib.rs"]:
        return args

    from check_kotodama_perf import BASELINE_SHA, _git_head, _require_git_paths_clean

    if _git_head(root) != BASELINE_SHA:
        raise SystemExit(f"Kotodama baseline {name} revision mismatch")
    _require_git_paths_clean(root, (relative,))
    version = subprocess.check_output([rustc, "--version"], text=True).split()
    if version[:2] != ["rustc", "1.99.1"]:
        raise SystemExit(f"Kotodama baseline {name} compiler mismatch")
    return [*args, warning]


if __name__ == "__main__":
    compiler, *arguments = sys.argv[1:]
    os.execvp(compiler, [compiler, *compiler_args(compiler, arguments)])
