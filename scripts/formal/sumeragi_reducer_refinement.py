#!/usr/bin/env python3
"""Rebuild the production reducer MIR and compare its generated Lean programs.

Run from the checkout with the pinned Rust toolchain and Cargo. The programs
come from one compilation of the iroha_sumeragi library using its default
features. Use --refresh after reviewing a changed program and its theorems.
"""

import argparse
from pathlib import Path

import sumeragi_applied_mir as applied
import sumeragi_body_mir as body
import sumeragi_commit_height_ir as commit_height
import sumeragi_dispatch_mir as dispatch
import sumeragi_flush_mir as flush
import sumeragi_install_mir as install
import sumeragi_plan_mir as plan
import sumeragi_plan_validation_mir as plan_validation
import sumeragi_resume_mir as resume
import sumeragi_signer_keys_mir as keys
import sumeragi_wanted_mir as wanted
import sumeragi_window_mir as window
from sumeragi_reducer_mir import compile_mir


def programs(mir: str) -> dict[Path, str]:
    modules = (dispatch, commit_height, keys, install, flush, wanted, body, plan, plan_validation, applied, window, resume)
    return {module.OUTPUT: module.generate(mir) for module in modules}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--refresh", action="store_true")
    args = parser.parse_args()
    current = programs(compile_mir())
    if args.refresh:
        for path, source in current.items():
            path.write_text(source, encoding="utf-8")
        return
    stale = [path.name for path, source in current.items()
             if not path.is_file() or path.read_text(encoding="utf-8") != source]
    if stale:
        raise SystemExit("Compiled reducer programs differ: " + ", ".join(stale))
    print(f"Production reducer MIR matches {len(current)} Lean programs.")


if __name__ == "__main__":
    main()
