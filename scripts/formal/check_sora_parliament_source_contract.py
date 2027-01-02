#!/usr/bin/env python3
"""Check that the bounded Parliament model remains bound to implementation guards.

This deterministic structural check is intentionally narrower than parsing or
compiling Rust. It fails when a modeled guard disappears, when authenticated
registration or reducer-derived corpus boundaries regress, when a plaintext or
fallback transition enters the closed Parliament instruction enum, when global
timed-OVN reservation admission or restore loses fail-atomic capacity checks, when a
persisted attempt can exceed the authoritative framed-state bound, when a signed
draft can claim a consensus-owned certificate outcome, or when the
current specifications regress to the retired proposal-time JIT description. It
also pins the modeled no-pulse hidden-electorate capacity failure and atomic
Policy-to-Confirmation capacity handoff. The model and implementation must also
share one proposal-wide fresh-randomness redraw ceiling across successor
attempts, sortition/Confirmation generations, and timed-OVN ballot retries;
committed transport replay must remain state-idempotent.
Native signed-assessment admission and User payment recording remain fee-checked.
Opaque signed committee/staking authority is checked independently before
optional policy lookup. The queue and executor refuse `Executable::IvmProved`
until the complete native STARK relation exists. The retired replay path and
binding-only Torii producer must stay out of proof-carrying governance.
Governance availability is isolated from consensus. Native NPoS control is due
at B−1 and, only under PqV1, also at B−2. The Parliament slot index is read under
`crates/iroha_core/src/sumeragi` only by the HC224 mutation hook, a sortition slot
is the first consensus-native pulse height derived from fields frozen in the
attempt, and no missing-pulse classification, veto or substitute draw exists in
the reducer, planner, executor, State, restore or the model.
It also keeps the PR model run bound to archived copies of its exact inputs and
to stable, source-identified result metadata.

Requires Python 3.10+ and the repository sources; no third-party dependencies or
environment variables are needed. Paths resolve from this script and checks are
read-only.
"""

from __future__ import annotations

import argparse
import ast
import hashlib
import posixpath
import re
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]

# Former public/provider owners only; native Core evidence verification is retained.
RETIRED_TIMED_OVN_BALLOT_ROUTES = (
    "/v1/gov/parliament/ballots/{ballot_attempt_id}/casting-context",
    "/v1/gov/parliament/ballots/{ballot_attempt_id}/casting-proof",
    "/v1/gov/parliament/ballots/{ballot_attempt_id}/release-context",
    "/v1/gov/parliament/ballots/{ballot_attempt_id}/partial-release",
)


RETIRED_TIMED_OVN_TORII_IDENTIFIERS = (
    "parliament_tle_release",
    "parliament_tle_release_coordinator",
    "with_parliament_tle_release_coordinator",
    "handler_gov_parliament_timed_ovn_casting_context_read",
    "handler_gov_parliament_timed_ovn_casting_proof",
    "handler_gov_parliament_tle_release_context_read",
    "handler_gov_parliament_tle_partial_release",
    "TleReleaseCoordinatorV1",
)


RETIRED_TIMED_OVN_ROUTE_DESCRIPTORS = (
    "GOV_PARLIAMENT_TIMED_OVN_CASTING_CONTEXT_READ",
    "GOV_PARLIAMENT_TIMED_OVN_CASTING_PROOF",
    "GOV_PARLIAMENT_TLE_RELEASE_CONTEXT_READ",
    "GOV_PARLIAMENT_TLE_PARTIAL_RELEASE",
)


RETIRED_TLE_DAEMON_IDENTIFIERS = (
    "parliament_tle_partial_release_signer",
    "with_parliament_tle_partial_release_signer",
    "parliament_tle_release_coordinator",
    "with_parliament_tle_release_coordinator",
    "parliament_tle_release_tests",
    "TlePartialReleaseSignerV1",
    "TleReleaseCoordinatorV1",
    "CapabilityProbeSigner",
    "threshold_signer_startup_readiness_never_consults_parliament_tle_custody",
)


RETIRED_TLE_BROKER_SURFACES = (
    ("crates/irohad/src/runtime_provider_broker/protocol_primitives.rs", (
        "OPERATION_PARLIAMENT_TLE_PARTIAL_RELEASE_SIGN_V1",
        "OPERATION_PARLIAMENT_TLE_CAPABILITY_ATTEST_V1",
        "ParliamentTleCapabilityAttestRequestWireV1",
        "ParliamentTleCapabilityAttestResultWireV1",
    )),
    ("crates/irohad/src/runtime_provider_broker/protocol_operation_validation.rs", (
        "OPERATION_PARLIAMENT_TLE_PARTIAL_RELEASE_SIGN_V1",
        "OPERATION_PARLIAMENT_TLE_CAPABILITY_ATTEST_V1",
        "decode_parliament_tle_capability_attest_request",
        "verify_parliament_tle_capability_attest_result",
        "verify_parliament_tle_partial_release_result",
        "ParliamentTlePartialReleaseSigner",
    )),
    ("crates/irohad/src/runtime_provider_broker/validate_operation_payload.rs", (
        "OPERATION_PARLIAMENT_TLE_CAPABILITY_ATTEST_V1",
        "parliament_tle_partial_release_signer_slot",
    )),
    ("crates/irohad/src/runtime_provider_broker/platform_operation_dispatch.rs", (
        "OPERATION_PARLIAMENT_TLE_CAPABILITY_ATTEST_V1",
        "parliament_tle_partial_release_signer_slot",
        "parliament_tle_capability_attest",
    )),
    ("crates/irohad/src/runtime_provider_broker/protocol/platform/operation_dispatch/consensus.rs", (
        "parliament_tle_capability_attest",
        "attest_partial_release_capability",
        "parliament_tle_partial_release_signer",
    )),
    ("crates/irohad/src/runtime_provider_broker/api.rs", (
        "ParliamentTlePartialReleaseSignerBrokerBackendV1",
        "ParliamentTlePartialReleaseSignerBrokerBackendErrorV1",
    )),
    ("crates/irohad/src/runtime_provider_broker/platform_provider_clients_03.rs", (
        "attest_partial_release_capability",
        "sign_projected_partial_release",
        "OPERATION_PARLIAMENT_TLE_CAPABILITY_ATTEST_V1",
        "ParliamentTleCapabilityAttestResultWireV1",
    )),
    ("crates/irohad/src/external_software_signer/consensus_threshold.rs", (
        "attest_partial_release_capability",
        "TlePartialReleaseCapabilityErrorV1",
        "ParliamentTlePartialReleaseSignerBrokerBackendErrorV1",
    )),
    ("crates/irohad/src/runtime_provider_broker/server_tests_04.rs", (
        "parliament_tle_capability_attestation_round_trips_over_authenticated_broker",
        "parliament_tle_capability_typed_proxy_requalifies_before_and_after_lookup",
        "parliament_tle_partial_release_round_trips_over_authenticated_broker",
        "ParliamentTleCapabilityResultFault",
        "OPERATION_PARLIAMENT_TLE_CAPABILITY_ATTEST_V1",
    )),
    ("crates/irohad/src/main.rs", (
        "parliament_tle_release_coordinator",
        "with_parliament_tle_release_coordinator",
    )),
)


def read(relative: str) -> str:
    path = ROOT / relative
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as error:
        raise RuntimeError(f"cannot read {relative}: {error}") from error
    marker = re.search(r"^(?:<<<<<<< .+|=======|>>>>>>> .+)$", text, re.M)
    if marker is not None:
        raise RuntimeError(
            f"{relative}: unresolved merge marker {marker.group(0)!r}"
        )
    return text


RUST_INCLUDE_LINE = re.compile(
    r'^(?P<indent>[ \t]*)include!\(\s*"(?P<path>[^"]+)"\s*\);[ \t]*$', re.M
)


def read_rust_with_includes(relative: str, stack: tuple[str, ...] = ()) -> str:
    """Read one Rust source and recursively expand its textual item includes."""
    if relative in stack:
        chain = " -> ".join((*stack, relative))
        raise RuntimeError(f"cyclic Rust include chain: {chain}")
    text = read(relative)
    parent = Path(relative).parent

    def expand(match: re.Match[str]) -> str:
        include_path = Path(match.group("path"))
        if include_path.is_absolute() or ".." in include_path.parts:
            raise RuntimeError(
                f"{relative}: non-local Rust include path {include_path.as_posix()!r}"
            )
        child = (parent / include_path).as_posix()
        expanded = read_rust_with_includes(child, (*stack, relative))
        indent = match.group("indent")
        if not indent:
            return expanded
        return indent + expanded.replace("\n", f"\n{indent}")

    return RUST_INCLUDE_LINE.sub(expand, text)


def require_all(relative: str, text: str, needles: tuple[str, ...]) -> None:
    missing = [needle for needle in needles if needle not in text]
    if missing:
        rendered = ", ".join(repr(item) for item in missing)
        raise RuntimeError(f"{relative}: missing modeled source binding(s): {rendered}")


def require_storage_borrowed_iterators(source: str) -> None:
    """Bind Parliament's ordered reverse reads to native, owner-borrowed GATs."""
    path = "crates/mv/src/storage.rs"
    # These declarations and read methods contain no string literals. Comments
    # cannot substitute for a live bound, concrete family, or original delegate.
    code = re.sub(r"/\*.*?\*/|//[^\n]*", "", source, flags=re.S)
    code = re.sub(r"\s+", "", code)

    def body(text: str, declaration: str) -> str:
        if text.count(declaration) != 1:
            raise RuntimeError(f"{path}: borrowed iterator declaration changed: {declaration}")
        start = text.index("{", text.index(declaration) + len(declaration))
        depth = 1
        for end in range(start + 1, len(text)):
            depth += (text[end] == "{") - (text[end] == "}")
            if depth == 0:
                return text[start + 1:end]
        raise RuntimeError(f"{path}: unclosed borrowed iterator declaration")

    trait = body(code, "pubtraitStorageReadOnly<K:Key,V:Value>")
    for binding in (
        "typeIter<'a>:DoubleEndedIterator<Item=(&'aK,&'aV)>+ExactSizeIteratorwhereSelf:'a;",
        "typeRangeIter<'a>:DoubleEndedIterator<Item=(&'aK,&'aV)>whereSelf:'a;",
        "fniter(&self)->Self::Iter<'_>;",
        "fnrange<Q>(&self,bounds:implRangeBounds<Q>)->Self::RangeIter<'_>whereK:Borrow<Q>,Q:Ord+?Sized;",
    ):
        if trait.count(binding) != 1:
            raise RuntimeError(f"{path}: borrowed iterator trait contract changed: {binding}")

    implementations = {
        "View": (
            "match&self.blocks{ViewInner::Txn(txn)=>txn.iter(),ViewInner::Snapshot(snapshot)=>snapshot.iter(),}",
            "match&self.blocks{ViewInner::Txn(txn)=>txn.range(bounds),ViewInner::Snapshot(snapshot)=>snapshot.range(bounds),}",
        ),
        "Block": (
            "self.assert_operable();self.writers.as_ref().blocks.iter()",
            "self.assert_operable();self.writers.as_ref().blocks.range(bounds)",
        ),
        "Transaction": ("self.current().iter()", "self.current().range(bounds)"),
    }
    for owner, expected in implementations.items():
        implementation = body(
            code,
            f"impl<K:Key,V:Value,M:StorageMode<K,V>>StorageReadOnly<K,V>for{owner}<'_,K,V,M>",
        )
        for family in ("Iter", "RangeIter"):
            binding = f"type{family}<'a>={family}<'a,K,V,M::Charge>whereSelf:'a;"
            if implementation.count(binding) != 1:
                raise RuntimeError(f"{path}: {owner} borrowed iterator family changed: {family}")
        for declaration, original in zip(
            (
                "fniter(&self)->Self::Iter<'_>",
                "fnrange<Q>(&self,bounds:implRangeBounds<Q>)->Self::RangeIter<'_>whereK:Borrow<Q>,Q:Ord+?Sized,",
            ),
            expected,
        ):
            if body(implementation, declaration) != original:
                raise RuntimeError(f"{path}: {owner} borrowed iterator must use its original native owner")


def require_identifiers_absent(
    relative: str, text: str, identifiers: tuple[str, ...]
) -> None:
    """Reject exact retired identifiers without matching longer live names."""
    alternatives = "|".join(re.escape(identifier) for identifier in identifiers)
    pattern = re.compile(
        rf"(?<![A-Za-z0-9_])(?P<identifier>{alternatives})(?![A-Za-z0-9_])"
    )
    found = sorted({match.group("identifier") for match in pattern.finditer(text)})
    if found:
        rendered = ", ".join(repr(item) for item in found)
        raise RuntimeError(
            f"{relative}: retired public Parliament identifier(s) remain: {rendered}"
        )


def require_public_items_absent(
    relative: str, text: str, identifiers: tuple[str, ...]
) -> None:
    """Reject exact retired public item/field declarations while allowing private internals."""
    alternatives = "|".join(re.escape(identifier) for identifier in identifiers)
    pattern = re.compile(
        rf"(?m)^\s*pub\s+(?:"
        rf"(?:struct|enum|type|const|fn|mod)\s+"
        rf"(?P<item>{alternatives})(?![A-Za-z0-9_])"
        rf"|(?P<field>{alternatives})(?![A-Za-z0-9_])\s*:"
        rf")"
    )
    found = sorted(
        {match.group("item") or match.group("field") for match in pattern.finditer(text)}
    )
    if found:
        rendered = ", ".join(repr(item) for item in found)
        raise RuntimeError(
            f"{relative}: retired public Parliament item(s) remain: {rendered}"
        )


def require_path_absent(relative: str) -> None:
    """Reject a retired source module if it is recreated."""
    if (ROOT / relative).exists():
        raise RuntimeError(f"{relative}: retired public Parliament module remains")


def section(text: str, start: str, end: str, relative: str) -> str:
    pattern = re.compile(re.escape(start) + r"(?P<body>.*?)" + re.escape(end), re.S)
    match = pattern.search(text)
    if match is None:
        raise RuntimeError(f"{relative}: cannot locate section beginning {start!r}")
    return match.group("body")


RUST_TEXT_PATH = Path(__file__).resolve().with_name("rust_text.py")
_RUST_TEXT: dict[str, object] = {}


def mask_rust(source: str) -> str:
    """Blank Rust comments and literals, preserving offsets, with the shared lexer."""
    if not _RUST_TEXT:
        namespace = {"__name__": "sora_parliament_rust_text", "__file__": str(RUST_TEXT_PATH)}
        exec(compile(RUST_TEXT_PATH.read_bytes(), str(RUST_TEXT_PATH), "exec"), namespace)
        _RUST_TEXT.update(namespace)
    return _RUST_TEXT["mask_rust_comments"](source)


def rust_item(text: str, declaration: str, relative: str) -> str:
    """Return one live Rust item from its declaration through its matching brace.

    Comments and literals are masked first, so a commented or quoted copy of the
    declaration is not an owner and a brace inside a string cannot move the end.
    """
    masked = mask_rust(text)
    starts = [match.start() for match in re.finditer(re.escape(declaration), masked)]
    if len(starts) != 1:
        raise RuntimeError(
            f"{relative}: expected one live declaration {declaration!r}, found {len(starts)}"
        )
    # A declaration may include its own opening brace; signatures contain none.
    opening = masked.find("{", starts[0])
    depth = 0
    for index in range(max(opening, 0), len(masked)):
        depth += (masked[index] == "{") - (masked[index] == "}")
        if depth == 0:
            return text[starts[0]:index + 1]
    raise RuntimeError(f"{relative}: unclosed item {declaration!r}")


def compact_rust(text: str) -> str:
    """Drop line comments and all whitespace for exact statement comparison."""
    return re.sub(r"\s+", "", re.sub(r"//[^\n]*", "", text))


def strip_rust_comments(source: str) -> str:
    """Blank Rust comments, preserving offsets and every literal, with the shared lexer.

    A masked region opens at a comment marker or at a literal. Literals are kept
    verbatim; each literal end is recomputed here and must agree with the lexer.
    """
    masked = mask_rust(source)
    output = list(source)
    length = len(source)
    index = 0
    while index < length:
        if masked[index] == source[index]:
            index += 1
            continue
        comment = True
        if source.startswith("//", index):
            end = source.find("\n", index)
            end = length if end < 0 else end
        elif source.startswith("/*", index):
            depth, end = 1, index + 2
            while end < length and depth:
                if source.startswith("/*", end):
                    depth, end = depth + 1, end + 2
                elif source.startswith("*/", end):
                    depth, end = depth - 1, end + 2
                else:
                    end += 1
        else:
            comment = False
            raw = re.match(r'(?:br|cr|r)(#*)"', source[index:index + 300])
            if raw is not None:
                terminator = '"' + raw.group(1)
                close = source.find(terminator, index + raw.end())
                end = length if close < 0 else close + len(terminator)
            else:
                opening = re.match(r"[bc]?[\"']", source[index:index + 2])
                if opening is None:
                    raise RuntimeError("Rust literal lexing disagrees with the shared mask")
                quote = opening.group(0)[-1]
                end = index + opening.end()
                while end < length and source[end] != quote:
                    end += 2 if source[end] == "\\" else 1
                end = min(end + 1, length)
        if any(character not in " \n" for character in masked[index:end]):
            raise RuntimeError("Rust literal lexing disagrees with the shared mask")
        if comment:
            for offset in range(index, end):
                if output[offset] != "\n":
                    output[offset] = " "
        index = end
    return "".join(output)


def live_rust_item(text: str, declaration: str, relative: str) -> tuple[str, str]:
    """Return one live item twice, whitespace-free: code only, and code with literals."""
    item = rust_item(text, declaration, relative)
    return (
        re.sub(r"\s+", "", mask_rust(item)),
        re.sub(r"\s+", "", strip_rust_comments(item)),
    )


def require_ordered_once(relative: str, owner: str, text: str, tokens: tuple[str, ...]) -> None:
    """Require every token exactly once in `text`, in the given order."""
    cursor = -1
    for token in tokens:
        count = text.count(token)
        if count != 1:
            raise RuntimeError(
                f"{relative}: {owner} must contain {token!r} exactly once, found {count}"
            )
        position = text.index(token)
        if position <= cursor:
            raise RuntimeError(f"{relative}: {owner} reordered {token!r}")
        cursor = position


def live_item_attributes(masked: str, declaration: str, relative: str) -> tuple[str, ...]:
    """Return every attribute of the one live `declaration`, outermost first.

    `masked` is `mask_rust` output, so brackets belong to code. The whole run is
    walked backwards from the declaration: an attribute placed before a pinned
    one, on its own line or spanning several, is part of the answer.
    """
    starts = [match.start() for match in re.finditer(re.escape(declaration), masked)]
    if len(starts) != 1:
        raise RuntimeError(
            f"{relative}: expected one live declaration {declaration!r}, found {len(starts)}"
        )
    attributes: list[str] = []
    end = len(masked[:starts[0]].rstrip())
    while end and masked[end - 1] == "]":
        depth, index = 0, end - 1
        while index >= 0:
            depth += (masked[index] == "]") - (masked[index] == "[")
            if depth == 0:
                break
            index -= 1
        if index < 1 or masked[index - 1] != "#":
            break
        attributes.append(re.sub(r"\s+", "", masked[index - 1:end]))
        end = len(masked[:index - 1].rstrip())
    return tuple(reversed(attributes))


def require_no_early_exit(relative: str, owner: str, code: str) -> None:
    """Reject `return` in whitespace-free masked code whose assertions must all run."""
    if "return" in code:
        raise RuntimeError(
            f"{relative}: {owner} must run every pinned assertion; it gained an early return"
        )


TEST_MODULE_OPENING = re.compile(
    r"#\[cfg\(test\)\]\s*(?:pub(?:\([a-z:_ ]*\))?\s+)?mod\s+[A-Za-z_][A-Za-z0-9_]*\s*\{"
)


def production_rust(source: str) -> str:
    """Mask comments and literals, then blank every inline `#[cfg(test)] mod name { .. }`.

    Offsets are preserved. Nothing else is removed: a `#[cfg(test)]` function, a
    mutation hook and a `#[cfg(not(..))]` block all stay visible to the caller.
    """
    masked = mask_rust(source)
    output = list(masked)
    cursor = 0
    while True:
        opening = TEST_MODULE_OPENING.search(masked, cursor)
        if opening is None:
            return "".join(output)
        depth, end = 1, opening.end()
        while end < len(masked) and depth:
            depth += (masked[end] == "{") - (masked[end] == "}")
            end += 1
        if depth:
            raise RuntimeError("unclosed inline Rust test module")
        for offset in range(opening.start(), end):
            if output[offset] != "\n":
                output[offset] = " "
        cursor = end


def parliament_identifiers(code: str) -> tuple[str, ...]:
    """Return every identifier occurrence naming Parliament in masked Rust code."""
    return tuple(
        identifier for identifier in re.findall(r"[A-Za-z_][A-Za-z0-9_]*", code)
        if "parliament" in identifier.lower()
    )


def require_parliament_identifiers(
    relative: str, owner: str, code: str, allowed: tuple[str, ...]
) -> None:
    """Require exactly the `allowed` Parliament identifier occurrences in masked code."""
    found = parliament_identifiers(code)
    if found != allowed:
        raise RuntimeError(
            f"{relative}: {owner} must not read governance state: expected Parliament "
            f"identifier(s) {allowed!r}, found {found!r}"
        )


SUMERAGI_SOURCE_DIR = "crates/iroha_core/src/sumeragi"
SUMERAGI_MODULE_ROOT = SUMERAGI_SOURCE_DIR + "/mod.rs"
# Modules compiled only for tests: unit-test modules and the certified test-chain
# harness. Every other module declaration, gated or not, is production code.
TEST_ONLY_MODULE_GATES = (
    "#[cfg(test)]",
    '#[cfg(any(test,feature="iroha-core-tests"))]',
)
MODULE_DECLARATION = re.compile(r"(?<![A-Za-z0-9_])mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")


def sumeragi_sources() -> dict[str, str]:
    """Read every module of the driver, keyed by repository path."""
    directory = ROOT / SUMERAGI_SOURCE_DIR
    return {
        path.relative_to(ROOT).as_posix(): read(path.relative_to(ROOT).as_posix())
        for path in sorted(directory.rglob("*.rs"))
    }


def sumeragi_production_modules(sources: dict[str, str]) -> dict[str, str]:
    """Follow module declarations from the driver root, skipping test-only modules.

    Returns the masked production code of every reachable file. A file is test-only
    by its declaration's `cfg` gate, never by its name, so renaming a production
    module cannot hide it. An unresolvable declaration is an error.
    """
    if SUMERAGI_MODULE_ROOT not in sources:
        raise RuntimeError(f"{SUMERAGI_MODULE_ROOT}: Sumeragi driver root is absent")
    reached: dict[str, str] = {}
    pending = [SUMERAGI_MODULE_ROOT]
    while pending:
        relative = pending.pop()
        if relative in reached:
            raise RuntimeError(f"{relative}: Rust module is declared twice")
        source = sources[relative]
        code = production_rust(source)
        reached[relative] = code
        if re.search(r"(?<![A-Za-z0-9_])include\s*!", code):
            raise RuntimeError(
                f"{relative}: a textual include would leave the scanned production modules"
            )
        location = Path(relative)
        base = location.parent if location.name == "mod.rs" else location.with_suffix("")
        for declaration in MODULE_DECLARATION.finditer(code):
            # Walk the attribute run backwards on masked code; read it from the source
            # so the `path` and `feature` literals are compared exactly.
            attributes: list[str] = []
            end = len(code[:declaration.start()].rstrip())
            visibility = re.search(r"pub(?:\([a-z:_ ]*\))?$", code[:end])
            if visibility is not None:
                end = len(code[:visibility.start()].rstrip())
            while end and code[end - 1] == "]":
                depth, index = 0, end - 1
                while index >= 0:
                    depth += (code[index] == "]") - (code[index] == "[")
                    if depth == 0:
                        break
                    index -= 1
                if index < 1 or code[index - 1] != "#":
                    break
                attributes.append(source[index - 1:end])
                end = len(code[:index - 1].rstrip())
            if any(re.sub(r"\s+", "", attribute) in TEST_ONLY_MODULE_GATES for attribute in attributes):
                continue
            name = declaration.group(1)
            explicit = []
            for attribute in attributes:
                if not re.search(r"\bpath\s*=", attribute):
                    continue
                match = re.fullmatch(r'#\[\s*path\s*=\s*"([a-zA-Z0-9_./-]+)"\s*\]', attribute)
                if not match or explicit or match[1].startswith("/"):
                    raise RuntimeError(f"{relative}: unsupported production module path for {name!r}")
                explicit.append(match[1])
            if explicit:
                # Resolve relative to the declaring file. Only an exact key in
                # the fixed input inventory is eligible, never a filesystem read.
                candidates = [posixpath.normpath((location.parent / explicit[0]).as_posix())]
            else:
                candidates = [(base / f"{name}.rs").as_posix(), (base / name / "mod.rs").as_posix()]
            present = [candidate for candidate in candidates if candidate in sources]
            if len(present) != 1:
                raise RuntimeError(
                    f"{relative}: cannot resolve production module {name!r} to one source file"
                )
            pending.append(present[0])
    return reached


def require_sumeragi_parliament_isolation(sources: dict[str, str]) -> None:
    """No production module of the Sumeragi driver names governance state.

    The single exception is the Parliament index read of the HC224 mutation hook in
    `epoch_beacon::required`, whose position `require_parliament_beacon_requirement`
    fixes by whole-body equality. A committed governance row therefore cannot reach
    pulse demand, admission, production, readiness or block execution.
    """
    modules = sumeragi_production_modules(sources)
    for required in (EPOCH_BEACON_PATH, BEACON_PRODUCER_PATH, BEACON_READINESS_PATH):
        if required not in modules:
            raise RuntimeError(
                f"{required}: the pulse demand owner left the scanned production modules"
            )
    for relative, code in sorted(modules.items()):
        allowed = (
            ("parliament_required_beacon_pulse_slots",) if relative == EPOCH_BEACON_PATH else ()
        )
        require_parliament_identifiers(relative, "the Sumeragi node driver", code, allowed)


def public_field_names(text: str) -> tuple[str, ...]:
    """Return public named fields from one Rust DTO source section."""
    return tuple(re.findall(r"\bpub\s+([A-Za-z_][A-Za-z0-9_]*)\s*:", text))


def require_opaque_release_authorizations(tle_release: str) -> None:
    """Keep constructor-authenticated release owners outside payload and frame codecs."""
    tle_release_path = "crates/iroha_core/src/tle_release.rs"
    authorized_context = section(
        tle_release,
        "/// Constructor-authenticated authorization for one committed TLE release share.",
        "/// Authorize a TLE release from one point-in-time committed state view.",
        tle_release_path,
    )
    for forbidden in (
        "NoritoSerialize", "SerializePayload", "DeserializePayload",
        "JsonSerialize", "Encode", "pub identity:",
    ):
        if forbidden in authorized_context:
            raise RuntimeError(
                f"{tle_release_path}: opaque release authorization exposes {forbidden!r}"
            )
    if re.search(
        r"impl\s+(?:Try)?From<[^>]*ValidatedTleReleaseProjectionV1[^>]*>\s+for\s+AuthorizedTleReleaseContextV1",
        tle_release,
    ):
        raise RuntimeError(
            f"{tle_release_path}: public broker projection can mint opaque Core authorization"
        )

def require_opaque_release_projection(tle_release: str) -> None:
    """Public verification results must never become decodable capabilities."""
    tle_release_path = "crates/iroha_core_timed_ovn/src/tle.rs"
    validated_projection = section(
        tle_release,
        "/// Revalidated public statement admitted by an authenticated runtime broker.",
        "/// Closed failures while validating a public authenticated-broker projection.",
        tle_release_path,
    )
    for forbidden in (
        "NoritoSerialize", "NoritoDeserialize", "SerializePayload", "DeserializePayload",
        "JsonSerialize", "JsonDeserialize",
    ):
        if forbidden in validated_projection:
            raise RuntimeError(
                f"{tle_release_path}: validated broker projection exposes {forbidden!r}"
            )

def require_opaque_casting_authorization(casting: str) -> None:
    """Keep the replay-validated casting context outside payload and frame codecs."""
    casting_path = "crates/iroha_core/src/tle_release/casting.rs"
    authorized_casting = section(
        casting,
        "/// Constructor-authenticated, replay-validated timed-OVN casting context.",
        "/// Authorize and replay-validate one public timed-OVN casting context.",
        casting_path,
    )
    for forbidden in (
        "NoritoSerialize",
        "NoritoDeserialize",
        "SerializePayload",
        "DeserializePayload",
        "JsonSerialize",
        "JsonDeserialize",
        "ballot_records:",
        "dropout_participant_hashes:",
        "partial_release:",
        "opening_root:",
    ):
        if forbidden in authorized_casting:
            raise RuntimeError(
                f"{casting_path}: opaque casting authorization exposes {forbidden!r}"
            )

RETIRED_PARLIAMENT_BROKER_PATHS = (
    "crates/irohad/src/runtime_provider_broker/protocol_primitives.rs",
    "crates/irohad/src/runtime_provider_broker/protocol_operation_validation.rs",
    "crates/irohad/src/runtime_provider_broker/validate_operation_payload.rs",
    "crates/irohad/src/runtime_provider_broker/platform_operation_dispatch.rs",
    "crates/irohad/src/runtime_provider_broker/protocol/platform/operation_dispatch/consensus.rs",
    "crates/irohad/src/runtime_provider_broker/api.rs",
    "crates/irohad/src/runtime_provider_broker/platform_provider_clients_03.rs",
    "crates/irohad/src/external_software_signer/consensus_threshold.rs",
    "crates/irohad/src/runtime_provider_broker/server_tests_04.rs",
    "crates/irohad/src/runtime_provider_broker/protocol_codec_and_bindings.rs",
    "crates/irohad/src/runtime_provider_broker/platform_server_transport.rs",
)


def require_retired_parliament_broker_exposure() -> None:
    """Bind retirement to the former broker owners and the current operation registry.

    IDs 124/125 have no named operation and the exact live known-operation
    predicate excludes them. The live reader rejects unknown IDs before reading
    a body, its budget wrapper delegates to that reader, and the server binds the
    decoded request's operation to the announced ID before dispatch. Complete
    reviewed item digests retain these checks and their original input bindings.
    The real ordinal test retains both negative cases.
    This is a scoped source check, not proof that no equivalent implementation
    could be written elsewhere, a broker runtime test, or anonymous integration.
    Core TLE authorization and native beacon startup remain separate checks.
    """
    sources = {path: read(path) for path in RETIRED_PARLIAMENT_BROKER_PATHS}
    for path, source in sources.items():
        code = mask_rust(source)
        if re.search(r"\b(?:[A-Za-z_0-9]*PARLIAMENT_TLE[A-Za-z_0-9]*|"
                     r"[A-Za-z_0-9]*parliament_tle[A-Za-z_0-9]*|"
                     r"[A-Za-z_0-9]*ParliamentTle[A-Za-z_0-9]*)\b", code):
            raise RuntimeError(f"{path}: retired Parliament broker exposure returned")
        require_identifiers_absent(path, code, (
            "TlePartialReleaseSignerV1", "TleProjectedPartialReleaseSignerV1",
            "ValidatedTleReleaseProjectionV1", "TleReleaseCoordinatorV1",
            "TlePartialReleaseShareV1",
        ))
    for path, identifiers in RETIRED_TLE_BROKER_SURFACES:
        require_identifiers_absent(path, mask_rust(sources.get(path) or read(path)), identifiers)
    primitives_path, validation_path, _, dispatch_path = RETIRED_PARLIAMENT_BROKER_PATHS[:4]
    primitives = sources[primitives_path]
    code = mask_rust(primitives)
    declarations = re.findall(r"\bconst\s+(OPERATION_[A-Z_0-9]+)\s*:\s*u16\s*=\s*([0-9]+)\s*;", code)
    names = re.findall(r"\bconst\s+(OPERATION_[A-Z_0-9]+)\s*:\s*u16\b", code)
    values = [int(value) for _, value in declarations]
    if (names != [name for name, _ in declarations] or len(names) != len(set(names))
            or len(values) != len(set(values)) or {124, 125}.intersection(values)):
        raise RuntimeError(f"{primitives_path}: retired broker operation ID returned or registry became ambiguous")
    known = unconditional_rust_item(sources[validation_path], "const fn operation_is_known(", validation_path)
    if rust_token_digest(known) != "793e9c8ecc1e3ea7e0b0f17755bc9c3b65b391d63930f85eb30ea4d392728f4e":
        raise RuntimeError(f"{validation_path}: reviewed broker known-operation predicate changed")
    if not set(re.findall(r"\bOPERATION_[A-Z_0-9]+\b", mask_rust(known))).issubset(names):
        raise RuntimeError(f"{primitives_path}: known broker operations lost their original declarations")
    module = construction_rust_item(primitives, "mod operation_ordinal_tests", primitives_path,
                                    attributes=("#[cfg(test)]",))
    ordinal = construction_rust_item(module, "fn post_soracloud_operation_ids_are_exact_and_ordered()",
                                     primitives_path, "mod operation_ordinal_tests", ("#[test]",))
    if rust_token_digest(ordinal) != "f19efe472a5b3f2d380c22c5387a4bed59468ac8f1fd0a6f09c4bbd5fc812252":
        raise RuntimeError(f"{primitives_path}: broker ordinal and unsupported-ID test changed")
    codec_path, transport_path = RETIRED_PARLIAMENT_BROKER_PATHS[-2:]
    for declaration, expected in (
        ("fn read_operation_request_frame_inner<",
         "2e09f31932331f32e40b5473768dbe4887e51c50f2d9de293696cf4afed1e913"),
        ("fn read_operation_request_frame_with_budget<",
         "b31b6785ad83268e9596df42ea7efef8392acde491123f5ec6f74c09d69547de"),
    ):
        item = unconditional_rust_item(sources[codec_path], declaration, codec_path)
        if rust_token_digest(item) != expected:
            raise RuntimeError(f"{codec_path}: live broker operation reader changed")
    server = construction_rust_item(
        sources[transport_path], "fn serve_client(", transport_path,
        attributes=('#[expect(clippy::needless_pass_by_value, reason = '
                    '"each blocking session owns its shared permits and ordered transcript")]',),
    )
    if rust_token_digest(server) != "d91bcb67f122835c5dc1663f766ea85736def8071b2cedecd64b4fcf61868d41":
        raise RuntimeError(f"{transport_path}: live broker request/discriminator binding changed")
    # Retain the shared live broker's original pre-dispatch requalification.
    dispatch = unconditional_rust_item(sources[dispatch_path], "fn dispatch_server_operation_with_session(", dispatch_path)
    require_ordered_once(dispatch_path, "broker pre-dispatch qualification", compact_rust(mask_rust(dispatch)), (
        "letrequalify=||qualify_server_binding(state,&request.binding,request.provider_metadata_digest);requalify()?;",
        "letresult=match(request.binding.slot,request.operation){",
    ))


def require_public_finding_endorsement_order(types: str) -> None:
    """Bind strict supporter ordering to certificate validation, regardless of wrapping."""
    path = "crates/iroha_data_model/src/governance/types.rs"
    evidence = section(
        types, "    fn validate_body_evidence(", "    fn validate_ballot_identity(", path
    )
    ordered_supporters = re.compile(
        r"!\s*public_finding\s*\.\s*endorsing_assignments\s*"
        r"\.\s*windows\s*\(\s*2\s*\)\s*"
        r"\.\s*all\s*\(\s*\|\s*pair\s*\|\s*"
        r"pair\s*\[\s*0\s*\]\s*<\s*pair\s*\[\s*1\s*\]\s*\)"
    )
    if ordered_supporters.search(evidence) is None:
        raise RuntimeError(
            f"{path}: certificate validation must reject supporters that are not strictly ordered"
        )


def require_sortition_registration_guards(world: str) -> None:
    """Follow both registration transitions into their shared admission helper.

    Comments and literals are masked first, so a commented or quoted copy of the
    shared admission call cannot stand in for a disconnected live call.
    """
    path = "crates/iroha_core/src/smartcontracts/isi/world.rs"
    world = mask_rust(world)
    for start, end, snapshot, candidates in (
        (
            "gov::ParliamentLifecycleTransitionV1::RegisterInitialSortition => {",
            "gov::ParliamentLifecycleTransitionV1::RegisterSortitionRequest(payload) => {",
            "canonical_initial_parliament_sortition_v1(&attempt, state_transaction)?",
            "candidates",
        ),
        (
            "gov::ParliamentLifecycleTransitionV1::RegisterSortitionRequest(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::ConsumeSortitionPulseBatch(payload) => {",
            "canonical_parliament_candidate_snapshot_v1(",
            "expected_candidates",
        ),
    ):
        branch = section(world, start, end, path)
        require_all(path, branch, (snapshot,))
        admission = re.compile(
            r"no_result_kind\s*=\s*apply_parliament_sortition_request_batch_v1\s*\(\s*"
            r"&mut\s+attempt\s*,\s*payload\s*,\s*&\s*\(\s*"
            + re.escape(candidates)
            + r"\s*\)\s*,\s*state_transaction\s*,?\s*\)\s*\?"
        )
        if admission.search(branch) is None:
            raise RuntimeError(
                f"{path}: {start!r} must use shared sortition admission with its canonical candidates"
            )
    admission_helper = section(
        world,
        "    fn apply_parliament_sortition_request_batch_v1(",
        "    fn ensure_parliament_logical_beacon_v1(",
        path,
    )
    require_all(
        path,
        admission_helper,
        (
            "entry.request.request_height != current_height",
            "ensure_parliament_logical_beacon_v1(",
            "entry.request.target_seats != configured_target",
            "ParliamentDecisionModeV1::HiddenBindingBallot",
            ".record_hidden_sortition_capacity_failure_batch(",
            "ParliamentNoResultKindV1::SortitionRetriesExhausted",
            ".register_sortition_request_batch(",
        ),
    )
    anonymity_guard = re.compile(
        r"if\s+!crate::governance::parliament::"
        r"hidden_ballot_population_meets_anonymity_floor_v1\s*\(\s*"
        r"expected_candidates\.len\(\)\s*,?\s*\)\s*&&\s*hidden_body_requested"
    )
    if anonymity_guard.search(admission_helper) is None:
        raise RuntimeError(
            f"{path}: shared sortition admission must enforce the hidden-electorate anonymity floor"
        )


RETIRED_SORTITION_SUBSTITUTION_IDENTIFIERS = (
    # The missing-pulse terminal and everything that classified, vetoed or indexed it.
    "PulseUnavailable",
    "SortitionPulseAvailable",
    "SortitionPulseStillPending",
    "pulse_missing_terminal",
    "pulse_available",
    "unavailable_beacon_pulse_slots_v1",
    "classifies_beacon_pulse_unavailable_at",
    "parliament_unavailable_beacon_pulse_slots",
    "unavailable_beacon_pulse_slots",
    "previous_unavailable_slots",
    "next_unavailable_slots",
)


def require_substitution_path_absent(relative: str, source: str) -> None:
    """Reject every retired missing-pulse identifier in live code, tests included.

    Longer live names such as `ReleasePulseUnavailable`, `release_pulse_available`
    and `unavailable_release_pulse_slots_v1` belong to the timed-OVN ballot and do
    not match: identifiers are compared whole.
    """
    alternatives = "|".join(
        re.escape(identifier) for identifier in RETIRED_SORTITION_SUBSTITUTION_IDENTIFIERS
    )
    found = sorted(set(re.findall(
        rf"(?<![A-Za-z0-9_])(?:{alternatives})(?![A-Za-z0-9_])", mask_rust(source)
    )))
    if found:
        raise RuntimeError(
            f"{relative}: the retired missing-pulse substitution path returned: "
            + ", ".join(repr(item) for item in found)
        )


def require_sortition_slot_rule(reducer: str, planner: str, world: str, world_host: str) -> None:
    """A sortition slot is the first consensus-native pulse height, frozen at request time.

    slot = aligned(max(request_height + delay, highest earlier generation slot + 1), L)
    with the delay and the NPoS epoch length L frozen in the attempt. One pure
    helper aligns, one method derives, both registration paths and the persistence
    recheck use it, and the one attempt-creation function shared by both executors
    rejects a chain without an NPoS cadence before any write. An election awaiting
    its pulse has no failure arm, no planner step and no terminal shape: it waits
    for exactly its slot.
    """
    path = "crates/iroha_core/src/governance/parliament.rs"
    planner_path = "crates/iroha_core/src/governance/parliament/planner.rs"
    world_path = "crates/iroha_core/src/smartcontracts/isi/world.rs"
    world_host_path = "crates/iroha_core/src/smartcontracts/isi/world_authority_host.rs"

    def body(source: str, declaration: str, relative: str) -> str:
        return compact_rust(mask_rust(rust_item(source, declaration, relative)))

    def equal(source: str, declaration: str, relative: str, expected: str, rule: str) -> None:
        if body(source, declaration, relative) != compact_rust(expected):
            raise RuntimeError(f"{relative}: {rule}")

    equal(reducer, "pub const fn aligned_sortition_pulse_height_v1(", path, """
        pub const fn aligned_sortition_pulse_height_v1(
            earliest: u64,
            epoch_length_blocks: u64,
        ) -> Option<u64> {
            if earliest == 0 || epoch_length_blocks < MIN_PARLIAMENT_SORTITION_PULSE_EPOCH_LENGTH_BLOCKS_V1
            {
                return None;
            }
            let lead = epoch_length_blocks - 1 - earliest % epoch_length_blocks;
            let Some(height) = earliest.checked_add(lead) else {
                return None;
            };
            if height.checked_add(1).is_none() {
                return None;
            }
            Some(height)
        }
    """, "the native pulse alignment must be the checked first height with (h + 1) % L == 0")
    live = re.sub(r"\s+", "", mask_rust(reducer))
    for token, count, rule in (
        ("pubconstMIN_PARLIAMENT_SORTITION_PULSE_EPOCH_LENGTH_BLOCKS_V1:u64=3;", 1,
         "the frozen epoch length floor must be three blocks"),
        ("fnaligned_sortition_pulse_height_v1(", 1, "one alignment helper"),
        # Production reaches the alignment through the one derivation method only.
        ("=>delayed,};aligned_sortition_pulse_height_v1("
         "earliest,self.sortition_pulse_epoch_length_blocks)}", 1,
         "the alignment must use the frozen epoch length"),
        ("fnderived_sortition_generation_pulse_height_v1(", 1, "one derivation method"),
        ("fnnext_sortition_generation_pulse_height_v1(", 1, "one next-slot method"),
        ("fnensure_sortition_generation_pulse_height_v1(", 1, "one exact-slot guard"),
        ("fninvalid_sortition_generation_slots_v1(", 1, "one persistence recheck"),
    ):
        if live.count(token) != count:
            raise RuntimeError(f"{path}: sortition slot rule changed: {rule}")
    production = re.sub(r"\s+", "", production_rust(reducer))
    for token, count in (
        ("aligned_sortition_pulse_height_v1(", 2),
        ("self.derived_sortition_generation_pulse_height_v1(", 3),
        ("self.ensure_sortition_generation_pulse_height_v1(", 2),
        ("self.invalid_sortition_generation_slots_v1()", 1),
    ):
        if production.count(token) != count:
            raise RuntimeError(
                f"{path}: sortition slot derivation must keep its closed call set: "
                f"{token!r} occurs {production.count(token)} time(s), expected {count}"
            )

    # The frozen fields, and their validation in the constructor and at restore.
    state_fields = body(reducer, "pub struct ParliamentAttemptStateV1 {", path)
    require_ordered_once(path, "ParliamentAttemptStateV1", state_fields, (
        "sortition_pulse_delay_blocks:u64,sortition_pulse_epoch_length_blocks:u64,",
    ))
    schedule_floor = (
        "sortition_pulse_delay_blocks==0||{0}sortition_pulse_epoch_length_blocks"
        "<MIN_PARLIAMENT_SORTITION_PULSE_EPOCH_LENGTH_BLOCKS_V1"
        "{{returnErr(ParliamentReducerErrorV1::InvalidSortitionPulseSchedule);}}"
    )
    constructor_owner = "pub(crate) fn try_new_with_randomness_redraws_before_attempt("
    constructor = body(reducer, constructor_owner, path)
    require_ordered_once(path, constructor_owner, constructor, (
        # Both frozen inputs are `u64`: the destructuring order alone gives them meaning.
        "policy_version:u64,(sortition_pulse_delay_blocks,sortition_pulse_epoch_length_blocks):"
        "(u64,u64),effect_preimage_hash:[u8;32],",
        "if" + schedule_floor.format(""),
        "policy_version,sortition_pulse_delay_blocks,sortition_pulse_epoch_length_blocks,"
        "effect_preimage_hash,",
    ))
    simple = body(reducer, "pub fn try_new(", path)
    require_ordered_once(path, "pub fn try_new(", simple, (
        "Self::try_new_with_randomness_redraws_before_attempt(attempt,0,policy_version,"
        "(sortition_pulse_delay_blocks,sortition_pulse_epoch_length_blocks,),"
        "effect_preimage_hash,expected_head,required_bodies,)}",
    ))
    validate_owner = "pub fn validate(&self) -> Result<(), ParliamentReducerErrorV1> {"
    validate = body(reducer, validate_owner, path)
    slot_refusal = (
        "ifinvalid_sortition_generation_slots.contains(&ParliamentPulseSlotV1::new("
        "{0}.beacon_session_id,{0}.pulse_height,)){{"
        "returnErr(ParliamentReducerErrorV1::InvalidSortitionPulseSchedule);}}"
    )
    require_ordered_once(path, validate_owner, validate, (
        "ifself." + schedule_floor.format("self."),
        "letinvalid_sortition_generation_slots=self.invalid_sortition_generation_slots_v1();",
        slot_refusal.format("failure"),
        slot_refusal.format("request"),
        # A pulse wait is an empty, failure-free shape; a terminal election always
        # consumed its pulse and closed its invitation window.
        "BodyElectionAttemptStatusV1::AwaitingPulse=>{"
        "if!election_awaiting_pulse_shape_is_empty(election)"
        "||election.failure_kind.is_some()||election.failure_height.is_some()"
        "{returnErr(ParliamentReducerErrorV1::ImmutableBindingMismatch);}}",
        "letdrawn_empty_terminal=election.pulse_id.is_some()&&election.pulse_output.is_some()"
        "&&assignment_plan_is_valid&&invitation_window_is_valid&&accepted_roster_len==0;",
        "letdrawn_insufficient_hidden_terminal=election.pulse_id.is_some()"
        "&&election.pulse_output.is_some()&&assignment_plan_is_valid"
        "&&invitation_window_is_valid&&",
        "letfailure_is_valid=match(election.failure_kind,election.failure_height){"
        "(Some(ParliamentElectionFailureKindV1::EmptyAcceptedRoster),Some(height),)=>{"
        "drawn_empty_terminal&&",
        "(Some(ParliamentElectionFailureKindV1::InsufficientHiddenBallotRoster),Some(height),)"
        "=>{drawn_insufficient_hidden_terminal&&",
    ))

    equal(reducer, "    fn derived_sortition_generation_pulse_height_v1(", path, """
        fn derived_sortition_generation_pulse_height_v1(
            &self,
            request_height: u64,
            previous_generation_height: Option<u64>,
        ) -> Option<u64> {
            let delayed = request_height.checked_add(self.sortition_pulse_delay_blocks)?;
            let earliest = match previous_generation_height {
                Some(previous) => delayed.max(previous.checked_add(1)?),
                None => delayed,
            };
            aligned_sortition_pulse_height_v1(earliest, self.sortition_pulse_epoch_length_blocks)
        }
    """, "a generation slot must be derived from the frozen delay, the frozen epoch length "
         "and the previous generation slot alone")
    equal(reducer, "    pub(crate) fn next_sortition_generation_pulse_height_v1(", path, """
        pub(crate) fn next_sortition_generation_pulse_height_v1(
            &self,
            request_height: u64,
            beacon_session_id: BeaconSessionId,
        ) -> Option<u64> {
            let previous = self
                .sortition_generation_requests_v1()
                .filter_map(|(slot, _)| {
                    (slot.beacon_session_id == beacon_session_id).then_some(slot.height)
                })
                .max();
            self.derived_sortition_generation_pulse_height_v1(request_height, previous)
        }
    """, "a new generation must sit strictly above every earlier slot of its beacon session")
    equal(reducer, "    fn ensure_sortition_generation_pulse_height_v1(", path, """
        fn ensure_sortition_generation_pulse_height_v1(
            &self,
            request_height: u64,
            pulse_height: u64,
            beacon_session_id: BeaconSessionId,
        ) -> Result<(), ParliamentReducerErrorV1> {
            let mut previous = None::<u64>;
            for (slot, generation_request_height) in self.sortition_generation_requests_v1() {
                if slot.beacon_session_id != beacon_session_id {
                    continue;
                }
                match slot.height.cmp(&pulse_height) {
                    core::cmp::Ordering::Less => {
                        previous = Some(previous.map_or(slot.height, |max| max.max(slot.height)));
                    }
                    core::cmp::Ordering::Equal if generation_request_height == request_height => {}
                    core::cmp::Ordering::Equal | core::cmp::Ordering::Greater => {
                        return Err(ParliamentReducerErrorV1::InvalidSortitionPulseSchedule);
                    }
                }
            }
            if self.derived_sortition_generation_pulse_height_v1(request_height, previous)
                != Some(pulse_height)
            {
                return Err(ParliamentReducerErrorV1::InvalidSortitionPulseSchedule);
            }
            Ok(())
        }
    """, "registration must accept exactly the derived slot")
    recheck_owner = "    fn invalid_sortition_generation_slots_v1("
    require_ordered_once(path, recheck_owner, body(reducer, recheck_owner, path), (
        "for(slot,request_height)inself.sortition_generation_requests_v1(){"
        "if*generations.entry(slot).or_insert(request_height)!=request_height{"
        "invalid.insert(slot);}}",
        "letmutprevious=None::<ParliamentPulseSlotV1>;for(slot,request_height)in&generations{"
        "letprevious_height=previous"
        ".filter(|previous|previous.beacon_session_id==slot.beacon_session_id)"
        ".map(|previous|previous.height);"
        "ifself.derived_sortition_generation_pulse_height_v1(*request_height,previous_height)"
        "!=Some(slot.height){invalid.insert(*slot);}previous=Some(*slot);}",
    ))
    # Both registration paths check the claimed slot: capacity evidence and election.
    for owner, intent in (
        ("    fn record_hidden_sortition_capacity_failure(", "request_intent"),
        ("    pub(crate) fn register_sortition_request(", "request"),
    ):
        require_ordered_once(path, owner, body(reducer, owner, path), (
            f"self.ensure_sortition_generation_pulse_height_v1({intent}.request_height,"
            f"{intent}.pulse_height,{intent}.beacon_session_id,)?;",
        ))
    retry_owner = "    pub(crate) fn next_sortition_retry_v1("
    require_ordered_once(path, retry_owner, body(reducer, retry_owner, path), (
        "letpulse_height=self.next_sortition_generation_pulse_height_v1("
        "request_height,beacon_session_id)?;",
    ))

    # Only a closed invitation window with an unviable roster fails an election.
    equal(reducer, "    pub fn fail_body_election_no_roster(", path, """
        pub fn fail_body_election_no_roster(
            &mut self,
            governance_attempt_id: GovernanceAttemptId,
            election_attempt_id: BodyElectionAttemptId,
            current_height: u64,
        ) -> Result<(), ParliamentReducerErrorV1> {
            self.ensure_active(governance_attempt_id)?;
            let proposal_redraw_budget_exhausted =
                self.randomness_redraws_used_v1()? == MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1;
            let election = self.elections.get(&election_attempt_id).ok_or(
                ParliamentReducerErrorV1::UnknownEntity(ParliamentReducerEntityV1::BodyElection),
            )?;
            let requirement = self.ensure_draw_eligible_body(election.attempt.request.body)?;
            if election.attempt.status != BodyElectionAttemptStatusV1::AcceptingInvitations {
                return Err(ParliamentReducerErrorV1::InvalidLifecycleTransition(
                    ParliamentReducerEntityV1::BodyElection,
                ));
            }
            if election
                .invitation_close_height
                .is_none_or(|close_height| current_height <= close_height)
            {
                return Err(ParliamentReducerErrorV1::InvitationWindowStillOpen);
            }
            let accepted_roster = accepted_roster(election)?;
            let failure_kind = if accepted_roster.is_empty() {
                ParliamentElectionFailureKindV1::EmptyAcceptedRoster
            } else if requirement.decision_mode == ParliamentDecisionModeV1::HiddenBindingBallot
                && !hidden_ballot_population_meets_anonymity_floor_v1(accepted_roster.len())
            {
                ParliamentElectionFailureKindV1::InsufficientHiddenBallotRoster
            } else {
                return Err(ParliamentReducerErrorV1::InvalidRoster);
            };
            let election = self
                .elections
                .get_mut(&election_attempt_id)
                .expect();
            election.attempt.status = BodyElectionAttemptStatusV1::NoRoster;
            election.failure_kind = Some(failure_kind);
            election.failure_height = Some(current_height);
            if election.attempt.sequence == MAX_PARLIAMENT_SORTITION_RETRIES_V1
                || proposal_redraw_budget_exhausted
            {
                self.attempt.status = GovernanceAttemptStatusV1::Rejected;
            }
            Ok(())
        }
    """, "an election may fail only from invitation acceptance on an objective roster fact; "
         "a pulse wait has no failure arm and no pulse argument")
    failure_kinds = body(reducer, "pub enum ParliamentElectionFailureKindV1 {", path)
    if re.findall(r"[A-Za-z_][A-Za-z0-9_]*(?=[,}])", failure_kinds) != [
            "EmptyAcceptedRoster", "InsufficientHiddenBallotRoster"]:
        raise RuntimeError(
            f"{path}: an election failure is an empty or sub-floor accepted roster, nothing else"
        )

    # The planner consumes the exact committed slot pulse and otherwise proposes
    # nothing for a waiting election, at any height.
    plan = body(planner, "pub fn plan_driver_v1(", planner_path)
    start = plan.find("letmutawaiting:")
    end = plan.find("letdrawing:Vec<_>=state")
    expected_wait = compact_rust("""
        let mut awaiting: BTreeMap<
            (BeaconSessionId, u64),
            Vec<(BodyElectionAttemptId, SortitionRequestId)>,
        > = BTreeMap::new();
        for (election_id, election) in &state.elections {
            let request = &election.attempt.request;
            if election.attempt.status == BodyElectionAttemptStatusV1::AwaitingPulse
                && request.pulse_height <= committed_height
            {
                awaiting
                    .entry((request.beacon_session_id, request.pulse_height))
                    .or_default()
                    .push((*election_id, request.id));
            }
        }
        for ((session, pulse_height), elections) in awaiting {
            if let Some((pulse_id, seed)) = world.verified_pulse(session, pulse_height) {
                let mut request_ids: Vec<_> =
                    elections.iter().map(|(_, request)| *request).collect();
                request_ids.sort_unstable();
                let transition = ParliamentLifecycleTransitionV1::ConsumeSortitionPulseBatch(
                    ParliamentConsumeSortitionPulseBatchV1 {
                        request_ids: request_ids.clone(),
                        beacon_session_id: session,
                        pulse_height,
                        pulse_id,
                    },
                );
                try_due(&mut state, due, transition, |state| {
                    state.consume_sortition_pulse_batch(
                        id,
                        request_ids,
                        (session, pulse_height, pulse_id, seed),
                        network_id,
                        governance,
                    )
                });
            }
        }
    """)
    if start < 0 or end < start or plan[start:end] != expected_wait:
        raise RuntimeError(
            f"{planner_path}: an election awaiting its pulse must yield a transition only "
            "when the pulse of its exact slot is committed"
        )
    fail_step = (
        "letaccepting:Vec<_>=state.elections.iter().filter(|(_,election)|{"
        "election.attempt.status==BodyElectionAttemptStatusV1::AcceptingInvitations})"
        ".map(|(election_id,_)|*election_id).collect();forelection_idinaccepting{"
        "letsealed=try_due(&mutstate,due,ParliamentLifecycleTransitionV1::SealBodyRoster("
        "ParliamentSealBodyRosterV1{election_attempt_id:election_id,}),"
        "|state|state.seal_body_roster(id,election_id,height),);"
        "if!sealed{try_due(&mutstate,due,ParliamentLifecycleTransitionV1::FailBodyElectionNoRoster("
        "ParliamentFailBodyElectionNoRosterV1{election_attempt_id:election_id,},),"
        "|state|state.fail_body_election_no_roster(id,election_id,height),);}}"
    )
    planner_code = re.sub(r"\s+", "", production_rust(planner))
    if (plan.count(fail_step) != 1
            or planner_code.count("FailBodyElectionNoRoster(") != 1
            or planner_code.count("fail_body_election_no_roster(") != 1):
        raise RuntimeError(
            f"{planner_path}: the only election failure step follows a closed invitation "
            "window that could not be sealed"
        )

    # The executor freezes the NPoS epoch length from committed state, or creates nothing.
    constant = re.sub(r"\s+", "", strip_rust_comments(world))
    if constant.count(
            "pub(crate)constPARLIAMENT_SORTITION_REQUIRES_NPOS_CADENCE_V1:&str="
            '"Parliamentsortitionrequirestheconsensus-nativeNPoSpulsecadence";') != 1:
        raise RuntimeError(
            f"{world_path}: the NPoS cadence rejection must keep its one stable message"
        )
    equal(world, "    pub(crate) fn parliament_sortition_pulse_epoch_length_v1(", world_path, """
        pub(crate) fn parliament_sortition_pulse_epoch_length_v1(
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<u64, Error> {
            let no_native_cadence = || {
                InstructionExecutionError::InvariantViolation(
                    PARLIAMENT_SORTITION_REQUIRES_NPOS_CADENCE_V1.into(),
                )
            };
            let policy = match state_transaction.world.sumeragi_npos_parameters() {
                Ok(policy) => policy,
                Err(error) => {
                    return Err(contract_attempt_instruction_error(
                        state_transaction,
                        error.map_rejection(|message| {
                            InstructionExecutionError::InvariantViolation(message.into())
                        }),
                    ));
                }
            };
            let epoch_length_blocks = policy
                .map(|policy| policy.epoch_length_blocks().get())
                .filter(|length| {
                    *length
                        >= crate::governance::parliament::MIN_PARLIAMENT_SORTITION_PULSE_EPOCH_LENGTH_BLOCKS_V1
                })
                .ok_or_else(no_native_cadence)?;
            let height = state_transaction.block_height();
            let schedule = state_transaction.world.consensus_schedule();
            let epoch = &schedule
                .ready(height)
                .map_err(|_| no_native_cadence())?
                .epoch;
            if epoch.mode != iroha_data_model::parameter::system::ConsensusMode::Npos
                || epoch.authorization.last_height % epoch_length_blocks != 0
            {
                return Err(no_native_cadence());
            }
            Ok(epoch_length_blocks)
        }
    """, "attempt creation must require both committed NPoS signals: the genesis policy and "
         "an Npos schedule epoch ending on a multiple of its length")
    # Both attempt executors (the baseline proposal table and the hosted SoraFS
    # authority proposal) only read, then delegate to one creation function. The
    # proposal host's writers (`write_status`, `apply_effect`) count as writes.
    writes = (".put_", ".insert(", ".remove(", ".emit_events(", "_mut(",
              ".write_status(", ".apply_effect(")
    create_owner = "    fn create_parliament_host_attempt("
    create = body(world, create_owner, world_path)
    cadence = (
        "letsortition_pulse_epoch_length_blocks="
        "parliament_sortition_pulse_epoch_length_v1(state_transaction)?;"
    )
    require_ordered_once(world_path, create_owner, create, (
        "letproposal_content_id=iroha_data_model::governance::types::ProposalContentId::new("
        "host.fingerprint());",
        "letgovernance_attempt_id=GovernanceAttemptId::derive_v1(proposal_content_id,"
        "attempt_sequence);",
        cadence,
        "crate::governance::parliament::ParliamentAttemptStateV1::"
        "try_new_with_randomness_redraws_before_attempt("
        "iroha_data_model::governance::types::GovernanceAttemptV1{id:governance_attempt_id,"
        "proposal_content_id,sequence:attempt_sequence,risk_tier,"
        "stage:iroha_data_model::governance::types::GovernanceStageV1::Qualification,"
        "status:GovernanceAttemptStatusV1::Active,},"
        "randomness_redraws_before_attempt,PARLIAMENT_GOVERNANCE_POLICY_VERSION_V1,"
        "(state_transaction.gov.parliament_sortition_pulse_delay_blocks,"
        "sortition_pulse_epoch_length_blocks),effect_preimage_hash,expected_head,required_bodies,)"
        ".map_err(parliament_reducer_error)?;",
        "host.write_status(crate::state::GovernanceProposalStatus::Proposed,state_transaction,)?;",
        ".put_parliament_attempt(attempt)",
        ".emit_events(",
    ))
    before_cadence = create[:create.index(cadence)]
    for write in writes:
        if write in before_cadence:
            raise RuntimeError(
                f"{world_path}: the NPoS cadence check must precede every write of attempt "
                f"creation; found {write!r} before it"
            )
    for relative, source, owner, delegation in (
        (world_path, world, "    impl Execute for gov::CreateParliamentGovernanceAttemptV1 {",
         "create_parliament_host_attempt(ParliamentProposalHost::Baseline(proposal_record),"
         "self.attempt_sequence,state_transaction,)}}"),
        (world_host_path, world_host,
         "impl Execute for iroha_data_model::isi::sorafs_authority::"
         "CreateSorafsAuthorityParliamentAttemptV1 {",
         "create_parliament_host_attempt(host,self.attempt_sequence,tx)}}"),
    ):
        executor = body(source, owner, relative)
        if executor.count("create_parliament_host_attempt(") != 1 or not executor.endswith(delegation):
            raise RuntimeError(
                f"{relative}: {owner.strip()} must end by delegating to the one attempt creation"
            )
        for write in writes:
            if write in executor[:-len(delegation)]:
                raise RuntimeError(
                    f"{relative}: {owner.strip()} must not write before attempt creation checks "
                    f"the NPoS cadence; found {write!r}"
                )
    world_code = re.sub(r"\s+", "", production_rust(world))
    # The definition and the baseline executor; the SoraFS executor in the host.
    for relative, code, count in (
        (world_path, world_code, 2),
        (world_host_path, re.sub(r"\s+", "", production_rust(world_host)), 1),
    ):
        if code.count("create_parliament_host_attempt(") != count:
            raise RuntimeError(f"{relative}: attempt creation must keep its closed caller set")
    for token, count in (
        ("parliament_sortition_pulse_epoch_length_v1(", 2),
        (".next_sortition_generation_pulse_height_v1(request_height,beacon_session_id)"
         ".ok_or_else(||{InstructionExecutionError::InvariantViolation(", 2),
    ):
        if world_code.count(token) != count:
            raise RuntimeError(
                f"{world_path}: sortition slots must come from the frozen attempt alone: "
                f"{token!r} occurs {world_code.count(token)} time(s), expected {count}"
            )
    fail_arm = compact_rust(mask_rust(section(
        world,
        "gov::ParliamentLifecycleTransitionV1::FailBodyElectionNoRoster(payload) => {",
        "gov::ParliamentLifecycleTransitionV1::SealBodyRoster(payload) => {",
        world_path,
    )))
    if fail_arm != compact_rust("""
            attempt
                .fail_body_election_no_roster(
                    governance_attempt_id,
                    payload.election_attempt_id,
                    current_height,
                )
                .map_err(parliament_reducer_error)?;
            if attempt.attempt().status
                == iroha_data_model::governance::types::GovernanceAttemptStatusV1::Rejected
            {
                no_result_kind = Some(
                    iroha_data_model::governance::types::ParliamentNoResultKindV1::SortitionRetriesExhausted,
                );
            }
        }
    """):
        raise RuntimeError(
            f"{world_path}: the election failure transition must never consult pulse availability"
        )
    pinned_test(
        world, world_path,
        "fn narrow_confirmation_request_freezes_exact_current_snapshot_and_schedule() {",
        (
            "assert_eq!(request.request_height,request_height);"
            "assert_eq!(Some(request.pulse_height),"
            "attempt.next_sortition_generation_pulse_height_v1(request_height,"
            "BeaconSessionId::for_network_v1(&state_transaction.network_id),));"
            "assert_eq!((request.pulse_height+1)%attempt.sortition_pulse_epoch_length_blocks(),0);"
            "assert!(request.pulse_height>=request_height+attempt.sortition_pulse_delay_blocks());"
            "assert_eq!(request.pulse_height,13);",
            "request.id,request.canonical_id()",
        ),
    )
    for relative, source in (
        (path, reducer), (planner_path, planner), (world_path, world),
        (world_host_path, world_host),
    ):
        require_substitution_path_absent(relative, source)


def require_sortition_retry_liveness(reducer: str) -> None:
    """Bind the model's one-generation retry and terminal audit to the reducer and planner.

    The model's single sortition generation stands for every failed body, so the reducer must
    admit only a retry of every `NoRoster` body (a partial retry could spend the last redraw
    unit and strand another failed body), on a fresh pulse slot whose awaiting requests share
    one snapshot. A later-stage body may exhaust its sortition while an earlier stage is live,
    and the terminal audit must accept that rejection. The driver plan must emit that exact
    retry (but not a futile capacity re-record) and keep only steps whose successor
    persistence accepts.
    """
    path = "crates/iroha_core/src/governance/parliament.rs"

    def code(item: str) -> str:
        return compact_rust(mask_rust(rust_item(reducer, item, path)))

    require_all(
        path,
        code("fn validate_sortition_registration_batch_v1("),
        (
            ".no_roster_sortition_generations_v1().into_keys()",
            "registered_bodies!=failed_bodies",
            "ifself.sortition_generation_slots_v1().contains(&ParliamentPulseSlotV1::new("
            "first.request.beacon_session_id,first.request.pulse_height,)){"
            "returnErr(ParliamentReducerErrorV1::InvalidSortitionPulseSchedule);}",
        ),
    )
    require_all(
        path,
        code("pub fn validate(&self) -> Result<(), ParliamentReducerErrorV1> {"),
        (
            "election.attempt.status==BodyElectionAttemptStatusV1::AwaitingPulse",
            ".entry(slot).or_insert(election.candidate_snapshot_index)"
            "!=election.candidate_snapshot_index",
        ),
    )
    require_all(
        path,
        code("fn no_roster_sortition_generations_v1("),
        (
            "self.active_elections.iter()",
            "self.active_sortition_capacity_failures.iter()",
            "BodyElectionAttemptStatusV1::NoRoster",
        ),
    )
    require_all(
        path,
        code("fn expected_completed_body_count_v1("),
        (
            "BodyInstanceStatusV1::NoResult=>returnOk(index)",
            "self.required_bodies[index..].iter().any(",
        ),
    )
    planner_path = "crates/iroha_core/src/governance/parliament/planner.rs"
    planner = read(planner_path)
    require_all(
        planner_path,
        compact_rust(mask_rust(rust_item(planner, "fn try_due<T>(", planner_path))),
        ("apply(&mutnext).is_err()||next.validate().is_err()",),
    )
    plan = compact_rust(mask_rust(rust_item(planner, "pub fn plan_driver_v1(", planner_path)))
    require_all(
        planner_path,
        plan,
        (
            ".next_sortition_retry_v1(height,logical_beacon,governance,eligible)",
            "letrecords_capacity_evidence=hidden_body_requested"
            "&&!hidden_ballot_population_meets_anonymity_floor_v1(candidate_snapshot.len());",
            "if!records_capacity_evidence&&trial.register_sortition_request_batch(",
            ".is_ok()&&trial.validate().is_ok()",
            "ParliamentLifecycleTransitionV1::RegisterSortitionRequest(",
        ),
    )


def construction_rust_item(source: str, declaration: str, path: str,
                           owner: str | None = None,
                           attributes: tuple[str, ...] = ()) -> str:
    """Locate one reviewed construction item, allowing only its exact attributes.

    Attribute tokens and literals are compared before removing that one item's
    attribute run. The existing owner locator then rejects conditional parents,
    qualifier changes, nested/foreign owners and inner attributes. Semicolon
    declarations are temporarily given an empty body only for that same owner
    check; no source or execution behavior is changed.
    """
    code = mask_rust(source)
    tokens = re.findall(r"[A-Za-z_][A-Za-z_0-9]*|[^\s]", declaration)
    pattern = r"\s*".join(
        rf"\b{re.escape(token)}\b" if re.fullmatch(r"[A-Za-z_][A-Za-z_0-9]*", token)
        else re.escape(token) for token in tokens
    )
    matches = list(re.finditer(pattern, code))
    if len(matches) != 1:
        raise RuntimeError(f"{path}: start construction requires one declaration {declaration!r}")
    # Rust raw identifiers denote the same item. Never ignore a raw live owner
    # while accepting an intact normal-name declaration in a conditional decoy.
    named = re.search(r"\b(fn|struct|mod)\s+([A-Za-z_][A-Za-z_0-9]*)", declaration)
    if named and len(re.findall(
            rf"\b{named[1]}\s+(?:r#)?{re.escape(named[2])}\b", code)) != 1:
        raise RuntimeError(f"{path}: start construction has ambiguous equivalent item names")
    macro = re.search(r"\bmacro_rules\s*!\s*([A-Za-z_][A-Za-z_0-9]*)", declaration)
    if macro and len(re.findall(
            rf"\bmacro_rules\s*!\s*(?:r#)?{re.escape(macro[1])}\b", code)) != 1:
        raise RuntimeError(f"{path}: start construction has ambiguous equivalent macro names")
    start = matches[0].start()
    first, end, actual = start, len(code[:start].rstrip()), []
    while end and code[end - 1] == "]":
        depth, index = 0, end - 1
        while index >= 0:
            depth += (code[index] == "]") - (code[index] == "[")
            if depth == 0:
                break
            index -= 1
        if index < 1 or code[index - 1] != "#":
            break
        first = index - 1
        actual.append(source[first:end])
        end = len(code[:first].rstrip())
    if rust_token_digest(" ".join(reversed(actual))) != rust_token_digest(" ".join(attributes)):
        raise RuntimeError(f"{path}: start construction changed reviewed item attributes")
    located = source[:first] + " " * (start - first) + source[start:]
    if declaration.rstrip().endswith(";"):
        terminal = matches[0].end() - 1
        located = located[:terminal] + "{}" + located[terminal + 1:]
        unconditional_rust_item(located, declaration.rstrip()[:-1], path, owner)
        return source[start:matches[0].end()]
    return unconditional_rust_item(located, declaration, path, owner)


def require_block_start_construction(state: str) -> None:
    """Bind exact acquired/executing owners and conditional replacement custody.

    This conservative source check pins complete reviewed items with literal-
    preserving tokens. The conditional DA notification owner has the same exact
    test/core-tests/bench predicate at creation, transfer and retirement. All
    ordinary World/membership/Cell/hash owners and joint retirement remain
    unconditional. These are structural obligations, not native qualification.
    """
    state_path = "crates/iroha_core/src/state.rs"
    path = "crates/iroha_core/src/state/state_block_construction.rs"
    acquisition_path = "crates/iroha_core/src/state/canonical_runtime/acquisition.rs"
    runtime_path = "crates/iroha_core/src/state/canonical_runtime.rs"
    policy_path = "crates/iroha_core/src/state/canonical_runtime/static_policy.rs"
    hydration_path = "crates/iroha_core/src/state/da_hydration.rs"
    module_lint = "#![allow(clippy::items_after_statements, clippy::used_underscore_binding)]"
    if state.count(module_lint) != 1:
        raise RuntimeError(f"{state_path}: start construction changed reviewed module lint")
    sources = {state_path: state.replace(module_lint, "", 1),
               path: read(path), acquisition_path: read(acquisition_path),
               runtime_path: read(runtime_path), hydration_path: read(hydration_path),
               policy_path: read(policy_path)}
    gate = '#[cfg(any(test, feature = "iroha-core-tests", feature = "bench"))]'
    lint = '''#[expect(clippy::large_types_passed_by_value,
        reason = "the acquired block owns the supplied header independently of its caller")]'''
    replacement_lint = '''#[expect(clippy::large_types_passed_by_value,
        reason = "the replacement block owns the supplied header independently of its caller")]'''
    fields_lint = '''#[expect(clippy::struct_excessive_bools,
        reason = "Independent block journals retain their own completion and refusal observations")]'''
    # Pin the defining module routes as actual top-level declarations. An intact
    # path spelling below cfg(any()), a macro or another module is not a route.
    for location, declaration, attributes in (
        (state_path, "mod state_block_construction;", ('#[path = "state/state_block_construction.rs"]',)),
        (state_path, "mod canonical_runtime;", ()),
        (state_path, "mod da_hydration;", ()),
        (runtime_path, "mod acquisition;", ('#[path = "canonical_runtime/acquisition.rs"]',)),
        (runtime_path, "pub(super) use acquisition::{AcquiredRuntimeBlock, AcquiredRuntimeBlockFields};", ()),
        (runtime_path, "mod static_policy;", ()),
        (runtime_path, "pub use static_policy::StaticExecutionPolicy;", ()),
    ):
        construction_rust_item(sources[location], declaration, location, attributes=attributes)

    # Full-item pins prevent early returns, extra effects, shadowed bindings and
    # intact handoff text hidden inside a conditional. The macro pin includes the
    # matching acquired-field declaration/init cfg and original release order;
    # its invocation binds exactly the original four State Cell sources.
    # Each block starts with an empty FASTPQ transfer digest cache, no signed
    # genesis foundation, no Network signature receipts and an empty slash journal.
    owners = (
        (path, "pub(super) fn construct_acquired_block<'state, R>(", "impl State", (lint,),
         "original writers and armed continuation", "bd6c41e88ad890b5c3fcbe277edd2dee49dfed42c273d573e361130202fd9897"),
        (path, "fn finish_state_block_construction<R>(", None, ("#[inline(never)]",),
         "bounded borrowed finish", "aa4f6e7dd39969dd98751ac40f7f1b87bd4664a960a937cd8ccadc99487831b1"),
        (acquisition_path, "macro_rules! runtime_cells", None, (),
         "original acquisition field and release inventory", "5aa79ff60434f078f739dd2d6afec96b9dd2fafe7935a8e0f685e46085965ca2"),
        (acquisition_path, "runtime_cells! {", None, (),
         "original four Cell sources", "f9ba176bbbc91b965a3d867296e37fcc62c3ccf5479e507fe5b20919b565821d"),
        (acquisition_path, "pub(in crate::state) struct AcquiredRuntimeBlock<'state>", None, (),
         "original acquisition target and field custody", "b34075a2f01296fb6cf8270ae66fba518214d00650e3c4873d86f417cd9329ad"),
        (acquisition_path, "impl<'state> AcquiredRuntimeBlock<'state>", None, (),
         "same-State rewind owner and one-shot field transfer", "5204fed5625dcfe0161bc6af8807f595270a8730383a9a0426d32e39b000207c"),
        (acquisition_path, "impl Drop for AcquiredRuntimeBlock<'_>", None, (),
         "original acquisition retirement", "8b8b13aa7aa4be8c2b2468e72e3a946b2912dc4215e4937f20bcfbe741c1ba0b"),
        (hydration_path, "pub(super) struct DaRewindReleases<'state>", None, (gate,),
         "conditional original rewind owner", "d7723d392ad6aabb7360677f49a52d598c2f5b753fec29d0dcf1fce13cf4df85"),
        (hydration_path, "impl<'state> DaRewindReleases<'state>", None, (gate,),
         "conditional original rewind sources", "2154aecc0c638b4f0fdf7d8ae636cd20746dd373a1360d6b30355df3dd683ac1"),
        (hydration_path, "pub(super) fn rewind_da_indexes_to_height_with_releases(", "impl State", (gate,),
         "borrowed original rewind kernel", "39db8f45edd603db73f72e9aba6ff2958f1c3b9497415cf71106afaaad11560a"),
        (state_path, "pub struct StateBlock<'state>", None, (),
         "original armed State owner", "ee7a37d3566f8a3fad4f005953b388cb00aeb4324a49d8243cfb5c0e755b3cd9"),
        (state_path, "pub struct StateBlockFields<'state>", None, (fields_lint,),
         "original armed State owner fields and paired cfg", "0bb6d22c51a9fc4f6f0a1d18bdc51314215612b971cd9b8f6d819b328a223fef"),
        (state_path, "fn from_fields(", "impl<'state> StateBlock<'state>", (),
         "original armed State owner", "098683d5a1eef932becc2dc383c875f30a3bea4b6f2dcebb15bc3022b8cd21ce"),
        (state_path, "impl mv::BlockRetirement for StateBlock<'_>", None, (),
         "original armed State owner writer retirement", "2e13183a5b1d2bf71b0e24ebe42df5cecc2f97025d4930b9a9c8f0be410b53e1"),
        (state_path, "impl Drop for StateBlock<'_>", None, (),
         "original armed State owner refund and notice order", "777282508d62d77ce46bdcf1b6bd52824be655d44dab69a9b92940e3e89866ba"),
        # The replacement shares the ordinary carrier's pre-acquisition reservation.
        # It still authenticates against the acquired predecessor before DA rewind.
        (state_path, "fn block_and_revert_with_pristine_carrier_stage_inner<E: std::fmt::Debug>(",
         "impl State", (replacement_lint, gate),
         "conditional replacement acquisition and handoff", "f063f687b16720f400975d913a091dc2b48dbf1c0d4025de182566778997d186"),
    )
    for location, declaration, owner, attributes, obligation, expected in owners:
        item = construction_rust_item(sources[location], declaration, location, owner, attributes)
        if rust_token_digest(item) != expected:
            raise RuntimeError(f"{location}: start construction changed {obligation}")
    # Item tokens alone do not resolve names: a new import/type alias or later
    # macro definition can change an otherwise identical body. These five
    # defining modules are therefore pinned in full, including every import,
    # macro and module item, rather than normalizing arbitrary binding surfaces.
    # Changes anywhere in these small sources require another scoped review.
    # This still trusts the surrounding Rust crate/dependency resolver/compiler;
    # it is not a complete semantic proof of arbitrary Rust programs.
    for location, expected in (
        (path, "134e64f1d29b7d4932f47cd5539aab2dac956da8e766f336a964a68cd97b89b9"),
        # The status projection takes the same World parameters directly.
        # Block construction and its acquired owners are unchanged.
        (runtime_path, "770e88992257a03184373d5fdcc9099addbc6d16052931e647bb4db8bf535aa0"),
        (policy_path, "cb1254ebf9560191d283805b3bd89f3f7369cd4216b56f9596648b69e6ffc00a"),
        (acquisition_path, "6a64d3d0231415fc30520a2a1d4466964e5ffd0f7470aff7f375fabc1649223c"),
        # Proposal readiness uses try_read(). Without a portable checkpoint,
        # only the audited Taira prefix can omit body reads. Kura has ruled
        # out both DA hashes and hydration still checks every archived hash
        # against State. Later bodies retain both certified bundle checks.
        (hydration_path, "ab715507efde81c16d6fb67c67be6b31967ec14656346361ac5022f70f3b1313"),
    ):
        if rust_token_digest(sources[location]) != expected:
            raise RuntimeError(f"{location}: start construction changed its defining module tokens")


def torii_without_reviewed_lint_attributes(source: str) -> str:
    """Remove only the two reviewed leading Torii lint attributes for ownership checks.

    The complete literal-preserving attribute tokens are pinned before removal.
    New inner cfg/allow attributes, non-leading attributes, altered conditions or
    additional code refuse. No general attribute stripping is performed.
    """
    path = "crates/iroha_torii/src/lib.rs"
    code = mask_rust(source)
    spans: list[tuple[int, int]] = []
    end = 0
    for match in re.finditer(r"#\s*!\s*\[", code):
        if code[end:match.start()].strip():
            raise RuntimeError(f"{path}: Torii exposure has non-leading inner attributes")
        depth, end = 1, match.end()
        while end < len(code) and depth:
            depth += (code[end] == "[") - (code[end] == "]")
            end += 1
        if depth:
            raise RuntimeError(f"{path}: Torii exposure has an unclosed inner attribute")
        spans.append((match.start(), end))
    attributes = " ".join(source[start:end] for start, end in spans)
    if rust_token_digest(attributes) != "ddf2d74124e2b0448b3c08b09a3c2df581bff953c013b5e1234e9dca3f822d69":
        raise RuntimeError(f"{path}: Torii exposure changed reviewed leading lint attributes")
    located = list(source)
    for start, end in spans:
        located[start:end] = " " * (end - start)
    return "".join(located)


RETIRED_TORII_RELEASE_PATH = "crates/iroha_torii/src/parliament_tle_release.rs"
PARLIAMENT_EXPOSURE_PATHS = (
    "crates/iroha_torii/src/lib.rs", "crates/iroha_torii/src/gov.rs",
    "crates/iroha_torii_shared/src/route_catalog.rs", "crates/irohad/src/main.rs",
    "crates/irohad/src/main/runtime_deps.rs",
)
PARLIAMENT_PUBLIC_ROUTES = (
    ("ATTEMPT_DRAFT", "attempt_draft", "app_signed_post", "attempts/draft", "attempt.draft"),
    ("ATTEMPT_READ", "attempt_read", "app_signed_get", "attempts/{governance_attempt_id}", "attempt.read"),
    ("ATTEMPT_PLAN", "attempt_plan", "app_signed_get", "attempts/{governance_attempt_id}/plan", "attempt.plan"),
    ("TRANSITION_DRAFT", "transition_draft", "app_signed_post", "transitions/draft", "transition.draft"),
)
# The account's own list. Its handler takes the caller from the verified request, never from input.
PARLIAMENT_ACCOUNT_LIST = (
    "ATTEMPTS_LIST", "gov::account_reads::handle_parliament_attempts", "app_signed_get", "attempts",
    "attempt.list",
)
PARLIAMENT_ACCOUNT_LIST_PATH = "crates/iroha_torii/src/gov/account_reads.rs"
PARLIAMENT_ACCOUNT_LIST_DIGEST = "b8a7fbca026bb43003ee444997d603fa40f5552ec62c8218289f91449f9ccb8d"


ANONYMOUS_BALLOT_PUBLIC_ROUTES = (
    ("SUBMIT", "governance.anonymous_ballot.submit", "/v1/gov/anonymous-ballots",
     "handler_gov_anonymous_ballot_submit"),
    ("POLL_SUBMIT", "governance.application_poll.submit", "/v1/gov/anonymous-ballots/polls",
     "handler_gov_application_ballot_submit"),
)
# Public evidence reads of the family: (tag, operation, path, Torii handler, projection owner).
# No read takes a credential, a seat, an assignment or a nullifier as a selector.
ANONYMOUS_BALLOT_PUBLIC_READS = (
    ("BOARD_READ", "governance.anonymous_ballot.board.read",
     "/v1/gov/anonymous-ballots/boards/{scope}",
     "handler_gov_anonymous_ballot_board_read", "handle_gov_anonymous_ballot_board_read"),
    ("POLL_READ", "governance.application_poll.read",
     "/v1/gov/anonymous-ballots/polls/{session}",
     "handler_gov_application_poll_read", "project"),
    ("POLL_PAGE_READ", "governance.application_poll.page.read",
     "/v1/gov/anonymous-ballots/polls/{session}/pages/{page}",
     "handler_gov_application_poll_page_read", "page"),
    ("ATTEMPT_READ", "governance.anonymous_ballot.attempt.read",
     "/v1/gov/anonymous-ballots/attempts/{governance_attempt_id}",
     "handler_gov_anonymous_parliament_attempt_read", "handle_gov_anonymous_parliament_attempt_read"),
)
# What an account- and session-free handler never names: a caller credential, a caller address,
# the ordinary transaction permit or its per-token accounting.
ANONYMOUS_BALLOT_HANDLER_FORBIDDEN = (
    "validate_api_token", "authenticated_principal", "tx_preauth_rate_limiter",
    "transaction_ingress_compute_inflight", "try_acquire_transaction_ingress_compute",
    "HeaderMap", "remote_addr", "RemoteAddr", "ConnectInfo", "cookie", "authorization",
)
ANONYMOUS_BALLOT_UNADDRESSED_BODY_READ = re.compile(
    r"(?<=\bread_unverified_body)\(\s*&app,\s*&HeaderMap::new\(\),\s*request\.into_body\(\),"
)


def require_anonymous_ballot_public_route() -> None:
    """Pin the anonymous family's public surface: two account- and session-free submission routes.

    The baseline `/v1/gov/parliament/*` set stays pinned by
    `require_retired_parliament_release_exposure`. This rule keeps the anonymous family's own
    route set exact, its admission class proof-based and unauthenticated, its handler free of
    caller credentials and ordinary transaction permits, and the account-authenticated
    entrypoint route closed to ballots. It checks source structure only: it does not qualify
    the proof profile, the ingress bounds or any anonymity transport.
    """
    catalog_path = "crates/iroha_torii_shared/src/route_catalog.rs"
    torii_path = "crates/iroha_torii/src/lib.rs"
    catalog, torii = read(catalog_path), read(torii_path)
    routes = {row[0]: row[2] for row in ANONYMOUS_BALLOT_PUBLIC_ROUTES + ANONYMOUS_BALLOT_PUBLIC_READS}
    declarations = ("SUBMIT", "POLL_SUBMIT", "BOARD_READ", "POLL_READ", "POLL_PAGE_READ", "ATTEMPT_READ")
    catalog_code = mask_rust(catalog)
    catalog_text = strip_rust_comments(catalog)
    torii_code = compact_rust(mask_rust(torii))
    found = tuple(re.findall(r"\bGOV_(?:ANONYMOUS_BALLOT|APPLICATION_POLL)_[A-Z_]+\b", catalog_code))
    if (set(routes) != set(declarations)
            or found != tuple("GOV_ANONYMOUS_BALLOT_" + tag for tag in declarations * 2)):
        raise RuntimeError(f"{catalog_path}: anonymous-ballot route definition/registry set changed")
    paths = tuple(re.findall(r'"(/v1/gov/anonymous-ballots[^"\n]*)"', catalog_text))
    if paths != tuple(routes[tag] for tag in declarations):
        raise RuntimeError(f"{catalog_path}: anonymous-ballot route path set changed")
    draft_rows = (("ATTEMPT", "attempts"), ("TRANSITION", "transitions"), ("CREDENTIAL", "credentials"))
    compact_catalog = compact_rust(catalog_text)
    draft_ids = tuple("GOV_ANONYMOUS_PARLIAMENT_" + tag + "_DRAFT" for tag, _ in draft_rows)
    observed = tuple(re.findall(r"\bGOV_ANONYMOUS_PARLIAMENT_[A-Z_]+\b", catalog_code))
    if observed != draft_ids + draft_ids:
        raise RuntimeError(f"{catalog_path}: authenticated anonymous Parliament draft set changed")
    for (tag, segment), descriptor_id in zip(draft_rows, draft_ids):
        owner = tag.lower()
        path = f"/v1/gov/anonymous-parliament/{segment}/draft"
        descriptor = (f'pub const {descriptor_id}: RouteDescriptor = app_signed_post('
                      f'"governance.anonymous_parliament.{owner}.draft", "{path}", );')
        mount = (f"{descriptor_id} => canonical_account_post(gov::anonymous_drafts::{owner}, "
                 "app_state, runtime_governance_body_limit);")
        if (compact_catalog.count(compact_rust(descriptor)) != 1
                or torii_code.count(compact_rust(mount)) != 1):
            raise RuntimeError(f"{torii_path}: {descriptor_id} requires its bounded authenticated mount")
    gov_path = "crates/iroha_torii/src/gov.rs"
    gov = read(gov_path)
    for tag, operation, path, handler, owner in ANONYMOUS_BALLOT_PUBLIC_READS:
        projections = "NONE" if tag in ("POLL_READ", "POLL_PAGE_READ") else "OPENAPI_AND_SDK"
        matches = list(re.finditer(rf"\bpub\s+const\s+GOV_ANONYMOUS_BALLOT_{tag}\s*:", mask_rust(catalog)))
        if len(matches) != 1:
            raise RuntimeError(f"{catalog_path}: anonymous-ballot {tag} descriptor is not unique")
        start = matches[0].start()
        descriptor = compact_rust(strip_rust_comments(catalog[start:catalog.index(";", start) + 1]))
        expected = compact_rust(
            f"pub const GOV_ANONYMOUS_BALLOT_{tag}: RouteDescriptor = RouteDescriptor::new("
            f'"{operation}", HttpMethod::Get, "{path}", ApiSurface::Public, Listener::Torii, '
            "RouteEffect::ReadOnly, AdmissionPolicy::Public,)"
            '.with_feature_gate(FeatureGate::Feature("app_api"))'
            f".with_projections(RouteProjections::{projections});"
        )
        if descriptor != expected:
            raise RuntimeError(f"{catalog_path}: anonymous-ballot {tag} descriptor changed")
        mount = f"GOV_ANONYMOUS_BALLOT_{tag} => public_get({handler});"
        if torii_code.count(compact_rust(mount)) != 1:
            raise RuntimeError(f"{torii_path}: anonymous-ballot {tag} mount changed")
        # The projection is the whole committed record of one public key: no secret material,
        # and no request field beyond the path parameter selects anything.
        if tag in ("POLL_READ", "POLL_PAGE_READ"):
            caller = compact_rust(mask_rust(rust_item(torii, f"async fn {handler}(", torii_path)))
            body = compact_rust(mask_rust(rust_item(torii, "async fn read_poll(", torii_path)))
            selector, forwarding = (("AxPath(session):AxPath<String>", "session,None")
                                    if tag == "POLL_READ" else
                                    ("AxPath((session,page)):AxPath<(String,u8)>", "session,Some(page)"))
            if (caller.count("AxPath(") != 1 or selector not in caller
                    or f"read_poll(app,headers,remote,socket,{forwarding}).await" not in caller
                    or caller.count("axum::Extension(socket):axum::Extension<PollSocket>") != 1
                    or caller.count("Extension<") != 1
                    or "Extension<" in body or any(field in body+caller for field in ("Query<", "Json<"))
                    or "letview=app.state.query_view();" not in body
                    or "view.authenticated_query_ledger_time_ms()" not in body
                    or ("let(pool,seconds)=ifpage.is_some(){(Arc::clone(&app.application_poll_page_inflight),60)}"
                        "else{(Arc::clone(&app.application_poll_read_inflight),20)};") not in body
                    or "letpermit=pool.try_acquire_owned()" not in body
                    or "letdeadline=socket.arm(tokio::time::Instant::now()+Duration::from_secs(seconds));" not in body
                    or "Bytes::from_owner(PollResponse{data,_deadline:deadline,_permit:permit,})" not in body
                    or "application_poll_page_inflight: Arc::new(tokio::sync::Semaphore::new(4))" not in torii
                    or "application_poll_read_inflight: Arc::new(tokio::sync::Semaphore::new(16))" not in torii
                    or "let expired = poll_expired.notified();" not in torii
                    or "() = expired => Ok(())" not in torii
                    or "anonymous_ballot_ingress_inflight" in body
                    or "application_poll::project(view.world(),id,now,view.height()asu64)" not in body
                    or "application_poll::page(&view,id,usize::from(number))" not in body):
                raise RuntimeError(f"{torii_path}: application poll must read one committed session")
            poll_path = "crates/iroha_core/src/governance/application_poll.rs"
            poll = read(poll_path)
            history_path = poll_path[:-3]+"/history.rs"
            history = read(history_path)
            projection = compact_rust(mask_rust(rust_item(history, "pub fn project(", history_path)))
            page = compact_rust(mask_rust(rust_item(history, "pub fn page(", history_path)))
            if ("Poll::decode(session,bytes)" not in projection
                    or "in&poll.entries{" not in projection or "hex::encode(seat.1)" not in projection
                    or "seat.0" in projection or "proof.as_bytes()" in projection
                    or "votes.chunks(PAGE).nth(number)" not in page
                    or page.count("history.authenticated_execution(at)") != 2
                    or "digest(&[frame.as_bytes()])" not in page
                    or "constPAGE:usize=2;" not in compact_rust(mask_rust(history))
                    or "seats.len()>LIMIT||entries.len()>seats.len()" not in compact_rust(mask_rust(poll))
                    or "constLIMIT:usize=100;" not in compact_rust(mask_rust(poll))):
                raise RuntimeError(f"{poll_path}: application poll must project bounded public records")
            continue
        projection = mask_rust(rust_item(gov, f"pub fn {owner}(", gov_path))
        signature = compact_rust(projection[:projection.index("{")])
        if not re.fullmatch(
            rf"pubfn{owner}\(state:&iroha_core::state::State,[a-z_]+:&str,?\)->Result<Vec<u8>,crate::Error>",
            signature,
        ):
            raise RuntimeError(f"{gov_path}: {owner} takes more than its one public path parameter")
        if "state.query_view()" not in projection or "to_bytes_bounded" not in projection:
            raise RuntimeError(f"{gov_path}: {owner} must project one bounded committed record")
        for forbidden in ("secret", "CredentialHandle", "nullifier", "assignment_id", "account"):
            if re.search(rf"\b{forbidden}\b", projection):
                raise RuntimeError(f"{gov_path}: {owner} names {forbidden}")
    # The shared reader charges the client address that its header map names. Both routes
    # must pass an empty map, and may name HeaderMap for nothing else.
    submission = mask_rust(rust_item(torii, "async fn submit_anonymous_ballot(", torii_path))
    submission, readers = ANONYMOUS_BALLOT_UNADDRESSED_BODY_READ.subn("(", submission)
    if readers != 1 or len(re.findall(r"\bread_\w*body\w*", submission)) != 1:
        raise RuntimeError(
            f"{torii_path}: submit_anonymous_ballot must read its body once, without a caller address")
    shares = mask_rust(rust_item(torii, "impl BallotIngressShares {", torii_path))
    for tag, operation, path, handler in ANONYMOUS_BALLOT_PUBLIC_ROUTES:
        projections = "NONE" if tag == "POLL_SUBMIT" else "OPENAPI_AND_SDK"
        matches = list(re.finditer(rf"\bpub\s+const\s+GOV_ANONYMOUS_BALLOT_{tag}\s*:", mask_rust(catalog)))
        if len(matches) != 1:
            raise RuntimeError(f"{catalog_path}: anonymous-ballot {tag} descriptor is not unique")
        start = matches[0].start()
        descriptor = compact_rust(strip_rust_comments(catalog[start:catalog.index(";", start) + 1]))
        expected = compact_rust(
            f"pub const GOV_ANONYMOUS_BALLOT_{tag}: RouteDescriptor = RouteDescriptor::new("
            f'"{operation}", HttpMethod::Post, "{path}", ApiSurface::Public, Listener::Torii, '
            "RouteEffect::Mutation, AdmissionPolicy::AnonymousBallotProof,)"
            ".with_authentication(AuthenticationPolicy::Unauthenticated)"
            '.with_feature_gate(FeatureGate::Feature("app_api"))'
            f".with_projections(RouteProjections::{projections})"
            ".with_cors_options(true);"
        )
        if descriptor != expected:
            raise RuntimeError(f"{catalog_path}: anonymous-ballot {tag} descriptor changed")
        mount = (f"GOV_ANONYMOUS_BALLOT_{tag} => limited_unauthenticated_post("
                 f"{handler}, anonymous_ballot_body_limit);")
        if torii_code.count(compact_rust(mount)) != 1:
            raise RuntimeError(f"{torii_path}: anonymous-ballot {tag} mount changed")
        wrapper = mask_rust(rust_item(torii, f"async fn {handler}(", torii_path))
        route_class = "true" if tag == "POLL_SUBMIT" else "false"
        exact = compact_rust(
            f"async fn {handler}(State(app): State<SharedAppState>, request: axum::http::Request<Body>,)"
            f" -> Result<Response, Error> {{ submit_anonymous_ballot(app, request, {route_class}).await }}"
        )
        if compact_rust(wrapper) != exact:
            raise RuntimeError(f"{torii_path}: anonymous-ballot {tag} class changed")
        for forbidden in ANONYMOUS_BALLOT_HANDLER_FORBIDDEN:
            if re.search(rf"\b{re.escape(forbidden)}\b", submission + shares):
                raise RuntimeError(
                    f"{torii_path}: {handler} reads a caller credential or an ordinary permit: {forbidden}"
                )
    flow = compact_rust(submission)
    steps = (
        "BallotAdmission::for_ingress(&app.state.world)",
        "(BallotAdmission::Mixed,_)=>Some(",
        "app.ballot_ingress_shares.acquire(application)",
        "app.anonymous_ballot_rate_limiter.allow(ANONYMOUS_BALLOT_INGRESS_RATE_KEY)",
        "ifapp.anonymous_ballot_ingress_inflight.available_permits()==0{returnErr(throttled());}",
        "read_unverified_body(app.anonymous_ballot_max_body_bytes,DEFAULT_ROUTE_TIMEOUT,)",
        "app.anonymous_ballot_ingress_inflight.clone().acquire_owned()",
        "let_class_permit=class_permit;",
        "ifBallotAdmission::of(view.world())!=mode",
        "ifBallotAdmission::is_application_scope(view.world(),&scope)!=application",
        "worker_app.queue.push(accepted,view)",
    )
    if any(flow.count(step) != 1 for step in steps) or list(map(flow.index, steps)) != sorted(map(flow.index, steps)):
        raise RuntimeError(f"{torii_path}: anonymous-ballot class or aggregate bound changed")
    for required in ("applications:share(jobs/2,rate/2,burst/2)",
                     "parliament:share(jobs.div_ceil(2),rate.div_ceil(2),burst.div_ceil(2))",
                     "ifapplication{&self.applications}else{&self.parliament}",
                     "share.inflight.clone().try_acquire_owned()",
                     "share.rate.allow(ANONYMOUS_BALLOT_INGRESS_RATE_KEY)"):
        if compact_rust(shares).count(required) != 1:
            raise RuntimeError(f"{torii_path}: anonymous-ballot ingress partition changed")
    entrypoint = compact_rust(strip_rust_comments(
        rust_item(torii, "async fn handler_post_transaction_entrypoint(", torii_path)))
    refusal = compact_rust(
        "if matches!(transaction, TransactionEntrypoint::AnonymousBallot(_)) {"
        "return Err(Error::AppQueryValidation {"
        'code: "anonymous_ballot_route_required",'
    )
    token = compact_rust("validate_api_token(app.as_ref(), &headers)")
    if (entrypoint.count(refusal) != 1 or entrypoint.count(token) != 1
            or entrypoint.index(refusal) > entrypoint.index(token)):
        raise RuntimeError(
            f"{torii_path}: the account-authenticated entrypoint route must refuse a ballot before any token"
        )
    gate = compact_rust(strip_rust_comments(rust_item(torii, "async fn enforce_api_token(", torii_path)))
    bypass = compact_rust(
        "if !app.is_private_root() && is_anonymous_ballot_submission_route(&req) {"
        "return Ok(next.run(req).await); }"
    )
    if gate.count(bypass) != 1:
        raise RuntimeError(f"{torii_path}: the anonymous-ballot listener-token exemption changed")
    predicate = compact_rust(strip_rust_comments(
        rust_item(torii, "fn is_anonymous_ballot_submission_metadata(", torii_path)))
    if predicate != compact_rust(
        "fn is_anonymous_ballot_submission_metadata(route: &MatchedRouteMetadata) -> bool {"
        "route.stable_route_id() == "
        "route_catalog::runtime_governance::GOV_ANONYMOUS_BALLOT_SUBMIT.stable_route_id()"
        "|| route.stable_route_id() == "
        "route_catalog::runtime_governance::GOV_ANONYMOUS_BALLOT_POLL_SUBMIT.stable_route_id() }"
    ):
        raise RuntimeError(f"{torii_path}: the anonymous-ballot route predicate changed")


def require_retired_parliament_release_exposure() -> None:
    """Keep the removed public TLE corridor absent from its original exposure owners.

    The exact current Parliament route set, registered handlers and daemon Torii
    dependency builder are checked, including renamed/inlined edits there. This
    is scoped source structure, not universal absence of an equivalent program,
    proof of native execution, or anonymous-ballot integration. Independent Core
    TLE authorization and consensus-native beacon checks remain mandatory.
    """
    require_path_absent(RETIRED_TORII_RELEASE_PATH)
    sources = {path: read(path) for path in PARLIAMENT_EXPOSURE_PATHS}
    for path, source in sources.items():
        code = mask_rust(source)
        if re.search(r"\b(?:[A-Za-z_0-9]*parliament_tle_[A-Za-z_0-9]*|"
                     r"[A-Za-z_0-9]*ParliamentTle[A-Za-z_0-9]*)\b", code):
            raise RuntimeError(f"{path}: retired public Parliament TLE exposure returned")
        if re.search(r'/v1/gov/parliament/ballots/[^"\n]*', strip_rust_comments(source)):
            raise RuntimeError(f"{path}: retired public Parliament ballot route returned")
    torii_path, gov_path, catalog_path, daemon_path, _ = PARLIAMENT_EXPOSURE_PATHS
    torii, gov, catalog, daemon = (sources[p] for p in PARLIAMENT_EXPOSURE_PATHS[:4])
    require_identifiers_absent(torii_path, mask_rust(torii), RETIRED_TIMED_OVN_TORII_IDENTIFIERS)
    require_identifiers_absent(catalog_path, mask_rust(catalog), RETIRED_TIMED_OVN_ROUTE_DESCRIPTORS)
    located_torii = torii_without_reviewed_lint_attributes(torii)
    lint = "#![allow(unexpected_cfgs)]"
    if gov.count(lint) != 1:
        raise RuntimeError(f"{gov_path}: current Parliament module lint changed")
    located_gov = gov.replace(lint, "", 1)
    # Both generic creators delegate the economic-mandate refusal. Bind its
    # implementation as well as both calls before a draft can be returned.
    anonymous_path = "crates/iroha_torii/src/gov/anonymous_drafts.rs"
    for path, source, header, pin in (
        (gov_path, located_gov, "fn reject_economic_draft(",
         "bbe21d18f66a75f586fbb0863b7a3040d7c6ee75e2be13231b0278b2988545f5"),
        (anonymous_path, read(anonymous_path), "pub(crate) async fn attempt(",
         "f8e962777ec6da960eeaf0f91a0ee308758416e1431eb74c358b30cfd5c2f483"),
    ):
        if rust_token_digest(construction_rust_item(source, header, path)) != pin:
            raise RuntimeError(f"{path}: Parliament draft proposal checks changed")
    public_rows = (*PARLIAMENT_PUBLIC_ROUTES, PARLIAMENT_ACCOUNT_LIST)
    expected_ids = tuple("GOV_PARLIAMENT_" + row[0] for row in public_rows)
    found_ids = tuple(re.findall(r"\bGOV_PARLIAMENT_[A-Z_]+\b", mask_rust(catalog)))
    if found_ids != expected_ids + expected_ids:
        raise RuntimeError(f"{catalog_path}: current Parliament route definition/registry set changed")
    if tuple(re.findall(r"\bGOV_PARLIAMENT_[A-Z_]+\b", mask_rust(torii))) != expected_ids:
        raise RuntimeError(f"{torii_path}: current Parliament route registration set changed")
    expected_paths = tuple('/v1/gov/parliament/' + row[3] for row in public_rows)
    actual_paths = tuple(re.findall(r'"(/v1/gov/parliament/[^"\n]*)"', strip_rust_comments(catalog)))
    if actual_paths != expected_paths:
        raise RuntimeError(f"{catalog_path}: current Parliament route path set changed")
    handler_pins = (
        # Drafts reject producer-finance mandates before checking JSON precision.
        ("f3368e5759a111d1fc7345b59ec62dde64d061aa2452a8ab549923e950222bea", "cce9083abb7673f6dd75ad287f8e690be41ea2f00451c0fe603a905b914439ec"),
        ("ebab8d0b25d5b1e220eb54bfcc4bdf6e5a499bf1ae392025bf445c25adf81611", "3aa253c10544d5d3cafb896276ad9e9b045b583f44b6eff0c7464fe1cdc42eb6"),
        ("53304c10dfd3ac9fb3defe2b9a26cbfd64ad11b447c47eaa9aa5a280f144c594", "4cf9d6c3c2b0116783c9699dcad8aea8e607903576b02cd6b718a58c7b0182e9"),
        ("27c316273576b5c4bcd15fa8c9b9c89cb06b81caa02080b01a9e4e39e497f0e7", "39c01c9a6e45176df47b719159988730ce368e9f69cc3e0ac156a19658c9f172"),
    )
    for row, pins in zip(public_rows, (*handler_pins, None)):
        tag, name, method, suffix, operation = row
        # A descriptor is a semicolon-terminated value, not a brace-owned item.
        # Locate its exact value and check its original enclosing owner using an
        # empty-body stand-in, as construction_rust_item does for module routes.
        declaration = "pub const GOV_PARLIAMENT_" + tag + ":"
        matches = list(re.finditer(
            rf"\bpub\s+const\s+GOV_PARLIAMENT_{tag}\s*:", mask_rust(catalog),
        ))
        if len(matches) != 1:
            raise RuntimeError(f"{catalog_path}: Parliament route descriptor owner changed: {tag}")
        start = matches[0].start()
        end = mask_rust(catalog).find(";", matches[0].end())
        if end == -1:
            raise RuntimeError(f"{catalog_path}: Parliament route descriptor is unterminated: {tag}")
        descriptor = catalog[start:end + 1]
        located = catalog[:matches[0].end()] + " {}" + catalog[end + 1:]
        construction_rust_item(located, declaration, catalog_path, "pub mod runtime_governance")
        expected = (f'pub const GOV_PARLIAMENT_{tag}: RouteDescriptor = {method}('
                    f'"governance.parliament.{operation}", "/v1/gov/parliament/{suffix}", );')
        if rust_token_digest(descriptor) != rust_token_digest(expected):
            raise RuntimeError(f"{catalog_path}: Parliament route descriptor changed: {tag}")
        verb = "post" if method.endswith("post") else "get"
        limit = "runtime_governance_body_limit" if verb == "post" else "0"
        handler = name if pins is None else f"handler_gov_parliament_{name}"
        route = f"GOV_PARLIAMENT_{tag}=>canonical_account_{verb}({handler},app_state,{limit});"
        require_ordered_once(torii_path, "Parliament route registration", compact_rust(mask_rust(torii)), (route,))
        if pins is None:
            item = construction_rust_item(
                read(PARLIAMENT_ACCOUNT_LIST_PATH), "pub async fn handle_parliament_attempts(",
                PARLIAMENT_ACCOUNT_LIST_PATH)
            if rust_token_digest(item) != PARLIAMENT_ACCOUNT_LIST_DIGEST:
                raise RuntimeError(f"{PARLIAMENT_ACCOUNT_LIST_PATH}: Parliament list handler changed")
            continue
        for path, source, prefix, attrs, pin in (
            (torii_path, located_torii, "async fn handler_gov_parliament_", ('#[cfg(feature = "app_api")]',), pins[0]),
            (gov_path, located_gov, "pub async fn handle_gov_parliament_", (), pins[1]),
        ):
            item = construction_rust_item(source, prefix + name + "(", path, attributes=attrs)
            if rust_token_digest(item) != pin:
                raise RuntimeError(f"{path}: current Parliament handler body changed: {name}")
    startup = rust_item(daemon, "async fn activate_with_runtime_deps(", daemon_path)
    builder = rust_item(startup, "let runtime_deps = (|| {", daemon_path)
    # BLS-normal and ML-DSA-65 nodes use their own key for both private
    # settlement signers. The builder installs no Parliament share provider.
    if (compact_rust(mask_rust(startup)).count("letruntime_deps=(||{") != 1
            or rust_token_digest(builder) != "4b2d9d93cab975f812570a11edf7485432adb219992a4f91b49f64d8f83cebd9"
            or not compact_rust(mask_rust(startup[startup.index(builder) + len(builder):])).startswith(")();letqueue_backpressure=")):
        raise RuntimeError(f"{daemon_path}: current Torii dependency construction changed")


def require_block_start_phase_call_order(state: str) -> None:
    """Bind the current same-block SCCP/Parliament call order before continuation.

    This checks only the constructor's source boundary. The defining construction
    owner and phase implementations remain separate mandatory checks below.
    """
    state_path = "crates/iroha_core/src/state.rs"
    # These exact current lint attributes cannot disable an owner. All other
    # attributes remain visible to the scoped unconditional-owner locator.
    module_lint = "#![allow(clippy::items_after_statements, clippy::used_underscore_binding)]"
    method_lints = '''    #[allow(clippy::too_many_lines)]
    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the acquired block owns the supplied header independently of its caller"
    )]
'''
    if state.count(module_lint) != 1 or state.count(method_lints) != 2:
        raise RuntimeError(f"{state_path}: start phases changed their reviewed lint attributes")
    located = state.replace(module_lint, "", 1).replace(method_lints, "")
    wrapper_source = unconditional_rust_item(
        located,
        "fn block_with_owned_start_stages<'state, E: std::fmt::Debug, T, R>(",
        state_path, "impl State",
    )
    wrapper = compact_rust(mask_rust(wrapper_source))
    delegate = (
        "self.block_with_owned_start_stages_with_carrier("
        "curr_block,None,before_start,after_start)"
    )
    if wrapper.count(delegate) != 1 or not wrapper.endswith("{" + delegate + "}"):
        raise RuntimeError(f"{state_path}: start phases must retain their original carrier delegate")
    constructor = unconditional_rust_item(
        located,
        "fn block_with_owned_start_stages_with_carrier<'state, E: std::fmt::Debug, T, R>(",
        state_path, "impl State",
    )
    phases = section(
        constructor,
        "        // Height-trigger: open/close referenda at scheduled heights",
        "        let current_slot =",
        state_path,
    )
    # This small statement region contains only the original height, the voted
    # SoraFS authority term pass (selected by the committed runtime, inside its
    # own rollback boundary on the same block), and the unconditional calls:
    # private-settlement expiry, SCCP S0, G0 draw, the one positioned pass (which
    # runs the baseline Parliament enactments between G2c and its G3 pause
    # enactments), then G4 lapse cleanup (specs/sccp.md §4.7.2, §4.14.7).
    # Ignore comments, but reject hidden conditions,
    # substituted owners/heights, duplicate calls, or swapped execution order.
    phases = strip_rust_comments(phases)
    expected = (
        "let now_h = sb._curr_block.height().get();"
        "if crate::runtime::sorafs_authority_enabled(sb.world.runtime_selection())"
        ".map_err(|error| StateBlockStartError::Policy(error.to_string()))?"
        "&& (sb.world.sorafs_authority_proposals.iter().next().is_some()"
        "|| sb.world.sorafs_authority_leases.iter().next().is_some())"
        "{let mut terms = sb.try_transaction()?;"
        "let result = crate::smartcontracts::isi::sorafs_authority::advance_terms(&mut terms);"
        "terms.ensure_execution_ready().map_err(StateBlockStartError::ExecutionDeferred)?;"
        "result.map_err(|error| {"
        'StateBlockStartError::Policy(format!("authority term execution: {error:?}"))})?;'
        "terms.apply();}"
        "Self::apply_block_start_private_settlement_expiry(&mut sb, now_h)"
        ".map_err(StateBlockStartError::Storage)?;"
        "crate::smartcontracts::isi::sccp::hook::begin_block(&mut sb)"
        ".map_err(StateBlockStartError::Storage)?;"
        "crate::smartcontracts::isi::sccp::fast_pause::draw::at_boundary(&mut sb)?;"
        "governance_start::run(&mut sb, |sb| {"
        "Self::apply_block_start_parliament_enactments(sb, now_h)"
        "})?;"
        "crate::smartcontracts::isi::sccp::pause_lifecycle::lapse_after_enactments(&mut sb)"
        ".map_err(StateBlockStartError::Storage)?;"
    )
    if re.sub(r"\s+", "", phases) != re.sub(r"\s+", "", expected):
        raise RuntimeError(f"{state_path}: start phases must use the original block and height in order")
    compact = compact_rust(mask_rust(constructor))
    # A malformed retained source policy refuses before either callback receives
    # a mutable block. Keep the original reason and bind the refusal's position
    # after source freezing, not merely its presence somewhere in the function.
    intrinsic_rejection = (
        "ifletSome(Err(error))=&sb.fastpq_source_quota{"
        "returnErr(StateBlockStartError::Policy(error.clone()));}"
    )
    if (compact.count(intrinsic_rejection) != 1
            or not 0 <= compact.find("sb.freeze_axt_block_start();")
            < compact.find(intrinsic_rejection)
            < compact.find("letcontinuation=before_start(&mutsb)")):
        raise RuntimeError(f"{state_path}: start phases lost the original intrinsic source refusal")
    ordered = (
        "letacquired=self.acquire_canonical_runtime_block(false)?;",
        "letmutsb=self.construct_acquired_block(acquired,curr_block,Box::new);",
        "sb.ordinary_carrier_membership_source=ordinary_source;",
        "sb.network_policy_routes=policy_routes;",
        "sb.freeze_fastpq_source_context();",
        "sb.require_storage_admission()?;",
        "sb.freeze_axt_block_start();",
        intrinsic_rejection,
        "letcontinuation=before_start(&mutsb).map_err(StateBlockStartError::Stage)?;",
        "Self::apply_block_start_private_settlement_expiry(&mutsb,now_h).map_err(StateBlockStartError::Storage)?;",
        "crate::smartcontracts::isi::sccp::hook::begin_block(&mutsb).map_err(StateBlockStartError::Storage)?;",
        "crate::smartcontracts::isi::sccp::fast_pause::draw::at_boundary(&mutsb)?;",
        "governance_start::run(&mutsb,|sb|{Self::apply_block_start_parliament_enactments(sb,now_h)})?;",
        "crate::smartcontracts::isi::sccp::pause_lifecycle::lapse_after_enactments(&mutsb)"
        ".map_err(StateBlockStartError::Storage)?;",
        "sb.start_of_block_effects_applied=true;",
        "sb.capture_execution_output_capacity();",
        "letresult=after_start(&mutsb,continuation).map_err(StateBlockStartError::Stage)?;",
    )
    positions = [compact.find(token) for token in ordered]
    if any(compact.count(token) != 1 for token in ordered) or positions != sorted(positions):
        raise RuntimeError(f"{state_path}: start phases must finish before the original continuation")
    require_block_start_world_transition_refusals(located, compact)
    # Region matching alone cannot rule out an outer conditional, substituted
    # closure, or early successful return around intact call text. Pin the whole
    # reviewed entry bodies with literal-preserving tokens; changes need review.
    if (rust_token_digest(wrapper_source) != "36d421b3f6c6311c4a41af89ad1982e9f9c9647fed5c27659b86b219487c8ca8"
            or rust_token_digest(constructor) != BLOCK_START_CONSTRUCTOR_DIGEST):
        raise RuntimeError(f"{state_path}: start phases changed their reviewed complete entry bodies")


# Only a full history pool can reclaim a pending merge and retry the same
# reservation once. Membership refusal stays local and precedes acquisition.
# The original pre-block World still fills the admitted carrier before either callback.
BLOCK_START_CONSTRUCTOR_DIGEST = "e5f147a0347e2615034f321710fd0c38760005d2c038f8a33ad9dc8c22641461"


def require_block_start_world_transition_refusals(located: str, constructor: str) -> None:
    """World transitions follow Parliament and keep migration refusals local and typed.

    The constructor no longer maps the callee's storage refusal: the callee now
    returns `StateBlockStartError<E>` itself because a selected migration stage can
    also defer locally. Bind that one post-Parliament call, its sibling order, and
    the callee's three-way mapping, so a local migration deferral cannot become a
    policy verdict on the block and no refusal can be swallowed. `constructor` is
    the comment- and literal-masked compact constructor body checked above.
    """
    state_path = "crates/iroha_core/src/state.rs"
    tail = compact_rust("""
        crate::smartcontracts::isi::sccp::pause_lifecycle::lapse_after_enactments(&mut sb)
            .map_err(StateBlockStartError::Storage)?;
        let current_slot =
            current_axt_slot_from_block(&sb._curr_block, sb.nexus.axt.slot_length_ms);
        Self::apply_block_start_world_transitions(&mut sb, now_h, current_slot)?;
        Self::sweep_expired_governance_locks_at_block_start(&mut sb, now_h)
            .map_err(StateBlockStartError::Storage)?;
        Self::apply_block_start_oracle_changes(&mut sb, now_h, current_slot)
            .map_err(StateBlockStartError::Storage)?;
        Self::apply_block_start_confidential_policies(&mut sb, now_h)
            .map_err(StateBlockStartError::Storage)?;
        sb.start_of_block_effects_applied = true;
    """)
    if constructor.count(tail) != 1 or constructor.count("apply_block_start_world_transitions(") != 1:
        raise RuntimeError(
            f"{state_path}: start phases must propagate world-transition refusals after Parliament"
        )
    transitions = compact_rust(strip_rust_comments(rust_item(
        located, "    fn apply_block_start_world_transitions<E: std::fmt::Debug>(", state_path,
    )))
    signature = compact_rust("""
        fn apply_block_start_world_transitions<E: std::fmt::Debug>(
            sb: &mut StateBlock<'_>,
            now_h: u64,
            current_slot: u64,
        ) -> Result<(), StateBlockStartError<E>> {
    """)
    stages = compact_rust("""
            crate::runtime::migration::run_stages(&mut fields.world, now_h, &mut context).map_err(
                |error| match error {
                    crate::runtime::migration::MigrationBoundaryError::Execution(
                        crate::execution_attempt::ExecutionAttemptError::Deferred(original),
                    ) => StateBlockStartError::ExecutionDeferred(original),
                    crate::runtime::migration::MigrationBoundaryError::Execution(
                        crate::execution_attempt::ExecutionAttemptError::Rejected(reason),
                    ) => StateBlockStartError::Policy(reason),
                    crate::runtime::migration::MigrationBoundaryError::Storage(original) => {
                        StateBlockStartError::Storage(original)
                    }
                },
            )?;
    """)
    expire = "crate::runtime::containment::expire_due(&mutwtx,now_h,now_ms);"
    referenda = "letto_open:Vec<(String,u64,u64)>=wtx"
    if (not transitions.startswith(signature) or transitions.count(stages) != 1
            or transitions.count("run_stages(") != 1
            or not 0 <= transitions.find(expire) < transitions.find(stages) < transitions.find(referenda)):
        raise RuntimeError(
            f"{state_path}: start phases must keep migration refusals local and typed before governance referenda"
        )


def require_governance_start_dispatch(dispatch: str) -> None:
    """Bind the one positioned pass to the global chain and to the root's selection.

    The pass runs once per block of the global chain. Parliament's items exist only where
    the committed selection installs the anonymous family, the baseline enactments run
    exactly once on every path, and the pass's rows and its applied flag stay with the
    block that ran it (design section 12.3, slice 3; specs/sccp.md section 4.7.2).
    """
    path = "crates/iroha_core/src/state/governance_start.rs"
    compact = compact_rust(mask_rust(strip_rust_comments(dispatch)))
    ordered = (
        "ifstate.sumeragi_schedule.original_root_scope()!=Some(SumeragiRootScope::Global)"
        "{returnbefore_enactments(state);}",
        "run_on_global_chain(state,before_enactments)?;"
        "ifcrate::governance::application_poll::selected(&state.world){",
        "letcutoff=state.native_execution_tip().map_or(0,|tip|tip.creation_time_ms());",
        "letdue=application_poll::due(&state.world,cutoff);",
        "application_poll::retire(&muttx,due).map_err(",
        "tx.apply();}}"
        "state.application_poll_carrier=crate::governance::application_poll::selected(&state.world);",
        "letinstalled=crate::runtime::parliament_anonymous_installed(state.world.runtime_selection())"
        ".map_err(StateBlockStartError::Policy)?",
        "letparliament=installed.then(||{",
        "letreport=run_governance_pass(state,parliament,&mutsccp,before_enactments)"
        ".map_err(start_error)?;",
        "state.governance_due_applied=report.governance_due_applied();",
        "ifinstalled{state.governance_start_outputs=Some(report.rows);}",
    )
    positions = [compact.find(token) for token in ordered]
    if any(compact.count(token) != 1 for token in ordered) or positions != sorted(positions):
        raise RuntimeError(f"{path}: the positioned pass must run once on the selected global root")
    # A refusal the node cannot decide is a deferral, never a verdict on the block.
    require_all(path, dispatch, (
        "let local = error.is_local()",
        "AnonymousPassWorldErrorV1::Storage(error) if local => StateBlockStartError::Storage(error),",
        "StateBlockStartError::ExecutionDeferred(ExecutionDeferral::AllocationUnavailable.into())",
        "ExecutionDeferral::VerifierArtifactsUnavailable.into(),",
        'error => StateBlockStartError::Policy(format!("governance block-start pass: {error}")),',
    ))


def require_block_start_enactment_phases(state: str) -> None:
    """Bind original ordered start ownership to bounded borrowed phase helpers."""
    state_path = "crates/iroha_core/src/state.rs"
    require_block_start_phase_call_order(state)
    require_block_start_construction(state)
    require_governance_start_dispatch(read("crates/iroha_core/src/state/governance_start.rs"))
    expiry = section(
        state,
        "    fn apply_block_start_private_settlement_expiry(",
        "    /// Resolve due Parliament effects before entering after-start execution.",
        state_path,
    )
    require_all(state_path, expiry, (
        ".private_settlement_lock_expiries",
        ".first_key_value()",
        ".is_some_and(|((expiry, _), ())| *expiry < now_h)",
        "let mut expiry = sb.try_transaction()?;",
        ".reconcile_expired_private_settlement_staged_locks_v1()",
        "expiry.apply();",
    ))
    due_enactment = rust_item(
        state,
        "    fn apply_block_start_parliament_enactments<E: std::fmt::Debug>(",
        state_path,
    )
    require_all(
        state_path,
        due_enactment,
        (
            ".parliament_certified_enactments.iter().next()",
            "*enact_at_height < now_h",
            ".parliament_certified_enactments",
            ".get(&now_h)",
            "for governance_attempt_id in due_parliament_certificates",
            "execute_due_parliament_certificate_v1(",
            "record_due_parliament_execution_failure_v1(",
            '"Parliament certified-enactment index retained a due bucket',
        ),
    )
    if "sb.world.parliament_attempts.iter()" in due_enactment:
        raise RuntimeError(
            f"{state_path}: block-start enactment selection regressed to an unbounded Parliament attempt scan"
        )

    compact_due = compact_rust(mask_rust(due_enactment))
    deferred = (
        "crate::execution_attempt::ExecutionAttemptError::Deferred(reason)"
        "=>StateBlockStartError::ExecutionDeferred(reason)"
    )
    if ("Result<(),StateBlockStartError<E>>" not in compact_due
            or compact_due.count(deferred) != 2
            or compact_due.count(".map_err(|error|matcherror{") != 2
            or compact_due.count("})?") != 2):
        raise RuntimeError(f"{state_path}: start phases must propagate both original execution deferrals")
    ordered_due = (
        "letmutenactment=sb.try_transaction()?;",
        "execute_due_parliament_certificate_v1(",
        "DueParliamentCertificateExecutionV1::EffectFailed",
        "drop(enactment);",
        "letmutfailure=sb.try_transaction()?;",
        "record_due_parliament_execution_failure_v1(",
        "failure.apply();",
    )
    positions = [compact_due.find(token) for token in ordered_due]
    if any(compact_due.count(token) != 1 for token in ordered_due) or positions != sorted(positions):
        raise RuntimeError(f"{state_path}: a failed effect must drop before its original failure recorder")


def require_parliament_event_capture(state: str) -> None:
    """Capture the committed telemetry projection before draining original events."""
    state_path = "crates/iroha_core/src/state.rs"
    # The committed Sumeragi carrier reaches the sole event drain only through
    # its original carrier-bound preparation; neither caller drains on its own.
    production = compact_rust(mask_rust(rust_item(
        state, "    pub(crate) fn apply_without_execution_with_sumeragi_commit(", state_path,
    )))
    carrier = compact_rust(mask_rust(rust_item(state, "    fn apply_without_execution_inner(", state_path)))
    if (production.count("self.finalize_sumeragi_execution_outputs(") != 1
            or production.count("state.apply_without_execution_inner(") != 1
            or carrier.count("self.prepare_deterministic_carrier_metadata(") != 1
            or carrier.count("self.prepare_carrier_publication_events(") != 1
            or "take_external_events" in production + carrier):
        raise RuntimeError(
            f"{state_path}: committed carrier events must drain only through the "
            "original Parliament projection"
        )
    require_all(state_path, production, (
        "self.finalize_sumeragi_execution_outputs(block,certificate,|state,output|{"
        "let(events,authorization)=state.apply_without_execution_inner(block,committee,Some(output));"
        "authorization.map(|()|events)})",
    ))
    require_all(state_path, carrier, (
        "if let Err(error) = self.prepare_deterministic_carrier_metadata(block.as_ref(), topology, output)"
        "{ return (Vec::new(), Err(error)); }"
        "let events = match self.prepare_carrier_publication_events(block.as_ref().header()) {"
        "Ok(events) => events, Err(error) => return (Vec::new(), Err(error)), }; (events, Ok(()))".replace(" ", ""),
    ))
    parliament_event_capture = mask_rust(rust_item(
        state, "    fn prepare_carrier_publication_events(", state_path
    ))
    carrier_guard = "ifheader!=self._curr_block{returnErr("
    projection = compact_rust(parliament_event_capture).find("letparliament_transitions=self")
    if not 0 <= compact_rust(parliament_event_capture).find(carrier_guard) < projection:
        raise RuntimeError(
            f"{state_path}: Parliament event capture must belong to the original carrier"
        )
    require_all(
        state_path,
        parliament_event_capture,
        (
            "let parliament_transitions = self",
            "crate::telemetry::parliament_lifecycle_metric_projection(event)",
            ".collect::<Vec<_>>();",
            "self.pending_parliament_telemetry_events",
            ".extend(parliament_transitions);",
            "Ok(self.world.take_external_events())",
        ),
    )
    if parliament_event_capture.count("self.world.take_external_events()") != 1:
        raise RuntimeError(f"{state_path}: Parliament event capture must drain exactly once after projection")
    capture_order = tuple(
        parliament_event_capture.find(token)
        for token in (
            "let parliament_transitions = self",
            "crate::telemetry::parliament_lifecycle_metric_projection(event)",
            ".collect::<Vec<_>>();",
            "self.pending_parliament_telemetry_events",
            ".extend(parliament_transitions);",
            "Ok(self.world.take_external_events())",
        )
    )
    if tuple(sorted(capture_order)) != capture_order:
        raise RuntimeError(
            f"{state_path}: Parliament telemetry projection must be captured before "
            "the external-event buffer is drained"
        )
    if "record_committed_parliament_transition(" in parliament_event_capture:
        raise RuntimeError(
            f"{state_path}: Parliament transition telemetry must not publish before commit"
        )


def require_completed_replay_source(source: str) -> None:
    """Retire the graph while preserving its exact configuration and committee identity."""
    path = "crates/iroha_core/src/sumeragi/executor/replay.rs"
    identity = compact_rust(mask_rust(rust_item(source, "struct ReplaySource {", path)))
    expected = (
        "structReplaySource{instance:Hash32,height:u64,block_hash:Hash32,"
        "epoch:EpochConfig,params:ChainParams,committee_digest:Hash,}"
    )
    if identity != expected:
        raise RuntimeError(f"{path}: completed replay must retain the complete original source identity")
    capture = compact_rust(mask_rust(rust_item(source, "    fn capture(", path)))
    expected_capture = (
        "fncapture(source:&AvailabilitySource)->Self{"
        "letHeightConfig{epoch,committee,params,}=source.config();Self{"
        "instance:source.instance(),height:source.height(),block_hash:source.block_hash(),"
        "epoch:**epoch,params:*params,committee_digest:committee_digest(committee),}}"
    )
    if capture != expected_capture:
        raise RuntimeError(f"{path}: completed replay must capture the complete original source configuration")
    digest = compact_rust(mask_rust(rust_item(source, "fn committee_digest(", path)))
    expected_digest = compact_rust(mask_rust("""
        fn committee_digest(committee: &Committee) -> Hash {
            Hash::new_from_writer(|writer| {
                writer.write_all(iroha_sumeragi::preimage::TAG_COMMITTEE)?;
                writer.write_all(
                    &u32::try_from(committee.n())
                        .expect("validated committee size fits u32")
                        .to_be_bytes(),
                )?;
                for key in committee.members() {
                    let bytes = key.as_bytes();
                    writer.write_all(
                        &u16::try_from(bytes.len())
                            .expect("validated public key length fits u16")
                            .to_be_bytes(),
                    )?;
                    writer.write_all(bytes)?;
                }
                Ok(())
            })
            .expect("incremental hash writer cannot fail")
        }
    """))
    if digest != expected_digest:
        raise RuntimeError(f"{path}: completed replay must stream the complete canonical committee preimage")


def unconditional_rust_item(source: str, declaration: str, path: str,
                            owner: str | None = None) -> str:
    """Locate unique declaration tokens in the exact unconditional inherent owner.

    This deliberately narrow locator supports module-level items and methods in
    one top-level inherent impl. Comments/spacing cannot hide another owner;
    cfg-disabled, test, nested-module, macro and foreign-impl decoys refuse.
    It is used only by the queue/Kura checks added for current source ownership.
    """
    code = mask_rust(source)
    # None of these current scoped owners uses inner attributes. Checking the
    # entire masked input also catches crate/impl cfg attributes separated from
    # the selected method by another item, where a local boundary check cannot.
    if re.search(r"#\s*!\s*\[", code):
        raise RuntimeError(f"{path}: unconditional owner input contains an inner attribute")
    tokens = re.findall(r"[A-Za-z_][A-Za-z_0-9]*|[^\s]", declaration)
    pattern = r"\s*".join(
        rf"\b{re.escape(token)}\b" if re.fullmatch(r"[A-Za-z_][A-Za-z_0-9]*", token)
        else re.escape(token) for token in tokens
    )
    matches = list(re.finditer(pattern, code))
    if len(matches) != 1:
        raise RuntimeError(f"{path}: expected one live declaration token owner {declaration!r}, found {len(matches)}")
    start = matches[0].start()
    # A supported method has exactly one enclosing brace, opened by its exact
    # attribute-free inherent impl. A supported free item has no enclosing scope.
    ancestors: list[str] = []
    boundary = 0
    for index, character in enumerate(code[:start]):
        if character == "{":
            ancestors.append(code[boundary:index])
            boundary = index + 1
        elif character == "}":
            if not ancestors:
                raise RuntimeError(f"{path}: unmatched Rust owner scope")
            ancestors.pop()
            boundary = index + 1
        elif character == ";":
            boundary = index + 1
    expected = [] if owner is None else [compact_rust(owner)]
    if [compact_rust(item) for item in ancestors] != expected:
        raise RuntimeError(f"{path}: declaration must retain its unconditional owner {owner!r}")
    prefix = compact_rust(code[boundary:start])
    if prefix not in ("", "#[must_use]", "#[derive(Debug,Default)]"):
        # Checking from the item boundary also sees attributes before an
        # unexpected pub/async/unsafe qualifier, not just immediately before fn.
        raise RuntimeError(f"{path}: declaration owner must be unconditional with its original qualifiers")
    opening = code.find("{", start)
    if opening < 0:
        raise RuntimeError(f"{path}: unconditional item has no body")
    depth = 0
    for index in range(opening, len(code)):
        depth += (code[index] == "{") - (code[index] == "}")
        if depth == 0:
            return source[start:index + 1]
    raise RuntimeError(f"{path}: unclosed unconditional item {declaration!r}")


def require_kura_claim_cleanup(lease: str, raw: str, retained: str) -> None:
    """Bind the current four-fence wrapper and its inert original claim notices.

    Exact live owners keep the wrapper migration from silently weakening the
    old physical-prefix check. This checks source structure; it does not replace
    the native HC274/HC352 callback and concurrency qualification.
    """
    lease_path = "crates/iroha_core/src/kura/publication_lease.rs"
    raw_path = "crates/iroha_core/src/kura/lane_geometry/raw_attempt.rs"
    retained_path = "crates/iroha_core/src/kura/publication_lease/retained.rs"

    def exact(source: str, path: str, declaration: str, expected: str,
              owner: str | None = None) -> None:
        item = unconditional_rust_item(source, declaration, path, owner)
        if compact_rust(strip_rust_comments(item)) != compact_rust(expected):
            raise RuntimeError(f"{path}: original Kura claim cleanup owner changed: {declaration}")

    exact(retained, retained_path, "pub(crate) fn new(kura: &'kura Kura)", """
        pub(crate) fn new(kura: &'kura Kura) -> Self {
            Self { kura, lease: None, releases: KuraPublicationReleases::new(kura), }
        }
    """, "impl<'kura> KuraPublicationSlot<'kura>")
    exact(lease, lease_path, "pub struct KuraPublicationReleases", """
        pub struct KuraPublicationReleases {
            source: super::KuraInstanceIdentity,
            fences: [iroha_allocation::release::DeferredReleaseBatch; 4],
            claims: super::lane_geometry::RawGeometryReleases,
        }
    """)
    exact(lease, lease_path, "impl KuraPublicationReleases", """
        impl KuraPublicationReleases {
            pub(crate) fn new(kura: &Kura) -> Self {
                Self {
                    source: kura.instance_identity(),
                    fences: [
                        kura.sidecar_lock.deferred_releases(),
                        kura.lane_geometry_lock.deferred_releases(),
                        kura.canonical_chain_lock.deferred_releases(),
                        kura.prune_lock.deferred_releases(),
                    ],
                    claims: super::lane_geometry::RawGeometryReleases::default(),
                }
            }
            fn retain(&mut self, mut cleanup: KuraPublicationCleanup) {
                for (notice, batch) in cleanup.fences.iter_mut().zip(&mut self.fences) {
                    if let Some(notice) = notice.take() {
                        assert!(notice.try_merge_into(batch).is_ok(), "original Kura cleanup source");
                    }
                }
                self.claims.append(std::mem::take(&mut cleanup.claims));
            }
        }
    """)
    exact(raw, raw_path, "pub struct RawGeometryReleases", """
        pub struct RawGeometryReleases { head: Option<Arc<ClaimSignal>>, }
    """)
    exact(raw, raw_path, "impl RawGeometryReleases", """
        impl RawGeometryReleases {
            fn push(&mut self, signal: Arc<ClaimSignal>) {
                *signal.next.lock() = self.head.take();
                self.head = Some(signal);
            }
            fn pop(&mut self) -> Option<Arc<ClaimSignal>> {
                let signal = self.head.take()?;
                self.head = signal.next.lock().take();
                Some(signal)
            }
            pub(crate) fn append(&mut self, mut other: Self) {
                while let Some(signal) = other.pop() { self.push(signal); }
            }
        }
    """)
    exact(raw, raw_path, "impl Drop for RawGeometryReleases", """
        impl Drop for RawGeometryReleases {
            fn drop(&mut self) {
                while let Some(signal) = self.pop() { signal.released.send_replace(true); }
            }
        }
    """)
    exact(raw, raw_path, "pub(in crate::kura) fn begin_publication(", """
        pub(in crate::kura) fn begin_publication(&self) {
            let mut state = self.state.lock();
            debug_assert!(!state.publication);
            state.publication = true;
        }
    """, "impl RawGeometryClaimGate")
    exact(raw, raw_path, "pub(in crate::kura) fn end_publication(", """
        pub(in crate::kura) fn end_publication(&self) -> RawGeometryReleases {
            let mut state = self.state.lock();
            state.publication = false;
            std::mem::take(&mut state.releases)
        }
    """, "impl RawGeometryClaimGate")
    exact(raw, raw_path, "fn release(&self, abandoned: bool)", """
        fn release(&self, abandoned: bool) {
            let mut immediate = RawGeometryReleases::default();
            {
                let mut state = self.state.lock();
                if state.active.ptr_eq(&Arc::downgrade(&self.signal)) {
                    state.active = Weak::new();
                    state.abandoned |= abandoned;
                }
                if !self.signal.ready.swap(true, Ordering::AcqRel) {
                    if state.publication && !cfg!(all(test, sumeragi_core_mutation = "HC352")) {
                        state.releases.push(Arc::clone(&self.signal));
                    } else { immediate.push(Arc::clone(&self.signal)); }
                }
            }
            drop(immediate);
        }
    """, "impl RawGeometryClaim")
    exact(lease, lease_path, "fn prepare_publication_fences<'kura>(", """
    fn prepare_publication_fences<'kura>(
        &'kura self, fences: &mut AcquiredKuraPublicationFences<'kura>,
    ) -> Result<u64, KuraPublicationPreparationError> {
        fn acquire<'kura>(field: &'static str, lock: &'kura PublicationMutex,
        ) -> Result<PublicationGuard<'kura>, KuraPublicationPreparationError> {
            lock.try_lock_or_wait().map_err(|wait| KuraPublicationPreparationError::Busy { field, wait })
        }
        self.ensure_canonical_storage_not_poisoned().map_err(KuraPublicationPreparationError::Storage)?;
        fences.prune = Some(acquire("prune_lock", &self.prune_lock)?);
        self.ensure_prune_recovery_not_required().map_err(KuraPublicationPreparationError::Storage)?;
        fences.canonical = Some(acquire("canonical_chain_lock", &self.canonical_chain_lock)?);
        let pending_canonical_bytes = self.try_pending_canonical_capacity_bytes_under_prune_and_canonical_guards()?;
        fences.geometry = Some(acquire("lane_geometry_lock", &self.lane_geometry_lock)?);
        fences.sidecar = Some(acquire("sidecar_lock", &self.sidecar_lock)?);
        self.ensure_prune_recovery_not_required().map_err(KuraPublicationPreparationError::Storage)?;
        self.ensure_canonical_storage_not_poisoned()
            .map_err(KuraPublicationPreparationError::Storage)?;
        self.raw_geometry_claim.begin_publication();
        fences.claims = Some(&self.raw_geometry_claim);
        Ok(pending_canonical_bytes)
    }
    """, "impl Kura")
    for declaration, owner in (
        ("fn release_into(", "impl AcquiredKuraPublicationFences<'_>"),
        ("pub(crate) fn retire_notices(", "impl<'kura> KuraPublicationSlot<'kura>"),
        ("pub(crate) fn try_prepare(", "impl<'kura> KuraPublicationSlot<'kura>"),
        ("fn release_writers(", "impl<'kura> KuraPublicationSlot<'kura>"),
        ("impl Drop for Acquisition<'_, '_>", None),
        ("impl Drop for KuraPhysicalScope<'_, '_>", None),
        ("impl Drop for KuraPublicationSlot<'_>", None),
    ):
        unconditional_rust_item(retained, declaration, retained_path, owner)


# Retired versions drop before the Kura notices on either terminal outcome.
# Only successful publication may notify the exporter of its own keyed tip.
KEYED_RETIREMENT = (
    'letpublication=self.publication.as_mut().expect("publication");'
    'letretired=publication.retired_keyed.take();'
    'ifpublication.published&&letSome((previous,Some(tip)))=retired{previous.notify_session_export(tip);}'
)
# Only a newly published block schedules local transaction history work.
# Every writer and notice must already have retired. Return the original verdict.
HISTORY_MERGE = (
    'ifmatches!(result,StatePublicationOutcome::Published){'
    'self.state_ref.transactions.schedule_history_merge();}'
)


def require_publication_kura_cleanup(publication: str) -> None:
    """Bind retained Kura release custody to the actual State attempt and cleanup."""
    path = "crates/iroha_core/src/state/publication.rs"
    source = compact_rust(strip_rust_comments(publication))
    require_ordered_once(path, "original publication cleanup fields", source, (
        "geometry_cleanup:crate::kura::KuraPublicationSlot<'state>,",
        "effect_cleanup:effect_publication::StateEffectLocks<'state>,",
        "commit_fence:crate::publication_lock::DeferredPublicationFence<'state,()>,",
    ))
    require_ordered_once(path, "original publication cleanup construction", source, (
        "geometry_cleanup:crate::kura::KuraPublicationSlot::new(&state.kura),",
        "effect_cleanup:effect_publication::StateEffectLocks::new(state),",
        "commit_fence:state.state_commit_lock.defer_notifications(),",
    ))
    attempt = compact_rust(strip_rust_comments(rust_item(
        publication, "    fn attempt_original_publication(", path,
    )))
    require_ordered_once(path, "original Kura physical scope", attempt, (
        "letmutgeometry_lease=geometry_cleanup.physical_scope();",
        "letmuteffect_locks=effect_cleanup.physical_scope();",
        "let_state_commit_lock=commit_fence.lock();",
        "letprepared_geometry=pending_autoscale_lifecycle.as_ref().map(|pending|{",
        "ifprepared_geometry.is_some(){geometry_lease.try_prepare().map_err(|error|matcherror{"
        "crate::kura::KuraPublicationPreparationError::Busy{wait,..}=>{TransactionsBlockError::PublicationBusy(wait)}"
        "crate::kura::KuraPublicationPreparationError::Storage(error)=>{TransactionsBlockError::from(LaneLifecycleError::GeometryStorage(error))}})?;}",
        "effect_locks.try_prepare().map_err(|(_,wait)|TransactionsBlockError::PublicationBusy(wait))?;*irreversible=true;",
        "ifletErr(error)=geometry.apply(geometry_lease.lease()){",
        "let_view_generation=publication_notice.begin();",
        "effect_locks.release_writers();drop(geometry_lease);",
        "ifletSome(post)=lifecycle_post_publication.take(){post.publish(state_ref);}",
        "drop(autoscale_lifecycle_guard);",
        "drop(_state_commit_lock);",
    ))
    preparation = rust_item(publication, "        if prepared_geometry.is_some() {", path)
    tail = publication[publication.index(preparation) + len(preparation):]
    writer = compact_rust(strip_rust_comments(rust_item(
        tail, "        {\n            let state_write_lock_wait_start", path,
    )))
    before_effects = writer[:writer.index("effect_locks.try_prepare()")]
    mutation = compact_rust('''#[cfg(all(test, sumeragi_core_mutation = "HC272"))]
        { *irreversible = true; }''')
    if (before_effects.count(mutation) != 1
            or "*irreversible=" in before_effects.replace(mutation, "", 1)):
        raise RuntimeError(f"{path}: original effect refusal must precede irreversible geometry")
    engine = compact_rust(strip_rust_comments(rust_item(
        publication, "    pub(crate) fn try_publish_with_queue_fees(", path,
    )))
    notices = ('self.publication.as_mut().expect("retainedoriginalpublication")'
               '.geometry_cleanup.retire_notices();')
    unwind = ('Err(payload)=>{original.poisoned=true;self.publication=Some(original);'
              'mv::BlockRetirement::release_writers(self);' + notices + 'resume_unwind(payload);}')
    # Retired keyed versions can wake allocation waiters: they drop only after every
    # terminal writer is released, and before any original Kura notice.
    terminal = ('letterminal=original.poisoned||original.published;self.publication=Some(original);'
                'ifterminal{mv::BlockRetirement::release_writers(self);'
                # A published block's prepared runtime checkpoint publishes once its writers are released.
                'ifself.publication.as_ref().is_some_and(|publication|publication.published)'
                '&&letSome(checkpoint)=self.publication.as_mut().expect("publication").runtime_checkpoint.take()'
                '{checkpoint.publish();}'
                + KEYED_RETIREMENT + '}' + notices + HISTORY_MERGE + 'result}')
    if (engine.count(".retire_notices()") != 2 or engine.count(notices) != 2 or engine.count(unwind) != 1
            or source.count("notify_session_export(") != 1
            or source.count("schedule_history_merge(") != 1
            or not engine.endswith(terminal) or attempt.count('.retire_notices()') != 0):
        raise RuntimeError(f"{path}: original Kura notices must follow complete State cleanup")

    retained_path = "crates/iroha_core/src/kura/publication_lease/retained.rs"
    retained = read(retained_path)
    release = compact_rust(strip_rust_comments(rust_item(
        retained, "    fn release_into(", retained_path,
    )))
    if release != compact_rust('''fn release_into(&mut self, releases: &mut KuraPublicationReleases) {
        if let Some(gate) = self.claims.take() {
            releases.claims.append(gate.end_publication());
        }
        for (guard, batch) in [ &mut self.sidecar, &mut self.geometry,
            &mut self.canonical, &mut self.prune, ].into_iter().zip(&mut releases.fences) {
            if let Some(guard) = guard.take() {
                if cfg!(all(test, sumeragi_core_mutation = "HC274")) {
                    drop(guard); continue;
                }
                assert!(guard.try_release_into(batch).is_ok(), "original Kura release batch");
            }
        }
    }'''):
        raise RuntimeError(f"{retained_path}: every original physical prefix must retain its exact release batch")
    prepare = compact_rust(strip_rust_comments(rust_item(
        retained, "    pub(crate) fn try_prepare(", retained_path,
    )))
    require_all(retained_path, prepare, (
        'assert!(self.lease.is_none(),"originalKuraleasemustbereleasedbeforeretry");',
        "letmutacquisition=Acquisition{fences:AcquiredKuraPublicationFences::new(),releases:&mutself.releases,};",
        "letpending_canonical_bytes=self.kura.prepare_publication_fences(&mutacquisition.fences)?;",
        "letfences=std::mem::replace(&mutacquisition.fences,AcquiredKuraPublicationFences::new(),);",
        "self.lease=Some(KuraPublicationLease{kura:self.kura,pending_canonical_bytes,fences,});",
    ))
    for declaration, body in (
        ("impl Drop for Acquisition<'_, '_>",
         "fn drop(&mut self) { self.fences.release_into(self.releases); }"),
        ("impl Drop for KuraPhysicalScope<'_, '_>",
         "fn drop(&mut self) { self.0.release_writers(); }"),
        ("impl Drop for KuraPublicationSlot<'_>",
         "fn drop(&mut self) { self.release_writers(); }"),
    ):
        item = compact_rust(strip_rust_comments(rust_item(retained, declaration, retained_path)))
        if item != compact_rust(declaration + " { " + body + " }"):
            raise RuntimeError(f"{retained_path}: partial and complete original physical owners must defer notices")
    release_writers = compact_rust(strip_rust_comments(rust_item(
        retained, "    fn release_writers(", retained_path,
    )))
    if release_writers != compact_rust("""
        fn release_writers(&mut self) {
            if let Some(mut lease) = self.lease.take() {
                lease.fences.release_into(&mut self.releases);
            }
        }
    """):
        raise RuntimeError(f"{retained_path}: original physical release must retain its source batches")
    retire = compact_rust(strip_rust_comments(rust_item(
        retained, "    pub(crate) fn retire_notices(", retained_path,
    )))
    if retire != compact_rust('''
        pub(crate) fn retire_notices(&mut self) {
            assert!(self.lease.is_none(), "original Kura physical scope must end before notification");
            let fresh = KuraPublicationReleases::new(self.kura);
            drop(std::mem::replace(&mut self.releases, fresh));
        }
    '''):
        raise RuntimeError(f"{retained_path}: notices must retain the four exact original Kura sources")
    require_kura_claim_cleanup(
        read("crates/iroha_core/src/kura/publication_lease.rs"),
        read("crates/iroha_core/src/kura/lane_geometry/raw_attempt.rs"),
        retained,
    )
    # These genuine native callbacks probe State, effect, and Kura siblings;
    # their three distinct paths remain the executable HC274 regression owner.
    tests_path = "crates/iroha_core/src/state/publication_effect_kura_tests.rs"
    tests = read(tests_path)
    for name, arguments in (
        ("partial_refusal", "true, false"),
        ("success", "false, false"),
        ("unwind", "false, true"),
    ):
        declaration = f"fn original_kura_{name}_callbacks_follow_all_state_siblings()"
        test = compact_rust(strip_rust_comments(rust_item(tests, declaration, tests_path)))
        if test != compact_rust(declaration + " { check_kura_release(" + arguments + "); }"):
            raise RuntimeError(f"{tests_path}: original Kura native cleanup regression is disconnected")


# The only World storage refusals a migration barrier may suspend on, and the only
# `LocalStateStorage` refusals a suspended original may retry. Both sites must agree.
N14_RETRYABLE_WORLD_STORAGE = (
    "mv::storage::AdmittedStorageError::Busy { .. }"
    " | mv::storage::AdmittedStorageError::Allocation(_)"
    " | mv::storage::AdmittedStorageError::Allocator { .. }"
)

N14_RESUME_BARRIER = """
pub(crate) fn resume_barrier(
    world: &mut WorldBlock<'_>,
    height: u64,
    progress: &mut BarrierProgress,
) -> MigrationBoundaryResult<()> {
    if world.runtime_migrations.iter().next().is_none() {
        return Ok(());
    }
    let catalog = release_catalog().map_err(|error| {
        MigrationBoundaryError::Execution(
            crate::execution_attempt::ExecutionAttemptError::Rejected(error.to_string()),
        )
    })?;
    let held = scratch::barrier_census(world, progress.completed_through)?;
    for entry in held.entries() {
        let id = entry.id;
        let Some(migration) = catalog.migration(&id).copied() else {
            progress.completed_through = Some(id);
            continue;
        };
        if entry.barrier_holds {
            migration.code.barrier(
                world,
                held.cursor(entry),
                matches!(entry.status, MigrationStatusV1::Complete(_)),
            )?;
        } else if matches!(
            entry.status,
            MigrationStatusV1::CutOver(_) | MigrationStatusV1::Drained(_)
        ) && migration.code.stale(world)
        {
            iroha_logger::error!(
                migration = %id,
                "a write reached the old storage after the cutover; the drain stops"
            );
            world
                .runtime_migrations
                .get_mut(&id)
                .expect("selected engine-owned migration record remains present")
                .status = MigrationStatusV1::StaleWrite(height);
        }
        progress.completed_through = Some(id);
    }
    Ok(())
}
"""

N14_TABLE_BARRIER_FN = """    fn barrier(
        &self,
        world: &mut WorldBlock<'_>,
        cursor: &[u8],
        copy_complete: bool,
    ) -> MigrationBoundaryResult<()> {"""
N14_TABLE_BARRIER = N14_TABLE_BARRIER_FN + """
        let budget = world.sccp_committee_generations.allocation_budget().clone();
        let (source, successor) = (self.pair.block)(world);
        let writes = RowBudget(Cell::new(
            u64::try_from(source.touched_entries().len()).ok(),
        ));
        let mut child = successor.try_transaction().map_err(|original| {
            MigrationBoundaryError::Storage(crate::state::StateStorageAdmissionError::World(
                mv::storage::AdmittedStorageError::Planning(original),
            ))
        })?;
        (self.barrier)(
            BarrierStorage {
                copy_complete,
                scratch: Scratch { budget: &budget },
                source: SourceChanges { storage: source },
                successor: BarrierSuccessor {
                    storage: &mut child,
                    writes: &writes,
                },
            },
            cursor,
        )?;
        let remaining = writes.remaining()?;
        if copy_complete && (remaining != 0 || child.len() != source.len()) {
            return Err(crate::execution_attempt::ExecutionAttemptError::Rejected(
                "completed migration did not mirror the full source journal".to_owned(),
            )
            .into());
        }
        child.apply();
        Ok(())
    }
"""

N14_SUSPENSION_NOTICE_OWNERS = (
    ("    pub(crate) fn finish_suspension(&mut self) {", """
    pub(crate) fn finish_suspension(&mut self) {
        let Some(Phase::Suspending(slot)) = self.phase.as_mut() else {
            panic!("original suspension slot required");
        };
        slot.suspend();
        let Some(Phase::Suspending(slot)) = self.phase.take() else {
            unreachable!()
        };
        let (original, cleanup) = slot.into_suspended();
        self.phase = Some(Phase::Suspended(original));
        self.suspension_cleanup = cleanup;
    }
    """),
    ("    pub(crate) fn finish_resumption(&mut self) {", """
    pub(crate) fn finish_resumption(&mut self) {
        let Some(Phase::Resuming(slot)) = self.phase.as_mut() else {
            panic!("prepared original resumption slot required");
        };
        assert!(slot.is_resumed());
        let original = slot.take_block();
        let Some(Phase::Resuming(slot)) = self.phase.take() else {
            unreachable!()
        };
        self.phase = Some(Phase::Executing(original));
        self.resumption_cleanup = Some(slot);
    }
    """),
    ("    pub(crate) fn recover_resumption(&mut self) {", """
    pub(crate) fn recover_resumption(&mut self) {
        let original = match self.phase.as_mut() {
            Some(Phase::Suspended(_)) => return,
            Some(Phase::Resuming(slot)) => slot.recover_suspended(),
            _ => panic!("original suspended or resuming field required"),
        };
        let Some(Phase::Resuming(slot)) = self.phase.take() else {
            unreachable!()
        };
        self.phase = Some(Phase::Suspended(original));
        self.resumption_cleanup = Some(slot);
    }
    """),
    ("    pub(crate) fn retire_suspension_cleanup(&mut self) {", """
    pub(crate) fn retire_suspension_cleanup(&mut self) {
        assert!(matches!(
            self.phase,
            Some(Phase::Suspended(_) | Phase::Frozen(_) | Phase::Reading(_))
        ));
        drop(self.resumption_cleanup.take());
        drop(std::mem::take(&mut self.suspension_cleanup));
    }
    """),
)


def require_publication_barrier_suspension(publication: str) -> None:
    """Bind the resumable N14 migration barrier to the one retained original publisher.

    The completed World tail is retained before the barrier can refuse, and the
    non-World fields freeze once before it. Only a local barrier deferral or a
    reviewed World storage refusal suspends the original executing World; a
    rejection or any other refusal stays terminal. A retry first reacquires that
    same World against the original State and predecessor generation under the
    commit fence, then resumes only the barrier's unfinished suffix and folds the
    accumulator once. A failed barrier callback discards its successor child.
    Partial reacquisition recovers before any suspension, resumption or non-World
    freeze notice retires, and those notices stay in their original slots until
    the attempt's fences are released. This is a structural obligation; the
    native publication migration tests own the executable codec, pool,
    contention, changed-predecessor, dropped-owner and prefix regressions.
    """
    path = "crates/iroha_core/src/state/publication.rs"
    storage_retry = compact_rust(N14_RETRYABLE_WORLD_STORAGE)
    engine = compact_rust(strip_rust_comments(rust_item(publication, "    pub(crate) fn try_publish_with_queue_fees(", path)))
    cleanup = compact_rust("""
        let mut result = self.attempt_original_publication(&mut original, fees);
        if original.world_suspended && !original.irreversible {
            let fields = self.fields.as_mut().expect("original completed tail");
            fields.world.recover_resumption();
            fields.world.retire_suspension_cleanup();
            fields.canonical_runtime.retire_frozen_cleanup();
            fields.native_execution_tip.retire_frozen_cleanup();
            fields.prev_commit_topology.retire_frozen_cleanup();
            fields.commit_topology.retire_frozen_cleanup();
            fields.transactions.retire_frozen_cleanup();
        }
        if original.fields_frozen && !original.irreversible {
            self.recover_original_publication_fields();
            self.retire_original_publication_notices();
    """)
    if (engine.count(cleanup) != 1 or engine.count(".recover_resumption();") != 1
            or engine.count(".retire_suspension_cleanup();") != 1
            or engine.count(".retire_frozen_cleanup();") != 5):
        raise RuntimeError(
            f"{path}: a suspended original must recover every partial reacquisition before its notices"
        )
    retry = compact_rust("""
        let retryable = (original.fields_frozen || original.world_suspended)
            && !original.irreversible
            && matches!(
                &error,
                TransactionsBlockError::ExecutionDeferred(_)
                    | TransactionsBlockError::CaptureDeferred(_)
                    | TransactionsBlockError::CheckpointDeferred(_)
                    | TransactionsBlockError::CheckpointReadDeferred(_)
                    | TransactionsBlockError::BlockHashesBusy(_)
                    | TransactionsBlockError::PublicationBusy(_)
                    | TransactionsBlockError::MembershipAdmission(
                        storage_transactions::MembershipAdmissionError::Busy(_)
                    )
                    | TransactionsBlockError::LocalStateStorage(
                        StateStorageAdmissionError::World(
    """) + storage_retry + compact_rust("""
                        )
                    )
            );
        if retryable {
    """)
    if engine.count(retry) != 1 or engine.count("letretryable=") != 1:
        raise RuntimeError(f"{path}: only reviewed local refusals of a reversible original may retry")

    attempt = compact_rust(strip_rust_comments(rust_item(
        publication, "    fn attempt_original_publication(", path,
    )))
    resumption = compact_rust("""
        fn attempt_original_publication(
            &mut self,
            original: &mut StatePublication<'state>,
            fees: Option<(&crate::queue::Queue, &[HashOf<TransactionEntrypoint>])>,
        ) -> Result<(), TransactionsBlockError> {
            self.require_storage_admission()
                .map_err(TransactionsBlockError::LocalStateStorage)?;
            if original.world_suspended {
                let _commit = original.commit_fence.lock();
                let generation = self.state_ref.state_view_generation();
                if !generation.is_multiple_of(2) || original.predecessor_generation != Some(generation)
                {
                    return Err(TransactionsBlockError::SnapshotObservationChanged);
                }
                let fields = self.fields.as_mut().expect("original suspended tail");
                fields
                    .world
                    .install_suspended_resumption(&fields.state_ref.world);
                fields
                    .world
                    .try_resume()
                    .map_err(original_preparation_error)?;
                fields.world.finish_resumption();
                original.world_suspended = false;
            }
            let StatePublication {
                capture_policy,
                geometry_cleanup,
                effect_cleanup,
                lifecycle_index_releases,
                publication_notice,
                world_effects,
                non_world_frozen,
                world_suspended,
                barrier_progress,
                world_cut,
    """)
    if not attempt.startswith(resumption):
        raise RuntimeError(
            f"{path}: a suspended original must reacquire its exact World before any other step"
        )
    barrier = compact_rust("""
                        TransactionsBlockError::ExecutionDeferred(reason)
                    }
                }
            })?;
            *world_effects = Some(effects);
        }
        if !*fields_frozen {
            if !*non_world_frozen {
                canonical_runtime.begin_freeze();
                native_execution_tip.begin_freeze();
                prev_committed_topology.begin_freeze();
                committed_topology.begin_freeze();
                transactions.finish_freeze()?;
                canonical_runtime.finish_freeze();
                native_execution_tip.finish_freeze();
                prev_committed_topology.finish_freeze();
                committed_topology.finish_freeze();
                *non_world_frozen = true;
            }
            if let Err(error) =
                crate::runtime::migration::resume_barrier(world, block_height, barrier_progress)
            {
                let retryable = match &error {
                    crate::runtime::migration::MigrationBoundaryError::Execution(
                        crate::execution_attempt::ExecutionAttemptError::Deferred(_),
                    ) => true,
                    crate::runtime::migration::MigrationBoundaryError::Storage(
                        StateStorageAdmissionError::World(
    """) + storage_retry + compact_rust("""
                            ,
                        ),
                    ) => true,
                    _ => false,
                };
                if retryable {
                    world.begin_suspension();
                    world.finish_suspension();
                    *world_suspended = true;
                }
                return Err(match error {
                    crate::runtime::migration::MigrationBoundaryError::Execution(
                        crate::execution_attempt::ExecutionAttemptError::Deferred(original),
                    ) => TransactionsBlockError::ExecutionDeferred(original),
                    crate::runtime::migration::MigrationBoundaryError::Execution(
                        crate::execution_attempt::ExecutionAttemptError::Rejected(_),
                    ) => TransactionsBlockError::WorldCommitPreparation,
                    crate::runtime::migration::MigrationBoundaryError::Storage(original) => {
                        TransactionsBlockError::LocalStateStorage(original)
                    }
                });
            }
            if !crate::runtime::keyed_state::selected(world.runtime_selection.get()) {
                world
                    .advance_state_accumulator(_curr_block.is_genesis())
                    .map_err(|error| {
                        error!(
                            block_height,
                            ?error,
                            "failed to advance the World state accumulator"
                        );
                        TransactionsBlockError::WorldCommitPreparation
                    })?;
            }
            world.begin_freeze();
            world.finish_freeze();
            *fields_frozen = true;
        }
        if !*runtime_checkpoint_prepared {
    """)
    if attempt.count(barrier) != 1:
        raise RuntimeError(
            f"{path}: only a local barrier refusal may suspend the retained World tail before its freeze"
        )

    publication_code = mask_rust(publication)
    code = compact_rust(publication_code)
    for token, expected in (
        ("crate::runtime::migration::resume_barrier(", 1), ("migration::barrier(", 0),
        ("BarrierProgress::default()", 1), (".begin_suspension();", 1),
        (".finish_suspension();", 1), (".install_suspended_resumption(", 1),
        (".try_resume()", 1), (".finish_resumption();", 1), (".recover_resumption();", 1),
        (".retire_suspension_cleanup();", 1), ("observe_tail(", 1),
        ("#[cfg(test)]migration_tests::observe_tail();leteffects=", 1),
    ):
        if code.count(token) != expected:
            raise RuntimeError(f"{path}: N14 barrier owner {token!r} must occur {expected} time(s)")
    # Like the Musubi success markers, each N14 marker has no other live mention.
    for marker, owners in (
        ("world_suspended", (
            "world_suspended:bool,", "world_suspended:false,",
            "iforiginal.world_suspended&&!original.irreversible{",
            "(original.fields_frozen||original.world_suspended)&&!original.irreversible&&",
            "iforiginal.world_suspended{let_commit=original.commit_fence.lock();",
            "fields.world.finish_resumption();original.world_suspended=false;}",
            ",non_world_frozen,world_suspended,barrier_progress,",
            "world.finish_suspension();*world_suspended=true;}",
        )),
        ("non_world_frozen", (
            "non_world_frozen:bool,", "non_world_frozen:false,",
            ",world_effects,non_world_frozen,world_suspended,",
            "if!*non_world_frozen{canonical_runtime.begin_freeze();",
            "committed_topology.finish_freeze();*non_world_frozen=true;}",
        )),
        ("barrier_progress", (
            "barrier_progress:crate::runtime::migration::BarrierProgress,",
            "barrier_progress:crate::runtime::migration::BarrierProgress::default(),",
            ",world_suspended,barrier_progress,world_cut,",
            "crate::runtime::migration::resume_barrier(world,block_height,barrier_progress)",
        )),
    ):
        mentions = re.findall(rf"(?<![A-Za-z0-9_]){marker}(?![A-Za-z0-9_])", publication_code)
        if len(mentions) != len(owners) or any(code.count(owner) != 1 for owner in owners):
            raise RuntimeError(f"{path}: N14 marker {marker!r} must stay with its reviewed owners")

    # Barrier progress advances only after one migration completes, and the census
    # skips exactly that completed prefix. Its cursor is private to the engine.
    migration_path = "crates/iroha_core/src/runtime/migration.rs"
    migration = read(migration_path)
    resume = compact_rust(strip_rust_comments(unconditional_rust_item(
        migration, "pub(crate) fn resume_barrier(", migration_path,
    )))
    migration_code = compact_rust(strip_rust_comments(migration))
    if (resume != compact_rust(N14_RESUME_BARRIER)
            or migration_code.count(
                "#[derive(Default)]pub(crate)structBarrierProgress{completed_through:Option<DefinitionId>,}"
            ) != 1
            or migration_code.count("completed_through") != 4):
        raise RuntimeError(f"{migration_path}: barrier progress must advance only after each migration completes")
    scratch_path = "crates/iroha_core/src/runtime/migration/scratch.rs"
    census = compact_rust(strip_rust_comments(rust_item(
        read(scratch_path), "pub(super) fn barrier_census(", scratch_path,
    )))
    if (census.count(
            "completed_through.is_none_or(|done|**id>done)&&selection.active.binary_search(id).is_ok()"
        ) != 1 or census.count("completed_through") != 2):
        raise RuntimeError(f"{scratch_path}: the barrier census must skip exactly the completed prefix")
    storage_path = "crates/iroha_core/src/runtime/migration/storage.rs"
    table_barrier = compact_rust(strip_rust_comments(rust_item(
        read(storage_path),
        N14_TABLE_BARRIER_FN,
        storage_path,
    )))
    if table_barrier != compact_rust(N14_TABLE_BARRIER):
        raise RuntimeError(f"{storage_path}: a refused barrier callback must discard its successor child")

    # Suspension/resumption notices stay in their own slots until every sibling and
    # fence is free; frozen retirement also retires a completed resumption's slot.
    frozen_path = "crates/iroha_core/src/state/block_field/frozen.rs"
    retire = compact_rust(strip_rust_comments(rust_item(
        read(frozen_path), "    pub(crate) fn retire_frozen_cleanup(&mut self) {", frozen_path,
    )))
    if retire != compact_rust("""
        pub(crate) fn retire_frozen_cleanup(&mut self) {
            assert!(!self.released, "field was terminally released");
            assert!(
                matches!(self.phase, Some(Phase::Frozen(_) | Phase::Reading(_))),
                "complete original frozen field required"
            );
            self.retire_suspension_cleanup();
            drop(self.retry_cleanup.take());
            drop(std::mem::take(&mut self.freeze_cleanup));
        }
    """):
        raise RuntimeError(f"{frozen_path}: frozen retirement must also retire suspension notices")
    suspended_path = "crates/iroha_core/src/state/block_field/suspended.rs"
    suspended = read(suspended_path)
    for declaration, expected in N14_SUSPENSION_NOTICE_OWNERS:
        item = compact_rust(strip_rust_comments(rust_item(suspended, declaration, suspended_path)))
        if item != compact_rust(expected):
            raise RuntimeError(
                f"{suspended_path}: suspension notices must stay in their original slots until retirement"
            )


def require_parliament_commit_publication(state: str) -> None:
    """Publish Parliament metrics only from the retained State owner, once, after publication."""
    state_path = "crates/iroha_core/src/state.rs"
    require_all(state_path, state, (
        "mod publication;", "publication: Option<publication::StatePublication<'state>>",
    ))
    # The telemetry distinction is retained by the same move-only execution
    # authority. It selects observations only, after the real replay path has
    # admitted sources, witnesses and finality through the ordinary pipeline.
    executor_path = "crates/iroha_core/src/sumeragi/executor.rs"
    executor_source = read(executor_path)
    # Qc carries no execution witness. The current certificate is captured from
    # this exact staged execution and must retain the State pool before authority
    # construction or publication; a refusal latches post-execution recovery.
    commit = compact_rust(mask_rust(rust_item(
        executor_source, "    fn commit_inner(", executor_path,
    )))
    prepared_custody = compact_rust(mask_rust("""
        let certificate = staged
            .executed
            .commit_certificate()
            .ok_or("prepared frame lost its certificate")?;
        if !certificate.admitted_to(&self.state.ivm_execution_budget()) {
            self.recovery = Some("prepared certificate lost its original pool custody".into());
            return Err("prepared certificate lost its original pool custody".into());
        }
    """))
    custody = commit.find(prepared_custody)
    authority = commit.find("letnative_execution=NativeExecutionAuthorization{")
    visibility = commit.find("matchpublish(overlay,fees){")
    if (commit.count(prepared_custody) != 1
            or commit.count("letnative_execution=NativeExecutionAuthorization{") != 1
            or commit.count("matchpublish(overlay,fees){") != 1
            or not 0 <= custody < authority < visibility):
        raise RuntimeError(
            f"{executor_path}: original prepared certificate must retain pool custody "
            "and recovery before authority or publication"
        )
    executor = compact_rust(executor_source)
    require_all(executor_path, executor, (
        "self.prepare_with_origin(block,commit_qc,CommitTelemetryOrigin::Forward)",
        "require_body_admission(block,&self.execution_budget)?;self.call(|reply|Request::Prepare(block.clone(),commit_qc.clone(),origin,reply))",
        "Request::Prepare(block,qc,origin,reply)=>{let_=reply.send(self.prepare_with_origin(&block,&qc,origin));}",
        "Request::Replay(block,qc,reply)=>{letresult=self.replay(&block,&qc);drop((block,qc));let_=reply.send(result);}",
        "pending.matches(self.live.as_ref(),block,qc)&&pending.telemetry_origin==origin",
        "iflive.telemetry_origin.is_some_and(|original|original!=origin){returnErr(PublicationError::Retryable(\"preparedexecutiontelemetryorigincannotbereplaced\".into(),));}",
        "live.telemetry_origin=Some(origin);",
        'telemetry_origin:live.telemetry_origin.expect("originalpreparedtelemetryorigin")',
        "pub(crate)fntelemetry_origin(&self)->CommitTelemetryOrigin{self.telemetry_origin}",
        "let(state,tip,telemetry_origin)=original.into_parts();Self{state,tip,parent:None,telemetry_origin,}",
    ))
    replay_modules = list(re.finditer(
        r"(?P<attrs>(?:[ \t]*#\[[^\n]+\]\s*)*)\bmod\s+replay\s*;",
        mask_rust(executor_source),
    ))
    if len(replay_modules) != 1 or replay_modules[0].group("attrs").strip():
        raise RuntimeError(f"{executor_path}: replay must use its original unconditional module")
    replay_dispatch = compact_rust(mask_rust(rust_item(
        executor_source, "    pub fn replay(", executor_path,
    )))
    # Admission and the serialized result keep the original PublicationError.
    # Pin their direct order and final expression so a diagnostic conversion,
    # ignored guard or substituted successful reply cannot erase local refusal.
    require_all(executor_path, replay_dispatch, (
        "->Result<(),PublicationError>{"
        "require_body_admission(block,&self.execution_budget)?;"
        ""
        "self.call(|reply|Request::Replay(block.clone(),commit_qc.clone(),reply))"
        ".unwrap_or_else(||Err(control::stopped()))}",
    ))
    replay_path = "crates/iroha_core/src/sumeragi/executor/replay.rs"
    replay_source = read(replay_path)
    require_completed_replay_source(replay_source)
    worker_replay = compact_rust(mask_rust(rust_item(
        replay_source, "    pub(super) fn replay(", replay_path,
    )))
    require_all(replay_path, worker_replay, ("self.replay_with_encoder(block,qc,encode)",))
    replay = compact_rust(mask_rust(rust_item(
        replay_source, "    fn replay_with_encoder(", replay_path,
    )))
    require_all(replay_path, replay, (
        "require_body_admission(block,&budget)?;",
        "returncompleted.acknowledge(block,qc,&budget,&mutencode);",
        "letprepared=self.prepare_with_origin(block,qc,CommitTelemetryOrigin::HistoricalReplay);self.retire_append_result();matchprepared?{Some(result)ifresult==qc.result=>{}",
        "self.commit(block,qc)?;",
        "ifletErr(error)=self.retire_completed_replay(block,qc){"
        "ifletPublicationError::RecoveryRequired(reason)=&error{"
        "self.recovery=Some(reason.clone());}returnErr(error);}",
    ))
    retirement = compact_rust(mask_rust(rust_item(
        replay_source, "    fn retire_completed_replay(", replay_path,
    )))
    # Retirement may hash and release only the certificate of the same published
    # execution. `invalid` below preserves PublicationError::RecoveryRequired,
    # including missing-certificate and original-pool custody refusals.
    replay_custody = compact_rust(mask_rust("""
        let certificate = staged
            .executed
            .commit_certificate()
            .ok_or_else(|| invalid("published replay lost its certificate"))?;
        if !certificate.admitted_to(&self.state.ivm_execution_budget()) {
            return Err(invalid(
                "published replay certificate lost original pool custody",
            ));
        }
        let header = Hash::new(certificate.consensus_header());
    """))
    custody = retirement.find(replay_custody)
    retirement_move = retirement.find("letlive=self.live.take()")
    if (retirement.count(replay_custody) != 1
            or retirement.count("letlive=self.live.take()") != 1
            or not 0 <= custody < retirement_move):
        raise RuntimeError(
            f"{replay_path}: original replay certificate must retain pool custody "
            "and typed recovery before retirement"
        )
    require_all(replay_path, retirement, (
        "iforiginal!=qc||live.header!=*block.header()||live.availability!=*block.availability()||live.source!=*block.source()||live.telemetry_origin!=Some(CommitTelemetryOrigin::HistoricalReplay)",
        "letqc=Hash::new(certificate.commit_qc());",
        "letpayload=Hash::new(block.payload().as_slice());",
        "->Result<(),PublicationError>{",
        "letinvalid=|reason:&str|PublicationError::RecoveryRequired(reason.to_owned());",
        "letview=self.state.try_view_once()?;",
        "self.completed_replay=Some(CompletedReplay{"
        "source:ReplaySource::capture(&live.source),tip,header,qc,availability,payload,});",
    ))
    acknowledgement = compact_rust(mask_rust(rust_item(
        replay_source, "    fn acknowledge(", replay_path,
    )))
    require_all(replay_path, acknowledgement, (
        "else{preparation::encoding_failure(&error)}",
        "letheader=digest(CertificatePart::Header(block.header()))?;",
        "letqc=digest(CertificatePart::Qc(qc))?;",
        "letavailability=digest(CertificatePart::Availability(block.availability()))?;",
        compact_rust(mask_rust(
            'if !cfg!(all(test, sumeragi_core_mutation = "HC94")) '
            '&& self.source != ReplaySource::capture(block.source())'
        )),
        "self.payload!=Hash::new(block.payload().as_slice())"
        "||self.header!=header||self.qc!=qc||self.availability!=availability",
    ))
    startup_path = "crates/iroha_core/src/sumeragi/startup.rs"
    require_all(startup_path, compact_rust(read(startup_path)), (
        "telemetry_origin:matchstored{Some(_)=>super::executor::CommitTelemetryOrigin::HistoricalReplay,None=>super::executor::CommitTelemetryOrigin::Forward,}",
        "(self.state,self.tip,self.telemetry_origin)",
    ))
    seal_path = "crates/iroha_core/src/state/output_seal.rs"
    seal = compact_rust(rust_item(read(seal_path),
                                 "    pub(in crate::state) fn committed_telemetry_origin(", seal_path))
    require_all(seal_path, seal, (
        "Some(ExecutionOutputPlanState::Finalized(finalized))=>{Ok(finalized.authorized.native_execution.telemetry_origin())}",
        '_=>Err("telemetryoriginlacksfinalizedexecutionauthority".into())',
    ))
    path = "crates/iroha_core/src/state/publication.rs"
    publication = read(path)
    source_compact = re.sub(r"\s+", "", re.sub(r"//[^\n]*", "", publication))
    require_all(path, source_compact, (
        "pub(crate)fntry_publish(&mutself)->StatePublicationOutcome{self.try_publish_with_queue_fees(None)}",
        "pub(super)fncommit_inner(mutself)->Result<(),TransactionsBlockError>{self.try_publish().into_result()}",
        "letmutoriginal=self.publication.take().unwrap_or_else(||StatePublication::new(self.state_ref,self.pipeline.state_capture));",
        "iforiginal.published{self.publication=Some(original);returnStatePublicationOutcome::Published;}",
        "iforiginal.poisoned{self.publication=Some(original);returnStatePublicationOutcome::RecoveryRequired(TransactionsBlockError::PublicationRecoveryRequired,);}",
        "letmutresult=self.attempt_original_publication(&mutoriginal,fees);",
        "iforiginal.fields_frozen&&!original.irreversible{self.recover_original_publication_fields();self.retire_original_publication_notices();"
        "ifmatches!(result,Err(TransactionsBlockError::CheckpointDeferred(_)))&&letSome(checkpoint)=original.runtime_checkpoint.as_ref()"
        "&&letErr(reason)=checkpoint.request(){result=Err(TransactionsBlockError::CheckpointDeferred(reason));}}",
        "self.publication=Some(original);ifterminal{mv::BlockRetirement::release_writers(self);"
        "ifself.publication.as_ref().is_some_and(|publication|publication.published)"
        "&&letSome(checkpoint)=self.publication.as_mut().expect(\"publication\").runtime_checkpoint.take()"
        "{checkpoint.publish();}"
        + KEYED_RETIREMENT + "}"
        "self.publication.as_mut().expect(\"retainedoriginalpublication\").geometry_cleanup.retire_notices();"
        + HISTORY_MERGE + "result",
        '#[cfg(feature="telemetry")]lettelemetry_origin=this.committed_telemetry_origin().map_err(|_|TransactionsBlockError::WorldCommitPreparation)?;',
    ))
    require_publication_kura_cleanup(publication)
    # The attempt pins the certified tip and the separate configured adoption
    # checkpoint. Its helper must still allow learned boundaries only for a keyed
    # root, whose successor can authenticate the snapshot required for restart.
    boundary = unconditional_rust_item(publication, "fn learned_history_boundary(", path)
    if rust_token_digest(boundary) != rust_token_digest("""
        fn learned_history_boundary(
            world: &impl WorldReadOnly,
            now_ms: u64,
        ) -> Option<crate::state::upgrade_checkpoint::UpgradeCheckpointV1> {
            crate::runtime::keyed_state::selected(world.runtime_selection())
                .then(|| crate::runtime::checkpoint::history_boundary(world, now_ms))
                .flatten()
        }
    """):
        raise RuntimeError(f"{path}: only keyed State may supply a learned history boundary")
    policy_owner = compact_rust(mask_rust(unconditional_rust_item(
        publication, "fn new(", path, "impl<'state> StatePublication<'state>",
    )))
    if not policy_owner.startswith(
        "fnnew(state:&'stateState,"
        "capture_policy:iroha_config::parameters::actual::StateCapture,)->Self{"
        "Self{capture_policy,geometry_cleanup:"
    ) or policy_owner.count("capture_policy") != 2:
        raise RuntimeError(f"{path}: original publication must retain its captured policy")
    constructor = section(source_compact, "impl<'state>StatePublication<'state>{", "impl<'state>StateBlock<'state>{", path)
    if not (0 <= constructor.find("effect_cleanup:effect_publication::StateEffectLocks::new(state)")
            < constructor.find("commit_fence:state.state_commit_lock.defer_notifications()")):
        raise RuntimeError(f"{path}: original effect and commit-fence owners must precede publication")
    commit = section(publication, "    fn attempt_original_publication(",
                     "\n#[cfg(test)]", path)
    # Reversible World and geometry preflight precede the final State writer.
    # Physical geometry follows complete original effect acquisition under that
    # writer, before visibility; World effects follow the same World journal.
    compact = re.sub(r"\s+", "", re.sub(r"//[^\n]*", "", commit))
    # The retained effects come from the original propagated preparation and
    # survive the final accumulator write before the immutable field freeze.
    prepare_call = "world_commit::PreparedWorldCommit::prepare_overlay_mutations("
    original_preparation = "leteffects=" + prepare_call
    retained = "*world_effects=Some(effects);"
    refusal = "ExecutionAttemptError::Deferred(reason)=>{TransactionsBlockError::ExecutionDeferred(reason)}}})?"
    preparation_code = compact_rust(mask_rust(commit))
    call = preparation_code.find(prepare_call)
    propagated = preparation_code.find(refusal, call)
    assignment = preparation_code.find(retained)
    frozen = preparation_code.find("if!*fields_frozen{")
    if (preparation_code.count(prepare_call) != 1 or preparation_code.count(original_preparation) != 1
            or preparation_code.count("leteffects=") != 1
            or preparation_code.count(retained) != 1 or preparation_code.count("*world_effects=Some(") != 1
            or not 0 <= call < propagated < frozen
            or not propagated < assignment < frozen):
        raise RuntimeError(f"{path}: World preparation must propagate refusal before publication")
    # The retained World is validated in three ordered stages after its fields
    # freeze. The policy prefix reruns on every attempt. Each Musubi stage is
    # skipped only by its own retained success, granted by the one statement
    # after that stage's propagated typed refusal. The original retained group
    # capture and reader retirement follow validation, before tiered capture.
    validator = "world_commit::PreparedWorldCommit::validate_prepared_"
    state_pool = "(world,&state_ref.ivm_execution_budget(),)"
    typed_refusal = compact_rust("""
        |error| match error {
            crate::execution_attempt::ExecutionAttemptError::Rejected(_) => {
                TransactionsBlockError::WorldCommitPreparation
            }
            crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                TransactionsBlockError::ExecutionDeferred(reason)
            }
        }
    """)
    markers = ("musubi_live_validated", "musubi_validated")
    validation = f"{validator}policy_transition(world).map_err({typed_refusal},)?;" + "".join(
        f"if!*{marker}{{{validator}{stage}{state_pool}.map_err({typed_refusal})?;*{marker}=true;}}"
        for marker, stage in zip(markers, ("musubi_live", "musubi_universal"))
    )
    group_capture = compact_rust("""
        retained_musubi_group::OriginalMusubiCapture {
            state: state_ref, world: &mut *world, group: &mut *musubi_group_read,
            policy: *capture_policy, generation: current_generation,
        }.advance_for_publication()?;
        if musubi_group_read.as_ref().is_none_or(|plan| !plan.retired) {
            return Err(TransactionsBlockError::SnapshotObservationChanged);
        }
    """)
    freeze_end = "*fields_frozen=true;}"
    validated = preparation_code.find(validation)
    if (preparation_code.count(validation) != 1 or preparation_code.count(validator) != 3
            or preparation_code.count(freeze_end) != 1
            or not frozen < preparation_code.find(freeze_end) < validated
            or preparation_code.count(group_capture) != 1
            or not preparation_code.startswith(
                group_capture + "iftiered_snapshot.is_none()", validated + len(validation))):
        raise RuntimeError(f"{path}: retained World validation must propagate refusal before publication")
    # These are the original destructured inputs and the observed generation.
    # The complete live owner is also pinned below: use counts alone would not
    # reject replacing the source of an otherwise unchanged local binding.
    # After the frozen keyed cut borrows the original fields, the publication
    # fields are borrowed again from that same original owner, each by its name.
    # Checkpoint preparation serializes that same finalized overlay directly
    # after the joint freeze, before the keyed cut installs the membership
    # publisher, and retains its original result before publication is attempted.
    require_ordered_once(path, "original capture inputs", preparation_code, (
        "letStatePublication{capture_policy,geometry_cleanup,",
        "refunds:_,}=original;letthis=self;",
        "letstate_ref=this.state_ref;",
        "}=this.fields.as_mut().expect();#[cfg(feature=)]letcommitted_parliament_attempt_counts=",
        "letcurrent_generation=state_ref.state_view_generation();",
        "*fields_frozen=true;}if!*runtime_checkpoint_prepared{"
        "*runtime_checkpoint=state_ref.runtime_checkpoint_capture.prepare(this)?;"
        "*runtime_checkpoint_prepared=true;}"
        "ifletSome(checkpoint)=runtime_checkpoint.as_ref(){checkpoint.durability()?;}"
        "ifkeyed_cut.is_none()&&letSome(execution)=&this.keyed_execution{",
        "*keyed_cut=Some(published);}"
        "letStateBlockFields{canonical_runtime,native_execution_tip,"
        "world,block_hashes,transactions,commit_topology:committed_topology,"
        "prev_commit_topology:prev_committed_topology,nexus,pending_da_commitments,"
        "pending_autoscale_lifecycle,#[cfg(feature=)]pending_parliament_telemetry_events,"
        "pending_public_lane_slash_observability,_curr_block,..}=this.fields.as_mut().expect();",
    ))
    if preparation_code.count("=this.fields.as_mut().expect();") != 2:
        raise RuntimeError(f"{path}: original publication must borrow its fields from the original owner only")
    # This exact current lint attribute cannot disable the engine owner. Every
    # other attribute remains visible to the scoped unconditional-owner locator.
    engine_lint = """#[expect(
    clippy::result_large_err,
    reason = "Refusal returns the original retained owner without an additional fallible error allocation"
)]
impl<'state> StateBlock<'state> {
"""
    if publication.count(engine_lint) != 1:
        raise RuntimeError(f"{path}: original publication changed its reviewed lint attributes")
    original_attempt = unconditional_rust_item(
        publication.replace(engine_lint, "impl<'state> StateBlock<'state> {\n", 1),
        "fn attempt_original_publication(", path, "impl<'state> StateBlock<'state>",
    )
    # A success marker has no other live mention: it is declared, constructed
    # false, bound once from the original owner, and read and granted only in
    # its own stage above. Its one other write resets it to false.
    publication_code = mask_rust(publication)
    compact_publication = compact_rust(publication_code)
    for marker in markers:
        owners = (
            f"{marker}:bool,", f"{marker}:false,", f"original.{marker}=false;",
            f",{marker},", f"if!*{marker}{{", f"*{marker}=true;",
        )
        mentions = re.findall(rf"(?<![A-Za-z0-9_]){marker}(?![A-Za-z0-9_])", publication_code)
        if (len(mentions) != len(owners)
                or any(compact_publication.count(owner) != 1 for owner in owners)):
            raise RuntimeError(f"{path}: retained World validation success must stay with its original stage")
    geometry = section(compact, "ifletErr(error)=geometry.apply(geometry_lease.lease()){",
                       "autoscale_start.elapsed()", path)
    if not geometry.endswith("returnErr(TransactionsBlockError::from(error));}"):
        raise RuntimeError(f"{path}: geometry refusal must return before State publication")
    parliament_telemetry = (
        '#[cfg(feature="telemetry")]{iftelemetry_origin==crate::sumeragi::executor::CommitTelemetryOrigin::Forward{for&(transition,no_result_kind)'
        "inpending_parliament_telemetry_events.iter(){"
    )
    ordered = (
        "letcommitted_parliament_attempt_counts=world.parliament_attempt_counts.is_dirty()",
        "let_state_commit_lock=commit_fence.lock();",
        prepare_call,
        "*tiered_snapshot=Some(",
        "letprepared_geometry=pending_autoscale_lifecycle.as_ref().map(|pending|{",
        "ifprepared_geometry.is_some(){geometry_lease.try_prepare().map_err(|error|matcherror{",
        # Queue admission takes the lane lifecycle fence before its State view, so the
        # final writer first retains that fence (unless the autoscale guard already
        # holds it) and certified fee holds are released inside the visibility interval.
        "letstate_write_lock_wait_start=Instant::now();let_fee_admission=fees.filter(|(_,hashes)|!hashes.is_empty())"
        ".and_then(|_|admission_fence.take()).map(|fence|fence.lock());let_state_write_lock=write_fence.lock();",
        "block_hashes.try_prepare_publication().map_err(|error|matcherror{",
        "world.try_prepare_frozen_publication().map_err(original_preparation_error)?;",
        "effect_locks.try_prepare().map_err(|(_,wait)|TransactionsBlockError::PublicationBusy(wait))?;",
        "ifletErr(error)=geometry.apply(geometry_lease.lease()){",
        "let_view_generation=publication_notice.begin();",
        "transactions.publish_prepared();",
        "canonical_runtime.publish_prepared();",
        "world.publish_prepared();",
        "ifletSome((queue,hashes))=fees{queue.release_published_fees(hashes);}",
        "block_hashes.publish_prepared();",
        "lettip=keyed_cut.as_ref().map(|cut|cut.tip);"
        "*retired_keyed=Some((state_ref.keyed_versions.lock().install(keyed_cut.take()),tip,));",
        "world_effects.take().expect(\"originalpreparedWorldeffects\").publish(",
        "drop(autoscale_lifecycle_guard);",
        parliament_telemetry,
        "tiered_snapshot.take().expect(\"originalpreparedtieredsnapshot\").publish(",
        "drop(_state_commit_lock);",
        "*published=true;",
    )
    positions = [compact.find(token) for token in ordered]
    # The same State writer is also acquired once during the earlier preflight,
    # without the fee admission fence; the ordered final writer above retains it.
    writer = "letstate_write_lock_wait_start=Instant::now();let_state_write_lock=write_fence.lock();"
    if (compact.count(writer) != 1
            or any(compact.count(token) != 1 for token in ordered)
            or positions != sorted(positions)):
        raise RuntimeError(f"{path}: Parliament telemetry requires ordered prepared State publication")
    # The enclosing final writer block follows the complete Kura preparation
    # block; extracting matching braces keeps scope checks independent of layout.
    prepared_geometry = rust_item(commit, "        if prepared_geometry.is_some() {", path)
    writer_tail = commit[commit.index(prepared_geometry) + len(prepared_geometry):]
    publication = compact_rust(strip_rust_comments(rust_item(writer_tail, "        {\n            let state_write_lock_wait_start", path)))
    writer_order = (
        "let_state_write_lock=write_fence.lock();",
        "block_hashes.try_prepare_publication().map_err(|error|matcherror{mv::PublicationPreparationError::Busy(wait)=>{TransactionsBlockError::BlockHashesBusy(wait)}_=>TransactionsBlockError::SnapshotObservationChanged,})?;",
        "world.try_prepare_frozen_publication().map_err(original_preparation_error)?;",
        "canonical_runtime.try_prepare_frozen_publication().map_err(original_preparation_error)?;",
        "native_execution_tip.try_prepare_frozen_publication().map_err(original_preparation_error)?;",
        "effect_locks.try_prepare().map_err(|(_,wait)|TransactionsBlockError::PublicationBusy(wait))?;",
        "letautoscale_storage_hold=ifletSome(geometry)=prepared_geometry{",
        "let_view_generation=publication_notice.begin();",
        "transactions.publish_prepared();", "canonical_runtime.publish_prepared();",
        "native_execution_tip.publish_prepared();",
        "world.publish_prepared();",
        "block_hashes.publish_prepared();",
        "world_effects.take().expect(\"originalpreparedWorldeffects\").publish(",
    )
    writer_positions = [publication.find(token) for token in writer_order]
    if any(publication.count(token) != 1 for token in writer_order) or writer_positions != sorted(writer_positions):
        raise RuntimeError(f"{path}: canonical publication requires the original State writer and generation")
    # The original writer scope must directly execute publication. An intact
    # statement nested in a conditional, or an explicitly released guard, is not
    # the modeled successful commit boundary. Ignore string braces in logging.
    lexical = re.sub(r'"(?:\\.|[^"\\])*"', '""', publication)
    if lexical.count("{") != lexical.count("}"):
        raise RuntimeError(f"{path}: original State writer scope must close before post-publication")
    for token in writer_order:
        lexical_token = re.sub(r'"(?:\\.|[^"\\])*"', '""', token)
        before = lexical[:lexical.index(lexical_token)]
        if before.count("{") - before.count("}") != 1:
            raise RuntimeError(f"{path}: State publication must be unconditional under its original writer")
    if "drop(_state_write_lock);" in publication or "drop(_view_generation);" in publication:
        raise RuntimeError(f"{path}: State publication must retain its original writer and generation")
    # Match the exact nested control-flow region, not independent tokens which
    # could survive while the replay origin, publisher or gauge changes scope.
    telemetry = section(compact, 'ifletSome(post)=da_post_publication.take(){post.publish(state_ref);}',
                        "*published=true;", path)
    start = telemetry.find(parliament_telemetry)
    expected = """
        #[cfg(feature="telemetry")]
        {
            if telemetry_origin == crate::sumeragi::executor::CommitTelemetryOrigin::Forward {
                for &(transition, no_result_kind) in pending_parliament_telemetry_events.iter() {
                    state_ref.telemetry.record_committed_parliament_transition(transition, no_result_kind);
                }
            }
            if let Some(counts) = committed_parliament_attempt_counts {
                let (status_counts, stage_counts) = counts.telemetry_counts();
                state_ref.telemetry.set_parliament_attempt_counts(status_counts, stage_counts);
            }
            if let Some(citizens_total) = committed_citizens_total {
                state_ref.telemetry.record_citizens_total(citizens_total);
            }
        }
        tiered_snapshot.take().expect("original prepared tiered snapshot").publish(state_ref);
        {
            state_ref.enforce_nexus_storage_budget(block_height);
            {
                state_ref.persist_query_index_status(block_height, Some(block_header_hash));
            }
        }
        drop(_state_commit_lock);
    """
    expected = re.sub(r"\s+", "", expected)
    if start < 0 or telemetry[start:] != expected:
        raise RuntimeError(f"{path}: Parliament telemetry requires exact transition and gauge scopes")
    if compact.find(expected) <= positions[ordered.index("drop(autoscale_lifecycle_guard);")]:
        raise RuntimeError(f"{path}: Parliament telemetry must follow successful canonical publication")
    if compact.count(".record_committed_parliament_transition(") != 1:
        raise RuntimeError(f"{path}: Parliament commit must have one exact transition-metric publisher")
    # The N14 resumable barrier follows every earlier explanatory check, so each
    # retains its own diagnostic; its new invariants are explicit before the pin.
    require_publication_barrier_suspension(read(path))
    # Bind the complete reviewed defining owner after the specific explanatory
    # checks. This covers substitutions, shadows and conditional bypasses while
    # retaining literals, typed refusals and the original frozen journal sources.
    if rust_token_digest(original_attempt) != ORIGINAL_PUBLICATION_OWNER_DIGEST:
        raise RuntimeError(f"{path}: original publication changed its complete live owner")


# Complete reviewed attempt owner after the N14 resumable barrier and the
# certified queue fee release; its new suspension, progress and retry invariants
# are explicit in `require_publication_barrier_suspension`, and the fee admission
# fence and release in the ordered publication above, before this whole-owner pin.
# Kura learns a committed history boundary only from a keyed root
# (`learned_history_boundary`, specs/sumeragi.md §16.5). The certified tip
# also selects the debug-only clock sample bracketing State writer release.
# The sample never controls publication, persistence or Parliament telemetry.
# The original block also retains its authenticated genesis runtime foundation.
# The keyed cut retains its exact tip for a post-publication export notice.
# Slash telemetry borrows the charged amounts after lifecycle release.
# Without prepared effects or an output plan the first attempt prunes expired
# AXT guards and their unreferenced budget families before freezing the World.
ORIGINAL_PUBLICATION_OWNER_DIGEST = "99d7a9167b7ca905282bd774de4e223942de62f2acf9210b151abdac6deebd9e"


EPOCH_BEACON_PATH = "crates/iroha_core/src/sumeragi/epoch_beacon.rs"
BEACON_PRODUCER_PATH = "crates/iroha_core/src/sumeragi/epoch_beacon/producer.rs"
BEACON_CONTROL_PATH = "crates/iroha_core/src/sumeragi/epoch_beacon/control.rs"
BEACON_READINESS_PATH = (
    "crates/iroha_core/src/sumeragi/epoch_beacon/producer/readiness.rs"
)
BEACON_PRODUCER_TESTS_PATH = "crates/iroha_core/src/sumeragi/epoch_beacon/producer/tests.rs"
BEACON_EXECUTION_TESTS_PATH = (
    "crates/iroha_core/src/sumeragi/epoch_beacon/producer/execution_tests.rs"
)
SCHEDULE_EXECUTION_PATH = "crates/iroha_core/src/sumeragi/schedule/execution.rs"
NATIVE_HEADER_SOURCE_PATH = "crates/iroha_core/src/block/native_header_source.rs"


BEACON_ROSTER_PATH = "crates/iroha_core/src/beacon.rs"
BEACON_ROSTER_CODEC_PATH = "crates/iroha_core/src/beacon/validation.rs"
BEACON_SEALED_SESSION_PATH = "crates/iroha_core/src/beacon/session_owner/validated.rs"
BEACON_DKG_OWNER_PATH = "crates/iroha_core/src/beacon/session_owner/dkg.rs"


def require_validator_committee_boundary(committee: str) -> None:
    """Publish only the certified original preparation, generation and beacon credentials."""
    committee_path = "crates/iroha_core/src/state/validator_committee.rs"
    boundary = section(committee, "pub(crate) fn finalize_validator_committee_boundary(",
                       "fn owns_validator(", committee_path)
    require_all(committee_path, boundary, (
        "let context = frozen.current();", "let boundary = frozen.boundary();",
        "boundary.validate_against(context)?", "let snapshot = &boundary.next;",
        "boundary.height != self._curr_block.height().get()", "context.network_id != self.network_id",
        "self.block_hashes().hash_at(anchor_index) != Some(&boundary.selection_anchor)",
        "self.block_hashes().hash_count() != anchor_index + 1",
        "verify_progress(&self.world, &transition)?",
        "transition.outcome = Some(*outcome)", "transition.validate()?",
        "get(&credentials.beacon.session_id)",
        "transition.preparation.committee != snapshot.committee",
        "old.retire(outcome.first_height)", "next.activate(outcome.first_height)",
        "beacon_rotation = Some((old, next))", "if let Some((old, next)) = beacon_rotation",
        "ValidatorEpochDecisionV1::RetainAndCancel",
        "retention must cancel the exact frozen attempt",
    ))
    # The frozen epoch now owns the preparing-authorization check for both decisions.
    epoch_path = "crates/iroha_data_model/src/sumeragi/epoch.rs"
    _, preparation = live_rust_item(read(epoch_path), "    pub fn validate_preparation(", epoch_path)
    require_all(epoch_path, preparation, (
        "{preparation.validate_against_preparing_authorization(&self.authorization)?;"
        'if!cfg!(all(test,sumeragi_model_mutation="DM64"))'
        "&&!self.permits_voting_transition(preparation.version,"
        "committee_algorithm(&preparation.committee)?,)?{returnErr(",
    ))
    policy, _ = live_rust_item(committee, "pub(crate) fn validate_readiness_policy(", committee_path)
    require_all(committee_path, policy, (
        "{letmismatch=ifbeacon==BeaconEpochBindingV1::PqV1{"
        "transition.credentials.is_some()||!transition.readiness.is_empty()"
        "}else{!transition.pq_readiness.is_empty()};ifmismatch{returnErr(.into());}Ok(())}",
    ))
    require_ordered_once(committee_path, "frozen committee activation", compact_rust(mask_rust(boundary)), (
        "context.validate_preparation(&transition.preparation)?;"
        "validate_readiness_policy(context.authorization.beacon,&transition)?;"
        "verify_progress(&self.world,&transition)?;transition.outcome=Some(*outcome);"
        "transition.validate()?;",
        "ifoutcome.decision==ValidatorEpochDecisionV1::Activate{"
        "iftransition.preparation.committee!=snapshot.committee{",
        "ifcontext.authorization.beacon!=BeaconEpochBindingV1::PqV1{"
        "letcredentials=transition.credentials.as_ref().ok_or()?;",
        "letBeaconEpochBindingV1::Installed(previous)=context.authorization.beaconelse{",
        "ifself.world.active_global_beacon_key_session()!=Some(previous.session_id){",
        ".get(&previous.session_id)",
        ".get(&credentials.beacon.session_id)",
        "old.retire(outcome.first_height)",
        "next.activate(outcome.first_height)",
    ))



def require_beacon_finalization_roster(committee: str) -> None:
    """Finalization authenticates the original current and frozen target rosters."""
    committee_path = "crates/iroha_core/src/state/validator_committee.rs"
    finalization = section(committee, "pub fn validate_beacon_finalization(",
                           "impl StateBlock<'_> {", committee_path)
    require_all(committee_path, finalization, (
        "current_authority(state)?", "validate_against_generation(authority)",
        "authority.generation != 0 || authorization.beacon != BeaconEpochBindingV1::Bootstrap",
        "authenticated_global_threshold_beacon_roster_hash_v1(&record.session, authorizing_roster)",
        "validator_committee_transitions()", "validate_against_preparing_authorization(authorization)?",
        "active != Some(incumbent.session_id)", "current.session.transcript_hash != incumbent.transcript_hash",
        "transition.outcome.is_some()", "height >= authorization.last_height",
        "record.session.session_id != preparation.beacon_session_id()?",
        "record.session.adaptive_dkg.session.start_height <= preparation.selection_height",
        "record.session.adaptive_dkg.finalized_at_height >= preparation.first_height - 1",
        "let target_roster = preparation.committee.iter().map(|seat| &seat.validator);",
        "authenticated_global_threshold_beacon_roster_hash_iter_v1(&record.session, target_roster)",
        "Ok(false)",
    ))


def require_borrowed_beacon_roster_and_sealed_binding() -> None:
    """Borrowed identities retain canonical order, exact count and current seal binding."""
    source = read(BEACON_ROSTER_PATH)
    authenticated = compact_rust(rust_item(
        source, "pub(crate) fn authenticated_global_threshold_beacon_roster_hash_iter_v1<",
        BEACON_ROSTER_PATH))
    require_all(BEACON_ROSTER_PATH, authenticated, (
        "I:ExactSizeIterator<Item=&'aPeerId>+Clone,",
        "letcount=roster.len();",
        "letroster_hash=global_threshold_beacon_roster_hash_iter_v1(roster);",
        "ifsession.roster_hash!=roster_hash||usize::from(session.committee_size)!=count{"
        "returnErr(GlobalThresholdBeaconError::RosterMismatch);}",
        "Ok(roster_hash)",
    ))
    digest = compact_rust(rust_item(
        source, "pub fn global_threshold_beacon_roster_hash_iter_v1<", BEACON_ROSTER_PATH))
    require_all(BEACON_ROSTER_PATH, digest, (
        "I:ExactSizeIterator<Item=&'aPeerId>+Clone,",
        "*iroha_crypto::HashOf::new(&validation::RosterIter(roster)).as_ref()",
    ))
    codec = compact_rust(rust_item(
        read(BEACON_ROSTER_CODEC_PATH),
        "impl<'a, I> norito::core::SerializePayload for RosterIter<I>",
        BEACON_ROSTER_CODEC_PATH))
    require_all(BEACON_ROSTER_CODEC_PATH, codec, (
        "I:ExactSizeIterator<Item=&'aPeerId>+Clone,",
        "norito::core::write_element_sequence::<PeerId,_>(writer,self.0.clone())",
    ))
    sealed = read(BEACON_SEALED_SESSION_PATH)
    recheck = compact_rust(rust_item(sealed, "    pub fn check_binding(", BEACON_SEALED_SESSION_PATH))
    require_all(BEACON_SEALED_SESSION_PATH, recheck, (
        "validate_binding(self.record(),expected)",
    ))
    binding = compact_rust(rust_item(sealed, "fn validate_binding(", BEACON_SEALED_SESSION_PATH))
    require_all(BEACON_SEALED_SESSION_PATH, binding, (
        "ifsource.version!=iroha_data_model::consensus::GLOBAL_THRESHOLD_BEACON_VERSION_V1{"
        "returnErr(GlobalThresholdBeaconError::UnsupportedVersion{actual:source.version,});}",
        "ifsource.network_id!=expected.network_id{returnErr(GlobalThresholdBeaconError::NetworkMismatch);}",
        "ifsource.session_id!=expected.session_id{returnErr(GlobalThresholdBeaconError::SessionMismatch);}",
        "ifsource.roster_hash!=expected.roster_hash{returnErr(GlobalThresholdBeaconError::RosterMismatch);}",
        "ifsource.transcript_hash!=expected.transcript_hash{returnErr(GlobalThresholdBeaconError::TranscriptMismatch);}",
        "beacon::validate_adaptive_dkg_geometry(source)?;",
    ))


def require_beacon_borrowed_witness(beacon: str, producer: str, control: str) -> None:
    """Bind the original prepared context to the exact borrowed witness encoder.

    The complete build/encode items, direct module routes and producer import
    are bound. The small codec module pin includes its imports and macros.
    Surrounding producer type/name resolution, Pulse/ControlWitness definitions,
    Norito serializer semantics and compiler/runtime behavior remain explicit
    premises. This source check does not establish byte, allocation or runtime
    equivalence and does not qualify production.
    """
    for declaration in ("pub mod control;", "pub mod producer;"):
        construction_rust_item(beacon, declaration, EPOCH_BEACON_PATH)
    construction_rust_item(producer, "use super::control;", BEACON_PRODUCER_PATH)
    build = construction_rust_item(
        producer, "pub(crate) fn build(", BEACON_PRODUCER_PATH, "impl NativeBeaconProducer")
    expected_build = """
        pub(crate) fn build(
            &self,
            context: &ControlWitnessContext,
        ) -> Result<ControlWitness, NativeBeaconError> {
            let source = ApplicationControlContext {
                instance: self.instance,
                epoch: context.epoch,
                height: context.height,
                parent_hash: context.parent_hash,
                parent_result: context.parent_result,
            };
            if self.prepared.as_ref() != Some(&source) {
                return Err(NativeBeaconError::Context);
            }
            if let Some(duty) = self.pq_duty {
                let height = context.height;
                return match duty {
                    PqDuty::PublicFrame => self
                        .pq_control
                        .as_ref()
                        .filter(|(original, _)| *original == source)
                        .map(|(_, control)| *control)
                        .ok_or(NativeBeaconError::AwaitingShares { height }),
                    PqDuty::Election if self.pq_election == Some(source) => Ok(ControlWitness::empty()),
                    PqDuty::Election => Err(NativeBeaconError::AwaitingElection { height }),
                };
            }
            let pulse = match &self.active {
                None => None,
                Some(active) => Some(active.finalized.ok_or(NativeBeaconError::AwaitingShares {
                    height: context.height,
                })?),
            };
            control::encode(pulse.as_ref()).map_err(NativeBeaconError::from)
        }
    """
    if rust_token_digest(build) != rust_token_digest(expected_build):
        raise RuntimeError(
            f"{BEACON_PRODUCER_PATH}: original prepared context and actual demanded shares "
            "must reach the borrowed witness encoder with error propagation"
        )
    encode = construction_rust_item(control, "pub fn encode(", BEACON_CONTROL_PATH)
    expected_encode = """
        pub fn encode(pulse: Option<&Pulse>) -> Result<ControlWitness, ControlCodecError> {
            let mut witness = ControlWitness::empty();
            if let Some(pulse) = pulse {
                norito::core::write_canonical_to_writer(pulse, &mut witness)?;
            }
            Ok(witness)
        }
    """
    if rust_token_digest(encode) != rust_token_digest(expected_encode):
        raise RuntimeError(
            f"{BEACON_CONTROL_PATH}: borrowed original pulse must stream into its returned "
            "witness with codec error propagation"
        )
    if rust_token_digest(control) != "fc542c8e9acb60d3aa77f204887fbe6792ea217b187bd707a21735a5e14f8804":
        raise RuntimeError(f"{BEACON_CONTROL_PATH}: borrowed witness codec changed defining module tokens")


def require_parliament_beacon_requirement(beacon: str, producer: str, readiness: str) -> None:
    """Authenticated root ownership and consensus-native demand gate every consumer.

    Only global NPoS roots demand native control. The signed beacon policy
    selects a threshold pulse or a PQ freeze and opening. No Parliament row
    schedules or vetoes either. Only the HC224 mutation reads the slot index.
    """
    require_borrowed_beacon_roster_and_sealed_binding()
    path = EPOCH_BEACON_PATH
    ownership = compact_rust(rust_item(beacon, "fn owns_global_control(", path))
    expected_ownership = compact_rust("""
        fn owns_global_control(
            scope: SumeragiRootScope,
            world: &impl WorldReadOnly,
            current: &ValidatorEpochContextV1,
        ) -> Result<bool, String> {
            scope.validate().map_err(|error| error.to_string())?;
            if matches!(scope, SumeragiRootScope::Global) {
                return Ok(true);
            }
            if current.mode != ConsensusMode::Permissioned
                || current.authorization.beacon != BeaconEpochBindingV1::Bootstrap
                || world.active_global_beacon_key_session().is_some()
                || world.global_beacon_pulses().iter().next().is_some()
            {
                return Err("private root cannot own global epoch or beacon control".into());
            }
            Ok(false)
        }
    """)
    if ownership != expected_ownership:
        raise RuntimeError(
            f"{path}: private roots must refuse global control custody from native "
            "signals alone, never from governance rows"
        )
    # The PQ freeze is a native duty. Only the test mutation consults Parliament.
    requirement = compact_rust(rust_item(beacon, "pub fn required(", path))
    expected = compact_rust("""
        pub fn required(
            scope: SumeragiRootScope,
            world: &impl WorldReadOnly,
            current: &ValidatorEpochContextV1,
            height: u64,
        ) -> Result<bool, String> {
            if !owns_global_control(scope, world, current)? {
                return Ok(false);
            }
            let pq = current.authorization.beacon == BeaconEpochBindingV1::PqV1;
            if pq
                && (world.active_global_beacon_key_session().is_some()
                    || world.global_beacon_key_sessions().iter().next().is_some()
                    || world.global_beacon_pulses().iter().next().is_some())
            {
                return Err("PQ consensus cannot carry threshold beacon state".into());
            }
            let native = current.mode == ConsensusMode::Npos
                && (height.checked_add(1) == Some(current.authorization.last_height)
                    || (pq && height.checked_add(2) == Some(current.authorization.last_height)));
            #[cfg(all(test, sumeragi_core_mutation = "HC224"))]
            {
                Ok(native
                    || world
                        .parliament_required_beacon_pulse_slots()
                        .get(&(BeaconSessionId::for_network_v1(&current.network_id), height))
                        .is_some_and(|attempts| !attempts.is_empty()))
            }
            #[cfg(not(all(test, sumeragi_core_mutation = "HC224")))]
            {
                Ok(native)
            }
        }
    """)
    if requirement != expected:
        raise RuntimeError(
            f"{path}: native demand must follow the signed NPoS beacon schedule, "
            "with the Parliament index confined to the HC224 mutation hook"
        )
    # Whole-body equality above places the one index read inside the hook. Every
    # other live statement of the file is free of governance state.
    require_parliament_identifiers(
        path, "consensus pulse demand", production_rust(beacon),
        ("parliament_required_beacon_pulse_slots",),
    )
    # The in-file unit test holds a retained index row against both roots.
    scope_module = "mod root_scope_tests {"
    if live_item_attributes(mask_rust(beacon), scope_module, path) != ("#[cfg(test)]",):
        raise RuntimeError(f"{path}: the root-scope tests must stay a compiled test module")
    pinned_test(
        rust_item(beacon, scope_module, path), path,
        "fn retained_parliament_slot_row_creates_no_demand_on_private_or_global_root() {",
        (
            "world.parliament_required_beacon_pulse_slots.insert(slot,row.clone());",
            "assert_eq!(view.parliament_required_beacon_pulse_slots().get(&slot),Some(&row));"
            "assert_eq!(required(scope,&view,&epoch,7),Ok(false));"
            "assert_eq!(required(SumeragiRootScope::Global,&view,&epoch,7),Ok(false));"
            "assert_eq!(owns_global_control(scope,&view,&epoch),Ok(false));",
            "letcaptured=capture(scope,&view,hashes.block_hashes(),&epoch,1,None,None).unwrap();"
            "assert!(captured.pulse().is_none()&&captured.link().is_none());",
            "wrong_mode.mode=ConsensusMode::Npos;"
            "assert!(required(scope,&view,&wrong_mode,7).unwrap_err().contains());}",
        ),
        ('.unwrap_err().contains("globalepochorbeacon")',),
    )
    # Follower admission: a demanded pulse is obligatory, an unrequested one is
    # refused, and a supplied pulse passes the committed slot history and the
    # height roster before its threshold proof is verified.
    admission = compact_rust(rust_item(beacon, "pub fn capture(", path))
    admission_order = (
        "current.validate()?;",
        compact_rust("""
            match (height, expected_context.as_ref()) {
                (1, None) if supplied.is_none() => {}
                (1, _) => {
                    return Err(
                        "signed genesis cannot contain a native pulse or native parent context".into(),
                    );
                }
                (_, Some(context)) => {
                    context.validate().map_err(str::to_owned)?;
                    if context.epoch != current.authorization.epoch
                        || context.epoch_context_id != current.context_id()?
                    {
                        return Err(
                            "native beacon expected context differs from the authenticated epoch".into(),
                        );
                    }
                }
                (_, None) => {
                    return Err(
                        "native beacon admission lacks its independently checked native context".into(),
                    );
                }
            }
        """),
        compact_rust("""
            if height < current.authorization.first_height
                || height > current.authorization.last_height
                || u64::try_from(hashes.hash_count())
                    .ok()
                    .and_then(|height| height.checked_add(1))
                    != Some(height)
            {
                return Err("native beacon witness is outside its exact committed prestate".into());
            }
        """),
        "letdemanded=required(scope,world,current,height)?;",
        # PqV1 must leave both threshold fields empty. The native header source
        # and schedule separately verify the original control and its lease.
        compact_rust("""
            if current.authorization.beacon == BeaconEpochBindingV1::PqV1 {
                if supplied.is_some() {
                    return Err("unexpected threshold pulse under PQ beacon policy".into());
                }
                return Ok(VerifiedEpochPulse { pulse: None, link: None, });
            }
        """),
        compact_rust("""
            let Some(pulse) = supplied else {
                return if demanded {
                    Err("mandatory native beacon control witness is absent".into())
                } else {
                    Ok(VerifiedEpochPulse {
                        pulse: None,
                        link: None,
                    })
                };
            };
        """),
        compact_rust("""
            if !demanded {
                return Err("native beacon control witness was not requested".into());
            }
        """),
        compact_rust("""
            if pulse.network_id != current.network_id
                || pulse.height != height
                || pulse.round != crate::beacon::GLOBAL_THRESHOLD_BEACON_PULSE_ROUND_V1
            {
                return Err("native beacon witness changes its network, height or round".into());
            }
            let parent = height
                .checked_sub(1)
                .filter(|height| *height > 0)
                .ok_or("native beacon witness lacks finalized parent")?;
            let index = usize::try_from(parent - 1).map_err(|_| "native beacon parent index overflows")?;
            let anchor = GlobalThresholdBeaconChainAnchorV1 {
                height: parent,
                block_hash: *hashes
                    .hash_at(index)
                    .ok_or("native beacon parent is absent")?,
            };
        """),
        "validate_pending_slot(world,current,height)?;",
        compact_rust("""
            if world.global_beacon_pulses().get(&pulse.pulse_id).is_some() {
                return Err("native beacon witness repeats a committed pulse".into());
            }
            if world.active_global_beacon_key_session() != Some(pulse.session_id) {
                return Err("native beacon witness uses an inactive session".into());
            }
        """),
        compact_rust("""
            if !record.is_active_at(height)
                || record.session.adaptive_dkg.finalized_at_height > parent
                || record.session.adaptive_dkg.session.authority_generation
                    != current.authorization.authority_generation
                || (current.authorization.beacon != BeaconEpochBindingV1::Bootstrap
                    && current.authorization.beacon != BeaconEpochBindingV1::Installed(installed))
            {
                return Err("native beacon witness changes the authorized generation or transcript".into());
            }
        """),
        "letpeers=current.committee.iter().map(|seat|&seat.validator);",
        "authenticated_global_threshold_beacon_roster_hash_iter_v1(&record.session,peers)",
        compact_rust("""
            let binding = GlobalThresholdBeaconSessionBindingV1 {
                network_id: current.network_id,
                session_id: pulse.session_id,
                roster_hash,
                transcript_hash: record.session.transcript_hash,
            };
            let session = &record.session;
            session
                .check_binding(&binding)
                .map_err(|error| error.to_string())?;
            let link = verify_finalized_global_threshold_beacon_pulse_v1(
                session,
                &pulse,
                anchor,
                expected_context
                    .as_ref()
                    .ok_or("native pulse has no parent context")?,
            )
            .map_err(|error| error.to_string())?;
        """),
    )
    positions = [admission.find(token) for token in admission_order]
    if (any(admission.count(token) != 1 for token in admission_order)
            or positions != sorted(positions)):
        raise RuntimeError(
            f"{path}: follower admission must require, refuse and authenticate the committed demand"
        )
    require_all(path, admission, (
        "record.session.adaptive_dkg.session.authority_generation!=current.authorization.authority_generation",
        "current.authorization.beacon!=BeaconEpochBindingV1::Installed(installed)",
        "Ok(VerifiedEpochPulse{pulse:Some(pulse),link:Some(link),})",
    ))
    pending = compact_rust(rust_item(beacon, "fn validate_pending_slot(", path))
    expected_pending = compact_rust("""
        fn validate_pending_slot(
            world: &impl WorldReadOnly,
            current: &ValidatorEpochContextV1,
            height: u64,
        ) -> Result<(), String> {
            let slot = (BeaconSessionId::for_network_v1(&current.network_id), height);
            if world.global_beacon_pulse_slots().get(&slot).is_some()
                || world.global_beacon_pulse_slots().len() != world.global_beacon_pulses().len()
            {
                return Err("native beacon witness repeats or contradicts committed pulse history".into());
            }
            if let Some(previous) = world
                .global_beacon_latest_pulse()
                .get(&GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY)
            {
                previous.validate().map_err(|error| error.to_string())?;
                if (
                    height,
                    crate::beacon::GLOBAL_THRESHOLD_BEACON_PULSE_ROUND_V1,
                ) <= (previous.height, previous.round)
                {
                    return Err("native beacon witness does not advance pulse history".into());
                }
            } else if world.global_beacon_pulses().iter().next().is_some() {
                return Err("native beacon history lost its latest cursor".into());
            }
            Ok(())
        }
    """)
    if pending != expected_pending:
        raise RuntimeError(
            f"{path}: the committed slot check must keep slot uniqueness, count equality and "
            "the monotonic cursor, with no governance veto"
        )

    # Local production opens one round only on that same committed demand, after
    # the committed slot check, and never builds an empty witness for it.
    producer_path = BEACON_PRODUCER_PATH
    code = compact_rust(mask_rust(producer))
    if code.count("super::required(") != 1 or code.count("ActiveRound::open(") != 1:
        raise RuntimeError(
            f"{producer_path}: native production must retain one original beacon requirement"
        )
    parent_source = compact_rust(rust_item(producer, "    fn parent_source(", producer_path))
    parent_order = (
        "ifcontext.instance!=self.instance||applied.0.checked_add(1)!=Some(context.height)"
        "||applied.1!=context.parent_hash||u64::try_from(state.height()).ok()!=Some(applied.0)"
        "{returnErr(NativeBeaconError::Context);}",
        compact_rust("""
            let parent = state.native_execution_tip().ok_or_else(|| {
                NativeBeaconError::Source("published State has no original execution tip".into())
            })?;
        """),
        compact_rust("""
            let journal_matches = {
                #[cfg(all(test, sumeragi_core_mutation = "HC17"))]
                { true }
                #[cfg(not(all(test, sumeragi_core_mutation = "HC17")))]
                { state.block_hashes().last() == Some(&parent.iroha_hash()) }
            };
            if parent.height() != applied.0 || !journal_matches {
                return Err(NativeBeaconError::Source(
                    "original execution tip differs from the published State hash journal".into(),
                ));
            }
        """),
        "ifparent.core_hash()!=context.parent_hash||parent.result()!=context.parent_result"
        "{returnErr(NativeBeaconError::Context);}",
        "Ok(parent)}",
    )
    positions = [parent_source.find(token) for token in parent_order]
    if (any(parent_source.count(token) != 1 for token in parent_order)
            or positions != sorted(positions) or not parent_source.endswith(parent_order[-1])):
        raise RuntimeError(
            f"{producer_path}: native production must authenticate the original tip and published parent cut"
        )
    source = compact_rust(rust_item(producer, "    fn ensure_source<'state>(", producer_path))
    activation = compact_rust("""
        let pq_duty = match current.authorization.beacon {
            BeaconEpochBindingV1::PqV1 if required => Some(PqDuty::PublicFrame),
            BeaconEpochBindingV1::PqV1 if context.height == current.authorization.last_height => {
                Some(PqDuty::Election)
            }
            _ => None,
        };
        let active = if required && pq_duty.is_none() {
            super::validate_pending_slot(state.world(), current, context.height)
                .map_err(NativeBeaconError::Source)?;
            Some(ActiveRound::open(
    """)
    installed = "self.active=active;self.pq_duty=pq_duty;self.prepared=Some(*context);Ok(current)}"
    source_order = (
        "letparent=self.parent_source(state,context,applied)?;",
        "letretained=state.world().consensus_schedule();",
        ".ready(context.height)",
        "ifcurrent.network_id!=*state.network_id()||schedule::core_epoch(current)",
        compact_rust("""
            let root_scope = crate::sumeragi::lanes::routing::committed_root_scope(state.world())
                .ok_or_else(|| {
                    NativeBeaconError::Source("native control requires immutable root scope".into())
                })?;
            let required = super::required(root_scope, state.world(), current, context.height)
                .map_err(NativeBeaconError::Source)?;
        """),
        "ifself.prepared.as_ref()==Some(context){returnOk(current);}",
        activation,
        "GlobalThresholdBeaconChainAnchorV1{height:applied.0,block_hash:parent.iroha_hash(),}",
        ")?)}else{None};",
        installed,
    )
    positions = [source.find(token) for token in source_order]
    if (any(source.count(token) != 1 for token in source_order)
            or positions != sorted(positions) or not source.endswith(installed)):
        raise RuntimeError(
            f"{producer_path}: native production must activate only on the committed demand"
        )
    require_beacon_borrowed_witness(beacon, producer, read(BEACON_CONTROL_PATH))
    # The current producer verifies original share custody directly before its
    # first signing call. A cached source/share cannot turn this into a detached
    # attestation flag or project the signing refusal into a successful output.
    drive = compact_rust(rust_item(producer, "    pub(crate) fn drive(", producer_path))
    signing = compact_rust("""
        if active.own.is_none()
            && let (Some(index), Some(signer)) = (active.local, self.signer.as_ref())
        {
            signer
                .attest_partial_signing_capability(active.aggregator.session(), index)
                .map_err(|_| NativeBeaconError::LocalSigning)?;
            let partial = signer
                .sign_partial(active.aggregator.session(), active.aggregator.payload())
                .map_err(|_| NativeBeaconError::LocalSigning)?;
    """)
    if drive.count(signing) != 1:
        raise RuntimeError(
            f"{producer_path}: native signing must attest original session custody "
            "and propagate refusal before signing"
        )
    # Both the threshold horizon and current PQ readiness ignore governance state.
    require_parliament_identifiers(
        producer_path, "native pulse production", production_rust(producer), ()
    )
    require_parliament_identifiers(
        BEACON_READINESS_PATH, "the native readiness horizon", production_rust(readiness), ()
    )
    refresh_owner = "    pub(crate) fn refresh_readiness("
    refresh, _ = live_rust_item(readiness, refresh_owner, BEACON_READINESS_PATH)
    require_ordered_once(BEACON_READINESS_PATH, refresh_owner, refresh, (
        "if!super::super::owns_global_control(root_scope,world,current)"
        ".map_err(NativeBeaconError::Source)?{",
        "next_required_pulse_height:None,",
        "letnext=(current.mode==ConsensusMode::Npos)"
        ".then(||current.authorization.last_height.checked_sub(1))"
        ".flatten().filter(|height|*height>=context.height);",
        "next_required_pulse_height:next,",
        "ifcurrent.authorization.beacon==BeaconEpochBindingV1::PqV1{"
        "letdemand=super::super::required(root_scope,world,current,context.height)"
        ".map_err(NativeBeaconError::Source)?;",
        "letavailable=ifdemand{self.pq_control.as_ref().is_some_and(|(original,_)|original==context)}"
        "elseifcontext.height==current.authorization.last_height{self.pq_election.as_ref()==Some(context)}"
        "else{true};",
        "ready:local.is_none()||available,});returnOk(());}",
        "horizon.session_covers_next_pulse=next.is_some_and(|height|record.is_active_at(height));",
    ))
    if refresh.count("next_required_pulse_height") != 2 or refresh.count("letnext=") != 1:
        raise RuntimeError(
            f"{BEACON_READINESS_PATH}: the readiness horizon must have one native source"
        )
    for relative, text in (
        (path, beacon), (producer_path, producer), (BEACON_READINESS_PATH, readiness),
    ):
        for scan in ("requires_beacon_pulse_at(", "classifies_beacon_pulse_unavailable_at(",
                     "classifies_release_pulse_unavailable_at(",
                     "parliament_unavailable_beacon_pulse_slots", "parliament_attempts"):
            if scan in text:
                raise RuntimeError(
                    f"{relative}: beacon demand regressed to a Parliament attempt or "
                    "unavailable-slot scan"
                )


RESTORE_TESTS_PATH = "crates/iroha_core/src/state/deserialize_world.rs"
SORTITION_ISI_TESTS_PATH = (
    "crates/iroha_core/src/smartcontracts/isi/world_parliament_initial_sortition_tests.rs"
)
MUTATION_GATE_PATH = "scripts/sumeragi_mutation_gate.py"
SUMERAGI_SPEC_PATH = "specs/sumeragi.md"
HC224_KILL_TEST = (
    "pending_parliament_slots_create_no_native_control_demand_and_never_block_unrelated_work"
)
HC224_KILL_TEST_PATH = "sumeragi::epoch_beacon::producer::tests::execution_tests::" + HC224_KILL_TEST


def pinned_test(
    source: str, relative: str, declaration: str, code_tokens: tuple[str, ...],
    literal_tokens: tuple[str, ...] = (),
) -> None:
    """One compiled `#[test]` runs every pinned assertion once, in order, with no early exit.

    `code_tokens` are matched on whitespace-free code with comments and literals
    masked, so a commented or quoted copy is not an assertion. `literal_tokens` are
    matched likewise on code that keeps its literals.
    """
    if live_item_attributes(mask_rust(source), declaration, relative) != ("#[test]",):
        raise RuntimeError(f"{relative}: {declaration} must be a compiled test")
    code, text = live_rust_item(source, declaration, relative)
    require_no_early_exit(relative, declaration, code)
    require_ordered_once(relative, declaration, code, code_tokens)
    require_ordered_once(relative, declaration, text, literal_tokens)


def pinned_helper(
    source: str, relative: str, declaration: str, code_tokens: tuple[str, ...]
) -> None:
    """One live test helper keeps every pinned statement once, in order, with no early exit."""
    code, _ = live_rust_item(source, declaration, relative)
    require_no_early_exit(relative, declaration, code)
    require_ordered_once(relative, declaration, code, code_tokens)


def require_parliament_pulse_isolation_evidence(
    execution_tests: str, restore: str, sortition_tests: str, mutation_gate: str, spec: str
) -> None:
    """A missing Parliament pulse blocks no block, replay, restore or later consumption.

    The HC224 kill test runs the real execution path over a pending governance
    slot; the NPoS test shows the native obligation is unchanged by that state;
    the restore tests show a wait survives a snapshot on its exact slot; the
    rotation test shows late consumption uses the retained session and nothing
    else. The mutation gate and the spec each carry exactly one HC224 row.

    The two Result-aware assertion owners have complete literal-preserving item
    pins: extra branches, loops or dormant closures cannot keep their assertion
    text while disabling it. Surrounding helpers/fixtures, macro and type/name
    resolution, compiler and runtime behavior remain explicit premises. These
    source checks do not execute or qualify the native tests.
    """
    path = BEACON_EXECUTION_TESTS_PATH
    pinned_helper(execution_tests, path, "fn admit(", (
        "chain.setup_world_at(2_000,|transaction|{"
        "transaction.world.put_parliament_attempt(attempt).expect();});",
    ))
    pinned_helper(execution_tests, path, "fn slot_index(", (
        "chain.state().view().world().parliament_required_beacon_pulse_slots().iter()"
        ".map(|(slot,attempts)|(*slot,attempts.clone())).collect()}",
    ))
    pinned_helper(execution_tests, path, "fn assert_sortition_awaits(", (
        "letattempt=view.world().parliament_attempts().get(&attempt_id).expect();",
        "forbodyin[ParliamentBody::RulesCommittee,ParliamentBody::PolicyJury]{",
        "letelection=attempt.election(&BodyElectionAttemptId::derive_v1(attempt_id,body,0))"
        ".expect().attempt();",
        "assert_eq!(election.status,BodyElectionAttemptStatusV1::AwaitingPulse);",
        "assert_eq!((election.request.beacon_session_id,election.request.pulse_height),"
        "(logical_session(chain),slot),",
    ))
    pinned_helper(execution_tests, path, "fn assert_no_pulse(", (
        "assert!(view.world().global_beacon_pulses().iter().next().is_none());",
        "assert!(view.world().global_beacon_pulse_slots().iter().next().is_none());",
        "assert!(view.world().global_beacon_latest_pulse()"
        ".get(&GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY).is_none());",
    ))
    pinned_helper(execution_tests, path, "fn assert_no_demand_at_next_height(", (
        "letheight=chain.height()+1;",
        "letcurrent=&retained.ready(height).unwrap().epoch;",
        "assert_eq!(current.mode,ConsensusMode::Permissioned);",
        "assert!(!super::super::super::required(SumeragiRootScope::Global,view.world(),"
        "current,height).unwrap(),",
        "letmutproducer=NativeBeaconProducer::new(chain.instance(),Some(key),None);",
        "assert!(producer.drive(&view,&context,applied).expect().is_none());",
        "assert!(producer.active.is_none(),",
        "assert!(producer.build(&build_context(&context,0)).expect().is_empty());",
    ))
    pinned_helper(execution_tests, path, "fn commit_unrelated_work(", (
        "chain.commit(Vec::new());letstored=chain.committed(chain.height());",
        "assert!(stored.block().has_consensus_work());",
        "assert_eq!(stored.block().external_transactions().len(),1);",
        "assert!(stored.block().network_output_at(0)"
        ".is_some_and(|(_,output)|output.result.is_ok()),",
        "assert!(stored.header().unwrap().control_witness.is_empty());",
        "assert_eq!(stored.commitment().beacon,None);",
    ))
    pinned_helper(execution_tests, path, "fn invalid(", (
        "letoutcome=executor.execute(candidate,&hash,false);",
        "assert!(matches!(outcome,Ok(Some(ExecOutcome::Invalid))),);",
        "assert_eq!(u64::try_from(view.height()).unwrap(),chain.height());",
        "assert!(view.world().global_beacon_pulses().is_empty());",
        "assert!(view.world().global_beacon_pulse_slots().is_empty());",
    ))
    pinned_test(execution_tests, path, f"fn {HC224_KILL_TEST}() {{", (
        "constSLOT:u64=9;",
        "letmutcustody=seeded(prefix());letmutchain=prefix();letmutreplay=prefix();",
        "crate::beacon::tests::pending_batched_sortition_attempt("
        "&chain.network_id(),&roster(&chain),SLOT,);",
        # The index row is present on every chain and the generation awaits the slot.
        "fortargetin[&custody.chain,&chain,&replay]{admit(target,attempt.clone());"
        "assert_eq!(slot_index(target),"
        "vec![((logical_session(target),SLOT),BTreeSet::from([attempt_id]))],);"
        "assert_sortition_awaits(target,attempt_id,SLOT);}",
        "assert!(chain.state().view().world().active_global_beacon_key_session().is_none()"
        "&&chain.state().view().world().global_beacon_key_sessions().iter().next().is_none(),",
        # Not required; a producer without any session reports nothing; no seat signs.
        "assert_no_demand_at_next_height(&chain);{letview=custody.chain.state().view();"
        "letapplied=(8,custody.context.parent_hash);forproducerin&mutcustody.producers{"
        "assert!(producer.drive(&view,&custody.context,applied).unwrap().is_none());"
        "assert!(producer.active.is_none());"
        "assert!(producer.build(&build_context(&custody.context,0)).unwrap().is_empty());}}",
        "assert!(custody.counts.iter().all(|count|count.load(Ordering::SeqCst)==0),",
        # The slot block commits unrelated work with the empty witness and no pulse row.
        "letindex=slot_index(&chain);letninth=commit_unrelated_work(&mutchain);"
        "assert_eq!(chain.height(),SLOT);assert_no_pulse(&chain);"
        "assert_sortition_awaits(&chain,attempt_id,SLOT);assert_eq!(slot_index(&chain),index);",
        # The same body carrying a genuine pulse is Invalid; without it, Valid.
        "with_pulse.control_witness="
        "control::encode(Some(genuine_pulse_at_next_height(&custody,&custody.chain)).as_ref()).unwrap();"
        "letunrequested=custody.chain.author_payload(with_pulse,bytes.clone());"
        "invalid(&mutexecutor_in(&custody.chain,ConsensusMode::Permissioned,"
        "ninth.block().header().creation_time(),),"
        "&custody.chain,&unrequested,);",
        "assert!(matches!(executor_in(&custody.chain,ConsensusMode::Permissioned,"
        "ninth.block().header().creation_time(),)"
        ".execute(&requested_nothing,&hash,false),Ok(Some(ExecOutcome::Valid{..}))),",
        "assert_sortition_awaits(&custody.chain,attempt_id,SLOT);",
        # Every later block likewise, far past the unserved slot.
        "whilechain.height()+1<release{assert_no_demand_at_next_height(&chain);"
        "commit_unrelated_work(&mutchain);assert_no_pulse(&chain);"
        "assert_sortition_awaits(&chain,attempt_id,SLOT);"
        "assert_eq!(slot_index(&chain),index);}",
        "assert!(chain.height()-SLOT>=12&&chain.height()>=BALLOT_REGISTERED_AT);",
        # Cold replay reproduces every certified result over the same pending request.
        "replay.replay_from(&chain).expect();assert_eq!(replay.height(),chain.height());"
        "forheightinSLOT..=chain.height(){"
        "assert_eq!(replay.committed(height).core_hash(),chain.committed(height).core_hash());"
        "assert_eq!(replay.committed(height).result(),chain.committed(height).result());}"
        "assert_no_pulse(&replay);assert_sortition_awaits(&replay,attempt_id,SLOT);"
        "assert_eq!(slot_index(&replay),index);",
        # TODO: the timed-OVN release-slot half below leaves with the timed-OVN ballot
        # (specs/parliament_private_ballot_design.md 12.2 step 4).
        "admit(&chain,ballot_attempt);assert_eq!(chain.height()+1,release);",
        "assert_no_demand_at_next_height(&chain);assert_no_pulse(&chain);"
        "assert_sortition_awaits(&chain,attempt_id,SLOT);letview=chain.state().view();",
        "assert!(stored.requires_beacon_pulse_at(logical_session(&chain),release));}",
    ))
    # Preserve the exact bodies as well as their explanatory assertion sequence.
    # Token presence alone would allow an intact assertion under `if false`.
    for declaration, attributes, expected in (
        ("fn invalid(", (), "487d195192345c1710f0ffe7c66b000d1442c41459d84e335aed1bdc6e2e98f6"),
        (f"fn {HC224_KILL_TEST}() {{", ("#[test]",), "a7f6814ad38d361ab9e76564378ef495f85efdfca06e6f0e8782fee21affefcf"),
    ):
        item = construction_rust_item(execution_tests, declaration, path, attributes=attributes)
        if rust_token_digest(item) != expected:
            raise RuntimeError(f"{path}: Result-aware assertion owner changed its complete body")
    # The native obligation at the NPoS pre-boundary height is unchanged by a pending
    # governance slot that the alignment rule put on that same height.
    pinned_test(
        execution_tests, path,
        "fn npos_boundary_pulse_stays_mandatory_with_or_without_pending_parliament_slots() {",
        (
            "fnmandatory_at_nine(fixture:Fixture)->(Fixture,Pulse){",
            "letrefusal=matchfixture.chain.begin_proposal(proposal,ControlWitness::empty())"
            "{Ok(_)=>panic!(),Err(refusal)=>refusal,};",
            "assert_eq!(fixture.chain.height(),8);",
            "fixture.chain.commit_with_control(Some(50_000),Vec::new(),Signers::Quorum,witness);",
            "assert_eq!(stored.commitment().beacon,Some(pulse));",
            "assert_eq!(view.world().global_beacon_pulse_slots()"
            ".get(&(logical_session(&fixture.chain),9)),Some(&pulse.pulse_id));",
            "let(plain,_)=mandatory_at_nine(fixture());"
            "assert!(slot_index(&plain.chain).is_empty());",
            "letmutchain=npos_prefix(4);",
            "crate::beacon::tests::pending_batched_sortition_attempt_with_schedule("
            "&chain.network_id(),&roster(&chain),3,3,NPOS_EPOCH_LENGTH_BLOCKS,);"
            "assert_eq!(slot,9,",
            "admit(&chain,attempt);letindex=slot_index(&chain);assert_eq!(index,"
            "vec![((logical_session(&chain),9),BTreeSet::from([attempt_id]))]);",
            "whilechain.height()<8{",
            "assert_eq!(current.mode,ConsensusMode::Npos);"
            "assert!(!super::super::super::required(SumeragiRootScope::Global,view.world(),"
            "current,height).unwrap(),",
            "commit_unrelated_work(&mutchain);assert_no_pulse(&chain);"
            "assert_sortition_awaits(&chain,attempt_id,9);assert_eq!(slot_index(&chain),index);}",
            "let(present,pulse)=mandatory_at_nine(seeded(chain));"
            "assert_sortition_awaits(&present.chain,attempt_id,9);"
            "assert_eq!(slot_index(&present.chain),index);",
            ".verified_pulse(logical_session(&present.chain),9),Some(("
            "iroha_data_model::governance::types::BeaconPulseId::new(pulse.pulse_id),"
            "crate::beacon::global_threshold_beacon_governance_seed_v1(&pulse,9),)));}",
        ),
        ('assert!(refusal.contains("Invalid"),"{refusal}");',),
    )

    # Restore: no Parliament state vetoes a stored pulse, and a wait far past its
    # unserved slot restores on exactly that slot, never on a later pulse.
    awaiting = (
        "assert_eq!(election.status,"
        "iroha_data_model::governance::types::BodyElectionAttemptStatusV1::AwaitingPulse);"
    )
    rebuilt_index = (
        "assert_eq!(restored.parliament_required_beacon_pulse_slots.view().iter()"
        ".map(|(slot,attempts)|(*slot,attempts.clone())).collect::<Vec<_>>(),"
        "vec![(pulse_slot,BTreeSet::from([governance_attempt_id]))]"
    )
    restore_module = "mod global_beacon_persistence_tests {"
    if live_item_attributes(mask_rust(restore), restore_module, RESTORE_TESTS_PATH) != (
            "#[cfg(test)]",):
        raise RuntimeError(
            f"{RESTORE_TESTS_PATH}: the pulse persistence tests must stay a compiled test module"
        )
    restore_tests = rust_item(restore, restore_module, RESTORE_TESTS_PATH)
    pinned_test(
        restore_tests, RESTORE_TESTS_PATH,
        "fn restore_accepts_pulse_at_a_slot_a_pending_sortition_election_names() {",
        (
            "crate::beacon::tests::pending_batched_sortition_attempt("
            "&network_id,&roster,pulse.height,);",
            "assert_eq!(attempt.election(&election_attempt_id).expect().attempt()"
            ".request.pulse_height,pulse.height);",
            "world.global_beacon_pulses.insert(pulse.pulse_id,pulse);",
            "world.parliament_attempts.insert(governance_attempt_id,attempt);"
            "validate_global_beacon_persistence(&world).expect();",
            awaiting + "assert_eq!(election.request.pulse_height,pulse.height);}",
        ),
    )
    pinned_test(
        restore_tests, RESTORE_TESTS_PATH,
        "fn world_snapshot_roundtrip_keeps_a_pulse_wait_on_its_exact_slot() {",
        (
            "crate::governance::parliament::pulse_awaiting_parliament_attempt_for_testing(",
            "attempt.validate_restored_height_v1(pulse_height+1_000_000).expect();",
            "world.parliament_attempts.insert(governance_attempt_id,attempt.clone());"
            "letencoded=json::to_json(&world).expect();",
            "letrestored=parse_world(",
            ".map_err(crate::state::deserialize::snapshot_format_error_for_test).expect();",
            "assert_eq!(restored_attempt,&attempt);",
            awaiting + "assert_eq!(election.request.pulse_height,pulse_height);}",
            rebuilt_index + ");}",
        ),
    )
    pinned_test(
        restore_tests, RESTORE_TESTS_PATH,
        "fn world_snapshot_roundtrip_past_an_unserved_slot_keeps_the_request_on_that_slot() {",
        (
            "constLATER_PULSE:u64=41;",
            "crate::beacon::signed_persisted_pulse_fixture_for_world(network_id,LATER_PULSE,&budget,);",
            "crate::governance::parliament::pulse_awaiting_parliament_attempt_for_testing(",
            "assert!(pulse_slot.1+12<LATER_PULSE);",
            awaiting + "assert_eq!((election.request.beacon_session_id,"
            "election.request.pulse_height),pulse_slot);}};pending(&attempt);",
            "forrestored_heightin[pulse_slot.1,pulse_slot.1+12,LATER_PULSE,"
            "LATER_PULSE+1_000_000,]{"
            "attempt.validate_restored_height_v1(restored_height).expect();}",
            "world.global_beacon_pulses.insert(pulse.pulse_id,pulse);"
            "world.global_beacon_pulse_slots.insert(later_slot,pulse.pulse_id);",
            "world.parliament_attempts.insert(governance_attempt_id,attempt.clone());"
            "validate_global_beacon_persistence(&world).expect();",
            "letrestored=parse_world(",
            ".map_err(crate::state::deserialize::snapshot_format_error_for_test).expect();",
            "assert_eq!(restored_attempt,&attempt);pending(restored_attempt);",
            rebuilt_index + ",",
            "assert_eq!(restored.global_beacon_pulse_slots.view().iter()"
            ".map(|(slot,id)|(*slot,*id)).collect::<Vec<_>>(),"
            "vec![(later_slot,pulse.pulse_id)]);}",
        ),
    )

    # Late consumption after a beacon rotation: the stored slot pulse verifies under
    # its retained session and yields the same seed; no substitute ever draws.
    refused = "refused(&mutstate_transaction,slot_height,"
    pinned_test(
        sortition_tests, SORTITION_ISI_TESTS_PATH,
        "fn parliament_sortition_consumes_the_slot_pulse_under_its_retained_session_after_rotation() {",
        (
            "constROTATION_HEIGHT:u64=10;constEXECUTION_HEIGHT:u64=12;",
            "ParliamentPermissionlessProgressPhase::AwaitingPulse,",
            "assert!(slot_height<ROTATION_HEIGHT&&ROTATION_HEIGHT<EXECUTION_HEIGHT);",
            "letpulse=session_a.pulse(anchor(slot_height),context);"
            "letother_height=session_a.pulse(anchor(slot_height+1),context);"
            "letsuccessor=session_b.pulse(anchor(slot_height),context);"
            "assert_eq!((pulse.height,successor.height),(slot_height,slot_height));"
            "assert_ne!(pulse.session_id,successor.session_id);",
            ".verified_pulse(slot.0,slot.1)};"
            "letseed=crate::beacon::global_threshold_beacon_governance_seed_v1(&pulse,slot_height);"
            "letexpected=Some((BeaconPulseId::new(pulse.pulse_id),seed));"
            "assert_eq!(verified(&state_transaction),expected);",
            "world.retire_global_beacon_key_session(pulse.session_id,ROTATION_HEIGHT).expect();",
            "world.activate_global_beacon_key_session(successor.session_id,ROTATION_HEIGHT)"
            ".expect();assert_eq!(world.active_global_beacon_key_session(),"
            "Some(successor.session_id));",
            "assert!(old.is_active_at(slot_height)&&!old.is_active_at(EXECUTION_HEIGHT));",
            "assert!(!new.is_active_at(slot_height)&&new.is_active_at(EXECUTION_HEIGHT));}"
            "assert_eq!(verified(&state_transaction),expected,);"
            "assert_eq!(crate::beacon::verified_persisted_global_threshold_beacon_governance_seed_v1("
            "&state_transaction.world,&network_id,&pulse,slot_height,),Ok(seed));",
            "==BodyElectionAttemptStatusV1::AwaitingPulse};",
            "leterror=consume(state_transaction,pulse_height,pulse_id).expect_err();",
            "assert!(rendered.contains(expected),",
            "assert!(awaiting_pulse(state_transaction));};",
            refused + "successor.pulse_id,UNKNOWN,);store(&mutstate_transaction,successor);"
            + refused + "successor.pulse_id,UNVERIFIED,);"
            "state_transaction.world.global_beacon_pulse_slots.insert(slot,successor.pulse_id);"
            + refused + "successor.pulse_id,UNVERIFIED,);"
            "assert_eq!(verified(&state_transaction),None);",
            refused + "other_height.pulse_id,MISMATCH,);"
            "consume(&mutstate_transaction,other_height.height,other_height.pulse_id,)"
            ".expect_err();assert!(awaiting_pulse(&state_transaction));",
            "store(&mutstate_transaction,tampered);" + refused + "pulse.pulse_id,UNVERIFIED,);"
            "assert_eq!(verified(&state_transaction),None);}store(&mutstate_transaction,pulse);",
            refused + "[0xE3;32],UNKNOWN);",
            "assert_eq!(verified(&state_transaction),expected);"
            "consume(&mutstate_transaction,slot_height,pulse.pulse_id).expect();",
            "assert_eq!(election.attempt().status,BodyElectionAttemptStatusV1::Drawing);"
            "assert_eq!(election.pulse_id(),Some(BeaconPulseId::new(pulse.pulse_id)));"
            "assert_eq!(election.pulse_output(),Some(seed),);}",
        ),
        (
            'constUNKNOWN:&str="unknownfinalizedbeaconpulse";'
            'constMISMATCH:&str="doesnotmatchthepersistedfinalizedbeaconpulse";'
            'constUNVERIFIED:&str="failedpublicDKGorfinal-signatureverification";',
        ),
    )

    # Sumeragi 13.4: exactly one HC224 row in the gate and in the spec, naming the test.
    # The gate is parsed, so a commented or quoted row is not a row.
    try:
        gate = ast.parse(mutation_gate)
    except SyntaxError as error:
        raise RuntimeError(f"{MUTATION_GATE_PATH}: cannot parse the mutation gate: {error}") from error

    def hc224_rows(node: ast.AST) -> list[ast.Call]:
        return [
            call for call in ast.walk(node)
            if isinstance(call, ast.Call) and isinstance(call.func, ast.Name)
            and call.func.id == "m" and call.args
            and isinstance(call.args[0], ast.Constant) and call.args[0].value == "HC224"
        ]

    core_tables = [
        statement.value for statement in gate.body
        if isinstance(statement, ast.Assign) and len(statement.targets) == 1
        and isinstance(statement.targets[0], ast.Name)
        and statement.targets[0].id == "CORE_MUTATIONS"
    ]
    rows = hc224_rows(gate)
    if len(core_tables) != 1 or len(rows) != 1 or hc224_rows(core_tables[0]) != rows:
        raise RuntimeError(
            f"{MUTATION_GATE_PATH}: HC224 must be a Core mutation row, exactly once"
        )
    row = rows[0]
    if (len(row.args) != 3 or row.keywords or not isinstance(row.args[2], ast.List)
            or [getattr(test, "value", None) for test in row.args[2].elts]
            != [HC224_KILL_TEST_PATH]):
        raise RuntimeError(
            f"{MUTATION_GATE_PATH}: Core mutation HC224 must have exactly one row killed by "
            f"{HC224_KILL_TEST_PATH} alone"
        )
    rows = [line for line in spec.splitlines() if "HC224" in line]
    cells = [cell.strip() for cell in rows[0].split("|")] if len(rows) == 1 else []
    if (len(cells) != 6 or cells[0] or cells[5] or cells[1] != "HC224"
            or "`epoch_beacon::required`" not in cells[2]
            or cells[3] != f"`{HC224_KILL_TEST}`" or not cells[4]):
        raise RuntimeError(
            f"{SUMERAGI_SPEC_PATH}: section 13.4 must have exactly one HC224 row killed by "
            f"{HC224_KILL_TEST}"
        )


def require_native_beacon_pulse_application(
    block: str, native_source: str, schedule: str
) -> None:
    """The signed header witness is the sole pulse owner, admitted before any write."""
    block_path = "crates/iroha_core/src/block.rs"
    payload = compact_rust(rust_item(
        block, "        fn validate_sumeragi_consensus_effects(", block_path
    ))
    require_all(block_path, payload, (
        "ifblock.global_beacon_pulse().is_some()"
        "||block.header().global_beacon_pulse_hash().is_some()"
        '{returnErr(Self::npos_effects_error("nativepayloadrejectsasecondbeaconpulseowner",));}',
    ))
    execution = compact_rust(rust_item(
        block, "        fn state_block_for_execution<'state>(", block_path
    ))
    execution_order = (
        "Self::validate_sumeragi_consensus_effects(block)?;",
        ".block_with_recorded_pristine_carrier_stage(",
        ".request_sumeragi_schedule_with_preparation(crate::sumeragi::startup::GENESIS_HEIGHT,"
        "block,profile.sumeragi_pulse(),profile.sumeragi_pulse_context(),successor_context,)"
        ".map_err(BlockValidationError::from)?;",
    )
    positions = [execution.find(token) for token in execution_order]
    if (any(execution.count(token) != 1 for token in execution_order)
            or positions != sorted(positions)):
        raise RuntimeError(
            f"{block_path}: the pristine schedule must admit the header pulse before effects"
        )
    # Followers decode the pulse only from the signed native header witness.
    native_path = NATIVE_HEADER_SOURCE_PATH
    include = 'include!("block/native_header_source.rs");'
    masked_block = mask_rust(block)
    live_includes = [
        match.start() for match in re.finditer(re.escape(include), block)
        if masked_block.startswith("include!(", match.start())
    ]
    if len(live_includes) != 1:
        raise RuntimeError(f"{block_path}: the native header source must remain the included owner")
    header_source = compact_rust(rust_item(
        native_source, "    pub(crate) fn native_header_source<'state>(", native_path
    ))
    require_all(native_path, header_source, (
        "{Self::native_header_source_with_beacon(block,state,native_header,native_payload,"
        "successor_context,None,).map(|(source,_)|source)}",
    ))
    owner = "    pub(crate) fn native_header_source_with_beacon<'state>("
    verified, _ = live_rust_item(native_source, owner, native_path)
    require_ordered_once(native_path, owner, verified, (
        "successor_context.pq_beacon=None;",
        "successor_context.authenticate(&view,&block.header(),&expected_context)?;",
        "letcurrent=&view.world().consensus_schedule().ready(native_header.height)?.epoch;"
        "ifcurrent.authorization.beacon==BeaconEpochBindingV1::PqV1{",
        "letdraw=super::pq_beacon::validate_control(tip.root_scope(),current,&block.header(),"
        "native_header,evidence,).map_err(|error|Self::execution_context_error(error.to_string()))?;",
        "successor_context.pq_beacon=Some(super::pq_beacon::CheckedControl::new("
        "native_header.height,expected_context,draw,boundary,));returnOk((None,draw));}",
        "ifevidence.is_some(){returnErr(Self::execution_context_error(,));}",
        "letpulse=crate::sumeragi::epoch_beacon::control::decode(&native_header.control_witness)"
        ".map_err(|error|Self::execution_context_error(error.to_string()))?;Ok((pulse,None))",
        "if!crate::state::is_stable_state_view_generation(generation,observed_generation){",
        "let(pulse,draw)=authenticated?;Ok((NativeHeaderSource{state,generation,header:block.header(),",
        "expected_context,pulse,},draw,))}",
    ))

    schedule_path = SCHEDULE_EXECUTION_PATH
    request = compact_rust(rust_item(
        schedule, "    pub(crate) fn request_sumeragi_schedule_with_preparation(", schedule_path
    ))
    # A retained native successor preparation rechecks the same successor-context
    # kernel; a standalone request authenticates directly. Neither may skip it.
    require_all(schedule_path, request, (
        "source.header()!=self._curr_block",
        "ifletSome(original)=successor{original.recheck(self,&self._curr_block,expected)?;}"
        "else{authenticate_successor_context(self,&self._curr_block,expected)?;}",
    ))
    capture = (
        "epoch_beacon::capture(root_scope,&self.world,self.block_hashes(),{epoch},height,"
        "supplied_pulse,expected_context,).map_err(ScheduleError::Epoch)?;"
    )
    application = compact_rust("""
            if let (Some(value), Some(link)) = (pulse.pulse(), pulse.link()) {
                let slot = (
                    iroha_data_model::governance::types::BeaconSessionId::for_network_v1(
                        &value.network_id,
                    ),
                    value.height,
                );
                self.world
                    .global_beacon_pulses
                    .insert(value.pulse_id, value);
                self.world
                    .global_beacon_pulse_slots
                    .insert(slot, value.pulse_id);
                self.world
                    .global_beacon_latest_pulse
                    .insert(GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY, link);
            }
            self.sumeragi_schedule = ScheduleStep::Requested {
                captured,
                pulse,
                root_scope,
            };
            Ok(())
        }
    """)
    request_order = (
        compact_rust("""
                let root_scope = if height == genesis_height {
                    iroha_data_model::sumeragi_finality::signed_genesis_consensus_metadata(source)
                        .map_err(|error| {
                            crate::execution_attempt::genesis_read_attempt_error(error, |error| {
                                ScheduleError::Epoch(error.to_string())
                            })
                        })?
                    .sumeragi_context
                    .root_scope
            } else {
                crate::sumeragi::lanes::routing::committed_root_scope(&self.world).ok_or_else(|| {
                    ScheduleError::Epoch("native control requires immutable root scope".into())
                })?
            };
        """),
        capture.format(epoch="&epoch"),
        "letcurrent=&schedule.ready(height)?.epoch;",
        "letpq=current.authorization.beacon==iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1::PqV1;"
        "letlease=successor.and_then(|original|original.pq_beacon.as_ref());"
        "letopening=lease.and_then(|control|control.opening());"
        "ifopening.is_some()!=(pq&&height.checked_add(1)==Some(current.authorization.last_height))"
        "{returnErr(ScheduleError::Epoch(",
        # The recorded opening names the network, its own height and the one verified word.
        "letgovernance=opening.map(|word|{letnetwork=&current.network_id;letsession="
        "iroha_data_model::governance::types::BeaconSessionId::for_network_v1(network);"
        "((session,height),crate::beacon::pq_governance_pulse_id_v1(network,height,word),)});",
        "ifself.world.pq_governance_draws.get(slot).is_some(){returnErr(ScheduleError::Epoch(",
        "ifpq!=lease.is_some()||lease.is_some_and(|lease|!lease.matches(height,expected_context))"
        "{returnErr(ScheduleError::Epoch(",
        capture.format(epoch="current"),
        "letfrozen=ifletSome(lease)=lease{letselected=lease.take_boundary().ok_or_else(",
        "ifselected.current()!=current||selected.boundary().height!=height{returnErr(",
        "ifletSome((slot,id))=governance{self.world.pq_governance_draws.insert(slot,id);}",
        application,
    )
    positions = [request.find(token) for token in request_order]
    if (any(request.count(token) != 1 for token in request_order)
            or positions != sorted(positions) or not request.endswith(application)
            or request.count(".global_beacon_pulses.insert(") != 1
            or request.count(".pq_governance_draws.insert(") != 1):
        raise RuntimeError(
            f"{schedule_path}: only the verified height-roster pulse may be applied, once"
        )


def require_beacon_parliament_pulse_fixtures(
    core: str,
    fixtures: str,
    state_tests: str,
    producer: str,
    producer_tests: str,
    execution_tests: str,
) -> None:
    """Follow the compiled fixtures to canonical admission and both demand consumers."""
    core_path = "crates/iroha_core/src/beacon.rs"
    tests_path = "crates/iroha_core/src/beacon/tests.rs"
    state_tests_path = "crates/iroha_core/src/state/tests.rs"

    def compiled_module(source: str, relative: str, declaration: str, attributes: str) -> None:
        code = re.sub(r"/\*.*?\*/|//[^\n]*", "", source, flags=re.S)
        declarations = list(re.finditer(
            r"(?P<attrs>(?:[ \t]*#\[[^\n]+\]\s*)*)" + declaration, code,
        ))
        if (len(declarations) != 1
                or re.sub(r"\s+", "", declarations[0].group("attrs")) != attributes):
            raise RuntimeError(
                f"{relative}: Parliament pulse fixtures must use the original test module"
            )

    compiled_module(core, core_path, r"pub\(crate\)\s+mod\s+tests\s*;", "#[cfg(test)]")
    compiled_module(producer, BEACON_PRODUCER_PATH, r"(?<![A-Za-z0-9_])mod\s+tests\s*;",
                    "#[cfg(test)]")
    compiled_module(
        producer_tests, BEACON_PRODUCER_TESTS_PATH, r"mod\s+execution_tests\s*;",
        '#[path="execution_tests.rs"]',
    )
    rust_item(fixtures, "pub fn pending_batched_sortition_attempt(", tests_path)

    # Canonical admission maintains the one governance-local slot index. A pulse wait
    # has no expiry, never conflicts with a finalized pulse, and only consuming the
    # pulse of the exact slot ends it. No unavailable-slot table exists.
    pinned_helper(state_tests, state_tests_path, "fn parliament_pending_sortition_slot_fixture(", (
        "crate::beacon::tests::pending_batched_sortition_attempt("
        "&network_id,&roster,pulse_height);",
    ))
    index_entry = (
        "assert_eq!(transaction.parliament_required_beacon_pulse_slots.get(&pulse_slot),"
        "Some(&BTreeSet::from([governance_attempt_id])));"
    )
    index_empty = (
        "assert!(transaction.parliament_required_beacon_pulse_slots.iter().next().is_none());"
    )
    pinned_test(
        state_tests, state_tests_path,
        "fn parliament_required_beacon_slot_index_tracks_lifecycle_and_removal() {",
        (),
        (
            "parliament_pending_sortition_slot_fixture(0xD9,pulse_height);",
            '.put_parliament_attempt(attempt.clone()).expect("persistthelivesortitionrequest");'
            + index_entry,
            "assert_eq!(attempt.fail_body_election_no_roster(governance_attempt_id,"
            "election_attempt_id,pulse_height+1_000_000,),"
            "Err(ParliamentReducerErrorV1::InvalidLifecycleTransition("
            "crate::governance::parliament::ParliamentReducerEntityV1::BodyElection)));",
            '.put_parliament_attempt(attempt.clone()).expect("rewritetheunchangedpulsewait");'
            "assert_eq!(transaction.parliament_required_beacon_pulse_slots.iter()"
            ".map(|(slot,attempts)|(*slot,attempts.clone())).collect::<BTreeMap<_,_>>(),"
            "BTreeMap::from([(pulse_slot,BTreeSet::from([governance_attempt_id]))]));",
            "attempt.fail_sortition_generation_with_empty_roster_for_tests(",
            ".put_parliament_attempt(attempt)"
            '.expect("replacetheliverequestwithitsdrawntranscript");' + index_empty,
            "assert!(transaction.remove_parliament_attempt_for_testing(&governance_attempt_id)"
            ".is_some());" + index_empty + "}",
        ),
    )
    rebuilt_entry = (
        "assert_eq!(world.parliament_required_beacon_pulse_slots.view().get(&pulse_slot),"
        "Some(&BTreeSet::from([governance_attempt_id])));"
    )
    pinned_test(
        state_tests, state_tests_path,
        "fn parliament_required_beacon_slot_index_rebuilds_and_tracks_removal() {",
        (
            "parliament_pending_sortition_slot_fixture(0xD4,pulse_height);",
            "attempt.validate_restored_height_v1(pulse_height+1_000_000).expect();",
            "world.parliament_attempts.insert(governance_attempt_id,attempt);"
            "world.rebuild_governance_read_indexes().expect();" + rebuilt_entry
            + "world.parliament_required_beacon_pulse_slots=Storage::default();"
            "world.rebuild_governance_read_indexes().expect();" + rebuilt_entry,
            "assert!(transaction.remove_parliament_attempt_for_testing(&governance_attempt_id)"
            ".is_some());assert!(transaction.parliament_required_beacon_pulse_slots"
            ".get(&pulse_slot).is_none());}",
        ),
    )
    pinned_test(
        state_tests, state_tests_path,
        "fn parliament_sortition_slot_never_conflicts_with_a_finalized_pulse() {",
        (
            "parliament_pending_sortition_slot_fixture(0xD5,41);",
            "crate::beacon::signed_persisted_pulse_fixture_for_world(network_id,41,&budget);",
            "failed.fail_sortition_generation_with_empty_roster_for_tests(",
            "assert!(pending.unavailable_release_pulse_slots_v1().is_empty());"
            "assert!(failed.unavailable_release_pulse_slots_v1().is_empty());",
            "for(attempt,awaited)in[(pending,true),(failed,false)]{",
            "world.global_beacon_pulses.insert(pulse.pulse_id,pulse);"
            "world.rebuild_global_beacon_pulse_slots().expect();",
            "assert_eq!(transaction.put_parliament_attempt(attempt.clone()),Ok(()));"
            "assert_eq!(transaction.parliament_required_beacon_pulse_slots.get(&pulse_slot)"
            ".is_some(),awaited);",
            "world.parliament_attempts.insert(governance_attempt_id,attempt);"
            "world.rebuild_governance_read_indexes().expect();"
            "assert_eq!(world.parliament_required_beacon_pulse_slots.view().get(&pulse_slot)"
            ".is_some(),awaited);}}",
        ),
    )
    # TODO: the timed-OVN ballot keeps the only committed-pulse contradiction check, on
    # its release slot; delete this pin with the ballot path
    # (specs/parliament_private_ballot_design.md 12.2 step 4).
    pinned_test(
        state_tests, state_tests_path,
        "fn parliament_attempt_rejects_release_unavailable_ballot_at_a_finalized_pulse_slot_atomically() {",
        (
            "crate::governance::parliament::tests::release_pulse_unavailable_attempt_fixture_v1("
            "release_session,);",
            "assert_eq!(attempt.unavailable_release_pulse_slots_v1(),"
            "BTreeSet::from([release_slot]));",
            "forslotsin[Vec::new(),vec![(release_session,release_height-1),"
            "(release_session,release_height+1),(other_session,release_height),],]{",
            "assert_eq!(transaction.put_parliament_attempt(attempt.clone()),Ok(()));"
            "assert_eq!(transaction.parliament_attempts.get(&governance_attempt_id),"
            "Some(&attempt));}",
            "letworld=world_with_pulse_slots(&[release_slot]);",
            "assert_eq!(transaction.put_parliament_attempt(attempt.clone()),"
            "Err(ParliamentReducerErrorV1::BeaconPulseAlreadyAvailable));"
            "assert!(transaction.parliament_attempts.get(&governance_attempt_id).is_none());"
            + index_empty,
        ),
    )
    retired_state_tests = (
        "parliament_unavailable_beacon_slot_index_rebuilds_and_tracks_removal",
        "parliament_attempt_rejects_unavailable_slot_after_pulse_finalization_atomically",
        "parliament_unavailable_slot_rebuild_rejects_finalized_pulse_fail_atomically",
        "parliament_unavailable_beacon_pulse_slots",
        "unavailable_beacon_pulse_slots_v1",
    )
    require_identifiers_absent(state_tests_path, mask_rust(state_tests), retired_state_tests)

    # The generic native consumers take demand from the executed NPoS chain alone:
    # its pre-boundary height 9. They admit no Parliament attempt and write no
    # governance index; directly fabricating either would hide the native demand.
    def chain_owned(relative: str, owner: str, code: str, readers: tuple[str, ...]) -> None:
        for identifier in sorted(set(re.findall(r"[A-Za-z_][A-Za-z0-9_]*", code))):
            if "parliament" in identifier.lower() and identifier not in readers:
                raise RuntimeError(
                    f"{relative}: {owner} must take demand from the NPoS chain, not from "
                    f"governance state: {identifier!r}"
                )
        if "pending_batched_sortition_attempt" in code:
            raise RuntimeError(
                f"{relative}: {owner} must not admit a Parliament sortition attempt"
            )

    fixture_owner = "fn fixture() -> Fixture {"
    fixture_code, fixture = live_rust_item(
        producer_tests, fixture_owner, BEACON_PRODUCER_TESTS_PATH
    )
    chain_owned(BEACON_PRODUCER_TESTS_PATH, fixture_owner, fixture_code,
                ("parliament_required_beacon_pulse_slots",))
    require_no_early_exit(BEACON_PRODUCER_TESTS_PATH, fixture_owner, fixture_code)
    require_ordered_once(BEACON_PRODUCER_TESTS_PATH, fixture_owner, fixture_code, (
        "letfixture=seeded(npos_prefix(8));",
        "letcurrent=&retained.ready(9).unwrap().epoch;",
        "assert_eq!(current.mode,ConsensusMode::Npos);",
        "assert_eq!(current.authorization.last_height,NPOS_EPOCH_LENGTH_BLOCKS);",
        "assert!(view.world().parliament_required_beacon_pulse_slots().iter().next().is_none(),",
        "assert!(super::super::required(SumeragiRootScope::Global,view.world(),current,9)"
        ".unwrap(),",
        "assert!(!super::super::required(SumeragiRootScope::Global,view.world(),current,8)"
        ".unwrap()&&!super::super::required(SumeragiRootScope::Global,view.world(),current,10)"
        ".unwrap(),",
    ))
    npos_owner = "fn npos_prefix(height: u64) -> CertifiedTestChain {"
    npos_code, _ = live_rust_item(producer_tests, npos_owner, BEACON_PRODUCER_TESTS_PATH)
    chain_owned(BEACON_PRODUCER_TESTS_PATH, npos_owner, npos_code, ())
    require_ordered_once(BEACON_PRODUCER_TESTS_PATH, npos_owner, npos_code, (
        "config.consensus_mode=SumeragiConsensusMode::Npos;",
        "epoch_length_blocks:NonZeroU64::new(NPOS_EPOCH_LENGTH_BLOCKS).unwrap(),",
        "Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(policy.epoch_length_blocks,)),",
        "letmutchain=CertifiedTestChain::start(config)",
        "whilechain.height()<height{chain.commit(Vec::new());}",
    ))
    if re.sub(r"\s+", "", mask_rust(producer_tests)).count(
            "constNPOS_EPOCH_LENGTH_BLOCKS:u64=10;") != 1:
        raise RuntimeError(
            f"{BEACON_PRODUCER_TESTS_PATH}: the fixture epoch must put its native pulse at 9"
        )
    seeded_owner = "fn seeded(chain: CertifiedTestChain) -> Fixture {"
    seeded_code, _ = live_rust_item(producer_tests, seeded_owner, BEACON_PRODUCER_TESTS_PATH)
    chain_owned(BEACON_PRODUCER_TESTS_PATH, seeded_owner, seeded_code, ())
    require_ordered_once(BEACON_PRODUCER_TESTS_PATH, seeded_owner, seeded_code, (
        "assert_eq!(chain.height(),8);",
    ))

    # Canonical Parliament admission has one producer owner, on a Permissioned chain
    # that has no native pulse cadence. Admission derives the governance-local index
    # and nothing else: demand stays false, the horizon has no height, no round
    # opens, the witness is empty and no seat signs.
    parliament_owner = (
        "fn parliament_attempt_admission_derives_the_slot_index_and_no_pulse_demand() {"
    )
    not_required_at_nine = (
        "assert!(!super::super::required(SumeragiRootScope::Global,view.world(),current,9)"
        ".unwrap(),"
    )
    pinned_test(producer_tests, BEACON_PRODUCER_TESTS_PATH, parliament_owner, (
        "letmutfixture=seeded(prefix());",
        "assert_eq!(current.mode,ConsensusMode::Permissioned);" + not_required_at_nine,
        "crate::beacon::tests::pending_batched_sortition_attempt(&chain.network_id(),&roster,9);",
        ".put_parliament_attempt(attempt).expect();"
        "assert_eq!(transaction.world.parliament_required_beacon_pulse_slots"
        ".get(&(BeaconSessionId::for_network_v1(&chain.network_id()),9)),"
        "Some(&BTreeSet::from([attempt_id])));});",
        "letview=state.view();{letretained=view.world().consensus_schedule();"
        "letcurrent=&retained.ready(9).unwrap().epoch;" + not_required_at_nine,
        ".refresh_readiness(&view,&fixture.context,applied,generation).unwrap();"
        "let(horizon,ready)=reporting.read(generation,9,8).unwrap();assert!(ready,",
        "assert_eq!(horizon.epoch_length_blocks,0);"
        "assert_eq!(horizon.next_required_pulse_height,None,",
        "assert!(!horizon.session_covers_next_pulse);forproducerin&mutfixture.producers{"
        "assert!(producer.drive(&view,&fixture.context,applied).unwrap().is_none(),",
        "assert!(producer.active.is_none());"
        "assert!(producer.build(&build_context(&fixture.context,0)).unwrap().is_empty(),",
        "assert!(fixture.counts.iter().all(|count|count.load(Ordering::SeqCst)==0),",
    ))
    # The readiness horizon is native-only on both chain kinds: the NPoS boundary
    # pulse and never a governance slot; nothing at all on a Permissioned root.
    pinned_test(
        producer_tests, BEACON_PRODUCER_TESTS_PATH,
        "fn readiness_horizon_is_native_only_with_pending_parliament_slots() {",
        (
            "letchain=npos_prefix(5);",
            "assert_eq!(npos_context.height,6);",
            "crate::beacon::tests::pending_batched_sortition_attempt(&chain.network_id(),&roster,7);",
            "assert_eq!(view.world().parliament_required_beacon_pulse_slots().get(&slot),"
            "Some(&BTreeSet::from([attempt_id])));",
            "assert_eq!(current.mode,ConsensusMode::Npos);forheightin6..=10{"
            "assert_eq!(super::super::required(SumeragiRootScope::Global,view.world(),"
            "current,height).unwrap(),height==9,",
            "let(horizon,ready)=report.read(generation,6,5).unwrap();"
            "assert_eq!(horizon.epoch_length_blocks,NPOS_EPOCH_LENGTH_BLOCKS);"
            "assert_eq!(horizon.next_required_pulse_height,Some(9),",
            "assert!(!ready,",
            ".is_none()&&validator.active.is_none(),",
            "letchain=prefix();",
            "crate::beacon::tests::pending_batched_sortition_attempt(&chain.network_id(),&roster,9);",
            ".get(&(BeaconSessionId::for_network_v1(&chain.network_id()),9)),"
            "Some(&BTreeSet::from([attempt_id])));"
            "assert!(view.world().active_global_beacon_key_session().is_none());",
            "let(horizon,ready)=report.read(generation,9,8).unwrap();assert!(ready,",
            "assert_eq!(horizon.next_required_pulse_height,None);"
            "assert_eq!(horizon.active_session_id,None);"
            "assert!(!horizon.local_provider_ready&&!horizon.session_covers_next_pulse);}",
        ),
    )
    real_shares = compact_rust(rust_item(
        producer_tests,
        "fn all_seats_drive_real_shares_once_and_followers_use_only_transported_pulse()",
        BEACON_PRODUCER_TESTS_PATH,
    ))
    require_all(BEACON_PRODUCER_TESTS_PATH, real_shares, (
        "Err(NativeBeaconError::AwaitingShares{height:9})",
        "control::verify_result(&witness,None).is_err()",
    ))
    if real_shares.count("Err(NativeBeaconError::AwaitingShares{height:9})") != 2:
        raise RuntimeError(
            f"{BEACON_PRODUCER_TESTS_PATH}: observers and validators must await actual shares"
        )
    foreign_committee = compact_rust(rust_item(
        producer_tests,
        "fn native_active_session_from_a_foreign_real_committee_refuses_before_signing()",
        BEACON_PRODUCER_TESTS_PATH,
    ))
    require_all(BEACON_PRODUCER_TESTS_PATH, foreign_committee, (
        "Err(NativeBeaconError::Source(_))",
        "count.load(Ordering::SeqCst)==0",
    ))
    # No committed governance classification can close a slot to the producer: the
    # unavailable-slot table and every test write of it are retired.
    for relative, text in (
        (BEACON_PRODUCER_TESTS_PATH, producer_tests),
        (BEACON_EXECUTION_TESTS_PATH, execution_tests),
    ):
        require_identifiers_absent(relative, mask_rust(text), retired_state_tests)
    replay = compact_rust(rust_item(
        execution_tests,
        "fn transported_pulse_executes_once_and_cold_replay_reproduces_the_certified_result()",
        BEACON_EXECUTION_TESTS_PATH,
    ))
    require_all(BEACON_EXECUTION_TESTS_PATH, replay, (
        "letreplay=same_predecessor(&fixture,true);",
        "missing_header.control_witness=ControlWitness::empty();",
        "invalid(&mutworker,&replay,&missing);",
        'expect("coldexecutorreproducestheoriginalcertifiedpulsewrites")',
        'expect("completedpublicationisidempotent")',
    ))
    refusals = compact_rust(rust_item(
        execution_tests,
        "fn native_pulse_refusals_preserve_the_exact_predecessor_and_require_actual_work()",
        BEACON_EXECUTION_TESTS_PATH,
    ))
    require_all(BEACON_EXECUTION_TESTS_PATH, refusals, (
        "letunrequested=same_predecessor(&fixture,false);",
        "invalid(&mutexecutor(&unrequested,ordinary.block().header().creation_time()),"
        "&unrequested,&unrequested_body,);",
    ))
    # The replay State differs from the unrequested one only by its NPoS tip: 8 puts
    # the next height on the pre-boundary pulse, 7 on an ordinary height.
    predecessor_owner = (
        "fn same_predecessor(fixture: &Fixture, demand: bool) -> CertifiedTestChain {"
    )
    predecessor, _ = live_rust_item(
        execution_tests, predecessor_owner, BEACON_EXECUTION_TESTS_PATH
    )
    chain_owned(BEACON_EXECUTION_TESTS_PATH, predecessor_owner, predecessor, ())
    require_no_early_exit(BEACON_EXECUTION_TESTS_PATH, predecessor_owner, predecessor)
    require_ordered_once(BEACON_EXECUTION_TESTS_PATH, predecessor_owner, predecessor, (
        "lettip=ifdemand{8}else{7};letchain=npos_prefix(tip);",
        "assert_eq!(chain.instance(),fixture.chain.instance());",
        "letcurrent=&retained.ready(tip+1).unwrap().epoch;",
        "assert_eq!(current.mode,ConsensusMode::Npos);",
        "assert_eq!(super::super::super::required(SumeragiRootScope::Global,view.world(),"
        "current,tip+1).unwrap(),demand,",
    ))


def require_encrypted_beacon_dkg_source(model: str, core: str) -> None:
    """Bind the public DKG layout and fail-closed all-edge finalization to source."""
    model_path = "crates/iroha_data_model/src/consensus.rs"
    core_path = "crates/iroha_core/src/beacon.rs"
    fields = {
        "GlobalThresholdBeaconDkgSessionV1": (
            "version", "network_id", "session_id", "attempt_id",
            "authority_generation", "roster_hash", "committee_size", "threshold",
            "start_height", "commitments_end_height", "deliveries_end_height",
            "acceptances_end_height",
        ),
        "GlobalThresholdBeaconDkgDealerCommitmentV1": (
            "dealer_index", "coefficient_commitments", "constant_term_proof", "signature",
        ),
        "GlobalThresholdBeaconDkgRecipientKeyV1": (
            "recipient_index", "validator", "x25519_public_key",
            "mlkem768_public_key", "signature",
        ),
        "GlobalThresholdBeaconDkgEncryptedShareV1": (
            "dealer_index", "recipient_index", "dealer_commitment_hash",
            "recipient_key_hash", "delivery_height", "ephemeral_x25519_public_key",
            "mlkem768_ciphertext", "encrypted_share", "signature",
        ),
        "GlobalThresholdBeaconDkgShareAcceptanceV1": (
            "dealer_index", "recipient_index", "dealer_commitment_hash",
            "encrypted_share_hash", "accepted_height", "signature",
        ),
        "GlobalThresholdBeaconDkgTranscriptV1": (
            "session", "generator_h", "generator_v", "dealer_commitments",
            "recipient_keys", "encrypted_shares", "share_acceptances",
            "qualified_dealers", "event_hash", "finalized_at_height",
        ),
    }
    for name, expected in fields.items():
        body = section(model, f"pub struct {name} {{", "\n}", model_path)
        actual = public_field_names(body)
        if actual != expected:
            raise RuntimeError(
                f"{model_path}: {name} must have exact signed encrypted DKG fields; "
                f"expected {expected!r}, found {actual!r}"
            )
    for retired in (
        "GlobalThresholdBeaconDkgComplaintV1",
        "GlobalThresholdBeaconDkgComplaintResponseV1",
        "complaint_responses",
        "revealed_share",
    ):
        if retired in model:
            raise RuntimeError(f"{model_path}: retired public DKG layout remains: {retired}")

    finalization = section(
        core, "    /// Finalize only after every frozen dealer/recipient edge is accepted.",
        "\n}\n\nfn validate_dkg_session(", core_path,
    )
    require_all(core_path, finalization, (
        "let all_edges = seats\n            .checked_mul(seats)",
        "self.recipient_keys.len() != seats",
        "|| self.dealer_commitments.len() != seats",
        "|| self.encrypted_shares.len() != all_edges",
        "|| self.share_acceptances.len() != all_edges",
        "self.aborted = true;",
        "return Err(GlobalThresholdBeaconError::IncompleteDkgEdges.into());",
        "encrypted_shares,\n            share_acceptances,",
    ))
    # Follow the sole retained constructor rather than requiring an uncharged
    # inline DTO. Publication must keep the original snapshot, budget and cause.
    retained_order = (
        "letsnapshot=self.public_snapshot()?;",
        "letfinalized=session_owner::retain_finalized_dkg("
        "snapshot.record(),&qualified_dealers,event_hash,height,&derived,&self.budget,)?;",
        "self.finalized=Some(finalized);",
        "self.last_updated_height=height;",
    )
    compact_finalization = compact_rust(finalization)
    positions = [compact_finalization.rfind(token) for token in retained_order]
    if any(position < 0 for position in positions) or positions != sorted(positions):
        raise RuntimeError(f"{core_path}: finalization must publish the original retained DKG owner")
    retained = compact_rust(rust_item(
        read(BEACON_DKG_OWNER_PATH), "pub(in crate::beacon) fn retain_finalized_dkg(",
        BEACON_DKG_OWNER_PATH,
    ))
    require_all(BEACON_DKG_OWNER_PATH, retained, (
        "letmutreservation=budget.try_reserve_bytes(demand.total_bytes()?)?;",
        "letmutconstruction=Construction::with_demand(demand,budget,&mutreservation)?;",
        "letpublic_shares=construction.copied(&derived.public_shares)?;",
        "letqualified_dealers=construction.copied(qualified_dealers)?;",
        "letrecipient_keys=construction.recipients(source.recipient_keys.iter())?;",
        "letdealer_commitments=construction.dealers(source.dealer_commitments.iter())?;",
        "letencrypted_shares=construction.edges(source.encrypted_shares.iter())?;",
        "letshare_acceptances=construction.acceptances(source.share_acceptances.iter())?;",
        "letadaptive_dkg=GlobalThresholdBeaconDkgTranscriptV1{session:source.session,"
        "generator_h:source.generator_h,generator_v:source.generator_v,dealer_commitments,"
        "recipient_keys,encrypted_shares,share_acceptances,qualified_dealers,event_hash,"
        "finalized_at_height:height,};",
        "letowner=construction.finish(GlobalThresholdBeaconKeySessionV1{",
        "dkg_contribution_hash:event_hash,transcript_hash:derived.transcript_hash,})?;",
        "ifconstruction.reservation.remaining_bytes()!=0{"
        "returnErr(GlobalThresholdBeaconSessionError::PlanChanged);}",
        "Ok(owner)",
    ))
    geometry = rust_item(core, "fn validate_adaptive_dkg_geometry(", core_path)
    require_all(core_path, geometry, (
        "validate_dkg_session(&transcript.session)?;",
        "let seats = usize::from(session.committee_size);",
        "let all_edges = seats\n        .checked_mul(seats)",
        "transcript.recipient_keys.len() != seats",
        "|| transcript.dealer_commitments.len() != seats",
        "|| transcript.encrypted_shares.len() != all_edges",
        "|| transcript.share_acceptances.len() != all_edges",
        ".eq(1..=session.committee_size)",
        "return Err(GlobalThresholdBeaconError::IncompleteDkgEdges);",
        "validation::DkgSnapshotRef::from(transcript).validate_bounds()?;",
    ))
    verification = rust_item(core, "fn validate_adaptive_dkg_shape<V: validation::DkgSignatureVerifier>(", core_path)
    require_all(core_path, verification, (
        "verifier: &mut V",
        "Result<(), GlobalThresholdBeaconVerificationError<V::Resource>>",
        "validate_adaptive_dkg_geometry(record)?;",
        "validation::DkgSnapshotRef::from(transcript).validate_with_verifier(verifier)?;",
        "&transcript.encrypted_shares,\n        &transcript.share_acceptances,",
        "!= transcript.event_hash",
    ))
    ordered = (
        "validate_adaptive_dkg_geometry(record)?;",
        "validation::DkgSnapshotRef::from(transcript).validate_with_verifier(verifier)?;",
        "global_threshold_beacon_dkg_event_hash_v1(",
    )
    positions = [verification.find(token) for token in ordered]
    if (any(verification.count(token) != 1 for token in ordered)
            or positions != sorted(positions)):
        raise RuntimeError(f"{core_path}: geometry and original verifier must precede event admission")


def require_transfer_payment_order(transfer: str, asset_path: str) -> None:
    """Bind the consuming wrapper and both balance writers to the checked retail hook."""
    def body(declaration: str) -> str:
        method = mask_rust(rust_item(transfer, declaration, asset_path))
        return compact_rust(method[method.index("{"):])

    payment = "crate::retail_fee::record_payment("
    principal = ".apply_prechecked_numeric_asset_transfer_delta_exact("
    wrapper = body("fn apply(")
    delegate = "self.apply_in_place(state_transaction)?;"
    if (not wrapper.startswith("{" + delegate + "Ok(AppliedNumericTransfer{")
            or wrapper.count(".apply_in_place(") != 1 or payment in wrapper or principal in wrapper):
        raise RuntimeError(f"{asset_path}: transfer must propagate in-place apply before success")

    # Match the whole prefix through the first write. A conditional, early return
    # or swallowed error around either call must not satisfy an ordering check.
    checks = {
        "fn apply_in_place(": """
            let current = self.ensure_current(state_transaction);
            let retail_usage_update = self.retail_usage_update.take();
            current?;
        """,
        "fn apply_after_batch_preflight(": """
            debug_assert!(self.control_update.is_none(), "",);
        """,
    }
    charge_and_apply = """
        debug_assert!(self.numeric_spec.check(self.amount.as_numeric()).is_ok(), "",);
        if self.retail_payment {
            crate::retail_fee::record_payment(
                state_transaction, &self.source_id, self.destination_id.account(), &self.amount,
            )?;
        }
        state_transaction.world.apply_prechecked_numeric_asset_transfer_delta_exact(
            &self.source_id, &self.destination_id, &self.amount, &self.prechecked_delta,
            self.source_policy,
        )?;
    """
    for declaration, check in checks.items():
        apply = body(declaration)
        prefix = compact_rust(mask_rust("{" + check + charge_and_apply))
        if (not apply.startswith(prefix) or apply.count(payment) != 1
                or apply.count(principal) != 1):
            raise RuntimeError(f"{asset_path}: native assessment must precede principal transfer in {declaration}")


def require_signed_deferred_authority_and_native_fees(
    fee: str, authority: str, retail: str, asset: str, transaction: str, core: str,
    admission_source: str,
) -> None:
    """Bind signed staking authority and fees to their separate current owners.

    Opaque committee/staking checks precede optional policy resolution. Native
    User payments retain one signed assessment and finish in the transaction's
    original overlay; protocol custody movements are not customer payments.
    """
    fee_path = "crates/iroha_core/src/validation_fee.rs"
    authority_path = "crates/iroha_core/src/deferred_authority.rs"
    retail_path = "crates/iroha_core/src/retail_fee.rs"
    asset_path = "crates/iroha_core/src/smartcontracts/isi/asset.rs"
    tx_path = "crates/iroha_core/src/tx.rs"
    admission_path = "crates/iroha_core/src/tx/authority_admission.rs"
    core_path = "crates/iroha_core/src/lib.rs"

    def item(source: str, declaration: str, path: str) -> str:
        return re.sub(r"\s+", "", mask_rust(rust_item(source, declaration, path)))

    def function_item(source: str, declaration: str, path: str) -> str:
        """Like `item`, for a function whose parameters may destructure a struct.

        `declaration` ends with the parameter list's opening parenthesis. The body
        opens at the first brace after the balanced parameter list, so a braced
        parameter pattern cannot end the located item early.
        """
        masked = mask_rust(source)
        starts = [match.start() for match in re.finditer(re.escape(declaration), masked)]
        if len(starts) != 1 or not declaration.endswith("("):
            raise RuntimeError(
                f"{path}: expected one live declaration {declaration!r}, found {len(starts)}"
            )
        depth, index = 1, starts[0] + len(declaration)
        while depth and index < len(masked):
            depth += (masked[index] == "(") - (masked[index] == ")")
            index += 1
        opening = masked.find("{", index)
        if depth or opening < 0:
            raise RuntimeError(f"{path}: unclosed item {declaration!r}")
        for end in range(opening, len(masked)):
            depth += (masked[end] == "{") - (masked[end] == "}")
            if depth == 0:
                return re.sub(r"\s+", "", masked[starts[0]:end + 1])
        raise RuntimeError(f"{path}: unclosed item {declaration!r}")

    def require(path: str, source: str, bindings: tuple[str, ...]) -> None:
        require_all(path, source, tuple(re.sub(r"\s+", "", x) for x in bindings))

    core_code = mask_rust(core)
    # Every Core module declaration carries one test-only lint level, which
    # cannot gate compilation. The complete attribute run must be exactly that
    # attribute: any cfg, cfg_attr, path or other attribute refuses.
    module_attributes = ("#[cfg_attr(test,deny(clippy::large_stack_arrays))]",)
    for module in ("deferred_authority", "retail_fee", "validation_fee", "tx"):
        declarations = list(re.finditer(
            rf"(?m)^pub(?:\(crate\))? mod {module};$", core_code
        ))
        if (len(declarations) != 1 or live_item_attributes(
                core_code, declarations[0].group(0), core_path) != module_attributes):
            raise RuntimeError(f"{core_path}: native fee owner {module!r} must be unconditional")

    # Owned groups delegate their whole body to the borrowed-view owner, which
    # checks every instruction of every group before any policy lookup.
    owned_groups = item(fee, "pub(crate) fn enforce_opaque_deferred_instruction_groups(", fee_path)
    if owned_groups[owned_groups.index("{"):] != re.sub(r"\s+", "", """{
            enforce_opaque_deferred_instruction_views(
                groups.iter().flat_map(|(authority, instructions)| {
                    instructions.iter().map(move |instruction| (authority, instruction))
                }),
                groups.len(),
                &ordered.iter().map(|(authority, instruction)| (authority, instruction)),
                stx,
                origin,
            )
        }"""):
        raise RuntimeError(f"{fee_path}: opaque deferred groups must delegate to their borrowed owner")
    deferred = item(fee, "pub(crate) fn enforce_opaque_deferred_instruction_views<'a>(", fee_path)
    require(fee_path, deferred, (
        "{crate::deferred_authority::reject_opaque_instruction_authority("
        "groups.clone().map(|(_, instruction)| instruction), stx,)"
        ".map_err(|error| {transaction_attempt_rejection(stx,"
        "error.map_rejection(TransactionRejectionReason::Validation),)})?;"
        "let registry = validated_policy_registry(stx)",
        "active_policy_from_validated_registry(registry.as_ref(), stx)",
    ))
    shared_authority = item(authority, "pub fn reject_opaque_instruction_authority<'a>(", authority_path)
    require(authority_path, shared_authority, (
        "Result<(), Attempt<ValidationFail>>",
        "reject_opaque_committee_operations_with(instructions, &mut visited, 0, &mut |approve|",
        "live_proposal_instructions_for_approval(state_transaction, approve),"
        "state_transaction.world.runtime_selection.get(),)",
        ".map_err(|error| {error.map_rejection(|error| {ValidationFail::NotPermitted(",
    ))
    refusal = item(fee, "fn transaction_attempt_rejection(", fee_path)
    require(fee_path, refusal, (
        "ExecutionAttemptError::Rejected(error) => error",
        "ExecutionAttemptError::Deferred(reason) => {"
        "TransactionRejectionReason::Validation(state.defer_execution(reason))}",
    ))
    classifier = item(authority, "fn monetary_staking_wire_id(", authority_path)
    require(authority_path, classifier, (
        "instruction.as_any().downcast_ref::<$ty>().is_some()",
        "return iroha_data_model::isi::wire_id_of::<$ty>();",
        "classify!(RegisterPublicLaneCandidate, RegisterPublicLaneValidator,"
        "BondPublicLaneStake, FinalizePublicLaneUnbond, SlashPublicLaneValidator,"
        "ClaimPublicLaneRewards,);",
    ))
    single = item(authority, "fn reject_opaque_committee_operation(", authority_path)
    require(authority_path, single, (
        "custom.id() == &iroha_data_model::nexus::ValidatorCommitteeOperationV1::parameter_id()",
        "return Err(OpaqueDeferredAuthorityError::CommitteeOperation { instruction_index });",
        "if let Some(instruction_wire_id) = monetary_staking_wire_id(instruction)",
        "return Err(OpaqueDeferredAuthorityError::StakingOperation {instruction_index, instruction_wire_id,});",
    ))
    # The shared observer must cover both Ironwood parsing and classification.
    # A local refusal inside a nested envelope must survive the return to the scan.
    tx_code = mask_rust(transaction)
    for declaration in ("mod authority_admission;", "pub(crate) use authority_admission::{"):
        if live_item_attributes(tx_code, declaration, tx_path):
            raise RuntimeError(f"{tx_path}: multisig admission must be unconditional")
    require(tx_path, re.sub(r"\s+", "", tx_code), (
        "pub(crate) use authority_admission::{"
        "instructions_allow_multisig_envelope_authority_with_selection, multisig_envelope_attempt,"
        "multisig_instruction_attempt,};",
    ))
    observer = "pub(crate) fn multisig_instruction_attempt("
    if live_item_attributes(mask_rust(admission_source), observer, admission_path):
        raise RuntimeError(f"{admission_path}: multisig admission must be unconditional")
    require(admission_path, item(admission_source, observer, admission_path), (
        "Result<MultisigInstructionBox, ExecutionAttemptError<norito::Error>> {"
        "let observed = norito::core::classify_decode_attempt(|| {Ok::<_, norito::Error>("
        "crate::runtime::ironwood::admission::multisig_instruction(instruction, selection)"
        ".map_err(|error| {crate::smartcontracts::isi::multisig::multisig_instruction_decode_attempt("
        "error, std::convert::identity,) }),) });"
        "match observed {Ok(outcome) => outcome,"
        "Err(attempt) => Err(crate::execution_attempt::canonical_decode_attempt_error("
        "attempt, norito::core::DecodeAttemptError::into_error,)),}}",
    ))
    recursive = item(authority, "fn reject_opaque_committee_operations_with<'a, F>(", authority_path)
    proposal_scan = (
        "reject_opaque_committee_operations_with("
        "proposal.instructions.iter(), visited, depth + 1, resolve, selection,)?;"
    )
    require(authority_path, recursive, (
        "if depth > MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH {return Err(OpaqueDeferredAuthorityError::ProposalDepthExceeded.into());}",
        "reject_opaque_committee_operation(instruction, index)?;",
        "if let Some(proposal) = instruction.as_any().downcast_ref::<ProposeCurrentBindingMultisigV1>() {"
        + proposal_scan + "continue;}",
        "let multisig = match crate::tx::multisig_instruction_attempt(instruction, selection) {"
        "Ok(multisig) => Some(multisig),"
        "Err(Attempt::Deferred(reason)) => return Err(Attempt::Deferred(reason)),"
        "Err(Attempt::Rejected(_)) => None,};"
        "if let Some(multisig) = multisig {match multisig {"
        "MultisigInstructionBox::Propose(proposal) => {" + proposal_scan + "}",
        "MultisigInstructionBox::Approve(approval)",
        "Result<(), Attempt<OpaqueDeferredAuthorityError>>",
        "let Some((authority, instructions)) = resolve(&approval).map_err(|error| {"
        "error.map_rejection(|error| {OpaqueDeferredAuthorityError::ProposalReadFailed(error.to_string())})})?else",
        "reject_opaque_committee_operations_with(instructions.iter(), visited, depth + 1, resolve, selection,)?;",
        "return Err(OpaqueDeferredAuthorityError::UnresolvedMultisigApproval",
        "if visited.insert(identity)",
        "Executable::Instructions(nested)",
        "reject_opaque_committee_operations_with(nested.iter(), visited, depth + 1, resolve, selection,)?;",
        "Executable::IvmProved(proved)",
        "reject_opaque_committee_operations_with(proved.overlay.iter(), visited, depth + 1, resolve, selection,)?;",
        "Executable::Batch(items)",
        "std::slice::from_ref(instruction), visited, depth + 1, resolve, selection,)?;",
    ))
    require(authority_path, re.sub(r"\s+", "", mask_rust(authority)), (
        "const MAX_OPAQUE_DEFERRED_PROPOSAL_DEPTH: usize = 64;",
    ))

    direct = item(fee, "pub(crate) fn enforce_validation_fee_admission(", fee_path)
    require(fee_path, direct, (
        "{let _ = active_policy(state_transaction)?;crate::retail_fee::admit(tx, state_transaction)?;Ok(())}",
    ))
    admit = item(retail, "pub(crate) fn admit(", retail_path)
    require(retail_path, admit, (
        "tx.instructions().explicit_instructions().any(",
        "log.msg.starts_with(ASSESSMENT_MARKER_PREFIX)",
        "return Err(rejection(",
        "stx.world.retail_fee_source_transaction_hash = Some(*tx.hash().as_ref());",
        "tx.metadata().get(RETAIL_FEE_ASSESSMENT_METADATA_KEY)",
        "norito::json::from_str::<RetailFeeAssessmentV1>(value.get())",
        "bind_assessment(stx, assessment)?;",
    ))
    bind = item(retail, "fn bind_assessment(", retail_path)
    require(retail_path, bind, (
        "now >= assessment.expires_at_ms",
        "assessment.expires_at_ms > now.saturating_add(RETAIL_FEE_QUOTE_TTL_MS)",
        "if stx.world.retail_fee_assessment.is_some() {return Err(rejection(",
        "stx.world.retail_fee_assessment = Some(assessment);",
    ))
    deferred_admit = item(retail, "pub(crate) fn admit_deferred(", retail_path)
    require(retail_path, deferred_admit, (
        "decode_assessment_marker(log)",
        "if let Some(log) = instruction.as_any().downcast_ref::<Log>()"
        "&& let Some(assessment) = decode_assessment_marker(log)"
        ".map_err(|error| transaction_marker_error(stx, error))?"
        "&& reviewed.replace(assessment).is_some() {return Err(rejection(",
        "bind_assessment(stx, assessment)?;",
        "stx.world.retail_fee_assessment_marker_pending = true;",
    ))
    marker = item(retail, "fn decode_assessment_marker(", retail_path)
    require(retail_path, marker, (
        "if log.level != Level::TRACE {return Err((rejection(",
        "encoded.is_empty() || log.msg.len() > 4096 || encoded.len() % 2 != 0",
        "byte.is_ascii_digit()",
        "let assessment = norito::decode_canonical(&bytes)",
    ))
    consume = item(retail, "pub(crate) fn execute_assessment_marker(", retail_path)
    require(retail_path, consume, (
        "if stx.multisig_deferred_execution_stack.is_empty()"
        "|| !stx.world.retail_fee_assessment_marker_pending"
        "|| stx.world.retail_fee_assessment.as_ref() != Some(&assessment)",
        "stx.world.retail_fee_assessment_marker_pending = false;",
    ))
    record = item(retail, "pub(crate) fn record_payment(", retail_path)
    require(retail_path, record, (
        "if source.definition() != &policy.ds_asset_id || amount.is_zero() {return Ok(());}",
        "approved_source == source && approved_destination == destination && approved_amount == amount",
        "stx.world.retail_fee_exempt_payments.remove(index);",
        "if source.account() == destination && stx.world.retail_fee_assessment.is_none() {return Ok(());}",
        "if stx.world.retail_fee_assessment.is_none() {return Err(invalid(",
        "stx.world.retail_fee_observed_payments.push((source.clone(), RetailFeePaymentLegV1",
        "destination_account_id: destination.clone(), amount_minor_units: minor(amount)?",
    ))
    finish = item(retail, "pub(crate) fn finalize(", retail_path)
    require(retail_path, finish, (
        "if stx.world.retail_fee_assessment_marker_pending {return Err(rejection(",
        "if !stx.world.retail_fee_exempt_payments.is_empty() {return Err(rejection(",
        "let observed = std::mem::take(&mut stx.world.retail_fee_observed_payments);",
        "if observed.iter().any(|(id, _)| id != source) {return Err(rejection(",
        "transfers: observed.iter().map(|(_, leg)| leg.clone()).collect(),",
        "let expected = quote(&stx.world, stx.block_height(), stx.block_unix_timestamp_ms(), &request,)",
        "assessment.retail_enrolled != expected.retail_enrolled",
        "assessment.account_id != expected.account_id",
        "assessment.billing_month_start_ms != expected.billing_month_start_ms",
        "assessment.policy_revision != expected.policy_revision",
        "assessment.payments_used_before != expected.payments_used_before",
        "assessment.qualifying_payments != expected.qualifying_payments",
        "assessment.fee_minor != expected.fee_minor",
        "assessment.state_commitment != expected.state_commitment",
        "assessment.intent_hash != expected.intent_hash",
        "let source_transaction_hash = stx.world.retail_fee_source_transaction_hash.ok_or_else(",
        "let remaining = from.checked_sub(assessment.fee_minor).ok_or_else(",
        "to.checked_add(assessment.fee_minor).ok_or_else(",
        "set_balance(&mut stx.world, source, remaining)",
        "source_transaction_hash: Some(source_transaction_hash)",
        "assessment: Some(assessment.clone())",
        "store_receipt(&mut stx.world, &mut native_receipt)",
        "checked_add(assessment.qualifying_payments)",
        "stx.flush_retail_fee_transfer_transcripts()",
        "crate::validation_fee_rewards::credit_collected_fee(stx, &policy, period, collected)?;",
    ))
    if finish.index("letexpected=quote(") > finish.index("letremaining=from.checked_sub("):
        raise RuntimeError(f"{retail_path}: native fee must revalidate before debiting")

    transfer = rust_item(asset, "impl PreparedNumericTransferPlan {", asset_path)
    prepare = function_item(transfer, "fn prepare(", asset_path)
    require(asset_path, prepare, (
        "retail_payment: matches!(source_policy, NumericAssetTransferSourcePolicy::User"
        " | NumericAssetTransferSourcePolicy::PrivacyPoolDeposit(_))",
    ))
    require_transfer_payment_order(transfer, asset_path)

    admission = item(transaction, "pub(crate) fn validate_stateful_admission(", tx_path)
    require(tx_path, admission, (
        "crate::validation_fee::enforce_validation_fee_admission(tx, state_transaction)",
        "ExecutionAttemptError::Deferred(reason)",
        "state_transaction.defer_execution(reason)",
    ))
    # The accepted entrypoint hands its external signed input to the one signed
    # execution owner on the same overlay, marked external, and never finishes a
    # fee itself.
    accepted = item(transaction, "pub(crate) fn execute_accepted_transaction_in_overlay(", tx_path)
    require(tx_path, accepted, (
        "let signed = match tx.entrypoint() {",
        "TransactionEntrypoint::External(signed) => signed,",
    ))
    delegation = re.sub(r"\s+", "", "Self::execute_signed_transaction_in_overlay(signed,"
                        "state_transaction, ivm_cache, routing_decision, policy_route, genesis, true,)}")
    if (not accepted.endswith(delegation) or accepted.count("execute_signed_transaction_in_overlay(") != 1
            or "crate::retail_fee::finalize(" in accepted):
        raise RuntimeError(f"{tx_path}: native fee must finish once in the original transaction overlay")
    execute = item(transaction, "fn execute_signed_transaction_in_overlay(", tx_path)
    sequence = (
        "Self::validate_stateful_admission(",
        "Self::validate_transaction_with_runtime_executor(signed, state_transaction, ivm_cache)?;",
        "state_transaction.execute_data_triggers_dfs(&authority)",
        "crate::retail_fee::finalize(state_transaction)?;",
        "state_transaction.world.tx_sequences.insert(authority.clone(), seq);",
        "commit_faucet_claim_consumption(state_transaction, &admission);",
    )
    require(tx_path, execute, sequence)
    positions = [execute.index(re.sub(r"\s+", "", x)) for x in sequence]
    if positions != sorted(positions) or execute.count(re.sub(r"\s+", "", sequence[3])) != 1:
        raise RuntimeError(f"{tx_path}: native fee must finish once in the original transaction overlay")


def require_proved_execution_refusal(overlay: str, executor: str) -> None:
    """Bind the unavailable relation to an unconditional rejection before dispatch."""
    overlay_path = "crates/iroha_core/src/pipeline/overlay.rs"
    declaration = "pub(crate) fn ivm_proved_execution_unavailable() -> OverlayBuildError"
    refusal = rust_item(overlay, declaration, overlay_path)
    if rust_token_digest(refusal) != rust_token_digest(
        declaration + '{ OverlayBuildError::ZkProof('
        '"IvmProved requires the complete native STARK execution relation".to_owned(),) }'
    ):
        raise RuntimeError(f"{overlay_path}: changed proved execution refusal")
    path = "crates/iroha_core/src/executor.rs"
    body = rust_item(executor, "fn execute_transaction_body(", path)
    branch = rust_item(body, "if let Executable::IvmProved(proved) = transaction.instructions()", path)
    if not compact_rust(mask_rust(branch)).endswith(
        "returnErr(overlay_build_error_to_attempt_validation_fail("
        "state_transaction,crate::pipeline::overlay::ivm_proved_execution_unavailable(),));}"
    ):
        raise RuntimeError(f"{path}: proved execution must return the fixed refusal")


def require_proved_trigger_rejection(source: str) -> None:
    """Registration may not turn a proof-carrying trigger into plain IVM code."""
    path = "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs"
    require_all(
        path,
        source,
        ("Executable::IvmProved(_) => return Err(Error::ProofBackedTriggerUnavailable)",),
    )
    if "proved.bytecode" in source:
        raise RuntimeError(f"{path}: proved trigger was downgraded to plain bytecode")


THRESHOLD_READINESS_CALLS = frozenset({
    "Err", "Ok", "Some", "active_global_threshold_beacon_session_id_v1", "as_deref",
    "check_binding", "commit_topology_snapshot", "committed_height", "from", "get",
    "global_beacon_key_sessions", "global_threshold_beacon_roster_hash_v1", "is_active_at",
    "iter", "len", "map", "map_err", "network_id_ref", "ok_or", "position",
    "require_global_beacon_capability_for_local_seat_v1", "saturating_add", "transpose",
    "try_from", "unwrap_or", "validate", "world_view",
})
# The whole live code of each startup-custody owner: whitespace-free, comments and
# literal contents masked. Pinning it closes the control flow: an early success
# return, a shadowed binding or a gate that is not a plain call changes the text.
THRESHOLD_READINESS_BODIES = {
    "fn validate_threshold_signer_startup_readiness_v1(": (
        "fnvalidate_threshold_signer_startup_readiness_v1(state:&iroha_core::state::State,"
        "local_peer:&PeerId,runtime_deps:&IrohaRuntimeDeps,)->Result<(),&'staticstr>{"
        "useiroha_core::state::WorldReadOnlyas_;"
        "letworld=state.world_view();"
        "lettopology=state.commit_topology_snapshot();"
        "lettopology_roster_hash=iroha_core::beacon::global_threshold_beacon_roster_hash_v1("
        "&topology);"
        "letcommitted_height=u64::try_from(state.committed_height()).unwrap_or(u64::MAX);"
        "letactive_session_id=iroha_core::beacon::active_global_threshold_beacon_session_id_v1("
        "&world).map_err(|_|)?;"
        "ifletSome(active_session_id)=active_session_id{"
        "letrecord=world.global_beacon_key_sessions().get(&active_session_id).ok_or()?;"
        "record.validate().map_err(|_|)?;"
        "ifrecord.session.network_id!=*state.network_id_ref()"
        "||record.session.roster_hash!=topology_roster_hash"
        "||usize::from(record.session.committee_size)!=topology.len()"
        "||!record.is_active_at(committed_height.saturating_add(1)){returnErr();}"
        "letsession=&record.session;"
        "session.check_binding(&iroha_core::beacon::GlobalThresholdBeaconSessionBindingV1{"
        "network_id:*state.network_id_ref(),session_id:active_session_id,"
        "roster_hash:topology_roster_hash,transcript_hash:session.transcript_hash,})"
        ".map_err(|_|)?;"
        "letlocal_signer_index=topology.iter().position(|peer|peer==local_peer)"
        ".map(|index|{u16::try_from(index+1).map_err(|_|)}).transpose()?;"
        "require_global_beacon_capability_for_local_seat_v1(local_signer_index,"
        "runtime_deps.sumeragi_global_beacon_partial_signer.as_deref(),session,)?;}Ok(())}"
    ),
    "fn require_global_beacon_capability_for_local_seat_v1(": (
        "fnrequire_global_beacon_capability_for_local_seat_v1(local_signer_index:Option<u16>,"
        "signer:Option<&dyniroha_core::beacon::GlobalThresholdBeaconPartialSignerV1>,"
        "session:&iroha_core::beacon::ValidatedGlobalThresholdBeaconSessionV1,)"
        "->Result<(),&'staticstr>{"
        "require_global_beacon_signer_for_local_seat_v1(local_signer_index.is_some(),"
        "signer.is_some())?;"
        "let(Some(signer_index),Some(signer))=(local_signer_index,signer)else{returnOk(());};"
        "letattestation=signer.attest_partial_signing_capability(session,signer_index)"
        ".map_err(|_|,)?;"
        "if!attestation.matches(session,signer_index){returnErr(,);}Ok(())}"
    ),
    "fn require_global_beacon_signer_for_local_seat_v1(": (
        "fnrequire_global_beacon_signer_for_local_seat_v1(local_has_committee_seat:bool,"
        "signer_is_resolved:bool,)->Result<(),&'staticstr>{"
        "iflocal_has_committee_seat&&!signer_is_resolved{returnErr();}Ok(())}"
    ),
    "async fn preflight_threshold_signer_startup_readiness_v1(": (
        "asyncfnpreflight_threshold_signer_startup_readiness_v1("
        "state:Arc<iroha_core::state::State>,local_peer:PeerId,runtime_deps:IrohaRuntimeDeps,)"
        "->Result<(),&'staticstr>{"
        "tokio::task::spawn_blocking(move||{validate_threshold_signer_startup_readiness_v1("
        "&state,&local_peer,&runtime_deps)}).await.map_err(|_|)?}"
    ),
}
RETIRED_TLE_STARTUP_HELPERS = (
    "require_parliament_tle_signer_for_local_seat_v1",
    "require_parliament_tle_session_startup_binding_v1",
    "parliament_tle_local_participant_index_v1",
    "require_parliament_tle_capability_for_local_seat_v1",
)
RETIRED_TLE_STARTUP_LOOKUPS = (
    "tle_key_sessions_required_for_runtime_custody_v1",
    "tle_key_session_rosters",
    "attest_partial_release_capability",
    "parliament_tle_partial_release_signer",
    "sign_partial_release",
)


def require_threshold_signer_startup_readiness(runtime_deps: str, daemon: str) -> None:
    """Startup custody is consensus-native: the global beacon gates it, Parliament never does."""
    runtime_deps_path = "crates/irohad/src/main/runtime_deps.rs"
    daemon_path = "crates/irohad/src/main.rs"
    live_file = mask_rust(runtime_deps)

    # The four Parliament TLE startup helpers are deleted, under any caller.
    retired = re.compile(
        r"(?<![A-Za-z0-9_])(" + "|".join(RETIRED_TLE_STARTUP_HELPERS) + r")(?![A-Za-z0-9_])"
    )
    found = sorted({match.group(1) for match in retired.finditer(live_file)})
    if found:
        raise RuntimeError(
            f"{runtime_deps_path}: retired Parliament TLE startup helper(s) remain: "
            + ", ".join(found)
        )

    def consensus_native(owner: str, code: str) -> None:
        for lookup in (*RETIRED_TLE_STARTUP_LOOKUPS, ".sign_partial("):
            if lookup in code:
                raise RuntimeError(
                    f"{runtime_deps_path}: {owner} must not reach Parliament TLE custody "
                    f"or sign: {lookup!r}"
                )
        for identifier in sorted(set(re.findall(r"[A-Za-z_][A-Za-z0-9_]*", code))):
            lowered = identifier.lower()
            if ("parliament" in lowered or "tle" in lowered.split("_")
                    or re.match(r"Tle[A-Z]", identifier)):
                raise RuntimeError(
                    f"{runtime_deps_path}: {owner} must not name governance state: "
                    f"{identifier!r}"
                )

    def closed_body(owner: str, code: str) -> None:
        if code != THRESHOLD_READINESS_BODIES[owner]:
            raise RuntimeError(
                f"{runtime_deps_path}: {owner} differs from its modeled body; startup "
                "custody control flow is closed"
            )

    # The preflight body: global-beacon custody, in order, and nothing else is called.
    readiness_owner = "fn validate_threshold_signer_startup_readiness_v1("
    readiness, readiness_text = live_rust_item(runtime_deps, readiness_owner, runtime_deps_path)
    consensus_native(readiness_owner, readiness)
    require_ordered_once(runtime_deps_path, readiness_owner, readiness, (
        "letworld=state.world_view();",
        "lettopology=state.commit_topology_snapshot();",
        "lettopology_roster_hash=iroha_core::beacon::global_threshold_beacon_roster_hash_v1("
        "&topology);",
        "letactive_session_id=iroha_core::beacon::active_global_threshold_beacon_session_id_v1("
        "&world)",
        "ifletSome(active_session_id)=active_session_id{",
        "letrecord=world.global_beacon_key_sessions().get(&active_session_id)",
        "record.validate()",
        "ifrecord.session.network_id!=*state.network_id_ref()"
        "||record.session.roster_hash!=topology_roster_hash"
        "||usize::from(record.session.committee_size)!=topology.len()"
        "||!record.is_active_at(committed_height.saturating_add(1)){returnErr(",
        "letsession=&record.session;",
        "session.check_binding(&iroha_core::beacon::GlobalThresholdBeaconSessionBindingV1{",
        "letlocal_signer_index=topology.iter().position(|peer|peer==local_peer)",
        "require_global_beacon_capability_for_local_seat_v1(local_signer_index,"
        "runtime_deps.sumeragi_global_beacon_partial_signer.as_deref(),session,)?;}Ok(())}",
    ))
    readiness_code = mask_rust(rust_item(runtime_deps, readiness_owner, runtime_deps_path))
    calls = set(re.findall(
        r"([A-Za-z_][A-Za-z0-9_]*)\s*(?:!|::\s*<[^()]*>)?\s*\(",
        readiness_code[len(readiness_owner) - 1:],
    ))
    unexpected = sorted(calls - THRESHOLD_READINESS_CALLS)
    if unexpected:
        raise RuntimeError(
            f"{runtime_deps_path}: startup readiness gained an unmodeled call: "
            + ", ".join(unexpected)
        )
    closed_body(readiness_owner, readiness)
    require_all(runtime_deps_path, readiness_text, (
        '"activeglobal-beaconkeysessionisnotboundtothestartuproster"',
    ))

    capability_owner = "fn require_global_beacon_capability_for_local_seat_v1("
    capability, capability_text = live_rust_item(
        runtime_deps, capability_owner, runtime_deps_path
    )
    consensus_native(capability_owner, capability)
    require_ordered_once(runtime_deps_path, capability_owner, capability, (
        "require_global_beacon_signer_for_local_seat_v1(local_signer_index.is_some(),"
        "signer.is_some())?;",
        "let(Some(signer_index),Some(signer))=(local_signer_index,signer)else{returnOk(());};",
        "letattestation=signer.attest_partial_signing_capability(session,signer_index).map_err(",
        "if!attestation.matches(session,signer_index){returnErr(",
    ))
    closed_body(capability_owner, capability)
    require_all(runtime_deps_path, capability_text, (
        '"localglobal-beaconcommitteeseathasnoexactruntimecustodyattestation"',
        '"localglobal-beaconcommitteeseatreturnedamismatchedruntimecustodyattestation"',
    ))
    seat_owner = "fn require_global_beacon_signer_for_local_seat_v1("
    seat, seat_text = live_rust_item(runtime_deps, seat_owner, runtime_deps_path)
    consensus_native(seat_owner, seat)
    require_ordered_once(runtime_deps_path, seat_owner, seat, (
        "iflocal_has_committee_seat&&!signer_is_resolved{returnErr(",
    ))
    closed_body(seat_owner, seat)
    require_all(runtime_deps_path, seat_text, (
        '"localglobal-beaconcommitteeseathasnoresolvedpartialsigner"',
    ))

    wrapper_owner = "async fn preflight_threshold_signer_startup_readiness_v1("
    wrapper, _ = live_rust_item(runtime_deps, wrapper_owner, runtime_deps_path)
    consensus_native(wrapper_owner, wrapper)
    require_ordered_once(runtime_deps_path, wrapper_owner, wrapper, (
        "tokio::task::spawn_blocking(move||{validate_threshold_signer_startup_readiness_v1("
        "&state,&local_peer,&runtime_deps)}).await.map_err(",
    ))
    closed_body(wrapper_owner, wrapper)

    # The preflight is awaited, and its refusal propagated, before Sumeragi starts.
    if mask_rust(daemon).count("preflight_threshold_signer_startup_readiness_v1(") != 1:
        raise RuntimeError(f"{daemon_path}: startup must call the custody preflight exactly once")
    entry_owner = "pub(crate) async fn start_with_runtime_deps("
    # Accept exactly the reviewed boxed handoff, not arbitrary wrapper removal.
    # The original unconditional Iroha owner, complete signature and direct
    # awaits/error propagation are pinned. Preparation borrows the original
    # PQ finality dependency, then activation receives the unchanged owner.
    # Surrounding Box/name resolution,
    # allocator/compiler/runtime behavior remain premises; this is source
    # structure, not startup execution or memory qualification.
    entry_source = construction_rust_item(daemon, entry_owner, daemon_path, "impl Iroha")
    entry = compact_rust(mask_rust(entry_source))
    entry_body = compact_rust("""
        { let prepared = Box::pin(PreparedStartup::prepare(
              config, genesis, runtime_deps.sumeragi_pq_finality.as_deref(),
          )).await?;
          Box::pin(Self::activate_with_runtime_deps(
              build, prepared, logger, shutdown_signal, runtime_deps, musubi_publication_factory,
          )).await }
    """)
    if (entry[entry.index("{"):] != entry_body
            or rust_token_digest(entry_source) != "714b72946122a3e360c8807583caa737940390c888330c6585188d4fff66fb85"):
        raise RuntimeError(f"{daemon_path}: startup must propagate original preparation into awaited activation")
    startup_owner = "async fn activate_with_runtime_deps("
    startup, _ = live_rust_item(daemon, startup_owner, daemon_path)
    require_ordered_once(daemon_path, startup_owner, startup, (
        "letlocal_consensus_peer=config.common.trusted_peers.value().myself.id().clone();",
        "preflight_threshold_signer_startup_readiness_v1(Arc::clone(&state),"
        "local_consensus_peer.clone(),runtime_deps.clone(),).await"
        ".map_err(|message|Report::new(StartError::StartP2p).attach(message))?;",
        ".start_on_network(",
    ))
    # Unconditional: the preflight statement sits directly between its neighbours,
    # in their block, with no guard around it (the trace literal is masked).
    if startup.count(
        "letlocal_consensus_peer=config.common.trusted_peers.value().myself.id().clone();"
        "preflight_threshold_signer_startup_readiness_v1(Arc::clone(&state),"
        "local_consensus_peer.clone(),runtime_deps.clone(),).await"
        ".map_err(|message|Report::new(StartError::StartP2p).attach(message))?;"
        "log_startup_trace(,startup_trace_started_at);letnode=prepared.start_on_network("
    ) != 1:
        raise RuntimeError(
            f"{daemon_path}: the custody preflight must run unconditionally, directly before "
            "consensus start"
        )

    require_identifiers_absent(runtime_deps_path, live_file, RETIRED_TLE_DAEMON_IDENTIFIERS)
    # Parliament TLE provider injection was removed from the daemon. The native
    # beacon field/setter and its independent custody checks remain required.
    dependencies, _ = live_rust_item(runtime_deps, "pub struct IrohaRuntimeDeps {", runtime_deps_path)
    require_ordered_once(runtime_deps_path, "pub struct IrohaRuntimeDeps", dependencies, (
        "sumeragi_global_beacon_partial_signer:"
        "Option<Arc<dyniroha_core::beacon::GlobalThresholdBeaconPartialSignerV1>>,",
    ))
    require_ordered_once(runtime_deps_path, "runtime dependency setters", compact_rust(live_file), (
        "with_sumeragi_global_beacon_partial_signer(signer:"
        "Arc<dyniroha_core::beacon::GlobalThresholdBeaconPartialSignerV1>,)"
        "=>sumeragi_global_beacon_partial_signer;",
    ))
    module_owner = "mod threshold_signer_startup_tests {"
    module = rust_item(runtime_deps, module_owner, runtime_deps_path)
    if live_item_attributes(live_file, module_owner, runtime_deps_path) != ("#[cfg(test)]",):
        raise RuntimeError(f"{runtime_deps_path}: startup custody tests must stay a test module")
    live_module = mask_rust(module)

    def compiled_test(declaration: str) -> tuple[str, str]:
        if live_item_attributes(live_module, declaration, runtime_deps_path) != ("#[test]",):
            raise RuntimeError(f"{runtime_deps_path}: {declaration!r} must be a compiled test of threshold_signer_startup_tests")
        return live_rust_item(module, declaration, runtime_deps_path)

    probe_owner = "impl iroha_core::beacon::GlobalThresholdBeaconPartialSignerV1 for BeaconCapabilityProbeSigner {"
    _, probe = live_rust_item(module, probe_owner, runtime_deps_path)
    require_ordered_once(runtime_deps_path, probe_owner, probe, (
        "fnattest_partial_signing_capability(",
        '.push((session.record().session_id,expected_signer_index));',
        "fnsign_partial(",
        "self.sign_calls.fetch_add(1,Ordering::AcqRel);",
    ))

    # The consensus-native half still refuses a seated validator without exact custody.
    beacon_owner = (
        "fn threshold_signer_startup_readiness_requires_global_beacon_custody_for_local_seat() {"
    )
    beacon_code, beacon = compiled_test(beacon_owner)
    require_no_early_exit(runtime_deps_path, beacon_owner, beacon_code)
    require_ordered_once(runtime_deps_path, beacon_owner, beacon, (
        "letfixture=threshold_signer_readiness_fixture_v1(13);",
        "assert_eq!(validate_threshold_signer_startup_readiness_v1(&fixture.state,"
        "&fixture.local_peer,&IrohaRuntimeDeps::default(),),"
        'Err("localglobal-beaconcommitteeseathasnoresolvedpartialsigner"));',
        "for(mode,expected)in[(CapabilityMode::Exact,Ok(())),(CapabilityMode::Rejected,"
        'Err("localglobal-beaconcommitteeseathasnoexactruntimecustodyattestation"),),'
        "(CapabilityMode::MismatchedSeat,Err("
        '"localglobal-beaconcommitteeseatreturnedamismatchedruntimecustodyattestation",),),]{',
        "letsigner=Arc::new(BeaconCapabilityProbeSigner::new(mode));",
        "letruntime_deps=IrohaRuntimeDeps::default()"
        ".with_sumeragi_global_beacon_partial_signer(signer.clone());",
        "assert_eq!(validate_threshold_signer_startup_readiness_v1(&fixture.state,"
        "&fixture.local_peer,&runtime_deps,),expected);",
        "assert_eq!(signer.attestation_calls(),"
        "vec![(fixture.beacon_session_id,fixture.beacon_signer_index)]);",
        "assert_eq!(signer.sign_calls.load(Ordering::Acquire),0);",
        "assert_eq!(validate_threshold_signer_startup_readiness_v1(&fixture.state,"
        "&fixture.observer_peer,&IrohaRuntimeDeps::default(),),Ok(()));",
        "assert!(observer_signer.attestation_calls().is_empty());",
        "topology.get_mut().reverse();",
        'Err("activeglobal-beaconkeysessionisnotboundtothestartuproster"));',
        "assert!(exact_signer.attestation_calls().is_empty());",
    ))


def rust_token_digest(source: str) -> str:
    """Pin code tokens and exact literals while ignoring comments/code whitespace.

    Literal boundaries must agree with the shared Rust mask. Length-prefixing
    each token avoids both token concatenation and embedded-delimiter ambiguity.
    Unknown or malformed literal regions refuse instead of being repinned.
    """
    stripped = strip_rust_comments(source)
    masked = mask_rust(source)
    tokens = re.compile(
        r"r#[A-Za-z_][A-Za-z_0-9]*|[A-Za-z_0-9]+|"
        r"<<=|>>=|\.\.=|\.\.\.|&&|\|\||->|=>|::|==|!=|<=|>=|"
        r"\+=|-=|\*=|/=|%=|\^=|&=|\|=|<<|>>|\.\.|[^\s]"
    )
    result = hashlib.sha256()
    index = 0
    while index < len(stripped):
        if stripped[index].isspace():
            index += 1
            continue
        if stripped[index] != masked[index]:
            raw = re.match(r'(?:br|cr|r)(#*)"', stripped[index:])
            if raw:
                ending = '"' + raw.group(1)
                closing = stripped.find(ending, index + raw.end())
                if closing < 0:
                    raise RuntimeError("unclosed Rust raw literal in source pin")
                end = closing + len(ending)
            else:
                opening = re.match(r"[bc]?[\"']", stripped[index:])
                if opening is None:
                    raise RuntimeError("Rust source pin disagrees with literal mask")
                quote = opening.group()[-1]
                end = index + opening.end()
                while end < len(stripped) and stripped[end] != quote:
                    end += 2 if stripped[end] == "\\" else 1
                if end >= len(stripped):
                    raise RuntimeError("unclosed Rust literal in source pin")
                end += 1
            if any(character not in " \n" for character in masked[index:end]):
                raise RuntimeError("Rust source pin literal boundary disagrees with mask")
        else:
            match = tokens.match(stripped, index)
            if match is None:
                raise RuntimeError("unrecognized Rust source pin token")
            end = match.end()
        token = stripped[index:end].encode("utf-8")
        result.update(len(token).to_bytes(8, "big"))
        result.update(token)
        index = end
    return result.hexdigest()


def require_queue_signed_proposal_gas(executable: str, queue: str) -> None:
    """Bind proved/runtime proposal charging to its signed, fail-closed owner.

    The retired telemetry meter inspected ``proved.overlay`` separately. The
    current queue retains the admitted signed quote instead. Check the actual
    classifier, quote and entrypoint routing, not an incidental match binding.
    This is a conservative structural guard, not a Rust semantic proof.
    """
    executable_path = "crates/iroha_data_model/src/transaction/executable.rs"
    queue_path = "crates/iroha_core/src/queue.rs"
    signatures = {
        "pub fn requires_transaction_gas_limit(": "pub fn requires_transaction_gas_limit(&self) -> bool",
        "pub fn explicit_instructions(": "pub fn explicit_instructions(&self) -> impl Iterator<Item = &InstructionBox>",
        "pub const fn parse_transaction_gas_limit(": "pub const fn parse_transaction_gas_limit(fee_payment: &FeePaymentIntent) -> Option<u64>",
        "pub const fn require_transaction_gas_limit(": "pub const fn require_transaction_gas_limit(fee_payment: &FeePaymentIntent,) -> Result<u64, TransactionGasLimitError>",
        "fn signed_executable_proposal_gas_cost(": "fn signed_executable_proposal_gas_cost(signed: &iroha_data_model::transaction::SignedTransaction, zk_gas: &ConfidentialGas,) -> Result<u64, crate::execution_attempt::ExecutionAttemptError<ProposalGasCostError>>",
        "pub(crate) fn compute_proposal_gas_cost(": "pub(crate) fn compute_proposal_gas_cost(tx: &AcceptedTransaction<'_>, zk_gas: &ConfidentialGas,) -> Result<u64, crate::execution_attempt::ExecutionAttemptError<ProposalGasCostError>>",
        "fn refused(": "fn refused(err: Error, checked: CheckedTransaction<'static>) -> Failure",
    }

    def exact_body(source: str, path: str, declaration: str, expected: str,
                   owner: str | None = None) -> None:
        item = mask_rust(unconditional_rust_item(source, declaration, path, owner))
        if compact_rust(item[:item.index("{")]) != compact_rust(signatures[declaration]):
            raise RuntimeError(f"{path}: signed proposal gas signature changed: {declaration}")
        body = item[item.index("{"):]
        if re.sub(r"\s+", "", body) != re.sub(r"\s+", "", expected):
            raise RuntimeError(f"{path}: signed proposal gas body changed: {declaration}")

    exact_body(executable, executable_path, "pub fn requires_transaction_gas_limit(", """{
        match self {
            Self::Instructions(_) => false,
            Self::Batch(items) => items.iter()
                .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_))),
            Self::ContractCall(_) | Self::Ivm(_) | Self::IvmProved(_) => true,
        }
    }""", "impl Executable")
    # The queue borrows the same ordered projection as fee admission. Bind the
    # iterator as well as its caller so an omitted batch item changes the guard.
    exact_body(executable, executable_path, "pub fn explicit_instructions(", """{
        let instructions = match self {
            Self::Instructions(instructions) => Some(instructions.as_ref()),
            _ => None,
        };
        let batch = match self {
            Self::Batch(items) => Some(items.as_ref()),
            _ => None,
        };
        instructions.into_iter().flatten()
            .chain(batch.into_iter().flatten().filter_map(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => Some(instruction),
                ExecutableBatchItem::ContractCall(_) => None,
            }))
    }""", "impl Executable")
    exact_body(executable, executable_path, "pub const fn parse_transaction_gas_limit(", """{
        match fee_payment.gas_limit() {
            Some(limit) => Some(limit.get()),
            None => None,
        }
    }""")
    exact_body(executable, executable_path, "pub const fn require_transaction_gas_limit(", """{
        match parse_transaction_gas_limit(fee_payment) {
            Some(limit) => Ok(limit),
            None => Err(TransactionGasLimitError::Missing),
        }
    }""")
    exact_body(queue, queue_path, "fn signed_executable_proposal_gas_cost(", """{
        let executable = signed.instructions();
        if executable.requires_transaction_gas_limit() {
            return iroha_data_model::transaction::require_transaction_gas_limit(
                signed.fee_payment_intent(),
            ).map_err(|_| ProposalGasCostError::MissingSignedGasLimit.into());
        }
        match executable {
            Executable::Instructions(batch) => gas::meter_instructions(batch.as_ref(), zk_gas)
                .map_err(|original| {
                    crate::execution_attempt::ExecutionAttemptError::Deferred(original.into())
                }),
            Executable::Batch(_) => {
                gas::meter_instruction_iter(executable.explicit_instructions(), zk_gas).map_err(
                    |original| {
                        crate::execution_attempt::ExecutionAttemptError::Deferred(original.into())
                    },
                )
            }
            Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => {
                Err(ProposalGasCostError::MissingSignedGasLimit.into())
            }
        }
    }""", "impl Queue")
    # A signerless ballot pays no fee and spends no ordinary gas: the per-block ballot budget
    # bounds it (design section 3.6). Any other quote for it is a change to review.
    exact_body(queue, queue_path, "pub(crate) fn compute_proposal_gas_cost(", """{
        match tx.entrypoint() {
            TransactionEntrypoint::AnonymousBallot(_) => Ok(0),
            iroha_data_model::transaction::TransactionEntrypoint::External(signed) => {
                Self::signed_executable_proposal_gas_cost(signed, zk_gas)
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedCommitment(_) => {
                Ok(gas::meter_sealed_transaction_commitment(tx.encoded_len()))
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedReveal(reveal) => {
                Self::signed_executable_proposal_gas_cost(reveal.signed_transaction(), zk_gas)
            }
        }
    }""", "impl Queue")
    # Refusal returns the exact accepted input by move and retains its typed
    # reason. Pin the helper as well as the admission call sites that use it.
    exact_body(queue, queue_path, "fn refused(", """{
        Failure {
            tx: Box::new(checked.into_accepted()),
            err,
        }
    }""", "impl Queue")

    declaration = "fn prepare_checked_for_enqueue<C: QueueAdmissionStateAccess>("
    original_admission = unconditional_rust_item(queue, declaration, queue_path, "impl Queue")
    admission = mask_rust(original_admission)
    signature = """fn prepare_checked_for_enqueue<C: QueueAdmissionStateAccess>(
        &self, checked: CheckedTransaction<'static>, routing_plan: RoutingPlan,
        state_access: &mut C, retired: &mut QueuePrivacyRetirements,
        #[cfg(feature = "telemetry")] telemetry_handle: &StateTelemetry,
    ) -> Result<PreparedQueueAdmission, Failure>"""
    if compact_rust(strip_rust_comments(original_admission[:original_admission.index("{")])) != compact_rust(signature):
        raise RuntimeError(f"{queue_path}: signed proposal gas admission signature changed")
    tail = """
        let zk_gas = state_access.verification_gas();
        let proposal_gas_cost =
            match Self::compute_proposal_gas_cost(checked.as_accepted(), &zk_gas) {
                Ok(cost) => cost,
                Err(crate::execution_attempt::ExecutionAttemptError::Deferred(original)) => {
                    return Err(Self::refused(Error::Deferred(original), checked));
                }
                Err(crate::execution_attempt::ExecutionAttemptError::Rejected(error)) => {
                    return Err(Self::refused(
                        Error::NexusFeeAdmissionRejected {
                            code: FeeRejectionCode::InvalidGasLimit,
                            reason: error.to_string(),
                        },
                        checked,
                    ));
                }
            };
        let block_gas_limit = state_access.block_gas_limit();
        let bounded_by_its_signer = checked
            .as_accepted()
            .external()
            .is_some_and(|signed| signed.instructions().requires_transaction_gas_limit());
        if proposal_gas_cost > block_gas_limit && !bounded_by_its_signer {
            return Err(Self::refused(
                Error::NexusFeeAdmissionRejected {
                    code: FeeRejectionCode::InvalidGasLimit,
                    reason: format!(
                        "the transaction needs {proposal_gas_cost} gas and a block holds \\
                         {block_gas_limit}"
                    ),
                },
                checked,
            ));
        }
        let enqueued_at_ms = self.validation_timestamp_ms(checked.as_accepted());
        let expires_at = self
            .expiry_deadline_with_enqueue_timestamp(checked.as_accepted(), Some(enqueued_at_ms));
        let frame_digest = state_access
            .gossip_frame()
            .and_then(|original| original.digest_for(&checked.as_accepted().entrypoint_bytes()))
            .unwrap_or_else(|| Self::entrypoint_frame_digest(checked.as_accepted()));
        #[cfg(feature = "telemetry")]
        let pending_teu = proposal_gas_cost;
        Ok(PreparedQueueAdmission {
            checked, hash, sccp_exempt, routing_decision, routing_plan, encoded_len,
            proposal_gas_cost, enqueued_at_ms, expires_at, frame_digest, fee_reservation,
            #[cfg(feature = "telemetry")]
            pending_teu,
        })
    }"""
    compact = re.sub(r"\s+", "", admission)
    # Mask literals in the expected tail just as in production code. The cfg
    # string is additionally checked below without blanking literals.
    expected = re.sub(r"\s+", "", mask_rust(tail))
    anchor = "letzk_gas=state_access.verification_gas();"
    if (compact.count(anchor) != 1 or not compact.endswith(expected)
            or compact.count("PreparedQueueAdmission{") != 1):
        raise RuntimeError(f"{queue_path}: signed proposal gas admission tail changed")
    prefix = compact[:compact.index(anchor)]
    if prefix.count("{") - prefix.count("}") != 1:
        raise RuntimeError(f"{queue_path}: signed proposal gas quote must be at admission scope")
    # The pre-quote code may have early rejections, but textual `return Err`
    # alone cannot prove rejection: Err can be shadowed or recovered with
    # or_else. Pin the complete reviewed prefix instead of interpreting it.
    quote = re.search(r"\blet\s+zk_gas\s*=", admission)
    # The queue refuses IvmProved before the first State read, and raw code of a private root
    # from its committed scope before the inclusion check. Private carrier
    # failures return the original input before fee reservation or gas pricing.
    if quote is None or rust_token_digest(original_admission[:quote.start()]) != "023387c954a553b1e70edcb8afcdf5853af1b0195a5da5312b456d96d4684729":
        raise RuntimeError(f"{queue_path}: signed proposal gas admission prefix changed")
    literal_admission = re.sub(r"\s+", "", strip_rust_comments(original_admission))
    if not literal_admission.endswith(re.sub(r"\s+", "", tail)):
        raise RuntimeError(f"{queue_path}: signed proposal gas admission cfg changed")


def require_parliament_attempt_read_bound(source: str) -> None:
    """The live attempt-read owner bounds its original State projection."""
    path = "crates/iroha_torii/src/gov.rs"
    lint = "#![allow(unexpected_cfgs)]"
    if source.count(lint) != 1:
        raise RuntimeError(f"{path}: attempt-read changed its reviewed module lint")
    item = unconditional_rust_item(
        source.replace(lint, "", 1),
        "pub async fn handle_gov_parliament_attempt_read(", path,
    )
    code = compact_rust(mask_rust(item))
    require_ordered_once(path, "attempt-read", code, (
        "letview=state.query_view();",
        "letattempt=view.world().parliament_attempts().get(&governance_attempt_id)",
        "letstate_payload=norito::core::to_bytes_bounded("
        "attempt,MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1,)",
        "state_payload_hex:hex::encode(state_payload),",
    ))
    # Presence alone would accept a dead bounded call or a shadowed payload.
    # Keep the entire reviewed handler, including its return and qualifiers.
    if rust_token_digest(item) != "3aa253c10544d5d3cafb896276ad9e9b045b583f44b6eff0c7464fe1cdc42eb6":
        raise RuntimeError(f"{path}: attempt-read changed its complete bounded response owner")


def main() -> int:
    ivm_executable_path = "crates/iroha_data_model/src/transaction/executable.rs"
    ivm_executable = read(ivm_executable_path)
    require_all(
        ivm_executable_path,
        ivm_executable,
        (
            "IvmProved(IvmProved)",
            "pub struct IvmProved {",
            '"IvmProved" =>',
            "Executable::IvmProved(proved)",
        ),
    )
    ivm_transaction_path = "crates/iroha_data_model/src/transaction/mod.rs"
    require_all(
        ivm_transaction_path,
        read(ivm_transaction_path),
        ("IvmBytecode, IvmProved, TransactionGasLimitError",),
    )
    ivm_signed_path = "crates/iroha_data_model/src/transaction/signed.rs"
    require_all(
        ivm_signed_path,
        read(ivm_signed_path),
        (
            "PrivacyTransactionIntentUnsupportedPathV1::IvmProved",
            "Executable::IvmProved(proved)",
            "privacy_in_unsupported_path",
        ),
    )
    ivm_overlay_path = "crates/iroha_core/src/pipeline/overlay.rs"
    ivm_overlay = read(ivm_overlay_path)
    require_all(ivm_overlay_path, ivm_overlay, ("Executable::IvmProved(proved)",))
    require_proved_execution_refusal(ivm_overlay, read("crates/iroha_core/src/executor.rs"))
    for ivm_path, bindings in (
        (
            "crates/iroha_core/src/block.rs",
            ("Executable::IvmProved(_)", "ivm_proved_uses_live_overlay_scheduler_path"),
        ),
        (
            "crates/iroha_core/src/validation_fee.rs",
            ("enforce_validation_fee_admission",),
        ),
    ):
        require_all(ivm_path, read(ivm_path), bindings)
    require_queue_signed_proposal_gas(ivm_executable, read("crates/iroha_core/src/queue.rs"))
    torii_path = "crates/iroha_torii/src/lib.rs"
    torii_source = read(torii_path)
    for retired in (
        "derive_ivm_proved_payload_from_ivm_execution_bounded_with_vk_context",
        "handler_zk_ivm_derive",
        "handler_zk_ivm_prove",
    ):
        if retired in torii_source:
            raise RuntimeError(f"{torii_path}: retired IVM proof producer remains: {retired}")
    overlay_path = "crates/iroha_core/src/pipeline/overlay.rs"
    if "derive_ivm_proved_payload_from_ivm_execution" in read(overlay_path):
        raise RuntimeError(f"{overlay_path}: retired IVM proof producer remains")
    trigger_path = "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs"
    require_proved_trigger_rejection(read(trigger_path))

    types_path = "crates/iroha_data_model/src/governance/types.rs"
    types = read(types_path)
    require_all(
        types_path,
        types,
        (
            "if self.pulse_height <= self.request_height",
            "MAX_PARLIAMENT_BALLOT_RETRIES_V1: u32 = 16",
            "MAX_PARLIAMENT_GOVERNANCE_ATTEMPT_RETRIES_V1: u32 = 16",
            "MAX_PARLIAMENT_SORTITION_RETRIES_V1: u32 = 16",
            "MAX_PARLIAMENT_BALLOT_CORPUS_ENTRIES_V1: u32 = 1_000",
            "PARLIAMENT_TIMED_OVN_BALLOT_CHUNK_MAX_RECORDS_V1: usize = 32",
            "MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1: usize = 16 * 1024 * 1024",
            "MAX_PARLIAMENT_CITIZENS_V1: u32 = 65_536",
            "MAX_PARLIAMENT_CANDIDATE_SNAPSHOT_BYTES_V1: usize =",
            "CandidateCountExceedsMaximum",
            "self.candidate_count > MAX_PARLIAMENT_CITIZENS_V1",
            "pub fn parliament_timed_ovn_required_chunk_blocks_v1",
            "parliament_ballot_failure_root_v1",
            "parliament_ballot_result_root_v1",
            "OpeningDeadlineExpired",
            "pub enum ParliamentNoResultKindV1",
            "PublicFindingQuorumUnreachable",
            "PublicFindingDeadlineExpired",
            "BallotOpeningDeadlineExpired",
            "SortitionRetriesExhausted",
            "ConfirmationJuryCapacityUnavailable",
            "RandomnessRedrawBudgetExhausted",
            "impl From<ParliamentBallotFailureKindV1> for ParliamentNoResultKindV1",
            "ParliamentBallotFailureKindV1::RandomnessRedrawBudgetExhausted => {",
            "Self::RandomnessRedrawBudgetExhausted",
            "pub opening_deadline_height: u64",
            "ExecutionFailed",
            "parliament_execution_failure_root_v1",
            "pub const fn parliament_quorum_seats_v1",
            "parliament_public_finding_endorsement_root_v1",
            "pub struct ParliamentPublicFindingCertificateBindingV1",
            "pub endorsement_root: [u8; 32]",
            "pub endorsing_assignments: Vec<AssignmentId>",
            "pub endorsements: u32",
            "pub quorum: u32",
            "let endorsements = u32::try_from(public_finding.endorsing_assignments.len())",
            "public_finding.endorsements != quorum",
            "ballot.commitment_closed_at_height <= ballot.survivor_freeze_height",
            "ballot.commitment_closed_at_height > ballot.commitment_close_height",
            ".saturating_sub(ballot.survivor_freeze_height)",
            "parliament_timed_ovn_required_chunk_blocks_v1(",
        ),
    )
    require_public_finding_endorsement_order(types)
    if "AggregateOpeningFailed" in types:
        raise RuntimeError(
            f"{types_path}: unverifiable caller-triggered aggregate-opening failure remains"
        )

    reducer_path = "crates/iroha_core/src/governance/parliament.rs"
    reducer = read_rust_with_includes(reducer_path)
    require_all(
        reducer_path,
        reducer,
        (
            "first consumed pulse must cover every initially required body in one",
            "sortition_pulse_delay_blocks: u64",
            "sortition_pulse_epoch_length_blocks: u64",
            "InvalidSortitionPulseSchedule",
            "SortitionRetryLimitExceeded",
            "GovernanceAttemptRetryLimitExceeded",
            "MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1",
            "RandomnessRedrawLimitExceeded",
            "RandomnessRedrawLineageMismatch",
            "randomness_redraws_before_attempt: u32",
            "pub(crate) fn randomness_redraws_used_v1(",
            "fn ensure_sortition_generation_redraw_available_v1(",
            "fn ensure_ballot_redraw_available_v1(",
            "validate_parliament_randomness_redraw_lineage_v1",
            "AttemptStateSizeLimitExceeded",
            "fn candidate_snapshot_fits_resource_bounds_v1(",
            "MAX_PARLIAMENT_CANDIDATE_SNAPSHOT_BYTES_V1",
            "MAX_PARLIAMENT_CITIZENS_V1",
            "!candidate_snapshot_fits_resource_bounds_v1(&candidate_snapshot)",
            "!candidate_snapshot_fits_resource_bounds_v1(snapshot)",
            "TimedOvnResourceScheduleConflict",
            "TooManyConcurrentCastingContexts",
            "pub fn register_sortition_request_batch(",
            "MAX_PARLIAMENT_SORTITION_RETRIES_V1",
            "ParliamentElectionFailureKindV1::EmptyAcceptedRoster",
            "ParliamentElectionFailureKindV1::InsufficientHiddenBallotRoster",
            "pub struct ParliamentSortitionCapacityFailureV1 {",
            "pub fn record_hidden_sortition_capacity_failure_batch(",
            "hidden_ballot_population_meets_anonymity_floor_v1(candidate_snapshot.len())",
            "failure.failure_height != failure.request_height",
            "active_sortition_capacity_failures",
            "BodyElectionAttemptStatusV1::AwaitingPulse",
            "BodyElectionAttemptStatusV1::Drawing",
            "BodyElectionAttemptStatusV1::AcceptingInvitations",
            "request.request_height < failure_height",
            "election.attempt.sequence == MAX_PARLIAMENT_SORTITION_RETRIES_V1",
            "election_awaiting_pulse_shape_is_empty(election)",
            "pub(crate) fn precheck_close_ballot_registration(",
            "current_height == ballot.registration_close_height",
            "pub(crate) fn precheck_freeze_ballot_survivors(",
            "current_height == ballot.survivor_freeze_height",
            "pub(crate) fn precheck_freeze_timed_ovn_corpus(",
            "timed_commitment_height_is_in_window(ballot, current_height)",
            "height > ballot.survivor_freeze_height",
            "height <= ballot.commitment_close_height",
            "timed_commitment_completed_in_window(ballot)",
            "ParliamentBallotFailureKindV1::CommitmentDeadlineExpired",
            "minimum_registration_phase_blocks = u64::from(policy.max_corpus_entries)",
            "policy.registration_phase_blocks < minimum_registration_phase_blocks",
            "policy.survivor_freeze_phase_blocks < minimum_survivor_freeze_phase_blocks",
            "parliament_timed_ovn_required_chunk_blocks_v1(policy.max_corpus_entries)",
            "timed_ovn_policy.max_corpus_entries < original_seats",
            "policy.opening_phase_blocks == 0",
            ".checked_add(policy.opening_phase_blocks)",
            "at_height > ballot.opening_deadline_height",
            "result_height > opening_deadline_height",
            "self.used_tle_sessions.contains_key(&tle_session_id)",
            "self.used_tle_sessions\n            .insert(tle_session_id, ballot_attempt_id)",
            "previous.attempt.status != BallotAttemptStatusV1::NoResult",
            "registered_at_height < failure_height",
            "release_pulse_available: bool",
            "classify_ballot_failure(ballot, release_pulse_available, current_height)",
            "current_height > ballot.opening_deadline_height",
            "ParliamentBallotFailureKindV1::ReleasePulseUnavailable",
            "ParliamentBallotFailureKindV1::OpeningDeadlineExpired",
            "ParliamentBallotFailureKindV1::ConfirmationJuryCapacityUnavailable",
            "ParliamentBallotFailureKindV1::RandomnessRedrawBudgetExhausted",
            "eligible_confirmation_candidates: Option<u32>",
            "eligible_confirmation_candidates < MIN_PARLIAMENT_HIDDEN_BALLOT_ANONYMITY_V1",
            "request.target_seats < MIN_PARLIAMENT_HIDDEN_BALLOT_ANONYMITY_V1",
            "!hidden_ballot_population_meets_anonymity_floor_v1(candidate_snapshot.len())",
            "request.request_height < policy_result_height",
            "request.request_height != policy_result_height",
            "sequences.get(&0)",
            "fn policy_margin_is_strict_and_atomic_confirmation_roster_is_fresh()",
            "fn hidden_sortition_capacity_failure_is_typed_bounded_and_consumes_no_pulse()",
            "fn hidden_sortition_capacity_restore_rejects_mutated_evidence()",
            "fn live_sortition_candidates_retain_bonds_until_terminal_or_superseded()",
            "fn retryable_singleton_capacity_failure_retains_only_its_live_candidate_bond()",
            "restore must reject a narrow Policy approval without its atomic Confirmation request",
            "restore must reject a Confirmation snapshot backdated before the Policy result",
            "restore must reject a sequence-zero Confirmation snapshot delayed past the Policy result",
            "parliament_ballot_failure_root_v1(",
            "if at_height != certificate.enact_at_height",
            "if observed_head == certificate.expected_head",
            "pub fn mark_execution_failed(",
            "parliament_execution_failure_root_v1(",
            "GovernanceAttemptStatusV1::ExecutionFailed",
            "pub fn record_attempt_absence(",
            "if &assignment.member != member",
            "!body.public_finding_endorsements.is_empty()",
            "pub fn endorse_public_finding(",
            "find(|assignment| &assignment.member == member)",
            ".contains_key(&assignment.assignment_id)",
            "let quorum = parliament_quorum_seats_v1(body.instance.original_seats);",
            ".insert(assignment_id, result_root);",
            "if endorsements < quorum",
            "fn public_finding_quorum_is_unreachable(",
            ".checked_sub(body.excluded_assignments.len())",
            ".checked_sub(body.public_finding_endorsements.len())",
            "strongest_existing_root.saturating_add(remaining) < quorum",
            "pub fn fail_public_finding_no_result(",
            "if current_height <= deadline_height",
            "ParliamentNoResultKindV1::PublicFindingDeadlineExpired",
            "let retry_budget_exhausted = ballot.attempt.sequence == ballot.max_ballot_retries;",
            "proposal_wide_redraw_budget_composes_sortition_and_timed_ovn_retries",
            "successor_attempt_inherits_exact_proposal_redraw_prefix",
            "narrow_policy_at_randomness_redraw_ceiling_persists_terminal_no_result",
            "an exact transport retry must not spend a redraw unit",
            "parliament_public_finding_endorsement_root_v1(",
            "body.public_finding_binding = Some(ParliamentPublicFindingCertificateBindingV1",
            "endorsing_assignments,\n                endorsements,\n                quorum,",
        ),
    )
    canonical_attempt_ids = section(
        reducer,
        "pub fn canonical_governance_attempt_ids_v1(",
        "/// A reducible entity named by",
        reducer_path,
    )
    require_all(
        reducer_path,
        canonical_attempt_ids,
        (
            "0..=MAX_PARLIAMENT_GOVERNANCE_ATTEMPT_RETRIES_V1",
            "GovernanceAttemptId::derive_v1(proposal_content_id, sequence)",
        ),
    )
    attempt_size_validation = section(
        reducer,
        "pub(crate) fn validate_encoded_size_v1(",
        "fn expected_completed_body_count_v1(",
        reducer_path,
    )
    require_all(
        reducer_path,
        attempt_size_validation,
        (
            "norito::core::encoded_frame_len(self)",
            "MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1",
            "ParliamentReducerErrorV1::AttemptStateSizeLimitExceeded",
        ),
    )
    redraw_accounting = section(
        reducer,
        "pub(crate) fn randomness_redraws_used_v1(",
        "fn ensure_sortition_generation_redraw_available_v1(",
        reducer_path,
    )
    require_all(
        reducer_path,
        redraw_accounting,
        (
            "self.attempt.sequence == 0 && sortition_generations > 0",
            ".checked_sub(baseline_generations)",
            ".filter(|ballot| ballot.attempt.sequence > 0)",
            ".randomness_redraws_before_attempt",
            ".checked_add(sortition_redraws)",
            ".and_then(|used| used.checked_add(ballot_redraws))",
            "used > MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1",
        ),
    )
    sortition_redraw_guard = section(
        reducer,
        "fn ensure_sortition_generation_redraw_available_v1(",
        "fn ensure_ballot_redraw_available_v1(",
        reducer_path,
    )
    require_all(
        reducer_path,
        sortition_redraw_guard,
        (
            "generations.contains(&slot)",
            "self.attempt.sequence == 0 && generations.is_empty()",
            "self.randomness_redraws_used_v1()? < MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1",
            "ParliamentReducerErrorV1::RandomnessRedrawLimitExceeded",
        ),
    )
    ballot_redraw_guard = section(
        reducer,
        "fn ensure_ballot_redraw_available_v1(",
        "/// Return the distinct accounts referenced by this attempt",
        reducer_path,
    )
    require_all(
        reducer_path,
        ballot_redraw_guard,
        (
            "sequence == 0",
            "self.randomness_redraws_used_v1()? < MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1",
            "ParliamentReducerErrorV1::RandomnessRedrawLimitExceeded",
        ),
    )
    confirmation_redraw_terminalization = section(
        reducer,
        "pub fn finalize_opened_ballot(",
        "/// Construct and freeze the complete automatic governance certificate.",
        reducer_path,
    )
    require_all(
        reducer_path,
        confirmation_redraw_terminalization,
        (
            "eligible_confirmation_candidates < MIN_PARLIAMENT_HIDDEN_BALLOT_ANONYMITY_V1",
            "self.randomness_redraws_used_v1()? == MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1",
            "Some(ParliamentBallotFailureKindV1::RandomnessRedrawBudgetExhausted)",
            "if let Some(failure_kind) = confirmation_failure_kind",
            "ballot.failure_kind = Some(failure_kind)",
            "ballot.attempt.status = BallotAttemptStatusV1::NoResult",
            "BodyInstanceStatusV1::NoResult",
            "self.attempt.status = GovernanceAttemptStatusV1::Rejected",
            "return Ok(ParliamentAggregateOutcomeV1::NoResult)",
        ),
    )
    require_sortition_retry_liveness(reducer)
    ballot_failure_terminalization = section(
        reducer,
        "pub fn fail_ballot_no_result(",
        "/// Finalize a cryptographically opened aggregate and its body result.",
        reducer_path,
    )
    require_all(
        reducer_path,
        ballot_failure_terminalization,
        (
            "let proposal_redraw_budget_exhausted =",
            "self.randomness_redraws_used_v1()? == MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1",
            "retry_budget_exhausted || proposal_redraw_budget_exhausted",
            "self.attempt.status = GovernanceAttemptStatusV1::Rejected",
        ),
    )
    confirmation_redraw_terminal_test = section(
        reducer,
        "fn narrow_policy_at_randomness_redraw_ceiling_persists_terminal_no_result()",
        "fn sealed_and_released_cross_store_bindings_fail_closed_on_substitution()",
        reducer_path,
    )
    require_all(
        reducer_path,
        confirmation_redraw_terminal_test,
        (
            "MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1",
            "ParliamentAggregateOutcomeV1::NoResult",
            "GovernanceAttemptStatusV1::Rejected",
            '"the unaffordable Confirmation draw must never enter the pipeline"',
            '"the narrow Policy result must remain uncommitted"',
            "BodyInstanceStatusV1::NoResult",
            "BallotAttemptStatusV1::NoResult",
            "ParliamentBallotFailureKindV1::RandomnessRedrawBudgetExhausted",
            '"redraw-exhausted opening must restore canonically"',
            '"the redraw-exhaustion classification requires the exact shared ceiling"',
        ),
    )
    redraw_lineage = section(
        reducer,
        "pub fn validate_parliament_randomness_redraw_lineage_v1",
        "#[cfg(test)]\npub(crate) mod tests {",
        reducer_path,
    )
    require_all(
        reducer_path,
        redraw_lineage,
        (
            "attempts.sort_unstable_by_key(|attempt| attempt.borrow().attempt.sequence)",
            "attempt.randomness_redraws_before_attempt != expected_prefix",
            "attempt.randomness_redraws_before_attempt >= MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1",
            "expected_prefix = attempt.randomness_redraws_used_v1()?",
        ),
    )
    full_attempt_validation = section(
        reducer,
        "pub fn validate(&self) -> Result<(), ParliamentReducerErrorV1> {",
        "#[cfg(any(test, feature = \"iroha-core-tests\"))]",
        reducer_path,
    )
    if not full_attempt_validation.lstrip().startswith(
        "self.validate_encoded_size_v1()?;"
    ):
        raise RuntimeError(
            f"{reducer_path}: full attempt validation must begin with the exact size-only guard"
        )
    execution_failure_signature = re.search(
        r"pub fn mark_execution_failed\((?P<params>.*?)\)\s*->", reducer, re.S
    )
    if execution_failure_signature is None:
        raise RuntimeError(f"{reducer_path}: cannot locate execution-failure reducer")
    for caller_field in ("failure_root", "effect_preimage_hash"):
        if caller_field in execution_failure_signature.group("params"):
            raise RuntimeError(
                f"{reducer_path}: execution-failure reducer accepts caller field {caller_field!r}"
            )
    if "AggregateOpeningFailed" in reducer:
        raise RuntimeError(
            f"{reducer_path}: unverifiable caller-triggered aggregate-opening failure remains"
        )
    absence_check = section(
        reducer,
        "pub(crate) fn check_attempt_absence(",
        "pub fn record_attempt_absence(",
        reducer_path,
    )
    require_all(
        reducer_path,
        absence_check,
        (
            "public_finding_deadline_height",
            ".is_some_and(|deadline| current_height > deadline)",
            "ParliamentReducerErrorV1::PublicFindingWindowClosed",
        ),
    )
    absence_reducer = section(
        reducer,
        "pub fn record_attempt_absence(",
        "fn build_ballot_binding(",
        reducer_path,
    )
    require_ordered_once(
        reducer_path,
        "record_attempt_absence",
        absence_reducer,
        ("self.check_attempt_absence(", ".get_mut(&body_instance_id)"),
    )

    instruction_path = "crates/iroha_data_model/src/isi/governance/parliament.rs"
    instructions = read(instruction_path)
    require_all(
        instruction_path,
        instructions,
        (
            "MAX_PARLIAMENT_SORTITION_REQUESTS_PER_BATCH_V1: usize = 10",
            "pub struct ParliamentSortitionRequestRegistrationV1",
            "pub requests: Vec<ParliamentSortitionRequestRegistrationV1>",
            "next contiguous corpus chunk is appended",
            "complete exact survivor coverage and causes automatic corpus sealing",
            "entry.request.validate_capacity_intent(None).is_err()",
            "fn zero_candidate_sortition_intent_reaches_consensus_capacity_validation()",
        ),
    )
    for misplaced_policy_definition in (
        "pub const PARLIAMENT_TIMED_OVN_BALLOT_CHUNK_MAX_RECORDS_V1",
        "pub fn parliament_timed_ovn_required_chunk_blocks_v1",
    ):
        if misplaced_policy_definition in instructions:
            raise RuntimeError(
                f"{instruction_path}: timed-OVN chunk policy must be owned by {types_path}"
            )
    transition_enum = section(
        instructions,
        "pub enum ParliamentLifecycleTransitionV1 {",
        "/// Bounded audit classification",
        instruction_path,
    )
    for forbidden in (
        "Plain",
        "Plaintext",
        "Fallback",
        "ManualOpen",
        "ConstructCertificate",
        "MarkEnacted",
        "MarkSuperseded",
        "MarkExecutionFailed",
        "FinalizePublicFinding",
    ):
        if forbidden in transition_enum:
            raise RuntimeError(
                f"{instruction_path}: closed Parliament transition enum contains {forbidden!r}"
            )
    automatic_outcome = section(
        instructions,
        "pub enum ParliamentAutomaticExecutionOutcomeV1 {",
        "/// One closed, versioned transition accepted",
        instruction_path,
    )
    require_all(
        instruction_path,
        automatic_outcome,
        (
            "Enacted",
            "Superseded(ParliamentAutomaticSupersededV1)",
            "ExecutionFailed(ParliamentAutomaticExecutionFailedV1)",
        ),
    )
    require_all(
        instruction_path,
        transition_enum,
        (
            "RecordAttemptAbsence(ParliamentRecordAttemptAbsenceV1)",
            "EndorsePublicFinding(ParliamentEndorsePublicFindingV1)",
            "FailPublicFindingNoResult(ParliamentFailPublicFindingNoResultV1)",
        ),
    )
    require_all(
        instruction_path,
        instructions,
        (
            "PARLIAMENT_AUTOMATIC_EXECUTION_OUTCOME_DIGEST_V1",
            "impl ParliamentAutomaticExecutionOutcomeV1",
            "pub fn digest_v1(self) -> [u8; 32]",
        ),
    )
    failure_payload = section(
        instructions,
        "pub struct ParliamentFailBallotNoResultV1 {",
        "/// Canonical public final threshold release record",
        instruction_path,
    )
    require_all(
        instruction_path,
        failure_payload,
        ("pub ballot_attempt_id: BallotAttemptId",),
    )
    if "failure_kind" in failure_payload or "failure_root" in failure_payload:
        raise RuntimeError(
            f"{instruction_path}: caller can select reducer-derived ballot failure evidence"
        )
    objective_election_progress_payloads = (
        (
            "pub struct ParliamentConsumeSortitionPulseBatchV1 {",
            "/// Payload beginning invitation acceptance after a deterministic draw.",
            ("request_ids", "beacon_session_id", "pulse_height", "pulse_id"),
        ),
        (
            "pub struct ParliamentBeginInvitationAcceptanceV1 {",
            "/// Payload terminally recording an election whose invitation window closed",
            ("election_attempt_id",),
        ),
        (
            "pub struct ParliamentFailBodyElectionNoRosterV1 {",
            "/// A candidate's response to one canonical Parliament invitation.",
            ("election_attempt_id",),
        ),
        (
            "pub struct ParliamentSealBodyRosterV1 {",
            "/// Payload advancing one sealed body by exactly one deliberation phase.",
            ("election_attempt_id",),
        ),
    )
    for start, end, expected_fields in objective_election_progress_payloads:
        payload = section(instructions, start, end, instruction_path)
        actual_fields = public_field_names(payload)
        if actual_fields != expected_fields:
            raise RuntimeError(
                f"{instruction_path}: objective election-progress payload {start!r} "
                f"must expose exactly {expected_fields!r}, found {actual_fields!r}"
            )
    absence_payload = section(
        instructions,
        "pub struct ParliamentRecordAttemptAbsenceV1 {",
        "/// Payload endorsing one public nonbinding Parliament finding",
        instruction_path,
    )
    require_all(
        instruction_path,
        absence_payload,
        ("pub body_instance_id: BodyInstanceId", "pub assignment_id: AssignmentId"),
    )
    for caller_field in ("pub member:", "pub authority:"):
        if caller_field in absence_payload:
            raise RuntimeError(
                f"{instruction_path}: self-absence accepts caller field {caller_field!r}"
            )
    endorsement_payload = section(
        instructions,
        "pub struct ParliamentEndorsePublicFindingV1 {",
        "/// Payload triggering objective expiry of one public-finding endorsement window.",
        instruction_path,
    )
    require_all(
        instruction_path,
        endorsement_payload,
        ("pub body_instance_id: BodyInstanceId", "pub result_root: [u8; 32]"),
    )
    for caller_field in (
        "pub assignment_id:",
        "pub member:",
        "pub authority:",
        "pub endorsement_root:",
        "pub endorsements:",
        "pub quorum:",
    ):
        if caller_field in endorsement_payload:
            raise RuntimeError(
                f"{instruction_path}: public-finding endorsement accepts caller field {caller_field!r}"
            )
    public_failure_payload = section(
        instructions,
        "pub struct ParliamentFailPublicFindingNoResultV1 {",
        "/// Payload registering a fresh private timed-OVN ballot attempt.",
        instruction_path,
    )
    require_all(
        instruction_path,
        public_failure_payload,
        ("pub body_instance_id: BodyInstanceId",),
    )
    for caller_field in (
        "result_root",
        "failure_kind",
        "failure_height",
        "deadline_height",
    ):
        if caller_field in public_failure_payload:
            raise RuntimeError(
                f"{instruction_path}: public-finding expiry accepts caller field {caller_field!r}"
            )
    for start, end, forbidden in (
        (
            "pub struct ParliamentCloseBallotRegistrationV1 {",
            "/// Payload recording one registered seated member's authenticated dropout.",
            ("registration_records", "roster_root", "registered_voters"),
        ),
        (
            "pub struct ParliamentRecordBallotDropoutV1 {",
            "/// Payload freezing the exact nonempty survivor subset derived by Core.",
            ("participant_hash", "member_id"),
        ),
        (
            "pub struct ParliamentFreezeBallotSurvivorsV1 {",
            "/// Payload appending the exact next timed-OVN ciphertext and one-hot-proof chunk.",
            ("survivor_participant_hashes", "dropout_root", "survivor_corpus_root"),
        ),
    ):
        payload = section(instructions, start, end, instruction_path)
        for field in forbidden:
            if field in payload:
                raise RuntimeError(
                    f"{instruction_path}: caller-selected {field!r} re-entered {start}"
                )

    world_path = "crates/iroha_core/src/smartcontracts/isi/world.rs"
    world = read(world_path)
    require_all(
        world_path,
        world,
        (
            ".checked_add(configured_delay)",
            "parliament_certificate_enactment_height_v1(",
            "observed_head != certificate.expected_head",
            "apply_parliament_proposal_effect_v1",
            "parliament_sortition_seed_v1",
            "parliament_finalized_pulse_seed_v1",
            "parliament_verified_pulse_available_v1",
            "entry.request.target_seats != configured_target",
            "let first = payload.requests.first()",
            "for entry in &payload.requests",
            ".register_sortition_request_batch(",
            "request.beacon_session_id",
            "request.pulse_height",
            ".global_beacon_pulses",
            "ballot.release_beacon_session_id()",
            "release_pulse_available",
            "validate_ballot_registration_member",
            "parliament_ballot_participant_hash_v1",
            "lifecycle.registration_records().len()",
            ".close_registration(&tle_key_session)",
            "validate_ballot_dropout_member",
            ".record_dropout(participant_hash, &tle_key_session)",
            ".freeze_survivors(&tle_key_session)",
            ".seal_ballots(payload.ballot_records, &tle_key_session)",
            "PARLIAMENT_TIMED_OVN_BALLOT_CHUNK_MAX_RECORDS_V1",
            "DueParliamentCertificateExecutionV1",
            "execute_due_parliament_certificate_v1",
            "record_due_parliament_execution_failure_v1",
            "parliament_execution_failure_root_v1(",
            "ParliamentAutomaticExecutionOutcomeV1::Enacted",
            "ParliamentAutomaticExecutionOutcomeV1::Superseded",
            "ParliamentAutomaticSupersededV1 { observed_head }",
            "ParliamentAutomaticExecutionOutcomeV1::ExecutionFailed",
            "ParliamentAutomaticExecutionFailedV1 {",
            "ParliamentLifecycleTransitionV1::RecordAttemptAbsence(payload)",
            ".record_attempt_absence(",
            "payload.assignment_id,\n                            authority,\n                            current_height,",
            "ParliamentLifecycleTransitionV1::EndorsePublicFinding(payload)",
            ".endorse_public_finding(",
            "payload.result_root,\n                            authority,\n                            current_height,",
            "ParliamentLifecycleTransitionV1::FailPublicFindingNoResult(payload)",
            ".fail_public_finding_no_result(",
            "state_transaction.gov.parliament_public_finding_phase_blocks",
            "no_result_kind",
            "fn validated_active_parliament_tle_key_session_for_new_ballot_v1(",
            ".tle_key_session_eligible_for_new_ballots(",
            "key_session_id,\n                state_transaction.block_height(),",
            ".tle_key_session_rosters()",
            "frozen_ordered_roster != Some(ordered_roster)",
            '"active Parliament TLE key session is not bound to the current commit topology"',
            "let randomness_redraws_before_attempt = previous",
            "ParliamentAttemptStateV1::randomness_redraws_used_v1",
            "randomness_redraws_before_attempt\n                >= crate::governance::parliament::MAX_PARLIAMENT_RANDOMNESS_REDRAWS_V1",
            "ParliamentAttemptStateV1::try_new_with_randomness_redraws_before_attempt(",
        ),
    )
    manager_partition = section(
        world,
        "fn parliament_transition_requires_manager_v1(",
        "fn parliament_certificate_enactment_height_v1(",
        world_path,
    )
    require_all(
        world_path,
        manager_partition,
        (
            # SCCP route governance has no clerk (specs/sccp.md §4.14.5 item 3).
            "Some(ProposalKind::SccpRouteGovernance(_))",
            "ParliamentLifecycleTransitionKindV1::ConsumeSortitionPulseBatch",
            "ParliamentLifecycleTransitionKindV1::BeginInvitationAcceptance",
            "ParliamentLifecycleTransitionKindV1::FailBodyElectionNoRoster",
            "ParliamentLifecycleTransitionKindV1::SealBodyRoster",
            "ParliamentLifecycleTransitionKindV1::FreezeTimedOvnCorpus",
        ),
    )
    for manager_only in (
        "ParliamentLifecycleTransitionKindV1::EscalateRisk",
        "ParliamentLifecycleTransitionKindV1::CompleteQualification",
        "ParliamentLifecycleTransitionKindV1::RegisterSortitionRequest",
        "ParliamentLifecycleTransitionKindV1::AdvanceBodyPhase",
        "ParliamentLifecycleTransitionKindV1::RegisterBallotAttempt",
    ):
        if manager_only in manager_partition:
            raise RuntimeError(
                f"{world_path}: manager-only intent transition became permissionless: "
                f"{manager_only!r}"
            )
    create_attempt_execution = section(
        world,
        "impl Execute for gov::CreateParliamentGovernanceAttemptV1 {",
        "fn confirmation_candidate_snapshot_v1(",
        world_path,
    )
    require_all(
        world_path,
        create_attempt_execution,
        ("require_parliament_manager(authority, state_transaction)?;",),
    )
    require_all(
        world_path,
        world,
        (
            "fn canonical_parliament_eligible_candidates_with_limits_v1(",
            "state_transaction.world.citizens.len() > max_citizens",
            "let mut snapshot_bytes = norito::core::seq_len_prefix_len(0)",
            "norito::core::encoded_payload_len(account_id)",
            "snapshot_bytes > max_snapshot_bytes",
            "fn ensure_parliament_citizen_registry_capacity_with_limit_v1(",
            "!owner_is_already_citizen && current_citizens >= max_citizens",
            "MAX_PARLIAMENT_CITIZENS_V1",
            "fn parliament_candidate_snapshot_derivation_has_preallocation_resource_bounds()",
            "exact_snapshot_bytes - 1",
            "fn parliament_progress_authority_partition_is_exact()",
            "fn parliament_hidden_sortition_capacity_is_objective_for_zero_and_one_candidate()",
            "fn parliament_sortition_pulse_consumption_is_permissionless_and_exactly_bound()",
            "fn parliament_invitation_start_is_permissionless_and_election_bound()",
            "fn parliament_no_roster_failure_is_permissionless_and_reducer_derived()",
            "fn parliament_roster_sealing_is_permissionless_and_transcript_derived()",
            "fn parliament_proof_heavy_ballot_corpus_is_permissionless_but_shape_checked()",
            "fn parliament_non_manager_can_append_the_exact_next_timed_ovn_chunks()",
        ),
    )
    for branch_start, branch_end, bindings in (
        (
            # Sortition takes the recorded post-quantum opening of the height, or the same
            # finalized threshold pulse as before. Both bind the pulse identifier.
            "fn parliament_sortition_seed_v1(",
            "fn parliament_finalized_pulse_seed_v1(",
            (
                "crate::beacon::verified_pq_governance_pulse_v1(",
                "&state_transaction.network_id",
                "ensure_parliament_logical_beacon_v1(session_id, state_transaction)?",
                "expected != *pulse_id.as_bytes()",
                "parliament_finalized_pulse_seed_v1(session_id, height, pulse_id, state_transaction)",
            ),
        ),
        (
            "gov::ParliamentLifecycleTransitionV1::ConsumeSortitionPulseBatch(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::BeginInvitationAcceptance(payload) => {",
            (
                "parliament_sortition_seed_v1(",
                "payload.request_ids",
                "payload.beacon_session_id",
                "payload.pulse_height",
                "payload.pulse_id",
                "pulse_output",
                "&state_transaction.network_id",
                "&state_transaction.gov",
            ),
        ),
        (
            "gov::ParliamentLifecycleTransitionV1::BeginInvitationAcceptance(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::FailBodyElectionNoRoster(payload) => {",
            (
                "payload.election_attempt_id",
                "current_height",
                "state_transaction.gov.parliament_invitation_phase_blocks",
            ),
        ),
        (
            "gov::ParliamentLifecycleTransitionV1::FailBodyElectionNoRoster(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::SealBodyRoster(payload) => {",
            ("payload.election_attempt_id", "current_height"),
        ),
        (
            "gov::ParliamentLifecycleTransitionV1::SealBodyRoster(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::AdvanceBodyPhase(payload) =>",
            ("payload.election_attempt_id", "current_height"),
        ),
    ):
        branch = section(world, branch_start, branch_end, world_path)
        require_all(world_path, branch, bindings)
    require_sortition_registration_guards(world)
    require_sortition_slot_rule(
        reducer, read("crates/iroha_core/src/governance/parliament/planner.rs"), world,
        read("crates/iroha_core/src/smartcontracts/isi/world_authority_host.rs"),
    )
    for forbidden in (
        "ParliamentLifecycleTransitionV1::ConstructCertificate",
        "ParliamentLifecycleTransitionV1::MarkEnacted",
        "ParliamentLifecycleTransitionV1::MarkSuperseded",
        "ParliamentLifecycleTransitionV1::MarkExecutionFailed",
        "ParliamentLifecycleTransitionV1::FinalizePublicFinding",
    ):
        if forbidden in world:
            raise RuntimeError(
                f"{world_path}: consensus-owned action remains a public transition: {forbidden!r}"
            )
    finalize_branch = section(
        world,
        "gov::ParliamentLifecycleTransitionV1::FinalizeOpenedBallot(payload) => {",
        "gov::ParliamentLifecycleTransitionV1::BeginBallotOpeningBatch(payload) => {",
        world_path,
    )
    require_all(
        world_path,
        finalize_branch,
        (
            "canonical_parliament_eligible_candidates_v1(",
            "confirmation_candidate_snapshot_v1(",
            "eligible_confirmation_candidates",
            ".finalize_opened_ballot(",
            "canonical_confirmation_sortition_request_v1(",
            ".register_sortition_request(",
            ".construct_certificate(",
        ),
    )
    require_all(
        world_path,
        world,
        (
            "fn narrow_confirmation_request_freezes_exact_current_snapshot_and_schedule()",
            "request.id, request.canonical_id()",
        ),
    )
    for branch_start, branch_end, precheck, phase_guard, expensive_call in (
        (
            "gov::ParliamentLifecycleTransitionV1::CloseBallotRegistration(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::RecordBallotDropout(payload) => {",
            ".precheck_close_ballot_registration(",
            "TimedOvnLifecycleStateV1::Registered(_)",
            ".close_registration(&tle_key_session)",
        ),
        (
            "gov::ParliamentLifecycleTransitionV1::FreezeBallotSurvivors(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::FreezeTimedOvnCorpus(payload) => {",
            ".precheck_freeze_ballot_survivors(",
            "TimedOvnLifecycleStateV1::RegistrationClosed(_)",
            ".freeze_survivors(&tle_key_session)",
        ),
        (
            "gov::ParliamentLifecycleTransitionV1::FreezeTimedOvnCorpus(payload) => {",
            "gov::ParliamentLifecycleTransitionV1::FinalizeOpenedBallot(payload) => {",
            ".precheck_freeze_timed_ovn_corpus(",
            "TimedOvnLifecycleStateV1::SurvivorsFrozen(_)",
            ".seal_ballots(payload.ballot_records, &tle_key_session)",
        ),
    ):
        branch = section(world, branch_start, branch_end, world_path)
        require_all(world_path, branch, (precheck, phase_guard, expensive_call))
        if branch.find(precheck) > branch.find(expensive_call):
            raise RuntimeError(
                f"{world_path}: {precheck!r} must precede proof-heavy {expensive_call!r}"
            )
        if branch.find(phase_guard) > branch.find(expensive_call):
            raise RuntimeError(
                f"{world_path}: {phase_guard!r} must precede proof-heavy {expensive_call!r}"
            )

    corpus_branch = section(
        world,
        "gov::ParliamentLifecycleTransitionV1::FreezeTimedOvnCorpus(payload) => {",
        "gov::ParliamentLifecycleTransitionV1::FinalizeOpenedBallot(payload) => {",
        world_path,
    )
    require_all(
        world_path,
        corpus_branch,
        (
            "TimedOvnLifecycleStateV1::CorpusOpen(_)",
            "if let TimedOvnLifecycleStateV1::Sealed(sealed) = &lifecycle",
            ".freeze_timed_ovn_corpus(",
        ),
    )
    api_path = "crates/iroha_torii_shared/src/parliament_api.rs"
    api = read(api_path)
    require_all(api_path, api, ("impl ParliamentTransitionDraftRequestV1 {",))
    for forbidden in (
        "Transition::ConstructCertificate",
        "Transition::MarkEnacted",
        "Transition::MarkSuperseded",
        "Transition::MarkExecutionFailed",
        "Transition::FinalizePublicFinding",
    ):
        if forbidden in api:
            raise RuntimeError(
                f"{api_path}: public draft code references retired transition {forbidden!r}"
            )
    require_all(
        api_path,
        api,
        (
            "pub execution_failure_root: Option<[u8; 32]>",
        ),
    )
    if "PARLIAMENT_ATTEMPT_READ_MAX_STATE_BYTES_V1" in api:
        raise RuntimeError(
            f"{api_path}: retired compatibility alias for the authoritative state bound remains"
        )

    torii_gov_path = "crates/iroha_torii/src/gov.rs"
    torii_gov = read(torii_gov_path)
    require_parliament_attempt_read_bound(torii_gov)

    state_path = "crates/iroha_core/src/state.rs"
    state = read(state_path)
    require_all(
        state_path,
        state,
        (
            "due_parliament_certificates",
            "let mut enactment = sb.try_transaction()?;",
            "execute_due_parliament_certificate_v1(",
            "DueParliamentCertificateExecutionV1::EffectFailed",
            "drop(enactment);",
            "let mut failure = sb.try_transaction()?;",
            "record_due_parliament_execution_failure_v1(",
            "failure.apply();",
            "crate::telemetry::parliament_lifecycle_metric_projection(event)",
            "validate_parliament_randomness_redraw_lineage_v1(",
            "canonical_governance_attempt_ids_v1(",
            "for (expected_sequence, persisted_id) in",
            "if persisted_id == id",
            "history.push(&attempt)",
            "let Some(persisted) = self.parliament_attempts.get(&persisted_id) else",
            "if expected_sequence > attempt.attempt().sequence",
            "history.push(persisted)",
            "pub(crate) global_beacon_pulse_slots: Storage<(BeaconSessionId, u64), [u8; 32]>",
        ),
    )
    require_parliament_event_capture(state)
    require_parliament_commit_publication(state)
    parliament_startup = section(
        state,
        "    fn new_inner(",
        "    pub(crate) fn install_active_lane_markers_for_tests(",
        state_path,
    )
    require_all(
        state_path,
        parliament_startup,
        (
            "s.rebuild_derived_state_indexes()",
            "let (status_counts, stage_counts) = s",
            ".parliament_attempt_counts",
            ".telemetry_counts();",
            "telemetry_seed.set_parliament_attempt_counts(status_counts, stage_counts);",
        ),
    )
    startup_gauge_order = tuple(
        parliament_startup.find(token)
        for token in (
            "s.rebuild_derived_state_indexes()",
            "let (status_counts, stage_counts) = s",
            ".parliament_attempt_counts",
            ".telemetry_counts();",
            "telemetry_seed.set_parliament_attempt_counts(status_counts, stage_counts);",
        )
    )
    if tuple(sorted(startup_gauge_order)) != startup_gauge_order:
        raise RuntimeError(
            f"{state_path}: startup must rebuild Parliament derived indexes before "
            "publishing exact status/stage gauges"
        )
    for retired_full_scan in (
        "events.push(projection);",
        "seed_parliament_attempts(",
    ):
        if retired_full_scan in state:
            raise RuntimeError(
                f"{state_path}: retired Parliament telemetry full-scan/immediate-publication "
                f"path remains: {retired_full_scan!r}"
            )
    finalized_pulse_slot_rebuild = section(
        state,
        "pub(crate) fn rebuild_global_beacon_pulse_slots(&mut self) -> Result<(), String>",
        "fn rebuild_confidential_policy_transition_index",
        state_path,
    )
    require_all(
        state_path,
        finalized_pulse_slot_rebuild,
        (
            "BeaconSessionId::for_network_v1(&pulse.network_id)",
            "let slot =",
            "rebuilt.insert(slot, *stored_pulse_id)",
            '"global beacon pulses {} and {} claim the same logical-beacon-height slot"',
            "let current = {",
            "pulse_slot_index(pulses.iter())?",
            "let previous = {",
            "self.global_beacon_pulses.block_and_revert()",
            "self.global_beacon_pulse_slots = rebuild_derived_storage_with_previous(current, previous)",
        ),
    )
    pulse_rebuild_order = tuple(
        finalized_pulse_slot_rebuild.find(token)
        for token in (
            "let current = {",
            "let pulses = self.global_beacon_pulses.view();",
            "pulse_slot_index(pulses.iter())?",
            "let previous = {",
            "self.global_beacon_pulses.block_and_revert()",
            "self.global_beacon_pulse_slots = rebuild_derived_storage_with_previous(current, previous)",
        )
    )
    if tuple(sorted(pulse_rebuild_order)) != pulse_rebuild_order:
        raise RuntimeError(
            f"{state_path}: finalized pulse-slot rebuild must validate current and "
            "reverted views before installing the derived storage overlay"
        )

    events_path = "crates/iroha_data_model/src/events/data/governance.rs"
    events = read(events_path)
    require_all(
        events_path,
        events,
        (
            "pub struct GovernanceParliamentLifecycleTransitionApplied",
            "pub no_result_kind: Option<ParliamentNoResultKindV1>",
            "pub automatic_outcome: Option<ParliamentAutomaticExecutionOutcomeV1>",
        ),
    )

    telemetry_path = "crates/iroha_core/src/telemetry.rs"
    telemetry = read(telemetry_path)
    require_all(
        telemetry_path,
        telemetry,
        (
            "fn parliament_transition_label(",
            "fn parliament_no_result_label(",
            "fn parliament_no_result_matches_transition(",
            "pub(crate) fn parliament_lifecycle_metric_projection(",
            "Some((payload.transition_kind, payload.no_result_kind))",
            "record_committed_parliament_transition(",
            "Transition::FailPublicFindingNoResult",
            "Transition::FailBallotNoResult",
            "Transition::FailBodyElectionNoRoster",
            'Kind::SortitionRetriesExhausted => "sortition_retries_exhausted"',
            "NoResult::SortitionRetriesExhausted => transition == Transition::FailBodyElectionNoRoster",
            '"confirmation_jury_capacity_unavailable"',
            "NoResult::ConfirmationJuryCapacityUnavailable",
            "transition == Transition::FinalizeOpenedBallot",
            "pub(crate) fn seed_parliament_attempts(",
            "governance_parliament_attempts_by_status",
            "governance_parliament_attempts_by_stage",
        ),
    )

    metrics_path = "crates/iroha_telemetry/src/metrics.rs"
    metrics = read(metrics_path)
    require_all(
        metrics_path,
        metrics,
        (
            "pub governance_parliament_transitions_total: int_counter_vec(&[\"transition\"])",
            "pub governance_parliament_no_result_total: int_counter_vec(&[\"class\"])",
            "pub governance_parliament_attempts_by_status: gauge_vec(&[\"status\"])",
            "pub governance_parliament_attempts_by_stage: gauge_vec(&[\"stage\"])",
            '"fail_public_finding_no_result"',
            '"public_finding_quorum_unreachable"',
            '"public_finding_deadline_expired"',
            '"ballot_opening_deadline_expired"',
            '"sortition_retries_exhausted"',
            '"confirmation_jury_capacity_unavailable"',
            "fn confirmation_capacity_no_result_metric_is_pre_registered()",
        ),
    )
    commitment_precheck = section(
        reducer,
        "pub(crate) fn precheck_freeze_timed_ovn_corpus(",
        "fn precheck_ballot_checkpoint(",
        reducer_path,
    )
    require_all(
        reducer_path,
        commitment_precheck,
        (
            "timed_commitment_height_is_in_window(ballot, current_height)",
            "ballot.survivors_frozen_at_height == Some(ballot.survivor_freeze_height)",
        ),
    )
    ballot_failure_classifier = section(
        reducer,
        "fn classify_ballot_failure(",
        "fn ballot_failure_matches_state(",
        reducer_path,
    )
    require_all(
        reducer_path,
        ballot_failure_classifier,
        (
            "BallotAttemptStatusV1::TimedCommitment",
            "current_height > ballot.commitment_close_height",
            "ParliamentBallotFailureKindV1::CommitmentDeadlineExpired",
        ),
    )

    defaults_path = "crates/iroha_config/src/parameters/defaults.rs"
    defaults = read(defaults_path)
    require_all(
        defaults_path,
        defaults,
        (
            "pub const PARLIAMENT_SORTITION_PULSE_DELAY_BLOCKS: u64 = 4",
            "pub const PARLIAMENT_PUBLIC_FINDING_PHASE_BLOCKS: u64 = 3_600",
            "pub const SURVIVOR_FREEZE_PHASE_BLOCKS: u64 = 1_000",
            "pub const OPENING_PHASE_BLOCKS: u64 = 600",
        ),
    )
    actual_config_path = "crates/iroha_config/src/parameters/actual.rs"
    actual_config = read(actual_config_path)
    require_all(
        actual_config_path,
        actual_config,
        (
            "pub parliament_sortition_pulse_delay_blocks: u64",
            '"governance.parliament_sortition_pulse_delay_blocks"',
            "pub parliament_public_finding_phase_blocks: u64",
            '"governance.parliament_public_finding_phase_blocks"',
            "pub opening_phase_blocks: u64",
            ".checked_add(self.opening_phase_blocks)",
            '("opening_phase_blocks", self.opening_phase_blocks)',
            '"governance.parliament_timed_ovn.opening_phase_blocks"',
            "parliament_timed_ovn_required_chunk_blocks_v1(",
            "self.registration_phase_blocks >= required_registration_blocks",
            "self.survivor_freeze_phase_blocks >= required_single_record_blocks",
            "self.commitment_phase_blocks >= required_chunk_blocks",
        ),
    )
    user_config_path = "crates/iroha_config/src/parameters/user.rs"
    user_config = read(user_config_path)
    require_all(
        user_config_path,
        user_config,
        (
            "pub parliament_sortition_pulse_delay_blocks: u64",
            "PARLIAMENT_SORTITION_PULSE_DELAY_BLOCKS",
            "parliament_sortition_pulse_delay_blocks: self",
            '"parliament_sortition_pulse_delay_blocks must be non-zero"',
            "pub parliament_public_finding_phase_blocks: u64",
            "PARLIAMENT_PUBLIC_FINDING_PHASE_BLOCKS",
            "parliament_public_finding_phase_blocks: self",
            '"parliament_public_finding_phase_blocks must be non-zero"',
            "pub opening_phase_blocks: u64",
            "OPENING_PHASE_BLOCKS",
            "opening_phase_blocks: self.opening_phase_blocks",
        ),
    )

    timed_path = "crates/iroha_crypto/src/timed_ovn.rs"
    timed = read(timed_path)
    require_all(
        timed_path,
        timed,
        (
            "no plaintext, manual-opening, or\n//! post-freeze recovery API",
            "validate_timed_ovn_official_release_audit_manifest_bytes_v1",
        ),
    )

    threshold_path = "crates/iroha_crypto/src/threshold_bls.rs"
    threshold = read(threshold_path)
    require_all(
        threshold_path,
        threshold,
        (
            "V1 fixes `n = 3f + 1`, signing threshold `f + 1`",
            "It implements no proactive/mobile-adversary refresh",
            "representation proof on every\n//! partial is mandatory",
            "scalar_bytes: Zeroizing<[[u8; 32]; 3]>",
        ),
    )

    evidence_path = "crates/iroha_core_timed_ovn/src/evidence.rs"
    evidence = read(evidence_path)
    require_all(
        evidence_path,
        evidence,
        (
            "Replayable, public-only evidence",
            "no secret fields, private-share codec, individual opening",
            "aggregate-only tally operation",
            "fn verify_final_release_pregate(",
            "CorpusOpen(TimedOvnCorpusOpenStateV1)",
            "fn is_bounded_ballot_prefix_extension(",
            "pub fn validate_committed_cache(",
        ),
    )
    corpus_open_impl = section(
        evidence,
        "impl TimedOvnCorpusOpenStateV1 {",
        "/// Public-only persisted evidence for a complete sealed timed-OVN ballot corpus.",
        evidence_path,
    )
    require_all(
        evidence_path,
        corpus_open_impl,
        (
            "fn validate_committed_cache(",
            "self.frozen.verification_common(tle_key_session)",
            "self.accumulator.validate_shape()",
        ),
    )
    if "self.frozen.validate_committed_cache" in corpus_open_impl:
        raise RuntimeError(
            f"{evidence_path}: a corpus append must not rederive the predecessor's frozen cache"
        )
    lifecycle_finalize = section(
        evidence,
        "/// Verify the unique threshold release and persist the aggregate-only tally.",
        "/// Replay and validate all public evidence required by the current phase.",
        evidence_path,
    )
    require_all(
        evidence_path,
        lifecycle_finalize,
        ("sealed.finalize_release_committed_cache(",),
    )
    cached_finalize = section(
        evidence,
        "fn finalize_release_committed_cache(",
        "/// Public tally derived only after a valid threshold release opens the aggregate.",
        evidence_path,
    )
    require_all(
        evidence_path,
        cached_finalize,
        ("self.verify_final_release_pregate(", "self.validate_committed_cache("),
    )
    if cached_finalize.find("verify_final_release_pregate") > cached_finalize.find(
        "validate_committed_cache"
    ):
        raise RuntimeError(
            f"{evidence_path}: fixed-size final-release verification must precede committed-cache validation"
        )

    restore_path = "crates/iroha_core/src/state/deserialize_world.rs"
    restore = read(restore_path)
    require_all(
        restore_path,
        restore,
        (
            "TimedOvnLifecycleStateV1::CorpusOpen(_)",
            ".validated_parliament_reducer_binding(key_session)",
            "timed_ovn_reducer_binding_matches(ballot_attempt_id, &lifecycle_binding)",
            "FailureKind::ConfirmationJuryCapacityUnavailable",
            "FailureKind::RandomnessRedrawBudgetExhausted",
            "phase == PersistedTimedOvnPhaseV1::Released",
            "post-opening NoResult must retain its released timed-OVN evidence",
            "let tle_key_session_rosters = world.tle_key_session_rosters.view();",
            "validate_tle_key_session_roster_binding_v1(public_state, ordered_roster)",
            '"TLE key session {key_session_id} is missing its frozen ordered roster"',
            '"frozen ordered roster references missing TLE key session {key_session_id}"',
            "proposal_attempts.sort_unstable_by_key(|attempt| attempt.attempt().sequence)",
            "validate_parliament_randomness_redraw_lineage_v1(",
            '"governance Parliament randomness-redraw lineage is invalid: {error}"',
            ".collect::<BTreeSet<_>>()",
        ),
    )
    # Restore never lets Parliament state contradict a stored consensus pulse: the
    # pulse persistence validator reads no governance table at all.
    pulse_restore_owner = "fn validate_global_beacon_persistence("
    pulse_restore = mask_rust(rust_item(restore, pulse_restore_owner, restore_path))
    require_parliament_identifiers(restore_path, pulse_restore_owner, pulse_restore, ())
    require_ordered_once(restore_path, pulse_restore_owner, re.sub(r"\s+", "", pulse_restore), (
        "letlogical_session=iroha_data_model::governance::types::BeaconSessionId::"
        "for_network_v1(&pulse.network_id);"
        "ifpulse_slots.get(&(logical_session,pulse.height))!=Some(pulse_id){",
    ))
    require_substitution_path_absent(restore_path, restore)
    if "terminally classified as unavailable" in restore:
        raise RuntimeError(
            f"{restore_path}: the retired pulse-versus-unavailable-slot restore conflict returned"
        )
    restore_size_validation = section(
        restore,
        "fn validate_parliament_attempt_encoded_size_bounds_v1(",
        "#[cfg(test)]\nmod timed_ovn_persistence_phase_tests",
        restore_path,
    )
    require_all(
        restore_path,
        restore_size_validation,
        (".validate_encoded_size_v1()", 'field: "parliament_attempts".into()'),
    )
    restore_attempt_prefix = section(
        restore,
        "world\n        .rebuild_global_beacon_pulse_slots()",
        "fn build_state(",
        restore_path,
    )
    require_all(
        restore_path,
        restore_attempt_prefix,
        ("validate_parliament_attempt_encoded_size_bounds_v1(&world)?;",),
    )
    grouped_restore_validation = section(
        restore,
        "let parliament_attempts_view = world.parliament_attempts.view();",
        "validate_tle_ovn_persistence(&world)?;",
        restore_path,
    )
    require_all(
        restore_path,
        grouped_restore_validation,
        (
            "let mut parliament_attempts_by_proposal = BTreeMap::<",
            "for (attempt_id, attempt) in parliament_attempts_view.iter()",
            "parliament_attempts_by_proposal",
            ".entry(attempt.proposal_content_id())",
            ".or_default()",
            ".push(attempt)",
        ),
    )
    grouped_restore_lineage = section(
        restore,
        "for (proposal_id, proposal) in governance_proposals_view.iter()",
        "crate::validation_fee::validate_persisted_policy_registry_governance_v1",
        restore_path,
    )
    require_all(
        restore_path,
        grouped_restore_lineage,
        (
            "let mut proposal_attempts = parliament_attempts_by_proposal",
            ".get(&proposal_content_id)",
            ".cloned()",
            ".unwrap_or_default()",
            "proposal_attempts.sort_unstable_by_key(|attempt| attempt.attempt().sequence)",
            "validate_parliament_randomness_redraw_lineage_v1(",
        ),
    )
    restored_reservations = section(
        restore,
        "    let mut active_resource_reservations = Vec::new();",
        "    let concurrent_casting_contexts = timed_ovn_evidence",
        restore_path,
    )
    require_all(
        restore_path,
        restored_reservations,
        (
            "for (governance_attempt_id, governance_attempt) in parliament_attempts.iter()",
            "for left_index in 0..active_resource_reservations.len()",
            "for right_index in left_index + 1..active_resource_reservations.len()",
            "parliament_timed_ovn_resource_windows_overlap_v1(left_windows, right_windows)",
            '"active timed-OVN resource reservations overlap',
        ),
    )
    restored_capacity = section(
        restore,
        "    let concurrent_casting_contexts = timed_ovn_evidence",
        "    for (governance_attempt_id, governance_attempt) in parliament_attempts.iter()",
        restore_path,
    )
    require_all(
        restore_path,
        restored_capacity,
        (
            "MAX_PARLIAMENT_CONCURRENT_CASTING_CONTEXTS_V1",
            "if concurrent_casting_contexts > maximum_casting_contexts",
            '"concurrent cast-capable timed-OVN contexts exceed the protocol maximum"',
        ),
    )

    state_path = "crates/iroha_core/src/state.rs"
    state = read(state_path)
    tle_roster_binding = section(
        state,
        "pub(crate) fn validate_tle_key_session_roster_binding_v1(",
        "/// Closed failures for the committed Parliament TLE key-session lifecycle.",
        state_path,
    )
    require_all(
        state_path,
        tle_roster_binding,
        (
            "let unique_peers = ordered_roster.iter().collect::<BTreeSet<_>>()",
            "ordered_roster.is_empty()",
            "unique_peers.len() != ordered_roster.len()",
            "usize::from(public_state.committee_size) != ordered_roster.len()",
            "global_threshold_beacon_roster_hash_v1(ordered_roster)",
            "fn validate_tle_key_session_lifecycle_head_v1(",
            "ordered_lifecycles.split_last()",
            "!lifecycle.selection_is_closed()",
            "active_key_session_id == latest.key_session_id",
            'Err("the open latest lifecycle head lacks its exact active TLE pointer")',
            'Err("a closed latest lifecycle head still has an active TLE pointer")',
        ),
    )
    restored_tle_head = section(
        restore,
        "    let mut lifecycle_rows = tle_key_session_lifecycles.iter().collect::<Vec<_>>();",
        "    for (ballot_attempt_id, lifecycle) in timed_ovn_evidence.iter()",
        restore_path,
    )
    require_all(
        restore_path,
        restored_tle_head,
        (
            "lifecycle_rows.sort_by",
            "active_tle_sessions.iter()",
            "*key != TLE_KEY_SESSION_SINGLETON_KEY",
            "active_key_session_id.replace(*key_session_id)",
            "validate_tle_key_session_lifecycle_head_v1(&ordered_lifecycles, active_key_session_id)",
        ),
    )
    checked_reservation_insert = section(
        state,
        "fn insert_parliament_timed_ovn_resource_reservation_v1(",
        "fn parliament_timed_ovn_reservation_reducer_error_v1(",
        state_path,
    )
    require_all(
        state_path,
        checked_reservation_insert,
        (
            "reservations.contains_key(&ballot_attempt_id)",
            "parliament_timed_ovn_resource_windows_overlap_v1(",
            "parliament_timed_ovn_casting_capacity_allows_new_v1(",
            "reservations.insert(ballot_attempt_id, reservation)",
        ),
    )
    insert_guards = (
        checked_reservation_insert.find("reservations.contains_key(&ballot_attempt_id)"),
        checked_reservation_insert.find("parliament_timed_ovn_resource_windows_overlap_v1("),
        checked_reservation_insert.find("parliament_timed_ovn_casting_capacity_allows_new_v1("),
        checked_reservation_insert.find("reservations.insert(ballot_attempt_id, reservation)"),
    )
    if tuple(sorted(insert_guards)) != insert_guards:
        raise RuntimeError(
            f"{state_path}: reservation duplicate/overlap/capacity guards must precede insertion"
        )
    attempt_admission = section(
        state,
        "    pub(crate) fn put_parliament_attempt(",
        "    /// Validate and persist one immutable public-only adaptive TLE key session.",
        state_path,
    )
    require_all(
        state_path,
        attempt_admission,
        (
            "attempt.validate()?",
            "canonical_governance_attempt_ids_v1(",
            "for (expected_sequence, persisted_id) in",
            "if persisted_id == id",
            "history.push(&attempt)",
            "let Some(persisted) = self.parliament_attempts.get(&persisted_id) else",
            "if expected_sequence > attempt.attempt().sequence",
            "history.push(persisted)",
            "let mut next_reservations = BTreeMap::new()",
            "insert_parliament_timed_ovn_resource_reservation_v1(",
            "for ballot_attempt_id in stale_reservations",
            "let stale_casting_candidates = self",
            ".parliament_timed_ovn_casting_candidates",
            "let active_casting_candidates = attempt",
            "parliament_timed_ovn_casting_candidate_v1(id, &attempt, *ballot_attempt_id)",
            "for ballot_attempt_id in stale_casting_candidates",
            "for (ballot_attempt_id, candidate) in active_casting_candidates",
            "let previous_enactment_height =",
            "ParliamentAttemptStateV1::certified_enactment_height_v1",
            "let next_enactment_height = attempt.certified_enactment_height_v1()",
            "self.parliament_certified_enactments",
            "let previous_required_slots =",
            "let next_required_slots = attempt.required_beacon_pulse_slots_v1()",
            "previous_required_slots.difference(&next_required_slots)",
            "self.parliament_required_beacon_pulse_slots",
            "self.global_beacon_pulse_slots.get(slot).is_some()",
            "return Err(ParliamentReducerErrorV1::BeaconPulseAlreadyAvailable)",
            "let previous_tle_retention_contributions =",
            ".map(ParliamentAttemptStateV1::tle_key_session_retention_contributions_v1)",
            "let next_tle_retention_contributions =",
            "attempt.tle_key_session_retention_contributions_v1()",
            "self.remove_parliament_tle_retention_contribution(",
            "self.parliament_attempts.insert(id, attempt)",
            "self.insert_parliament_tle_retention_contribution(",
        ),
    )
    if attempt_admission.find("insert_parliament_timed_ovn_resource_reservation_v1(") > attempt_admission.find(
        "for ballot_attempt_id in stale_reservations"
    ):
        raise RuntimeError(
            f"{state_path}: attempt admission mutates the live reservation index before validation"
        )
    if attempt_admission.find("self.global_beacon_pulse_slots.get(slot).is_some()") > attempt_admission.find(
        "for ballot_attempt_id in stale_reservations"
    ):
        raise RuntimeError(
            f"{state_path}: finalized-pulse contradiction must reject before live index mutation"
        )
    if attempt_admission.find("self.remove_parliament_tle_retention_contribution(") > attempt_admission.find(
        "self.parliament_attempts.insert(id, attempt)"
    ):
        raise RuntimeError(
            f"{state_path}: stale TLE retention contributors must be removed before attempt replacement"
        )
    if attempt_admission.find("self.insert_parliament_tle_retention_contribution(") < attempt_admission.find(
        "self.parliament_attempts.insert(id, attempt)"
    ):
        raise RuntimeError(
            f"{state_path}: replacement TLE retention contributors must follow authoritative attempt replacement"
        )
    # The one remaining committed-pulse contradiction check is governance-internal
    # and ballot-only: a timed-OVN ballot may not be classified ReleasePulseUnavailable
    # at a release slot that holds a finalized pulse. No sortition slot takes part.
    # TODO: delete with the timed-OVN ballot path
    # (specs/parliament_private_ballot_design.md 12.2 step 4).
    release_guard = (
        "ifattempt.unavailable_release_pulse_slots_v1().iter()"
        ".any(|slot|self.global_beacon_pulse_slots.get(slot).is_some())"
        "{returnErr(ParliamentReducerErrorV1::BeaconPulseAlreadyAvailable);}"
    )
    state_production = re.sub(r"\s+", "", production_rust(state))
    if (compact_rust(mask_rust(attempt_admission)).count(release_guard) != 1
            or state_production.count("BeaconPulseAlreadyAvailable") != 1
            or state_production.count("unavailable_release_pulse_slots_v1(") != 1):
        raise RuntimeError(
            f"{state_path}: the committed-pulse contradiction check must stay the one "
            "ballot-only release-slot guard of attempt admission"
        )
    require_substitution_path_absent(state_path, state)
    # No Parliament-derived state vetoes, invalidates or contradicts a consensus pulse.
    pulse_append_owner = "    pub(crate) fn verify_and_advance_global_beacon_pulse("
    pulse_append = mask_rust(rust_item(state, pulse_append_owner, state_path))
    require_parliament_identifiers(state_path, pulse_append_owner, pulse_append, ())
    pulse_append = re.sub(r"\s+", "", pulse_append)
    require_ordered_once(state_path, pulse_append_owner, pulse_append, (
        "letlogical_beacon_session_id=BeaconSessionId::for_network_v1(&pulse.network_id);"
        "letpulse_slot=(logical_beacon_session_id,pulse.height);"
        "ifself.global_beacon_pulse_slots.len()!=self.global_beacon_pulses.len(){"
        "returnErr(GlobalThresholdBeaconError::InvalidPulseHistory);}"
        "ifself.global_beacon_pulse_slots.get(&pulse_slot).is_some(){"
        "returnErr(GlobalThresholdBeaconError::ReusedPulse);}",
        "self.global_beacon_pulses.insert(link.pulse_id,pulse);"
        "self.global_beacon_pulse_slots.insert(pulse_slot,link.pulse_id);",
    ))
    if "PersistenceConflict" in pulse_append:
        raise RuntimeError(
            f"{state_path}: a stored consensus pulse must never conflict with governance state"
        )
    attempt_removal = section(
        state,
        "    pub fn remove_parliament_attempt_for_testing(",
        "    /// Test helper: index a manually seeded confidential-policy transition.",
        state_path,
    )
    require_all(
        state_path,
        attempt_removal,
        (
            "removed.certified_enactment_height_v1()",
            ".parliament_certified_enactments",
            "ParliamentAttemptStateV1::required_beacon_pulse_slots_v1",
            ".parliament_required_beacon_pulse_slots",
            ".parliament_timed_ovn_casting_candidates",
            "candidate.governance_attempt_id == *id",
            "removed.tle_key_session_retention_contributions_v1()",
            "self.remove_parliament_tle_retention_contribution(",
            "attempts.remove(id)",
            "let member_reference_updates =\n            parliament_member_reference_count_updates_v1(",
            "self.parliament_attempts\n            .remove(*id)",
            "self.apply_parliament_member_reference_count_updates(member_reference_updates)",
        ),
    )
    reference_preflight = attempt_removal.find(
        "let member_reference_updates =\n            parliament_member_reference_count_updates_v1("
    )
    authoritative_removal = attempt_removal.find(
        "self.parliament_attempts\n            .remove(*id)"
    )
    reference_apply = attempt_removal.find(
        "self.apply_parliament_member_reference_count_updates(member_reference_updates)"
    )
    if not reference_preflight < authoritative_removal < reference_apply:
        raise RuntimeError(
            f"{state_path}: Parliament member-reference updates must preflight before "
            "authoritative attempt removal and apply afterward"
        )
    state_tests_path = "crates/iroha_core/src/state/tests.rs"
    state_tests = read(state_tests_path)
    certified_enactment_regressions = section(
        state_tests,
        "fn parliament_certified_enactment_index_tracks_rebuild_transition_and_removal()",
        "fn parliament_required_beacon_slot_index_tracks_lifecycle_and_removal()",
        state_tests_path,
    )
    require_all(
        state_tests_path,
        certified_enactment_regressions,
        (
            "certified_parliament_attempt_for_testing(",
            ".parliament_certified_enactments",
            'expect("idempotent replacement retains one index member")',
            'expect("terminal replacement removes the due index member")',
            ".remove_parliament_attempt_for_testing(&governance_attempt_id)",
        ),
    )
    pulse_slot_regressions = section(
        state_tests,
        "fn parliament_required_beacon_slot_index_tracks_lifecycle_and_removal()",
        "fn governance_lock_index_rebuild_rejects_invalid_authoritative_records_fail_atomically()",
        state_tests_path,
    )
    require_all(
        state_tests_path,
        pulse_slot_regressions,
        (
            # The assertions of these tests are pinned in order by
            # require_beacon_parliament_pulse_fixtures; this keeps them in one block.
            ".parliament_required_beacon_pulse_slots",
            'expect("replace the live request with its drawn transcript")',
            "fn parliament_required_beacon_slot_index_rebuilds_and_tracks_removal()",
            "fn parliament_sortition_slot_never_conflicts_with_a_finalized_pulse()",
            'expect("a finalized pulse never contradicts a sortition slot")',
            "fn parliament_attempt_rejects_release_unavailable_ballot_at_a_finalized_pulse_slot_atomically()",
            "Err(ParliamentReducerErrorV1::BeaconPulseAlreadyAvailable)",
        ),
    )
    finalized_pulse_slot_regressions = section(
        state_tests,
        "fn global_beacon_pulse_slot_index_is_snapshot_skipped_rebuilt_and_unique()",
        "fn global_beacon_fixture_installs_the_logical_slot_index()",
        state_tests_path,
    )
    require_all(
        state_tests_path,
        finalized_pulse_slot_regressions,
        (
            "BeaconSessionId::for_network_v1(&pulse.network_id)",
            'assert!(!encoded.contains("global_beacon_pulse_slots"))',
            ".rebuild_global_beacon_pulse_slots()",
            ".global_beacon_pulse_at_slot(&pulse.network_id, pulse.height)",
            '"restore must reject two pulse records claiming one logical-beacon-height slot"',
        ),
    )
    tle_retention_regressions = section(
        state_tests,
        "fn tle_runtime_custody_projection_is_inclusive_and_retains_unbounded_history()",
        "fn parliament_timed_ovn_resource_index_tracks_only_the_active_retry()",
        state_tests_path,
    )
    require_all(
        state_tests_path,
        tle_retention_regressions,
        (
            ".rebuild_governance_read_indexes()",
            ".tle_key_sessions_required_for_runtime_custody_v1(62)",
            ".tle_key_sessions_required_for_runtime_custody_v1(63)",
            ".tle_key_sessions_required_for_runtime_custody_v1(u64::MAX)",
            '"the greatest opening deadline is inclusive"',
            '"retained historical custody does not depend on an active session"',
            '"u64::MAX custody remains required even at the maximum committed height"',
            '"terminal-height custody fails closed for the still-selectable session"',
        ),
    )
    tle_selection_index_regression = section(
        state_tests,
        "fn tle_selection_interval_index_resolves_only_the_latest_predecessor()",
        "fn parliament_tle_retention_rebuild_preserves_the_next_maximum()",
        state_tests_path,
    )
    require_all(
        state_tests_path,
        tle_selection_index_regression,
        (
            ".rebuild_governance_read_indexes()",
            ".selectable_tle_key_session_for_fresh_ballot_at(19)",
            ".selectable_tle_key_session_for_fresh_ballot_at(20)",
            ".selectable_tle_key_session_for_fresh_ballot_at(30)",
            '"an expired latest predecessor must not expose older history"',
            "fn tle_lifecycle_head_rebuild_requires_an_exact_reconstructible_pointer()",
            'expect_err("a non-latest lifecycle cannot remain open")',
            'expect_err("an open latest head requires its exact active pointer")',
            'expect_err("a closed latest head cannot retain an active pointer")',
            '"a rejected head must not partially publish rebuilt intervals"',
        ),
    )
    casting_candidate_index_regressions = section(
        state_tests,
        "fn parliament_timed_ovn_casting_candidate_index_tracks_exact_phase_windows()",
        "fn parliament_timed_ovn_resource_index_tracks_only_the_active_retry()",
        state_tests_path,
    )
    require_all(
        state_tests_path,
        casting_candidate_index_regressions,
        (
            ".parliament_timed_ovn_casting_candidates",
            "valid_from_height: 27",
            "valid_until_height_exclusive: 31",
            "valid_from_height: 31",
            "valid_until_height_exclusive: 34",
            "valid_from_height: 34",
            "valid_until_height_exclusive: 36",
            'expect("terminal ballot replacement removes the casting candidate")',
            "fn parliament_casting_snapshot_filters_candidate_window_before_evidence_lookup()",
            "for outside_height in [26, 31]",
            'expect("out-of-window candidates require no point lookups")',
            "TimedOvnCastingAuthorizationErrorV1::MissingTimedOvnEvidence",
        ),
    )
    derived_index_snapshot_regression = section(
        state_tests,
        "fn parliament_derived_indexes_are_snapshot_skipped_and_rebuilt()",
        "fn world_block_snapshot_schema_matches_committed_world()",
        state_tests_path,
    )
    require_all(
        state_tests_path,
        derived_index_snapshot_regression,
        (
            ".parliament_tle_key_session_retention_deadlines",
            'assert!(!encoded.contains("parliament_tle_key_session_retention_deadlines"))',
            ".parliament_timed_ovn_casting_candidates",
            'assert!(!encoded.contains("parliament_timed_ovn_casting_candidates"))',
            ".tle_key_session_selection_intervals",
            'assert!(!encoded.contains("tle_key_session_selection_intervals"))',
            ".rebuild_governance_read_indexes()",
            'expect("empty authoritative attempts rebuild an empty reservation index")',
        ),
    )
    derived_index_merge_regression = section(
        state_tests,
        "fn parliament_derived_index_changes_are_bound_into_merge_write_sets()",
        "fn world_block_snapshot_schema_matches_committed_world()",
        state_tests_path,
    )
    require_all(
        state_tests_path,
        derived_index_merge_regression,
        (
            ".parliament_timed_ovn_resource_reservations",
            ".parliament_timed_ovn_casting_candidates",
            ".merge_execution_write_set_bytes()",
            'b"parliament_timed_ovn_resource_reservations"',
            'b"parliament_timed_ovn_casting_candidates"',
            '"merge certification must bind changes to derived Parliament indexes"',
        ),
    )
    require_all(
        state_path,
        state,
        (
            "#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode)]\nstruct ParliamentTimedOvnResourceReservationV1",
            "#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode)]\npub(crate) struct ParliamentTimedOvnCastingCandidateV1",
            "fn parliament_timed_ovn_casting_candidate_v1(",
            "BallotAttemptStatusV1::Registration => (",
            "BallotAttemptStatusV1::SurvivorFreeze => (",
            "BallotAttemptStatusV1::TimedCommitment => (",
        ),
    )
    tle_session_admission = section(
        state,
        "    pub(crate) fn put_tle_key_session(",
        "    /// Schedule one committed public TLE key session for next-height activation.",
        state_path,
    )
    require_all(
        state_path,
        tle_session_admission,
        (
            "ordered_roster: Vec<PeerId>",
            "validate_tle_key_session_roster_binding_v1(&state, &ordered_roster)?",
            "self.tle_key_sessions.get(&key_session_id)",
            "self.tle_key_session_rosters.get(&key_session_id)",
            "(None, None)",
            "self.tle_key_sessions.insert(key_session_id, state)",
            ".insert(key_session_id, ordered_roster)",
            "_ => Err(TleReleaseAdapterError::TranscriptMismatch)",
        ),
    )
    tle_session_activation = section(
        state,
        "    pub(crate) fn activate_tle_key_session(",
        "    /// Schedule the active TLE key session to stop admitting ballots after this height.",
        state_path,
    )
    require_all(
        state_path,
        tle_session_activation,
        (
            "let latest_predecessor = self",
            "if let Some((previous_activation_height, (selectable_through_height, key_session_id))) =",
            "previous.activation_height != previous_activation_height",
            "previous.selectable_through_height != selectable_through_height",
            "!previous.selection_is_closed()",
        ),
    )
    required_tle_custody = section(
        state,
        "    fn tle_key_sessions_required_for_runtime_custody_v1(",
        "    /// Return the single ABI version accepted by the first release runtime.",
        state_path,
    )
    require_all(
        state_path,
        required_tle_custody,
        (
            "let next_height = committed_height.checked_add(1).unwrap_or(committed_height);",
            "self.selectable_tle_key_session_for_fresh_ballot_at(next_height)",
            "self.parliament_tle_key_session_retention_deadlines()",
            ".keys()",
            ".next_back()",
            ".is_some_and(|deadline| committed_height <= *deadline)",
        ),
    )
    selectable_tle_session = section(
        state,
        "    fn selectable_tle_key_session_for_fresh_ballot_at(",
        "    /// Return whether `key_session_id` is eligible for a fresh ballot at `height`.",
        state_path,
    )
    require_all(
        state_path,
        selectable_tle_session,
        (
            ".tle_key_session_selection_intervals()",
            ".range(..=height)",
            ".next_back()?",
            "self.tle_key_session_lifecycles().get(key_session_id)?",
            "lifecycle.activation_height == *activation_height",
            "lifecycle.selectable_through_height == *selectable_through_height",
            "lifecycle.permits_fresh_ballot_at(height)",
        ),
    )
    if "tle_key_session_lifecycles().iter()" in selectable_tle_session:
        raise RuntimeError(
            f"{state_path}: fresh-ballot TLE selection regressed to a full lifecycle scan"
        )
    tle_selection_intervals = section(
        state,
        "fn tle_key_session_selection_intervals_v1<'a>(",
        "struct ParliamentDerivedReadIndexesV1",
        state_path,
    )
    require_all(
        state_path,
        tle_selection_intervals,
        (
            "let mut intervals = BTreeMap::new()",
            "for (key_session_id, lifecycle) in lifecycles",
            "lifecycle.activation_height,",
            "lifecycle.selectable_through_height",
            "multiple TLE key-session lifecycles activate at height",
            "TLE key-session selection intervals for {previous_key_session_id} and {key_session_id} overlap",
            "for (singleton_key, key_session_id) in active_key_sessions",
            "validate_tle_key_session_lifecycle_head_v1(&ordered_lifecycles, active_key_session_id)",
            "Ok(intervals)",
        ),
    )
    parliament_derived_indexes = section(
        state,
        "fn parliament_derived_read_indexes_v1<'a>(",
        "impl World {",
        state_path,
    )
    # The derived Parliament indexes are a function of the attempts and of the
    # hosted SoraFS proposals' height-deadline receipts alone: no stored pulse can
    # make their rebuild fail. A closed proposal keeps its attempts but loses their
    # live work, exactly as `close_sorafs_authority_attempt_work` removes it.
    derived_owner = "fn parliament_derived_read_indexes_v1<'a>("
    derived_code = compact_rust(mask_rust(rust_item(state, derived_owner, state_path)))
    if (not derived_code.startswith(
            "fnparliament_derived_read_indexes_v1<'a>(attempts:implIntoIterator<Item="
            "(&'aGovernanceAttemptId,&'aParliamentAttemptStateV1)>,"
            "is_closed:implFn(ProposalContentId)->bool,)"
            "->Result<ParliamentDerivedReadIndexesV1,String>{")
            or "global_beacon" in derived_code or "finalized_beacon" in derived_code):
        raise RuntimeError(
            f"{state_path}: Parliament derived indexes must be rebuilt from attempts and closure receipts alone"
        )
    if derived_code.count(
            "forpulse_slotinattempt.required_beacon_pulse_slots_v1().into_iter()"
            ".filter(|_|!is_closed(attempt.proposal_content_id())){"
            "required_beacon_pulse_slots.entry(pulse_slot).or_default()"
            ".insert(*governance_attempt_id);}") != 1:
        raise RuntimeError(
            f"{state_path}: Parliament pulse demand must be every open attempt's frozen slots"
        )
    require_all(
        state_path,
        parliament_derived_indexes,
        (
            "let mut timed_ovn_resource_reservations = BTreeMap::new()",
            "insert_parliament_timed_ovn_resource_reservation_v1(",
            "let mut timed_ovn_casting_candidates = BTreeMap::new()",
            "parliament_timed_ovn_casting_candidate_v1(",
            "let mut certified_enactments =",
            "attempt.certified_enactment_height_v1()",
            "let mut required_beacon_pulse_slots =",
            "let mut tle_key_session_retention_deadlines =",
            "attempt.tle_key_session_retention_contributions_v1()",
            ".entry(opening_deadline)",
            "Ok(ParliamentDerivedReadIndexesV1 {",
        ),
    )
    rebuilt_reservations = section(
        state,
        "    fn rebuild_governance_read_indexes(",
        "    /// Rebuild the unique logical-beacon height lookup",
        state_path,
    )
    require_all(
        state_path,
        rebuilt_reservations,
        (
            "-> Result<(), String>",
            "self.citizens.view().len() > maximum_citizens",
            "MAX_PARLIAMENT_CITIZENS_V1",
            "tle_key_session_selection_intervals_v1(",
            "let reverted_attempts = self.parliament_attempts.block_and_revert()",
            "let reverted_lifecycles = self.tle_key_session_lifecycles.block_and_revert()",
            "let previous_tle_key_session_selection_intervals =",
            "let ParliamentDerivedReadIndexesV1 {",
            "self.parliament_timed_ovn_resource_reservations =",
            "self.parliament_timed_ovn_casting_candidates =",
            "self.parliament_certified_enactments =",
            "self.parliament_required_beacon_pulse_slots =",
            "self.parliament_tle_key_session_retention_deadlines =",
            "self.tle_key_session_selection_intervals =",
            "Ok(())",
        ),
    )
    # Current and predecessor indexes each take their closure receipts from the
    # hosted proposal table of the same version as their attempts.
    rebuilt_code = compact_rust(mask_rust(rebuilt_reservations))
    require_ordered_once(state_path, "rebuild_governance_read_indexes", rebuilt_code, (
        "letcurrent_parliament={letattempts=self.parliament_attempts.view();"
        "lethosted=self.sorafs_authority_proposals.view();"
        "parliament_derived_read_indexes_v1(attempts.iter(),|content|{hosted.get(content.as_bytes())"
        ".is_some_and(|r|r.deadline_closure.is_some())})?};",
        "letreverted_attempts=self.parliament_attempts.block_and_revert();"
        "letreverted_hosted=self.sorafs_authority_proposals.block_and_revert();",
        "letprevious_parliament=parliament_derived_read_indexes_v1(reverted_attempts.iter(),"
        "|content|{reverted_hosted.get(content.as_bytes())"
        ".is_some_and(|r|r.deadline_closure.is_some())})?;",
    ))
    if rebuilt_code.count("parliament_derived_read_indexes_v1(") != 2:
        raise RuntimeError(f"{state_path}: Parliament derived indexes must be rebuilt exactly twice")
    if rebuilt_reservations.find("parliament_derived_read_indexes_v1(") > rebuilt_reservations.find(
        "self.parliament_timed_ovn_resource_reservations ="
    ):
        raise RuntimeError(
            f"{state_path}: restore publishes the reservation index before complete validation"
        )

    require_block_start_enactment_phases(state)

    mv_storage_path = "crates/mv/src/storage.rs"
    mv_storage = read(mv_storage_path)
    require_storage_borrowed_iterators(mv_storage)
    require_all(
        mv_storage_path,
        mv_storage,
        (
            "assert_eq!(view.range(..=3).next_back(), Some((&3, &1)))",
            "assert_eq!(transaction.range(..=5).next_back(), Some((&5, &3)))",
        ),
    )

    tle_release_path = "crates/iroha_core/src/tle_release.rs"
    tle_public = read("crates/iroha_core_timed_ovn/src/tle.rs")
    require_opaque_release_projection(tle_public)
    tle_release = read(tle_release_path) + "\n" + tle_public
    require_all(
        tle_release_path,
        tle_release,
        (
            "pub struct AuthorizedTleReleaseContextV1",
            "pub fn authorize_parliament_tle_release_v1(",
            "BallotAttemptStatusV1::Opening",
            "finalized_height > opening_deadline_height",
            "pub trait TlePartialReleaseSignerV1: Send + Sync",
            "fn attest_partial_release_capability(",
            "expected_participant_index: u16,\n    ) -> Result<TlePartialReleaseCapabilityAttestationV1, TlePartialReleaseCapabilityErrorV1>;",
            "pub struct TlePartialReleaseCapabilityAttestationV1",
            "pub enum TlePartialReleaseCapabilityErrorV1",
            "impl TlePartialReleaseSignerV1 for InMemoryTlePartialReleaseSignerV1",
            "expected_participant_index != self.share.index()",
            "TlePartialReleaseCapabilityAttestationV1::for_validated_session(",
            "context: &AuthorizedTleReleaseContextV1",
            "pub struct AuthorizedTleReleaseProjectionV1",
            "pub struct ValidatedTleReleaseProjectionV1",
            "pub trait TleProjectedPartialReleaseSignerV1: Send + Sync",
            "projection: &ValidatedTleReleaseProjectionV1",
            "pub fn broker_projection_v1(",
            "pub const TLE_AUTHORIZED_RELEASE_IDENTITY_PAYLOAD_BYTES_V1: usize = 243",
            "pub identity_payload: [u8; TLE_AUTHORIZED_RELEASE_IDENTITY_PAYLOAD_BYTES_V1]",
            "let session = self.key_session.clone().validate()?;",
            ".validate_release_identity(&identity, self.finalized_height)?",
            "impl TleProjectedPartialReleaseSignerV1 for InMemoryTlePartialReleaseSignerV1",
            "pub struct InMemoryTlePartialReleaseSignerV1",
            "pub use custody::{RuntimeTleReleaseShareCustodyV1",
        ),
    )
    require_opaque_release_authorizations(tle_release)

    release_runtime_path = "crates/iroha_core/src/tle_release/runtime.rs"
    release_runtime = read(release_runtime_path)
    require_all(
        release_runtime_path,
        release_runtime,
        (
            "authorize_parliament_tle_release_v1(state, ballot_attempt_id)?",
            ".sign_partial_release(context)",
            ".verify_partial_release(context.identity(), context.finalized_height(), &partial)",
            "canonical.sort_by_key(|partial| partial.participant_index)",
            ".combine_partial_releases(context.identity(), context.finalized_height(), &canonical)",
            ".verify_final_release(",
            "ParliamentLifecycleTransitionV1::FinalizeOpenedBallot(",
        ),
    )

    custody_path = "crates/iroha_core/src/tle_release/custody.rs"
    custody = read(custody_path)
    require_all(
        custody_path,
        custody,
        (
            "pub struct RuntimeTleReleaseShareCustodyV1",
            "RwLock<BTreeMap<TleKeySessionId, InMemoryTlePartialReleaseSignerV1>>",
            "pub fn insert_validated_share(",
            "pub fn import_components(",
            "pub fn import_committed_components(",
            ".tle_key_sessions()",
            "pub fn retire_session(",
            "let next_height = committed_height.checked_add(1).unwrap_or(committed_height);",
            ".tle_key_session_eligible_for_new_ballots(key_session_id, next_height)",
            ".tle_key_session_retention_deadline_v1(key_session_id)",
            "deadline == u64::MAX || committed_height <= deadline",
            ".remove(&key_session_id)",
            "drop(retired);",
            ".get(&context.session().public_state().key_session_id)",
            "fn attest_partial_release_capability(",
            ".get(&session.public_state().key_session_id)",
            "signer.attest_partial_release_capability(session, expected_participant_index)",
            "impl TleProjectedPartialReleaseSignerV1 for RuntimeTleReleaseShareCustodyV1",
            ".get(&projection.session().public_state().key_session_id)",
            "signer.sign_projected_partial_release(projection)",
        ),
    )
    retirement = section(
        custody,
        "pub fn retire_session(",
        "impl Default for RuntimeTleReleaseShareCustodyV1",
        custody_path,
    )
    if retirement.find("tle_key_session_eligible_for_new_ballots") > retirement.find(
        ".tle_key_session_retention_deadline_v1(key_session_id)"
    ):
        raise RuntimeError(
            f"{custody_path}: active-session retirement guard must precede retention-index lookup"
        )
    custody_type = section(
        custody,
        "pub struct RuntimeTleReleaseShareCustodyV1 {",
        "impl RuntimeTleReleaseShareCustodyV1 {",
        custody_path,
    )
    for forbidden in ("derive(", "pub sessions", "Vec<TleKeySessionId>"):
        if forbidden in custody_type:
            raise RuntimeError(
                f"{custody_path}: runtime custody exposes forbidden inventory surface {forbidden!r}"
            )

    casting_path = "crates/iroha_core/src/tle_release/casting.rs"
    casting_public = read("crates/iroha_core_timed_ovn/src/casting.rs")
    casting_error_offset = casting_public.index(
        "/// Closed failures while authorizing a public timed-OVN casting context."
    )
    # Preserve declaration section boundaries across the state-free and state-authority owners.
    casting = (casting_public[:casting_error_offset] + "\n" + read(casting_path)
               + "\n" + casting_public[casting_error_offset:])
    require_all(
        casting_path,
        casting,
        (
            "pub fn authorize_parliament_timed_ovn_casting_context_v1(",
            "pub struct AuthorizedTimedOvnCastingContextV1",
            "pub struct ParliamentTimedOvnCastingContextArchiveV1",
            "pub struct ValidatedParliamentTimedOvnCastingContextArchiveV1",
            "pub enum ParliamentTimedOvnCastingPhaseV1",
            "PARLIAMENT_TIMED_OVN_CASTING_CONTEXT_ARCHIVE_VERSION_V1: u16 = 1",
            "PARLIAMENT_TIMED_OVN_CASTING_CONTEXT_ARCHIVE_MAX_BYTES_V1: usize = 4 * 1024 * 1024",
            "norito::core::to_bytes_bounded(",
            "pub fn try_from_parts_v1(",
            "pub fn validate_v1(",
            "rebuild_casting_registration_context_v1(",
            "PreparedTimedOvnAttemptV1::from_records(",
            "lifecycle.validate(&tle_key_session)?",
            "fn validate_casting_phase_window_v1(",
            "registered_at_height < registration_close_height",
            "registration_close_height < survivor_freeze_height",
            "survivor_freeze_height < commitment_close_height",
            "commitment_close_height < release_height",
            "current_height >= registered_at_height",
            "current_height < registration_close_height",
            "current_height >= registration_close_height",
            "current_height < survivor_freeze_height",
            "current_height >= survivor_freeze_height",
            "current_height < commitment_close_height",
            "TimedOvnCastingAuthorizationErrorV1::InvalidPhaseSchedule",
            "TimedOvnCastingAuthorizationErrorV1::PhaseWindowInactive",
            "GovernanceAttemptStatusV1::Active",
            "BodyInstanceStatusV1::Balloting",
            "ParliamentDecisionModeV1::HiddenBindingBallot",
            ".active_ballot_for_body(&body_instance_id)",
            ".registration_opened_at_finalized_height()",
            "TimedOvnLifecycleStateV1::Sealed(_) | TimedOvnLifecycleStateV1::Released(_)",
        ),
    )
    casting_snapshot = section(
        casting,
        "pub fn derive_parliament_timed_ovn_casting_snapshot_v1(",
        "fn compact_binding_from_world_v1(",
        casting_path,
    )
    require_all(
        casting_path,
        casting_snapshot,
        (
            ".parliament_timed_ovn_casting_candidates()",
            "evaluated_height < candidate.valid_from_height",
            "evaluated_height >= candidate.valid_until_height_exclusive",
            ".timed_ovn_evidence()",
            "TimedOvnCastingAuthorizationErrorV1::MissingTimedOvnEvidence",
            ".ok_or(TimedOvnCastingAuthorizationErrorV1::BindingMismatch)?",
            "bindings.sort_by_key(|binding| binding.ballot_attempt_id)",
        ),
    )
    if "world.timed_ovn_evidence().iter()" in casting_snapshot:
        raise RuntimeError(
            f"{casting_path}: compact casting snapshot regressed to a full evidence scan"
        )
    if casting_snapshot.find("evaluated_height < candidate.valid_from_height") > casting_snapshot.find(
        ".timed_ovn_evidence()"
    ):
        raise RuntimeError(
            f"{casting_path}: casting-candidate height filtering must precede point lookups"
        )
    compact_casting_binding = section(
        casting,
        "fn compact_binding_from_world_v1(",
        "/// Authorize and replay-validate one public timed-OVN casting context.",
        casting_path,
    )
    require_all(
        casting_path,
        compact_casting_binding,
        (
            "candidate.governance_attempt_id != governance_attempt_id",
            "candidate.valid_from_height != expected_valid_from_height",
            "candidate.valid_until_height_exclusive != expected_valid_until_height_exclusive",
            "TimedOvnCastingAuthorizationErrorV1::BindingMismatch",
        ),
    )
    casting_authorization = section(
        casting,
        "pub fn authorize_parliament_timed_ovn_casting_context_v1(",
        "/// Closed failures while authorizing a public timed-OVN casting context.",
        casting_path,
    )
    if casting_authorization.find("validate_casting_phase_window_v1(") > casting_authorization.find(
        "lifecycle.validate(&tle_key_session)?"
    ):
        raise RuntimeError(
            f"{casting_path}: exact phase window must be checked before proof-heavy lifecycle replay"
        )
    require_opaque_casting_authorization(casting)
    casting_archive = section(
        casting,
        "/// Canonical public-only archive for restarting a timed-OVN wallet operation.",
        "/// Constructor-authenticated, replay-validated timed-OVN casting context.",
        casting_path,
    )
    casting_archive_declaration = section(
        casting,
        "/// Canonical public-only archive for restarting a timed-OVN wallet operation.",
        "impl ParliamentTimedOvnCastingContextArchiveV1 {",
        casting_path,
    )
    require_all(
        casting_path,
        casting_archive,
        (
            "NoritoSerialize",
            "NoritoDeserialize",
            "registration_records: Vec<Vec<u8>>",
            "registration_opened_at_finalized_height: u64",
            "survivor_participant_hashes: Option<Vec<[u8; 32]>>",
            "release_identity: Option<TimedOvnReleaseIdentityPublicV1>",
        ),
    )
    for forbidden in (
        "JsonSerialize",
        "JsonDeserialize",
        "ballot_records:",
        "dropout_participant_hashes:",
        "partial_release:",
        "opening_root:",
        "AccountId:",
        "registration_close_height: u64",
        "survivor_freeze_height: u64",
        "commitment_close_height: u64",
    ):
        if forbidden in casting_archive_declaration:
            raise RuntimeError(
                f"{casting_path}: casting archive exposes forbidden material {forbidden!r}"
            )

    torii_path = "crates/iroha_torii/src/lib.rs"
    torii = read(torii_path)
    route_catalog_path = "crates/iroha_torii_shared/src/route_catalog.rs"
    route_catalog = read(route_catalog_path)
    require_retired_parliament_release_exposure()
    require_anonymous_ballot_public_route()

    retired_public_parliament_identifiers = (
        "ParliamentTerm",
        "CouncilState",
        "CouncilDerivationKind",
        "ParliamentRoster",
        "ParliamentBodies",
        "CitizenServiceDiscipline",
        "CitizenServiceEvent",
        "RecordCitizenServiceOutcome",
        "GovernanceCouncilPersisted",
        "GovernanceParliamentSelected",
        "GovernanceCitizenServiceRecorded",
        "CouncilPersisted",
        "ParliamentSelected",
        "CitizenServiceRecorded",
        "GovernanceProposalApproved",
        "ProposalApproved",
        "GovernanceParliamentApprovalRecorded",
        "ParliamentApprovalRecorded",
        "GovernanceParliamentAttemptTransitioned",
        "ParliamentAttemptTransitioned",
        "GovernanceParliamentBodyTransitioned",
        "ParliamentBodyTransitioned",
        "GovernanceParliamentBallotTransitioned",
        "ParliamentBallotTransitioned",
        "GovernanceParliamentConcentrationWarning",
        "ParliamentConcentrationWarning",
        "ParliamentConcentrationWarningV1",
        "GovernanceParliamentAggregateFinalized",
        "ParliamentAggregateFinalized",
        "GovernanceParliamentCertificateIssued",
        "ParliamentCertificateIssued",
    )

    # The former feature-gated governance event module duplicated the canonical
    # data-event stream and exposed caller-oriented Parliament outcomes. Keep
    # both the module and every uniquely named public payload/type retired. The
    # declaration-aware check deliberately does not confuse canonical enum
    # variants such as `ReferendumOpened` with those removed payload structs.
    retired_event_module_path = "crates/iroha_data_model/src/governance/events.rs"
    require_path_absent(retired_event_module_path)
    governance_mod_path = "crates/iroha_data_model/src/governance/mod.rs"
    governance_mod = read(governance_mod_path)
    if re.search(r"(?m)^\s*pub\s+mod\s+events\s*;", governance_mod):
        raise RuntimeError(
            f"{governance_mod_path}: retired duplicate governance event module is exported"
        )

    retired_public_item_identifiers = (
        "SudoExecutionResult",
        "SudoFailure",
        "SudoExecuted",
        "ReferendumProposed",
        "ReferendumOpened",
        "VoteCast",
        "ReferendumTallied",
        "GovernanceScheduled",
        "GovernanceEnacted",
        "GovernanceExecutionFailed",
        "ParliamentSelected",
        "ParliamentEnacted",
        "ParliamentExecutionFailed",
        "ParliamentHouse",
        "ParliamentTimeout",
        "ParliamentVetoed",
        "ParliamentMemberEjected",
        "CertificateRejected",
        "RescheduleRequired",
        "FastTrackGranted",
        "DepositSlashed",
        "GovernanceCouncilPersisted",
        "GovernanceParliamentSelected",
        "GovernanceCitizenServiceRecorded",
        "GovernanceProposalApproved",
        "GovernanceParliamentApprovalRecorded",
        "GovernanceParliamentAttemptTransitioned",
        "GovernanceParliamentBodyTransitioned",
        "GovernanceParliamentBallotTransitioned",
        "GovernanceParliamentConcentrationWarning",
        "GovernanceParliamentAggregateFinalized",
        "GovernanceParliamentCertificateIssued",
        "ParliamentConcentrationWarningV1",
        "CouncilDerivationKind",
        "ParliamentRoster",
        "ParliamentBodies",
        "ParliamentTerm",
        "CouncilState",
        "PRIMARY_PARLIAMENT_BODIES_V1",
        "ParliamentDrawPlan",
        "derive_attempt_body_plan_v1",
        "smallest_feasible_assignment_cap",
        "CitizenServiceDiscipline",
        "CitizenServiceEvent",
        "RecordCitizenServiceOutcome",
        "CITIZEN_SEAT_COOLDOWN_BLOCKS",
        "CITIZEN_MAX_SEATS_PER_EPOCH",
        "CITIZEN_FREE_DECLINES_PER_EPOCH",
        "CITIZEN_DECLINE_SLASH_BPS",
        "CITIZEN_NO_SHOW_SLASH_BPS",
        "CITIZEN_MISCONDUCT_SLASH_BPS",
        "citizen_service",
        "role_bond_multipliers",
        "bond_multiplier_for_role",
        "record_citizen_service_event",
        "record_council_draw",
    )
    require_path_absent("crates/iroha_core/src/governance/state.rs")
    retired_public_item_surfaces = (
        (governance_mod_path, governance_mod),
        (types_path, types),
        (instruction_path, instructions),
        (events_path, events),
        (world_path, world),
        (state_path, state),
        (telemetry_path, telemetry),
        (
            "crates/iroha_core/src/governance/draw.rs",
            read("crates/iroha_core/src/governance/draw.rs"),
        ),
        (
            "crates/iroha_config/src/parameters/defaults.rs",
            read("crates/iroha_config/src/parameters/defaults.rs"),
        ),
        (
            "crates/iroha_config/src/parameters/actual.rs",
            read("crates/iroha_config/src/parameters/actual.rs"),
        ),
        (
            "crates/iroha_config/src/parameters/user.rs",
            read("crates/iroha_config/src/parameters/user.rs"),
        ),
    )
    for relative, contract_surface in retired_public_item_surfaces:
        require_public_items_absent(
            relative,
            contract_surface,
            retired_public_item_identifiers,
        )

    retired_identifier_surfaces = (
        (types_path, types),
        (instruction_path, instructions),
        (events_path, events),
        (world_path, world),
        (state_path, state),
        (telemetry_path, telemetry),
        (metrics_path, metrics),
        (api_path, api),
        (torii_gov_path, torii_gov),
        (torii_path, torii),
        (route_catalog_path, route_catalog),
    )
    for relative, contract_surface in retired_identifier_surfaces:
        require_identifiers_absent(
            relative,
            contract_surface,
            retired_public_parliament_identifiers,
        )

    retired_identifier_surface_paths = (
        "crates/iroha_data_model/src/events/data/filters.rs",
        "crates/iroha_data_model/src/isi/governance.rs",
        "crates/iroha_data_model/src/isi/registry.rs",
        "crates/iroha_data_model/src/isi/registry/wire_ids.rs",
        "crates/iroha_torii/src/routing.rs",
        "crates/iroha_cli/src/gov.rs",
        "crates/iroha_config/src/parameters/defaults.rs",
        "crates/iroha_config/src/parameters/actual.rs",
        "crates/iroha_config/src/parameters/user.rs",
        "javascript/iroha_js/index.d.ts",
        "javascript/iroha_js/src/parliamentApiV1.js",
        "python/iroha_torii_client/parliament_api.py",
        "kotlin/core-jvm/src/main/java/org/hyperledger/iroha/sdk/client/ParliamentApiV1.kt",
        "java/iroha_android/src/main/java/org/hyperledger/iroha/android/client/ParliamentApiV1.java",
        "IrohaSwift/Sources/IrohaSwift/ToriiParliamentAPIV1.swift",
        "artifacts/openapi/torii.json",
        "artifacts/openapi/versions/current/torii.json",
        "crates/iroha_torii/assets/openapi/torii.json",
        "specs/governance_api.md",
        "specs/governance_pipeline.md",
        "specs/governance_playbook.md",
        "specs/sorafs/signing_ceremony.md",
        "fixtures/sorafs_chunker/README.md",
        "crates/iroha_cli/README.md",
    )
    for relative in retired_identifier_surface_paths:
        require_identifiers_absent(
            relative,
            read(relative),
            retired_public_parliament_identifiers,
        )

    require_threshold_signer_startup_readiness(
        read("crates/irohad/src/main/runtime_deps.rs"), read("crates/irohad/src/main.rs")
    )

    require_retired_parliament_broker_exposure()

    model_path = "formal/sora_parliament/SoraParliamentV1.tla"
    model = read(model_path)
    require_all(
        model_path,
        model,
        (
            "FuturePulseSortition ==",
            "SortitionPulseDelayBlocks",
            "MaxSortitionRetries",
            "MaxRandomnessRedraws",
            "governanceAttemptSequence",
            "randomnessRedrawsBeforeAttempt",
            "InitialSortitionRedrawCost ==",
            "ProposalRandomnessRedrawsUsed ==",
            "ProposalWideRandomnessRedrawBudget ==",
            "sortitionPulseHeight' = FreshSortitionPulseSlot",
            "IsNativePulseHeight(candidate) == (candidate + 1) % EpochLengthBlocks = 0",
            "AlignedSortitionPulseHeight(earliest) ==\n"
            "    earliest + (EpochLengthBlocks - 1 - (earliest % EpochLengthBlocks))",
            "SortitionPulseSlot(request, priorSlots) ==\n"
            "    LET delayed == request + SortitionPulseDelayBlocks\n"
            "        earliest ==\n"
            "            IF priorSlots = {} \\/ MaxHeightOf(priorSlots) < delayed\n"
            "            THEN delayed\n"
            "            ELSE MaxHeightOf(priorSlots) + 1\n"
            "    IN AlignedSortitionPulseHeight(earliest)",
            "FreshSortitionPulseSlot ==\n"
            "    SortitionPulseSlot(height, PriorSortitionGenerationSlots)",
            "       /\\ EpochLengthBlocks \\in Nat\n       /\\ EpochLengthBlocks >= 3\n",
            'SortitionFailureKinds == {None, "HiddenElectorateCapacityUnavailable"}',
            "NativeSortitionPulseSlots ==",
            "StrictlyIncreasingGenerationSlots ==",
            "FrozenSortitionRequestSlot ==",
            "\nExactPulseWaitIsGovernanceLocal ==\n"
            '    sortitionState = "AwaitingPulse" =>\n'
            "        /\\ sortitionFailureKind = None\n"
            "        /\\ sortitionFailureHeight = None\n"
            "        /\\ sortitionConsumedPulseHeight = None\n"
            "        /\\ ~ENABLED CommitInitialSortitionBatch\n"
            "        /\\ ~ENABLED RetryInitialSortitionBatch\n"
            "        /\\ \\A candidateCount \\in 0..2:\n"
            "              /\\ ~ENABLED\n"
            "                    RecordInitialHiddenSortitionCapacityFailure(candidateCount)\n"
            "              /\\ ~ENABLED\n"
            "                    RecordRetryHiddenSortitionCapacityFailure(candidateCount)\n"
            "        /\\ ~sortitionPulseKnown => ~ENABLED ConsumeInitialSortitionBatch\n\n",
            "AwaitingPulseLeavesOnlyByExactConsumption ==",
            "SortitionSlotNeverChangesAfterRegistration ==",
            "RetryInitialSortitionBatch ==",
            "ReplayCommittedTransportIdempotently ==",
            "RecordInitialHiddenSortitionCapacityFailure(candidateCount) ==",
            "RecordRetryHiddenSortitionCapacityFailure(candidateCount) ==",
            '"HiddenElectorateCapacityUnavailable"',
            "sortitionCandidateCount",
            "sortitionPulseConsumed",
            "HiddenElectorateCapacityConsumesNoPulse ==",
            "sortitionSequence < MaxSortitionRetries",
            "supersededSortitionAttempts' = supersededSortitionAttempts + 1",
            "ObjectiveBoundedSortitionRetries ==",
            "AdmitTimedOvnResourceReservation(candidate) ==",
            "RejectTimedOvnResourceReservation(candidate) ==",
            "ReleaseTimedOvnResourceReservation(candidate) ==",
            "TimedOvnReservationSafety ==",
            "RejectedReservationDoesNotLeak ==",
            "TimedOvnReservationAuditShape ==",
            "reservationAuditStep = 8",
            "SimultaneousInitialDraw ==",
            "RecordSelfAbsence(assignment) ==",
            'IF findingState = "AwaitingReflection"',
            "ELSE height <= findingDeadlineHeight",
            "EndorsePublicFinding(assignment, root) ==",
            "EnterPublicFindingReflection ==",
            "FailPublicFindingNoResult ==",
            "AuthorityBoundImmutableMemberRecords ==",
            "PublicFindingQuorumBinding ==",
            "FindingQuorumUnreachable(absent, endorsements) ==",
            'findingFailureKind\' = "QuorumUnreachable"',
            'findingFailureKind\' = "DeadlineExpired"',
            "PublicFindingQuorum",
            "AssignmentOrder",
            "CanonicalEndorserSequence",
            "certificateFindingEndorsementRoot",
            "certificateFindingEndorsingAssignments",
            "certificateFindingEndorsementCount",
            "certificateFindingQuorum",
            "ExactPhaseBoundaries ==",
            "PhaseCapacity ==",
            "RegistrationBlocks >= MaxCorpusEntries + 1",
            "SurvivorBlocks >= MaxCorpusEntries",
            "CommitmentBlocks * 32 >= MaxCorpusEntries",
            "FreezeCommitmentInWindow ==",
            "height > survivorFreezeHeight",
            "height <= commitmentCloseHeight",
            "commitmentClosedAt > survivorFreezeHeight",
            "commitmentClosedAt <= commitmentCloseHeight",
            "ExactPublicFindingDeadline ==",
            "ObjectiveReleaseAvailability ==",
            "OpeningBlocks",
            "BoundedOpeningWindow ==",
            "FreshRetrySessions ==",
            "NoResultTerminalization ==",
            "NoPlaintextOrFallback ==",
            "CertificateBindsApprovedResult ==",
            "ExactHeightCasEnactment ==",
            "CertifiedCannotPassDueHeight ==",
            '"ExecutionFailed"',
            "FinalizeAggregateApprovedAndCertify ==",
            "FinalizeNarrowPolicyCapacityNoResult(eligibleCount) ==",
            "FinalizeNarrowPolicyRandomnessRedrawBudgetExhausted ==",
            "ParliamentBallotFailureKindV1::RandomnessRedrawBudgetExhausted",
            "FinalizeNarrowPolicyAndRegisterConfirmationRequest ==",
            "AtomicPolicyConfirmationCapacity ==",
            "RecordInternalExecutionFailureAtExactHeight ==",
            "~releasePulseKnown",
        ),
    )
    redraw_accounting_model = section(
        model,
        "InitialSortitionRedrawCost ==",
        "PublicFindingQuorum ==",
        model_path,
    )
    require_all(
        model_path,
        redraw_accounting_model,
        (
            "BoolToNat(governanceAttemptSequence > 0)",
            'IF sortitionState = "None"',
            "sortitionSequence + InitialSortitionRedrawCost",
            'IF ballotState = "None" THEN 0 ELSE ballotSequence',
            "randomnessRedrawsBeforeAttempt +",
            "BoolToNat(confirmationRequestCommitted)",
        ),
    )
    redraw_init_model = section(model, "Init ==", "FindingLifecycleFrame ==", model_path)
    require_all(
        model_path,
        redraw_init_model,
        (
            "governanceAttemptSequence = 0",
            "randomnessRedrawsBeforeAttempt = 0",
            "governanceAttemptSequence = 1",
            "0..(MaxRandomnessRedraws - 1)",
        ),
    )
    redraw_budget_invariant = section(
        model,
        "ProposalWideRandomnessRedrawBudget ==",
        "FuturePulseSortition ==",
        model_path,
    )
    require_all(
        model_path,
        redraw_budget_invariant,
        (
            "ProposalRandomnessRedrawsUsed \\in 0..MaxRandomnessRedraws",
            "randomnessRedrawsBeforeAttempt < MaxRandomnessRedraws",
            'sortitionState = "NoRoster"',
            'ballotState = "NoResult"',
            'attemptStatus = "Rejected"',
        ),
    )
    initial_sortition_action = section(
        model,
        "CommitInitialSortitionBatch ==",
        "RecordInitialHiddenSortitionCapacityFailure(candidateCount) ==",
        model_path,
    )
    require_all(
        model_path,
        initial_sortition_action,
        (
            'sortitionState = "None"',
            "ProposalRandomnessRedrawsUsed + InitialSortitionRedrawCost <=",
            "MaxRandomnessRedraws",
        ),
    )
    sortition_retry_action = section(
        model,
        "RetryInitialSortitionBatch ==",
        "RecordRetryHiddenSortitionCapacityFailure(candidateCount) ==",
        model_path,
    )
    require_all(
        model_path,
        sortition_retry_action,
        (
            "ProposalRandomnessRedrawsUsed < MaxRandomnessRedraws",
            "sortitionSequence' = sortitionSequence + 1",
        ),
    )
    ballot_registration_action = section(
        model,
        "RegisterPrivateBallot ==",
        "CloseRegistrationAtBoundary ==",
        model_path,
    )
    require_all(
        model_path,
        ballot_registration_action,
        (
            'ballotState \\in {"None", "NoResult"}',
            'ballotState = "None" \\/',
            "ProposalRandomnessRedrawsUsed < MaxRandomnessRedraws",
            'ballotSequence\' = IF ballotState = "None" THEN 0 ELSE ballotSequence + 1',
        ),
    )
    transport_replay_action = section(
        model,
        "ReplayCommittedTransportIdempotently ==",
        "ReducerNext ==",
        model_path,
    )
    require_all(
        model_path,
        transport_replay_action,
        (
            "sortitionState",
            "ballotState",
            "confirmationRequestCommitted",
            "UNCHANGED vars",
        ),
    )
    for forbidden_update in (
        "sortitionSequence'",
        "ballotSequence'",
        "confirmationRequestCommitted'",
        "randomnessRedrawsBeforeAttempt'",
    ):
        if forbidden_update in transport_replay_action:
            raise RuntimeError(
                f"{model_path}: committed transport replay mutates {forbidden_update!r}"
            )
    for start, end in (
        (
            "RecordInitialHiddenSortitionCapacityFailure(candidateCount) ==",
            "RevealSortitionPulse ==",
        ),
        (
            "RecordRetryHiddenSortitionCapacityFailure(candidateCount) ==",
            "SealInvitationRosters ==",
        ),
    ):
        capacity_action = section(model, start, end, model_path)
        require_all(
            model_path,
            capacity_action,
            (
                "candidateCount \\in 0..2",
                'sortitionFailureKind\' = "HiddenElectorateCapacityUnavailable"',
                "sortitionFailureHeight' = height",
                "requestHeight' = height",
                "sortitionPulseKnown' = FALSE",
                "sortitionPulseConsumed' = FALSE",
                "sortitionCandidateCount' = candidateCount",
            ),
        )
        if "sortitionPulseConsumed' = TRUE" in capacity_action:
            raise RuntimeError(
                f"{model_path}: hidden-electorate capacity failure consumes a pulse"
            )
    confirmation_capacity_action = section(
        model,
        "FinalizeNarrowPolicyCapacityNoResult(eligibleCount) ==",
        "FinalizeNarrowPolicyRandomnessRedrawBudgetExhausted ==",
        model_path,
    )
    confirmation_redraw_exhaustion_action = section(
        model,
        "FinalizeNarrowPolicyRandomnessRedrawBudgetExhausted ==",
        "FinalizeNarrowPolicyAndRegisterConfirmationRequest ==",
        model_path,
    )
    require_all(
        model_path,
        confirmation_redraw_exhaustion_action,
        (
            "ProposalRandomnessRedrawsUsed = MaxRandomnessRedraws",
            'ballotState\' = "NoResult"',
            'attemptStatus\' = "Rejected"',
            "eligibleConfirmationCandidates' = 3",
            "policyBindingCommitted' = FALSE",
            "confirmationRequirementCommitted' = FALSE",
            "confirmationRequestCommitted' = FALSE",
            "confirmationRequestHeight' = None",
            "confirmationPulseHeight' = None",
        ),
    )
    require_all(
        model_path,
        confirmation_capacity_action,
        (
            "eligibleCount \\in 0..2",
            'ballotState\' = "NoResult"',
            'attemptStatus\' = "Rejected"',
            "policyBindingCommitted' = FALSE",
            "confirmationRequirementCommitted' = FALSE",
            "confirmationRequestCommitted' = FALSE",
            "confirmationRequestHeight' = None",
            "confirmationPulseHeight' = None",
        ),
    )
    confirmation_handoff_action = section(
        model,
        "FinalizeNarrowPolicyAndRegisterConfirmationRequest ==",
        "FinalizeAggregateRejected ==",
        model_path,
    )
    require_all(
        model_path,
        confirmation_handoff_action,
        (
            "eligibleConfirmationCandidates' = 3",
            "policyResultHeight' = height",
            "policyBindingCommitted' = TRUE",
            "confirmationRequirementCommitted' = TRUE",
            "confirmationRequestCommitted' = TRUE",
            "confirmationRequestHeight' = height",
            "confirmationPulseHeight' = FreshSortitionPulseSlot",
            "ProposalRandomnessRedrawsUsed < MaxRandomnessRedraws",
        ),
    )
    # The model has no missing-pulse terminal and no slot other than the derived one:
    # every registration, the Confirmation request included, freezes
    # FreshSortitionPulseSlot, and EpochLengthBlocks is a declared constant.
    for retired in (
        "PulseUnavailable",
        "FailSortitionPulseUnavailable",
        "' = height + SortitionPulseDelayBlocks",
    ):
        if retired in model:
            raise RuntimeError(
                f"{model_path}: the retired missing-pulse or unaligned-slot model returned: "
                f"{retired!r}"
            )
    slot_assignments = sorted(set(re.findall(
        r"(?:sortition|confirmation)PulseHeight' = ([A-Za-z]+)", model
    )))
    if (slot_assignments != [
            "FreshSortitionPulseSlot", "None", "confirmationPulseHeight", "sortitionPulseHeight"]
            or "sortitionPulseHeight' = None" in model
            or "sortitionPulseHeight' = confirmationPulseHeight" in model
            or "confirmationPulseHeight' = sortitionPulseHeight" in model
            or model.count("sortitionPulseHeight' = FreshSortitionPulseSlot") != 4
            or model.count("confirmationPulseHeight' = FreshSortitionPulseSlot") != 1
            or len(re.findall(r"(?m)^    EpochLengthBlocks,$", model)) != 1):
        raise RuntimeError(
            f"{model_path}: every modeled sortition slot must be the derived native pulse slot"
        )
    if "ConstructCertificate ==" in model:
        raise RuntimeError(
            f"{model_path}: certificate construction remains a separately schedulable action"
        )
    model_config_path = "formal/sora_parliament/SoraParliamentV1.cfg"
    model_config = read(model_config_path)
    if len(re.findall(r"(?m)^[ \t]*EpochLengthBlocks = 3[ \t]*$", model_config)) != 1:
        raise RuntimeError(
            f"{model_config_path}: the modeled epoch length must be bound exactly once as "
            "EpochLengthBlocks = 3"
        )
    require_all(
        model_config_path,
        model_config,
        (
            "SortitionPulseDelayBlocks = 1",
            "MaxSortitionRetries = 2",
            "MaxRandomnessRedraws = 2",
            "MaxConcurrentReservations = 2",
            "ReservationIds = {Reservation0, Reservation1, Reservation2}",
            "FirstConflictingReservation = Reservation0",
            "SecondConflictingReservation = Reservation1",
            "OpeningBlocks = 2",
            "RegistrationBlocks = 4",
            "SurvivorBlocks = 3",
            "CommitmentBlocks = 2",
            "MaxCorpusEntries = 3",
            "FindingBlocks = 2",
            "SeatedAssignments = {Seat0, Seat1}",
            "FirstAssignment = Seat0",
            "SecondAssignment = Seat1",
            "FindingRoots = {Finding0, Finding1}",
            "ObjectiveBoundedSortitionRetries",
            "ProposalWideRandomnessRedrawBudget",
            "HiddenElectorateCapacityConsumesNoPulse",
            "TimedOvnReservationSafety",
            "RejectedReservationDoesNotLeak",
            "TimedOvnReservationAuditShape",
            "AuthorityBoundImmutableMemberRecords",
            "PublicFindingQuorumBinding",
            "ExactPublicFindingDeadline",
            "PhaseCapacity",
            "BoundedOpeningWindow",
            "AtomicPolicyConfirmationCapacity",
            "CertificateBindsApprovedResult",
            "ExactHeightCasEnactment",
            "NoResultTerminalization",
        ),
    )
    expected_invariants = (
        "TypeOK",
        "ProposalWideRandomnessRedrawBudget",
        "FuturePulseSortition",
        "ObjectiveBoundedSortitionRetries",
        "HiddenElectorateCapacityConsumesNoPulse",
        "NativeSortitionPulseSlots",
        "StrictlyIncreasingGenerationSlots",
        "FrozenSortitionRequestSlot",
        "ExactPulseWaitIsGovernanceLocal",
        "TimedOvnReservationSafety",
        "RejectedReservationDoesNotLeak",
        "TimedOvnReservationAuditShape",
        "SimultaneousInitialDraw",
        "AuthorityBoundImmutableMemberRecords",
        "PublicFindingQuorumBinding",
        "ExactPublicFindingDeadline",
        "ExactBallotSchedule",
        "PhaseCapacity",
        "ExactPhaseBoundaries",
        "ObjectiveReleaseAvailability",
        "BoundedOpeningWindow",
        "FreshRetrySessions",
        "AtomicPolicyConfirmationCapacity",
        "NoPlaintextOrFallback",
        "CertificateBindsApprovedResult",
        "ExactHeightCasEnactment",
        "CertifiedCannotPassDueHeight",
        "NoResultTerminalization",
    )
    configured_invariants = tuple(
        line.strip()
        for line in section(
            model_config,
            "INVARIANTS\n",
            "\nCHECK_DEADLOCK FALSE",
            model_config_path,
        ).splitlines()
        if line.strip()
    )
    if configured_invariants != expected_invariants:
        raise RuntimeError(
            f"{model_config_path}: invariant block mismatch: "
            f"expected {expected_invariants!r}, found {configured_invariants!r}"
        )
    expected_properties = (
        "AwaitingPulseLeavesOnlyByExactConsumption",
        "SortitionSlotNeverChangesAfterRegistration",
    )
    configured_properties = tuple(
        line.strip()
        for line in section(
            model_config, "\nPROPERTIES\n", "\nINVARIANTS\n", model_config_path
        ).splitlines()
        if line.strip()
    )
    if configured_properties != expected_properties:
        raise RuntimeError(
            f"{model_config_path}: property block mismatch: "
            f"expected {expected_properties!r}, found {configured_properties!r}"
        )
    for invariant in (*expected_invariants, *expected_properties):
        declaration_count = len(
            re.findall(rf"(?m)^{re.escape(invariant)}[ \t]*==", model)
        )
        if declaration_count != 1:
            raise RuntimeError(
                f"{model_path}: invariant {invariant!r} must be declared exactly once; "
                f"found {declaration_count}"
            )

    lifecycle_world_path = "crates/iroha_core/src/smartcontracts/isi/world.rs"
    lifecycle_world = read(lifecycle_world_path)
    global_beacon_finalize = section(
        lifecycle_world,
        "                Action::FinalizeGlobalBeaconKey => {",
        "                Action::InstallParliamentTleKey => {",
        lifecycle_world_path,
    )
    require_all(
        lifecycle_world_path,
        global_beacon_finalize,
        (
            "norito::decode_canonical::<",
            "FinalizedGlobalThresholdBeaconKeySessionRecordV1,",
            "record.session.network_id != certificate.network_id",
            "record.activated_at_height.is_some()",
            "record.retired_at_height.is_some()",
            "validator_committee::validate_beacon_finalization(",
            "if bootstrap {",
            "record.activate(next_height)",
            "global_beacon_active_session.insert(",
        ),
    )
    for conflated_binding in (
        "record.session.roster_hash != certificate.roster_hash",
        "record.session.committee_size != certificate.committee_size",
    ):
        if conflated_binding in global_beacon_finalize:
            raise RuntimeError(
                f"{lifecycle_world_path}: global-beacon target DKG roster was conflated "
                f"with block-height authorization: {conflated_binding!r}"
            )
    lifecycle_model_path = "crates/iroha_data_model/src/isi/consensus_keys.rs"
    for path, source in ((lifecycle_world_path, lifecycle_world),
                         (lifecycle_model_path, read(lifecycle_model_path))):
        for retired in ("Action::InstallGlobalBeaconKey", "RetireGlobalBeaconKey"):
            if retired in source:
                raise RuntimeError(f"{path}: standalone beacon rotation remains: {retired}")

    committee_path = "crates/iroha_core/src/state/validator_committee.rs"
    committee = read(committee_path)
    require_beacon_finalization_roster(committee)
    require_validator_committee_boundary(committee)

    certificate_state_path = "crates/iroha_core/src/state.rs"
    certificate_state = read(certificate_state_path)
    certificate_preimage = section(
        certificate_state,
        "pub fn threshold_key_lifecycle_certificate_preimage_v1(",
        "pub(crate) fn threshold_key_lifecycle_roster_v1(",
        certificate_state_path,
    )
    require_all(
        certificate_state_path,
        certificate_preimage,
        (
            "let public_state_len = u64::try_from(certificate.public_state.len())",
            "let public_state_hash = Hash::new(&certificate.public_state);",
            "preimage.extend_from_slice(&public_state_len.to_be_bytes());",
            "preimage.extend_from_slice(public_state_hash.as_ref());",
        ),
    )

    beacon_producer = read(BEACON_PRODUCER_PATH)
    require_parliament_beacon_requirement(
        read(EPOCH_BEACON_PATH), beacon_producer, read(BEACON_READINESS_PATH)
    )
    require_sumeragi_parliament_isolation(sumeragi_sources())
    require_parliament_pulse_isolation_evidence(
        read(BEACON_EXECUTION_TESTS_PATH),
        read(RESTORE_TESTS_PATH),
        read(SORTITION_ISI_TESTS_PATH),
        read(MUTATION_GATE_PATH),
        read(SUMERAGI_SPEC_PATH),
    )
    beacon_state_path = "crates/iroha_core/src/beacon.rs"
    beacon_state = read(beacon_state_path)
    require_encrypted_beacon_dkg_source(
        read("crates/iroha_data_model/src/consensus.rs"), beacon_state
    )
    require_signed_deferred_authority_and_native_fees(
        read('crates/iroha_core/src/validation_fee.rs'),
        read('crates/iroha_core/src/deferred_authority.rs'),
        read('crates/iroha_core/src/retail_fee.rs'),
        read('crates/iroha_core/src/smartcontracts/isi/asset.rs'),
        read('crates/iroha_core/src/tx.rs'),
        read('crates/iroha_core/src/lib.rs'),
        read('crates/iroha_core/src/tx/authority_admission.rs'),
    )
    require_beacon_parliament_pulse_fixtures(
        beacon_state,
        read("crates/iroha_core/src/beacon/tests.rs"),
        read("crates/iroha_core/src/state/tests.rs"),
        beacon_producer,
        read(BEACON_PRODUCER_TESTS_PATH),
        read(BEACON_EXECUTION_TESTS_PATH),
    )
    require_native_beacon_pulse_application(
        read("crates/iroha_core/src/block.rs"),
        read(NATIVE_HEADER_SOURCE_PATH),
        read(SCHEDULE_EXECUTION_PATH),
    )

    for declaration in ("SPECIFICATION Spec", "INVARIANTS", "CHECK_DEADLOCK FALSE"):
        declaration_count = model_config.count(declaration)
        if declaration_count != 1:
            raise RuntimeError(
                f"{model_config_path}: {declaration!r} must appear exactly once; "
                f"found {declaration_count}"
            )

    workflow_path = ".github/workflows/pr.yml"
    workflow = read(workflow_path)
    formal_job = section(
        workflow,
        "  formal_models:\n",
        "\n  sora_parliament_lifecycle:\n",
        workflow_path,
    )
    require_all(
        workflow_path,
        formal_job,
        (
            '"$invocation_root/artifacts/formal/sora_parliament/inputs"',
            "SORA_PARLIAMENT_FORMAL_EVIDENCE_DIR=%s",
            'install -m 600 -- "$model_source" "$model_input"',
            'install -m 600 -- "$config_source" "$config_input"',
            '"schema": "iroha.sora_parliament.formal_run.v2"',
            '"source_commit": source_commit',
            '"successful": source_status == 0 and model_status == 0',
            '"jar_sha256": digest(jar_name)',
            '**evidence(model_name, "inputs/SoraParliamentV1.tla")',
            '**evidence(config_name, "inputs/SoraParliamentV1.cfg")',
            '"size_bytes": item.stat().st_size',
            'source_status_evidence["exit_status"] = source_status',
            'model_status_evidence["exit_status"] = model_status',
            '2>&1 | tee "$source_contract_log"',
            '-config "$config_input"',
            '"$model_input" 2>&1 | tee "$tlc_log"',
            'printf \'%s\\n\' "$tlc_status" > "$tlc_status_path"',
            "Validate SORA Parliament formal evidence closure",
            'if document.get("source_commit") != expected_commit:',
            'if entry.get("sha256") != hashlib.sha256(payload).hexdigest():',
            "name: sora-parliament-formal-pr",
            "path: ${{ steps.formal_layout.outputs.artifact_root }}/formal/sora_parliament",
            "if-no-files-found: error",
        ),
    )
    for status_capture in (
        'source_contract_status="${PIPESTATUS[0]}"',
        'tlc_status="${PIPESTATUS[0]}"',
    ):
        if formal_job.count(status_capture) != 1:
            raise RuntimeError(
                f"{workflow_path}: Parliament formal job must contain exactly one "
                f"{status_capture!r}"
            )
    if formal_job.count("name: sora-parliament-formal-pr") != 1:
        raise RuntimeError(
            f"{workflow_path}: Parliament formal artifact name must appear exactly once"
        )

    for spec_path in ("specs/governance_pipeline.md", "specs/governance_api.md"):
        spec = read(spec_path)
        folded = " ".join(spec.casefold().split())
        for retired in (
            "proposal-time JIT",
            "proposal-time Parliament snapshot",
            "Proposal-backed PLAIN",
        ):
            if retired.casefold() in folded:
                raise RuntimeError(f"{spec_path}: retired Parliament wording {retired!r}")
        for required in (
            "rollback-isolated",
            "ExecutionFailed",
            "ParliamentAutomaticExecutionOutcomeV1",
            "opening_phase_blocks",
            "parliament_sortition_pulse_delay_blocks",
            "ConsumeSortitionPulseBatch",
            "BeginInvitationAcceptance",
            "FailBodyElectionNoRoster",
            "SealBodyRoster",
            "RecordAttemptAbsence",
            "EndorsePublicFinding",
            "ceil(2 * original_seats / 3)",
            "endorsing_assignments",
            "parliament_public_finding_phase_blocks",
            "FailPublicFindingNoResult",
            "ParliamentNoResultKindV1",
            "parliament_private_ballot_design.md",
        ):
            if required.casefold() not in folded:
                raise RuntimeError(
                    f"{spec_path}: missing automatic execution contract wording {required!r}"
                )

    telemetry_spec_path = "specs/telemetry.md"
    telemetry_spec = read(telemetry_spec_path)
    require_all(
        telemetry_spec_path,
        telemetry_spec,
        (
            "governance_parliament_transitions_total{transition}",
            "governance_parliament_no_result_total{class}",
            "governance_parliament_attempts_by_status{status}",
            "governance_parliament_attempts_by_stage{stage}",
            "ParliamentNoResultKindV1",
            "public_finding_quorum_unreachable",
            "public_finding_deadline_expired",
            "sortition_retries_exhausted",
            "confirmation_jury_capacity_unavailable",
            "never use proposal, governance-attempt, body, ballot, assignment, pulse,",
        ),
    )

    model_readme_path = "formal/sora_parliament/README.md"
    model_readme = " ".join(read(model_readme_path).split())
    require_all(
        model_readme_path,
        model_readme,
        (
            "mathematically irreversible splits",
            "permissionless caller eventually submitting the deadline trigger",
            "post-deadline non-response rejection",
            "empty or live electorate below three",
            "without revealing or consuming a pulse",
            "Policy binding, Confirmation requirement, and Confirmation request all",
            "same transition commits the Policy binding and Confirmation requirement",
            "one proposal-wide redraw budget",
            "successor governance attempt's first sortition",
            "Exact request/session transport replays are state-idempotent",
            "required Confirmation draw at an already exhausted ceiling fails closed",
        ),
    )
    pipeline_spec = read("specs/governance_pipeline.md")
    require_all(
        "specs/governance_pipeline.md",
        pipeline_spec,
        (
            "Coercion-Resistant Voting via Anamorphic",
            "10.1145/3750555.3811888",
            "Timed OVN neither implements nor",
        ),
    )

    print("SORA Parliament source/model contract: ok")
    return 0


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    try:
        raise SystemExit(main())
    except RuntimeError as error:
        print(f"error: {error}", file=sys.stderr)
        raise SystemExit(1) from error
