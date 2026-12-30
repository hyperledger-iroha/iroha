#!/usr/bin/env python3
"""Match the source-level signing proofs to the four production methods.

Run from this checkout with Python 3.11+, Lake, and the pinned Rust toolchain.
Lean prints the typed rules. rustc matches their tokens inside the complete
method bodies, including cfg switches, local bindings and ordering before the
vote. Compilation uses only a temporary metadata file and needs no Cargo target.
"""

import argparse
import json
from pathlib import Path
import re
import subprocess

from sumeragi_rust_source import _declaration, _scope, _source_code, match_rust_tokens, read_body

ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"
CORE = "crates/iroha_sumeragi/src"
METHODS = {
    "resume": ("safety.rs", "SafetyRecord", "pub fn resume_view("),
    "timeout": ("safety.rs", "SafetyRecord", "pub fn timeout_view("),
    "prepare": ("machine/proposal.rs", "Core", "pub(super) fn try_prepare("),
    "commit": ("machine/votes.rs", "Core", "pub(super) fn try_commit("),
}

# Keep the surrounding method tokens explicit. An earlier call, a conditional
# around a guard, or a different binding at the cast changes the correspondence.
# Only the named holes below are interpreted by the associated Lean proofs.
_PREPARE = """
pub(super) fn try_prepare(&mut self) {
    let Some(me) = self.signer() else { return; };
    let view = self.view;
    @fence@
    if self.safety.is_none() || (self.mine.prepare.is_some() && !cfg!(sumeragi_mutation = "MS2")) {
        return;
    }
    let Some(bh) = self.proposal.as_ref()
        .filter(|held| held.p.view == view || cfg!(sumeragi_mutation = "MS3"))
        .map(|held| held.bh) else { return; };
    if !self.blocks.contains_key(&bh) { return; }
    let Some(ExecState::Valid { admission }) = self.exec.get(&bh).cloned() else { return; };
    let result = admission.result();
    @reservation@
    if self.certified_results(bh).iter().any(|e| *e != result) { return; }
    if self.t_ready.is_none() { self.t_ready = Some(self.now); }
    if !self.rnd.in_set_a(me.index) && (self.stage < 1 || cfg!(sumeragi_mutation = "ML3")) { return; }
    @store@
    #[cfg(not(sumeragi_mutation = "MS23"))]
    self.persist();
    self.cast_vote(me, VoteKind::Prepare, (bh, result));
    #[cfg(sumeragi_mutation = "MS23")]
    self.persist();
}
"""

_COMMIT = """
pub(super) fn try_commit(&mut self) {
    let Some(me) = self.signer() else { return; };
    let view = self.view;
    @fence@
    if self.mine.commit.is_some() || self.safety.is_none() { return; }
    @select@
    if !self.rnd.in_set_a(me.index) && (self.stage < 1 || cfg!(sumeragi_mutation = "ML3")) { return; }
    self.persist();
    @cast@
}
"""


# Only conventional file modules and these simple inherent impls are supported.
_MODULES = {
    "lib.rs": ("mod machine;", "pub mod safety;", "pub mod message;", "pub mod types;"),
    "machine/mod.rs": ("mod proposal;", "mod votes;"),
}

# Rust's structural equality compares the only field of Hash32. Keep the derive
# and layout together: a manual PartialEq implementation need not compare all bytes.
_HASH = """
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Encode, Decode, IntoSchema,)]
#[norito(decode_fields)]
pub struct Hash32(pub [u8; 32]);
"""

_SIGNED_TYPES = {
    "safety.rs": """
        #[derive(Clone, Copy, PartialEq, Eq, Debug, norito::Encode, norito::Decode)]
        pub struct RecordedVote""",
    "message.rs": """
        #[derive(Clone, PartialEq, Eq, Debug, Encode, Decode, NoritoSchema, IntoSchema)]
        #[norito_schema(name = "iroha_sumeragi::Qc")]
        #[norito(decode_fields, decode_from_slice)]
        pub struct Qc""",
}


def check_digest_types(code: dict[str, str]) -> None:
    """Bind byte equality and the three signed fields to their production declarations."""
    _declaration(code["types.rs"], _HASH, None, "types.rs")
    for path, header in _SIGNED_TYPES.items():
        text = code[path]
        opening = _declaration(text, _source_code(header) + "{", None, path).end() - 1
        for field, ty in (("view", "u64"), ("block_hash", "Hash32"), ("result", "Hash32")):
            # A direct, attribute-free field in this struct. Nested metadata
            # and other structs in the same file cannot supply the declaration.
            pattern = rf"(?:\{{|,)\s*(pub\s+{field}\s*:\s*{ty})\s*(?=[,}}])"
            groups = (_scope(text, match.start(1))[0] for match in re.finditer(pattern, text))
            if sum(len(stack) == 1 and stack[0][2] == opening for stack in groups) != 1:
                raise ValueError(f"{path}: expected an unconditional {field}: {ty} in the signing value")


def sources() -> dict[str, str]:
    crate = ROOT / CORE
    texts = {path: (crate / path).read_text(encoding="utf-8")
             for path in {*_MODULES, *_SIGNED_TYPES, "types.rs", *(path for path, _, _ in METHODS.values())}}
    code = {path: _source_code(text) for path, text in texts.items()}
    for path, declarations in _MODULES.items():
        for declaration in declarations:
            _declaration(code[path], declaration, None, path)
    check_digest_types(code)

    methods = {}
    for name, (path, owner, declaration) in METHODS.items():
        methods[name] = read_body(texts[path], code[path], declaration, owner, path)
    return methods


def lean_fragments() -> dict[str, str]:
    subprocess.run(
        ["lake", "build", "Sumeragi.PrepareReservation", "Sumeragi.CommitSelection"],
        cwd=LEAN, check=True,
    )
    result = subprocess.run(
        ["lake", "env", "lean", "--run", "tools/SumeragiSigning.lean"],
        cwd=LEAN, text=True, capture_output=True,
    )
    if result.returncode:
        raise ValueError(f"Lean signing rule export failed\n{result.stdout}{result.stderr}")
    return json.loads(result.stdout)


def check_methods(methods: dict[str, str], fragments: dict[str, str]) -> None:
    if methods.keys() != METHODS.keys() or fragments.keys() != {
        "resume", "timeout", "fence", "reservation", "store", "select", "cast",
    }:
        raise ValueError("Incomplete set of Rust methods or Lean signing rules")
    prepare = _PREPARE.replace("@fence@", fragments["fence"])
    prepare = prepare.replace("@reservation@", fragments["reservation"]).replace("@store@", fragments["store"])
    commit = _COMMIT.replace("@fence@", fragments["fence"])
    commit = commit.replace("@select@", fragments["select"]).replace("@cast@", fragments["cast"])
    expected = {
        "resume": fragments["resume"], "timeout": fragments["timeout"],
        "prepare": prepare, "commit": commit,
    }
    match_rust_tokens(methods, expected, ROOT)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="check the production methods (default)")
    parser.parse_args()
    try:
        check_methods(sources(), lean_fragments())
    except (OSError, ValueError, subprocess.CalledProcessError) as err:
        parser.exit(1, f"{err}\n")
    print("The Rust restart, Prepare and Commit methods match the Lean signing rules.")


if __name__ == "__main__":
    main()
