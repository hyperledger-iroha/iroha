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
import sumeragi_enter_mir as enter
import sumeragi_formation_mir as formation
import sumeragi_flush_mir as flush
import sumeragi_install_mir as install
import sumeragi_plan_mir as plan
import sumeragi_plan_validation_mir as plan_validation
import sumeragi_pool_mir as pool
import sumeragi_resume_mir as resume
import sumeragi_signer_keys_mir as keys
import sumeragi_signing_mir as signing
import sumeragi_signing_trace_mir as signing_trace
import sumeragi_validate_height_mir as validate_height
import sumeragi_wanted_mir as wanted
import sumeragi_window_mir as window
import sumeragi_cert_cache_mir as cert_cache
import sumeragi_justify_mir as justify
import sumeragi_learn_mir as learn
import sumeragi_restore_mir as restore
import sumeragi_intake_mir as intake
import sumeragi_own_proposal_mir as own_proposal
import sumeragi_view_invariant_mir as view_invariant
import sumeragi_resend_mir as resend
import sumeragi_verifier_mir as verifier
import sumeragi_form_tc_mir as form_tc
import sumeragi_build_state_mir as build_state
import sumeragi_restore_view_mir as restore_view
import sumeragi_cache_writers_mir as cache_writers
import sumeragi_timeout_pool_mir as timeout_pool
import sumeragi_sign_sites_mir as sign_sites
import sumeragi_record_check_mir as record_check
import sumeragi_vote_pool_writers_mir as vote_pool_writers
import sumeragi_tmo_encoder_mir as tmo_encoder
import sumeragi_on_vote_mir as on_vote
import sumeragi_timeout_link_mir as timeout_link
import sumeragi_verified_tc_mir as verified_tc
from sumeragi_reducer_mir import compile_mir


def programs(mir: str) -> dict[Path, str]:
    modules = (dispatch, commit_height, keys, install, flush, wanted, body, plan, plan_validation,
               applied, window, resume, enter, validate_height, pool, signing, signing_trace,
               formation, cert_cache, learn, justify, restore, intake, own_proposal,
               view_invariant, resend, verifier, verifier.tc, form_tc, build_state,
               restore_view, cache_writers, timeout_pool, sign_sites, record_check,
               vote_pool_writers, tmo_encoder, on_vote, timeout_link, verified_tc)
    # The profile gate pins every whole-crate scan's caller. A comprehension
    # adds a separate <dictcomp> frame on Python 3.11 and is inlined on 3.12+.
    outputs = {}
    for module in modules:
        outputs[module.OUTPUT] = module.generate(mir)
    return outputs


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
