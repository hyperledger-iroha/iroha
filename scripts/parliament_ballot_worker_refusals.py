#!/usr/bin/env python3
"""Exercise canonical refusal boundaries without changing the primary or cold samples.

Use --worker on a finished mode after the primary instrumented campaign.
Each control derives from the checked input pair and the checked
allocator journal of an accepted or late-invalid call. All child evidence is retained.
"""
from __future__ import annotations

import argparse
from pathlib import Path

if __package__:
    from . import check_parliament_ballot_canonical_resources as probe
    from . import parliament_ballot_worker_shapes as wire
    from .parliament_ballot_arena_model import block_bytes
    from .parliament_ballot_envelope_accounting import PROOF
else:
    import check_parliament_ballot_canonical_resources as probe
    import parliament_ballot_worker_shapes as wire
    from parliament_ballot_arena_model import block_bytes
    from parliament_ballot_envelope_accounting import PROOF


# Index of the fixed-width digest in AuthenticatedBallotContextV1.
# derive_checked compares these in order before computing the scope.
DIGEST_FIELDS = {"body_digest": 2, "list_digest": 3, "policy_hash": 8}


def semantic_cases(original: probe.Case) -> tuple[probe.Case, ...]:
    """Derive single-field refusals independently of heap limits and journals."""
    envelope, context = original.envelope, original.context
    if original.code != 0 or original.stage != "complete" or not envelope or not context:
        raise ValueError("expected an accepted whole input")

    def change(field: bytes) -> bytes:
        return bytes([field[0] ^ 1]) + field[1:]

    def encode(network: bytes, ballot: list[bytes]) -> bytes:
        return wire.frame("AnonymousBallotEnvelopeV1", wire.join([network, wire.join(ballot)]))

    network, record = wire.split(envelope[wire.HEADER:])
    ballot = wire.split(record)
    fields = wire.split(context[wire.HEADER:])
    if (len(network) != 32 or len(ballot) != 7 or len(ballot[4]) != 64 or len(ballot[6]) != PROOF or len(fields) != 9
            or any(len(fields[i]) != 64 for i in DIGEST_FIELDS.values()) or encode(network, ballot) != envelope
            or wire.frame("AuthenticatedBallotContextV1", wire.join(fields)) != context):
        raise ValueError("expected canonical V1 framing")
    # A new checksum on each frame lets the worker reach the semantic check.
    wrong_profile = ballot.copy()
    wrong_profile[4] = change(ballot[4])
    mismatches = []
    for name, index in DIGEST_FIELDS.items():
        modified = fields.copy()
        modified[index] = change(fields[index])
        wrong = wire.frame("AuthenticatedBallotContextV1", wire.join(modified))
        mismatches.append(probe.Case(f"bad_{name}", envelope, wrong, (), 4, "worker_error", "context_check"))
    return (
        probe.Case("other_network", encode(change(network), ballot), context, (), 1, "rejected", "envelope_network"),
        probe.Case("other_profile", encode(network, wrong_profile), context, (), 1, "rejected", "envelope_profile"),
        *mismatches,
        # The exact-length type must refuse before stamp verification. Rebuild
        # all enclosing lengths and the checksum so only the field is invalid.
        *(probe.Case(name, encode(network, [*ballot[:6], proof]), context, (), 1, "rejected", "envelope_decode")
          for name, proof in (("short_proof", ballot[6][:-1]), ("long_proof", ballot[6] + b"\0"))),
    )


def heap_thresholds(original: probe.Case, journal: bytes, peak: int) -> list[int]:
    """Find every strict high-water mark of rounded live blocks, including both copies.

    A quota below a request's live sum can only reach that request when
    every prior sum fits. The fatal page identifies exhaustion and the debit,
    without identifying the failing request. Verify the full original first.
    """
    _, counters = probe.replay_journal(journal)
    wire.input_lifetimes(journal, original)
    live = 0
    thresholds = []
    for word, location in probe.EVENT.iter_unpack(journal):
        size, exponent = divmod(word, 256)
        block = block_bytes(size, 1 << exponent)
        live += -block if location & 1 else block
        if not thresholds or live > thresholds[-1]:
            thresholds.append(live)
    if (type(peak) is not int or peak != counters["arena_peak_block_bytes"]
            or len(thresholds) < 3 or thresholds[-1] != peak or live):
        raise ValueError("inconsistent original heap peak")
    return thresholds


