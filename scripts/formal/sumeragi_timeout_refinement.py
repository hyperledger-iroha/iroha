#!/usr/bin/env python3
"""Match Sumeragi's timeout table, deadline calculation and Tick branch to Lean.

Reads the production file modules and uses the repository's Lean and Rust
toolchains. The source check assumes standard Rust integer and iterator semantics.
The 64-bit target agrees with the compilation check for Pacemaker::level.
"""

import argparse
import json
from pathlib import Path
import subprocess

from sumeragi_arithmetic_ir import TARGET
from sumeragi_rust_source import _declaration, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
CRATE = ROOT / "crates/iroha_sumeragi/src"
LEAN = ROOT / "formal/lean"

# Check module edges before selecting items. A same-named function on another
# type or reached through a conditional file path cannot supply the production body.
_BINDINGS = {
    "lib.rs": ("pub mod pacemaker;", "mod machine;", "pub mod types;"),
    "machine/mod.rs": ("mod timers;",),
    "types.rs": ("pub type Millis = u64;",),
    "pacemaker.rs": (
        "use crate::{api::{ConfigError,LocalParams},types::{ChainParams,HeightConfig,Millis,fault_threshold},};",
    ),
}

_FUNCTIONS = {
    "initialize": ("pacemaker.rs", "Pacemaker", "pub fn new(local:"),
    "update": ("pacemaker.rs", "Pacemaker", "pub fn set_t_max_eff("),
    "uncapped": ("pacemaker.rs", None, "fn uncapped_timeouts("),
    "levelCap": ("pacemaker.rs", None, "pub fn level_cap(t_base:"),
    "viewTimeout": ("pacemaker.rs", None, "pub fn view_timeout(t_base:"),
    "timeoutAt": ("pacemaker.rs", "Pacemaker", "pub fn timeout_at(&self,"),
    "instanceTimeout": ("pacemaker.rs", "Pacemaker", "pub fn view_timeout(&self,"),
    "allowance": ("pacemaker.rs", None, "pub fn propose_allowance("),
    "anchorFormula": ("pacemaker.rs", None, "pub fn anchor(t_enter:"),
    "deadline": ("pacemaker.rs", "Pacemaker", "pub fn view_deadline(&self,"),
    "anchor": ("machine/mod.rs", "Core", "fn anchor(&self)"),
    "eligible": ("machine/timers.rs", "Core", "pub(super) fn view_deadline("),
    "tick": ("machine/timers.rs", "Core", "pub(super) fn on_tick("),
}

# These two delegates bind the fields and arguments of the receiver to the free
# timeout function and the checked scalar implementation of Pacemaker::level.
_DELEGATES = {
    "timeoutAt": """pub fn timeout_at(&self, level: u32) -> Millis {
        view_timeout(self.t_base, self.t_max_eff, level)
    }""",
    "instanceTimeout": """pub fn view_timeout(&self, view: u64) -> Millis {
        self.timeout_at(self.level(view))
    }""",
}


def sources(crate: Path = CRATE) -> dict[str, str]:
    paths = set(_BINDINGS) | {path for path, _, _ in _FUNCTIONS.values()}
    texts = {path: (crate / path).read_text(encoding="utf-8") for path in paths}
    code = {path: _source_code(source) for path, source in texts.items()}
    for path, declarations in _BINDINGS.items():
        for declaration in declarations:
            _declaration(code[path], declaration, None, path)
    items = {
        name: read_body(texts[path], code[path], declaration, owner, path)
        for name, (path, owner, declaration) in _FUNCTIONS.items()
    }
    path = "pacemaker.rs"
    limit = _declaration(code[path], "pub const MAX_VIEW_TIMEOUT:", None, path)
    end = code[path].index(";", limit.end())
    items["maxTimeout"] = texts[path][limit.start():end + 1]
    return items


def lean_rules() -> dict[str, str]:
    subprocess.run(
        ["lake", "build", "Sumeragi.TimerConfiguration", "Sumeragi.ViewDeadline"], cwd=LEAN, check=True,
    )
    output = subprocess.check_output(
        ["lake", "env", "lean", "--run", "tools/SumeragiTimeout.lean"], cwd=LEAN, text=True,
    )
    fragments = json.loads(output)
    if fragments.keys() != (_FUNCTIONS.keys() - _DELEGATES.keys()) | {"maxTimeout"}:
        raise ValueError("Incomplete timeout table or deadline rule export")
    return fragments | _DELEGATES


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="check the production timeout rules (default)")
    parser.parse_args()
    try:
        # usize::try_from(level) preserves every u32 on the selected target.
        config = subprocess.check_output(["rustc", "--print", "cfg", "--target", TARGET], cwd=ROOT, text=True)
        if 'target_pointer_width="64"' not in config.splitlines():
            raise ValueError(f"Expected a 64-bit usize on {TARGET}")
        match_rust_tokens(sources(), lean_rules(), ROOT)
    except (OSError, ValueError, subprocess.CalledProcessError) as err:
        parser.exit(1, f"{err}\n")
    print("The Rust timeout table, deadline and Tick branch match the Lean rules.")


if __name__ == "__main__":
    main()
