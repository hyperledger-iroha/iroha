#!/usr/bin/env python3
"""Rebuild the Rust correspondence evidence used by ParliamentUpgrade.RustRefinement."""

import argparse
from pathlib import Path
import subprocess
import sys

from parliament_receipt_refinement import _TEST_LINT
from sumeragi_rust_source import _declaration, _source_code

ROOT = Path(__file__).resolve().parents[2]
CORE = "crates/iroha_core/src/"
MODEL = "crates/iroha_data_model/src/"
CORE_LINT = "#[cfg_attr(test, deny(clippy::large_stack_arrays))] "
MODULES = {
    CORE + "lib.rs": [CORE_LINT + "pub mod " + m + ";" for m in
                      ("governance", "runtime", "state", "execution_attempt", "sumeragi")],
    CORE + "sumeragi/mod.rs": ["pub mod schedule;"],
    CORE + "governance/mod.rs": ["pub mod parliament_anonymous;"],
    CORE + "governance/parliament_anonymous.rs": ["pub(crate) mod world_pass;", "mod restore;"],
    CORE + "governance/parliament_anonymous/world_pass.rs": ["mod runtime_upgrade;"],
    CORE + "runtime.rs": ["pub(crate) mod change_set;", "pub mod attestation;", "pub(crate) mod obligations;",
                           "pub(crate) mod child_admin;", "pub mod taira_parliament_bootstrap;"],
    CORE + "runtime/obligations.rs": ["pub(crate) mod registry;"],
    CORE + "runtime/change_set.rs": ["pub(crate) mod anonymous;"],
    MODEL + "lib.rs": ["pub mod governance;", "pub mod runtime;", "pub mod parameter;", "pub mod sumeragi_finality;"],
    MODEL + "sumeragi_finality.rs": ["mod epoch_graph;"],
    MODEL + "runtime/mod.rs": ["pub mod lifecycle;", "pub mod child_admin;", "pub mod taira_parliament_bootstrap;"],
    MODEL + "runtime/lifecycle.rs": ["mod checked;"],
    MODEL + "governance/mod.rs": ["pub mod anonymous_ballot;"],
    MODEL + "governance/anonymous_ballot.rs": [
        f"mod {m};" for m in ("outcome", "closure", "certificate", "governance_certificate", "runtime_enactment", "purpose")
    ],
    MODEL + "governance/anonymous_ballot/governance_certificate.rs": ["mod checked;"],
}
CHECKERS = (
    "parliament_ballot_ir", "parliament_certificate_refinement", "parliament_binding_refinement",
    "parliament_receipt_refinement", "parliament_g3_refinement", "parliament_activation_rust",
    "parliament_obligation_refinement", "parliament_corpus_refinement", "parliament_corpus_closure_refinement",
    "parliament_bootstrap_refinement", "parliament_child_admin_refinement",
    "parliament_seal_refinement", "parliament_certificate_header_refinement",
    "parliament_restore_refinement", "parliament_schedule_refinement", "parliament_snapshot_height_refinement",
    "parliament_snapshot_cuts_refinement", "parliament_worklist_refinement", "parliament_block_start_refinement",
)


def check_modules(root=ROOT):
    """Reject a different path, cfg-selected owner, or same-named nested module."""
    for path, declarations in MODULES.items():
        code = _source_code((root / path).read_text())
        if path == MODEL + "lib.rs":
            code = _TEST_LINT.sub(lambda match: " " * len(match[0]), code)
        for declaration in declarations:
            _declaration(code, declaration, None, path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="verify current checkout (default)")
    parser.parse_args()
    try:
        check_modules()
        for checker in CHECKERS:
            subprocess.run([sys.executable, "-B", str(Path(__file__).with_name(checker + ".py")), "--check"],
                           cwd=ROOT, check=True)
    except (ValueError, OSError, subprocess.CalledProcessError) as err:
        parser.exit(1, f"{err}\n")


if __name__ == "__main__":
    main()
