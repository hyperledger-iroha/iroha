#!/usr/bin/env python3
"""Compare the compiled requests with the model along the roster and policy axes.

Prerequisites: Python 3.11+, macOS or Linux on the worker's architecture, a finished
canonical worker, and one public valid fixture directory of the canonical campaign.
Nothing is built. Each run is a fresh supervised worker, and only --output is written.

A shape is the number of seats, the number of required bodies and the width of the
frozen bond. `synthesize` writes the canonical context of any shape and recomputes
every derived field, so the worker checks it completely. Its stamp then fails, because
a stamp binds the context. Up to that refusal the worker has made every request that
depends on the policy, and it recorded each one. After it, requests depend on the
number of seats only. The full proof is exercised at three roster sizes.

    parliament_ballot_worker_shapes.py --worker W --fixture DIR --output NEW_FILE
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass, replace
from functools import cache
import hashlib
from pathlib import Path
import tempfile
import json
import subprocess

if __package__:
    from . import (check_parliament_ballot_canonical_resources as probe,
                   parliament_ballot_worker_allocations as allocations)
else:
    import check_parliament_ballot_canonical_resources as probe
    import parliament_ballot_worker_allocations as allocations

HEADER = 40
P16 = b"PARL-SHAKE-V1\0\0\0"  # The construction domain of every transcript frame.
JURIES = (8, 9)  # PolicyJury and ConfirmationJury, the only bodies with anonymous ballots.
Shape = tuple[int, int, int, int]


def length(value: int) -> bytes:
    """Minimal unsigned LEB128 field length."""
    out = bytearray()
    while value >= 0x80:
        out.append(value & 0x7F | 0x80)
        value >>= 7
    return bytes(out + bytes([value]))


def split(record: bytes) -> list[bytes]:
    """The fields of one positional record. Refuses a length that is not minimal."""
    fields, at = [], 0
    while at < len(record):
        size = shift = 0
        start = at
        while True:
            if at == len(record) or shift >= 64:
                raise ValueError("unterminated or oversized field length")
            byte = record[at]
            at += 1
            size |= (byte & 0x7F) << shift
            shift += 7
            if byte < 0x80:
                break
        if record[start:at] != length(size) or at + size > len(record):
            raise ValueError("record has a noncanonical field length")
        fields.append(record[at:at + size])
        at += size
    return fields


def join(fields: list[bytes]) -> bytes:
    """Encode one positional record."""
    return b"".join(length(len(field)) + field for field in fields)


def sequence(payload: bytes) -> list[bytes]:
    """The items of a vector: a u64 count and one field for each item."""
    if len(payload) < 8:
        raise ValueError("missing sequence count")
    items = split(payload[8:])
    if len(items) != int.from_bytes(payload[:8], "little"):
        raise ValueError("sequence count differs from its items")
    return items


@cache
def _table() -> tuple[int, ...]:
    table = []
    for value in range(256):
        for _ in range(8):
            value = value >> 1 ^ (0xC96C5795D7870F42 if value & 1 else 0)
        table.append(value)
    return tuple(table)


def crc64(data: bytes) -> int:
    """CRC-64/XZ, the payload checksum of a frame."""
    table, value = _table(), (1 << 64) - 1
    for byte in data:
        value = table[(value ^ byte) & 0xFF] ^ value >> 8
    return value ^ (1 << 64) - 1


def frame(kind: str, payload: bytes) -> bytes:
    """The canonical frame of a data-model value: compact lengths and no padding."""
    name = f"iroha_data_model::governance::anonymous_ballot::{kind}"
    schema = hashlib.sha256(b"norito:v1:type-name\0" + name.encode()).digest()[:16]
    return (b"NRT0\0\0" + schema + b"\0" + len(payload).to_bytes(8, "little")
            + crc64(payload).to_bytes(8, "little") + b"\2" + payload)


def digest(tag: bytes, *fields: bytes) -> bytes:
    """SHA3-512 of a transcript frame whose first field is the construction domain."""
    parts = [len(tag).to_bytes(2, "little"), tag, (1 + len(fields)).to_bytes(2, "little")]
    for field in (P16, *fields):
        parts += [len(field).to_bytes(4, "little"), field]
    return hashlib.sha3_512(b"".join(parts)).digest()


@dataclass(frozen=True)
class Context:
    """One authenticated ballot context, with its policy still split into fields."""
    body: bytes
    proposal: bytes
    body_digest: bytes
    commitments: tuple[bytes, ...]
    profile: bytes
    policy: tuple[bytes, ...]

    @classmethod
    def read(cls, raw: bytes) -> "Context":
        """Parse a canonical context and require that `write` gives the same bytes."""
        body, proposal, body_digest, _, _, listed, profile, policy, _ = split(raw[HEADER:])
        found = cls(body, proposal, body_digest, tuple(sequence(listed)), profile, tuple(split(policy)))
        if found.write() != raw:
            raise ValueError("fixture context is not the canonical frame of its fields")
        return found

    def write(self) -> bytes:
        """Encode the context with all derived fields."""
        roster, seats = b"".join(self.commitments), len(self.commitments).to_bytes(2, "little")
        policy = join(list(self.policy))
        listed = len(self.commitments).to_bytes(8, "little") + join(list(self.commitments))
        return frame("AuthenticatedBallotContextV1", join([
            self.body, self.proposal, self.body_digest,
            digest(b"PARL/LIST/v1", self.body_digest, seats, roster),
            seats, listed, self.profile, policy,
            digest(b"PARL/POLICY/v1", frame("FrozenBallotPolicyV1", policy))]))

    @property
    def shape(self) -> Shape:
        """Seats, bodies, encoded bond bytes and native bond limbs."""
        amount = split(split(self.policy[2])[4])[0]
        value = int.from_bytes(amount[4:], "little")
        if not 0 < value < 1 << 128 or int.from_bytes(amount[:4], "little") != len(amount) - 4 or signed(value) != amount[4:]:
            raise ValueError("bond is not a positive minimal integer")
        return len(self.commitments), len(sequence(self.policy[1])), len(amount) - 4, -(-value.bit_length() // 64)


def signed(value: int) -> bytes:
    """Minimal little-endian two's complement of a positive integer."""
    return value.to_bytes(value.bit_length() // 8 + 1, "little")


def bond(width: int, limbs: int) -> int:
    """The largest bond with this encoded and native width."""
    if limbs not in allocations.bond_limbs(width):
        raise ValueError("impossible bond width")
    return min((1 << (8 * width - 1)) - 1, (1 << (64 * limbs)) - 1)


def synthesize(base: Context, shape: Shape) -> Context:
    """The context of another shape for the same body, proposal, profile and limits."""
    seats, bodies, width, limbs = shape
    if seats not in allocations.SEATS or bodies not in allocations.BODIES:
        raise ValueError("shape is not admitted")
    # Any strictly increasing values are a list. The digest binds them.
    commitments = tuple(index.to_bytes(4, "big") + hashlib.sha512(index.to_bytes(4, "big")).digest() + bytes(60)
                        for index in range(1, seats + 1))
    kinds = [kind for kind in range(10) if kind not in JURIES][:bodies - 2] + list(JURIES)
    required = [join([kind.to_bytes(4, "little"), int(kind in JURIES).to_bytes(4, "little"),
                      (1000).to_bytes(2, "little"), bytes(2)]) for kind in kinds]
    sortition = split(base.policy[2])
    amount = signed(bond(width, limbs))
    sortition[4] = join([len(amount).to_bytes(4, "little") + amount, bytes(4)])
    policy = list(base.policy)
    policy[1] = len(required).to_bytes(8, "little") + join(required)
    policy[2] = join(sortition)
    return replace(base, commitments=commitments, policy=tuple(policy))


def shapes() -> list[Shape]:
    """Every list size with one policy, then every policy with the smallest and largest list."""
    policies = [(bodies, width, limbs) for bodies in allocations.BODIES for width in allocations.BOND
                for limbs in allocations.bond_limbs(width)]
    widest = policies[-1]
    return ([(seats, *widest) for seats in allocations.SEATS]
            + [(seats, *policy) for seats in (allocations.SEATS[0], allocations.SEATS[-1])
               for policy in policies if policy != widest])


def replay_child(raw: dict, case: probe.Case) -> subprocess.CompletedProcess:
    """Derive the supervisor verdict again, including the exclusive fatal channel."""
    child = subprocess.CompletedProcess([], raw["raw_exit"], raw["raw_stdout"], raw["raw_stderr"])
    result = probe.supervisor.finish(child, bytes.fromhex(raw["fatal_control_hex"]), sum(case.lengths))
    if json.dumps(raw, sort_keys=True) != json.dumps(result.supervisor_evidence, sort_keys=True):
        raise ValueError("supervisor record differs from raw child output and control page")
    return result


def input_lifetimes(journal: bytes, case: probe.Case) -> None:
    """Check the initial to_vec copies and their explicit drops around the entire verification."""
    if len(journal) > probe.JOURNAL_BYTES or len(journal) % probe.EVENT.size:
        raise ValueError("invalid input journal length")
    events = list(probe.EVENT.iter_unpack(journal))
    # Empty slices have no allocation. A rejected reservation never activates routing.
    sizes = [] if case.code == 2 else [size for size in case.lengths if size]
    if not sizes:
        if events and case.code == 2:
            raise ValueError("input allocation before reservation")
        return
    count = len(sizes)
    copies = events[:count]
    if (len(events) < 2 * count or [word for word, _ in copies] != [size << 8 for size in sizes]
            or any(offset & 1 for _, offset in copies)):
        raise ValueError("journal does not begin with the exact input copies")
    owners = {offset for _, offset in copies}
    # Matching the last two events alone would allow a free and a same-size
    # reallocation at the original offset in the middle of the call.
    if (len(owners) != count or any((location & ~1) in owners for _, location in events[count:-count])
            or events[-count:] != [(word, offset | 1) for word, offset in reversed(copies)]):
        raise ValueError("input owners did not survive verification in drop order")


def difference(journal: bytes, wanted: list[allocations.Request]) -> str | None:
    """Name the first request in which a journal leaves the model."""
    found = probe.read_journal(journal)
    for index, (name, size, align) in enumerate(wanted):
        if index >= len(found) or found[index] != (size, align):
            got = found[index] if index < len(found) else "the end"
            return f"request {index} ({name}) is {got} and not {(size, align)}"
    if len(found) == len(wanted):
        return None
    return f"{len(found) - len(wanted)} requests follow the modeled sequence, first {found[len(wanted)]}"


def sweep(worker: Path, fixture: Path, timeout: float) -> dict:
    """Retain replayable allocator traces and raw results for the scheduled shape sweep."""
    manifest = probe.strict_json((fixture / "manifest.json").read_text())
    envelope, original = ((fixture / name).read_bytes() for name in ("envelope.norito", "context.norito"))
    probe.validate_fixture(manifest, envelope, original)
    base, program = Context.read(original), worker.read_bytes()
    rows = []
    with tempfile.TemporaryDirectory(dir=worker.parent) as scratch:
        paths = {name: Path(scratch) / name for name in ("envelope", "context", "journal")}
        paths["envelope"].write_bytes(envelope)
        for shape in shapes():
            context = synthesize(base, shape).write()
            paths["context"].write_bytes(context)
            paths["journal"].unlink(missing_ok=True)
            case = probe.Case("shape", envelope, context, (), 1, "rejected", "stamp")
            result = probe.supervisor.run(
                [str(worker.resolve()), str(paths["envelope"]), str(paths["context"]), "--network", manifest["network_id"],
                 "--body", manifest["body_instance_id"], "--journal", str(paths["journal"])],
                input_bytes=sum(case.lengths), timeout=timeout)
            report, journal = probe.validate(case, result), paths["journal"].read_bytes()
            probe.validate_journal(report, journal)
            input_lifetimes(journal, case)
            rows.append({"shape": list(shape), "context_sha256": probe.digest(context),
                         "journal_sha256": probe.digest(journal), "journal_hex": journal.hex(),
                         "supervisor": result.supervisor_evidence,
                         "difference": difference(journal, allocations.requests(*shape, "stamp"))})
    if worker.read_bytes() != program:
        raise ValueError("worker changed during the sweep")
    return {"schema": "parliament-ballot-worker-shapes-v1", "worker_sha256": probe.digest(program),
            "base_context_sha256": probe.digest(original), "envelope_sha256": probe.digest(envelope), "rows": rows}


def check(data: dict, worker_sha256: str, original: bytes, envelope: bytes) -> dict:
    """Rebuild each stamp refusal and independently replay the raw lifetime trace."""
    if (data["schema"] != "parliament-ballot-worker-shapes-v1" or data["worker_sha256"] != worker_sha256
            or data["base_context_sha256"] != probe.digest(original)
            or data["envelope_sha256"] != probe.digest(envelope)):
        raise ValueError("shapes of another worker or fixture")
    base = Context.read(original)
    rows = {tuple(row["shape"]): row for row in data["rows"]}
    if (rows.keys() != set(shapes()) or len(rows) != len(data["rows"])
            or any(type(n) is not int for shape in rows for n in shape)):
        raise ValueError("the sweep does not cover every scheduled shape once")
    max_prefix = max_total = max_stack = max_native = native_samples = 0
    for shape, row in rows.items():
        context = synthesize(base, shape).write()
        if row["context_sha256"] != probe.digest(context):
            raise ValueError(f"shape {shape} ran on another context")
        case = probe.Case("shape", envelope, context, (), 1, "rejected", "stamp")
        report = probe.validate(case, replay_child(row["supervisor"], case))
        journal = bytes.fromhex(row["journal_hex"])
        if probe.digest(journal) != row["journal_sha256"]:
            raise ValueError(f"shape {shape}: changed journal")
        probe.validate_journal(report, journal)
        input_lifetimes(journal, case)
        found = difference(journal, allocations.requests(*shape, "stamp"))
        if found is not None or row["difference"] is not None:
            raise ValueError(f"shape {shape}: {found or 'inconsistent difference'}")
        max_prefix = max(max_prefix, report["arena_max_block_end"])
        max_total = max(max_total, report["arena_total_block_bytes"])
        max_stack = max(max_stack, report["stack_observed_bytes"])
        # validate_journal accepts a pair of absent counters on platforms
        # without the observer. Keep that distinct from an observed zero.
        if report.get("native_malloc_bytes") is not None:
            native_samples += 1
            max_native = max(max_native, report["native_malloc_bytes"] + report["native_mapping_bytes"])
    return {"shapes": len(rows), "largest_stamp_prefix_bytes": max_prefix,
            "largest_stamp_total_block_bytes": max_total, "largest_stamp_stack_sample_bytes": max_stack,
            "stamp_native_observations": native_samples,
            "largest_stamp_native_bytes": max_native if native_samples else None,
            "all_shape_combinations_observed": False}


def main(argv: list[str] | None = None) -> int:
    """Run the sweep. Exit 1 when a compiled sequence differs from the model."""
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--fixture", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=60)
    args = parser.parse_args(argv)
    result = sweep(args.worker, args.fixture, args.timeout)
    probe.save_json(args.output, result)
    differing = [row for row in result["rows"] if row["difference"]]
    print(f"{len(result['rows'])} shapes, {len(differing)} differ", *(row["difference"] for row in differing[:3]), sep="\n")
    return int(bool(differing))


if __name__ == "__main__":
    raise SystemExit(main())
