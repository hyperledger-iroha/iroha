#!/usr/bin/env python3
"""Compare the worker's compiled heap requests with the typed model for every shape.

Prerequisites: Python 3.11+, macOS or Linux on the worker's architecture, a finished
canonical worker, and one public valid fixture directory of the canonical campaign.
Nothing is built. Each run is a fresh supervised worker, and only --output is written.

A shape is the number of seats, the number of required bodies and the width of the
frozen bond. `synthesize` writes the canonical context of any shape and recomputes
every derived field, so the worker checks it completely. Its stamp then fails, because
a stamp binds the context. Up to that refusal the worker has made every request that
depends on the policy, and it recorded each one. After it, requests depend on the
number of seats only, which the valid fixtures cover (`parliament_ballot_worker_obligations.py`).

    parliament_ballot_worker_shapes.py --worker W --fixture DIR --output NEW_FILE
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass, replace
from functools import cache
import hashlib
from pathlib import Path
import tempfile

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
        if int.from_bytes(amount[:4], "little") != len(amount) - 4 or signed(value) != amount[4:]:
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


def words(requests: list[allocations.Request]) -> bytes:
    """The journal that these requests leave: the size above the logarithm of the alignment."""
    return b"".join((size << 8 | align.bit_length() - 1).to_bytes(8, "little") for _, size, align in requests)


def difference(journal: bytes, wanted: list[allocations.Request]) -> str | None:
    """Name the first request in which a journal leaves the model."""
    if journal == words(wanted):
        return None
    found = probe.read_journal(journal)
    for index, (name, size, align) in enumerate(wanted):
        if index >= len(found) or found[index] != (size, align):
            got = found[index] if index < len(found) else "the end"
            return f"request {index} ({name}) is {got} and not {(size, align)}"
    return f"{len(found) - len(wanted)} requests follow the modeled sequence, first {found[len(wanted)]}"


def sweep(worker: Path, fixture: Path, timeout: float) -> dict:
    """Run every shape once and keep the digest of each journal."""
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
            rows.append({"shape": list(shape), "context_sha256": probe.digest(context),
                         "journal_sha256": probe.digest(journal), "native_charged_bytes": report["native_charged_bytes"],
                         "difference": difference(journal, allocations.requests(*shape, "stamp"))})
    if worker.read_bytes() != program:
        raise ValueError("worker changed during the sweep")
    return {"schema": "parliament-ballot-worker-shapes-v1", "worker_sha256": probe.digest(program),
            "base_context_sha256": probe.digest(original), "rows": rows}


def check(data: dict, worker_sha256: str, original: bytes) -> dict:
    """Recompute every context and expected journal and require the recorded digests."""
    if data["worker_sha256"] != worker_sha256 or data["base_context_sha256"] != probe.digest(original):
        raise ValueError("shapes of another worker or fixture")
    base, rows = Context.read(original), {tuple(row["shape"]): row for row in data["rows"]}
    if rows.keys() != set(shapes()) or len(rows) != len(data["rows"]):
        raise ValueError("the sweep does not cover every shape once")
    for shape, row in rows.items():
        if row["context_sha256"] != probe.digest(synthesize(base, shape).write()):
            raise ValueError(f"shape {shape} ran on another context")
        if row["journal_sha256"] != probe.digest(words(allocations.requests(*shape, "stamp"))):
            raise ValueError(f"shape {shape}: {row['difference'] or 'journal differs from the model'}")
    return {"shapes": len(rows), "largest_native_charge_bytes": max(row["native_charged_bytes"] for row in rows.values())}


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
