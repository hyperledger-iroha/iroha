#!/usr/bin/env python3
"""Keep a historical proc macro's Rust 1.99.1 compatibility diagnostic visible."""

import os
from pathlib import Path
import subprocess
import sys

WARNING = "-Wsemicolon-in-expressions-from-non-local-macros"
PACKAGE = Path("crates/iroha_version_derive")


def compiler_args(rustc: str, args: list[str]) -> list[str]:
    """Restore this warning only for the original baseline proc-macro source."""
    options = list(zip(args, args[1:]))
    if ("--crate-name", PACKAGE.name) not in options or (
        "--crate-type", "proc-macro"
    ) not in options:
        return args

    root = Path(os.environ["KOTODAMA_BASELINE_ROOT"]).resolve(strict=True)
    package = root / PACKAGE
    if Path(os.environ["CARGO_MANIFEST_DIR"]).resolve() != package:
        return args
    sources = [Path(arg).resolve() for arg in args if arg.endswith(".rs")]
    if sources != [package / "src/lib.rs"]:
        return args

    from check_kotodama_perf import BASELINE_SHA, _git_head, _require_git_paths_clean

    if _git_head(root) != BASELINE_SHA:
        raise SystemExit("Kotodama baseline proc-macro revision mismatch")
    _require_git_paths_clean(root, (PACKAGE / "Cargo.toml", PACKAGE / "src/lib.rs"))
    version = subprocess.check_output([rustc, "--version"], text=True).split()
    if version[:2] != ["rustc", "1.99.1"]:
        raise SystemExit("Kotodama baseline proc-macro compiler mismatch")
    return [*args, WARNING]


if __name__ == "__main__":
    compiler, *arguments = sys.argv[1:]
    os.execvp(compiler, [compiler, *compiler_args(compiler, arguments)])