def cases(original: probe.Case, journal: bytes, peak: int) -> tuple[probe.Case, ...]:
    """Rebuild all observable quota boundaries and the accepted input's semantic controls."""
    envelope, context = original.envelope, original.context
    if (original.name != "original" or original.options or not envelope or not context
            or (original.code, original.outcome, original.stage) not in
            ((0, "accepted", "complete"), (1, "rejected", "proof"))):
        raise ValueError("expected an accepted or late-invalid whole input")
    semantic = semantic_cases(original) if original.code == 0 else ()
    thresholds = heap_thresholds(original, journal, peak)
    names = ["short_envelope_copy", "short_context_copy",
             *(f"short_live_{limit}" for limit in thresholds[2:-1]), "short_peak"]
    heap = (
        *(probe.Case(name, envelope, context, ("--heap-limit", str(limit - 1)),
                     73, "resource_exhausted", None)
          for name, limit in zip(names, thresholds, strict=True)),
        probe.Case("exact_peak", envelope, context, ("--heap-limit", str(peak)),
                   original.code, original.outcome, original.stage),
    )
    if original.code == 1:
        return heap
    return (
        *heap,
        *semantic,
        # Both retrieval orders matter. A failed context read follows a successful
        # envelope read, but neither failure may enter the charged interval.
        *(probe.Case(f"{part}_{kind}", b"" if part == "envelope" else envelope,
                     b"" if part == "context" else context, (), 3, "input_error", stage, part)
          for part in ("envelope", "context")
          for kind, stage in (("missing", "staging_open"), ("directory", "staging_not_regular"))),
    )


def inputs(mode):
    """Bind every control to an original that passed campaign and journal replay."""
    for row in mode.campaign:
        if row["case"].name == "original":
            name = row["fixture"]
            manifest = mode.json(f"campaign/{name}/manifest.json")
            journal = row["journal"].read_bytes()
            yield name, manifest, journal, cases(row["case"], journal, row["report"]["arena_peak_block_bytes"])


def collect(mode) -> int:
    """Run all supplementary controls on the very same binary, preserving failures."""
    root = mode.directory / "refusals"
    worker = mode.directory / "canonical_resource_probe"
    root.mkdir(mode=0o700)
    failed = False
    for name, manifest, journal, controls in inputs(mode):
        folder = root / name
        folder.mkdir()
        for case in controls:
            if worker.read_bytes() != mode.worker:
                raise ValueError("worker changed before refusal control")
            result = probe.run_case(worker, folder / case.name, case, manifest, 120)
            if not result["pass"]:
                failed = True
            elif case.name == "exact_peak" and (folder / case.name / "journal.bin").read_bytes() != journal:
                failed = True
    if worker.read_bytes() != mode.worker:
        raise ValueError("worker changed during refusal controls")
    probe.save_json(root / "summary.json", {"worker_sha256": probe.digest(mode.worker),
                    "mode": mode.name, "pass": not failed, "profile_qualified": False})
    members = sorted(path for path in root.rglob("*") if path.is_file())
    (root / "SHA256SUMS").write_text("".join(
        f"{probe.digest(p.read_bytes())}  {p.relative_to(root)}\n" for p in members))
    return int(failed)


def main(argv: list[str] | None = None) -> int:
    """Select the matching campaign using the finished worker path."""
    if __package__:
        from . import parliament_ballot_worker_obligations as ledger
    else:
        import parliament_ballot_worker_obligations as ledger
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    args = parser.parse_args(argv)
    path = args.worker.resolve()
    if path.name != "canonical_resource_probe" or path.parent.name not in ledger.MODES:
        parser.error("expected a canonical worker in its mode directory")
    return collect(ledger.Mode(path.parents[1], path.parent.name))


if __name__ == "__main__":
    raise SystemExit(main())
