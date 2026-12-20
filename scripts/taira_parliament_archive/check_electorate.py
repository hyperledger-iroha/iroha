#!/usr/bin/env python3
"""Compare visible citizen registrations with the two original voter pools.

Offline aggregate diagnostic for the hash-pinned archive. Run after replay.py.
This checks recorded instructions, not a historical account permission proof.
No participant, transaction, individual amount or lookup key is printed.
"""
import argparse
import hashlib
import json
from pathlib import Path
import sys

PROOFS = (
    (1, 1, "0eb71c6a8e011f56350f8a4df34129d12657b5bee96b3ab08689cc00276cc2e7"),
    (2, 17890, "d05b0a0231fcaa20d00616b6c84fcd856908577eca482ab292a5d8a158096ed6"),
    (17891, 18071, "a99131c80bca3ab2222a0dd95e900742d86bf81fdb69084c7c58a10cafadad74"),
    (18072, 21446, "c358b6bd8f7d13769d50914a7e90430eaf28f6b786324709fb851a80a6e32c58"),
    (21447, 21669, "5515b180d423951db51dc50cb560f0bab52c81285ac94e4ae43c083ecebb2fc7"),
)
ROWS = "6e85553d96be09e874f2bbd9ab7a00d6cb39e14092143d7a9f2613936140bc07"
ADD = b"iroha.instruction.v1::governance::RegisterCitizen"
DROP = b"iroha.instruction.v1::governance::UnregisterCitizen"
PROPOSE = b"iroha.instruction.v1::governance::ProposeSccpRouteGovernance"
PERMISSION = b"CanProposeSccpRouteGovernance"


def require(condition):
    if not condition:
        raise ValueError("unrecognized original")


def bounded(path):
    require(not path.is_symlink() and path.is_file() and 0 < path.stat().st_size <= 8 << 20)
    with path.open("rb") as stream:
        data = stream.read((8 << 20) + 1)
    require(len(data) == path.stat().st_size <= 8 << 20)
    return data


def number(data):
    return int.from_bytes(data, "little")


def fields(data):
    """Only the compact field layout of the preauthenticated original frames."""
    items = []
    pos = 0
    while pos < len(data):
        size = 0
        for shift in (0, 7, 14, 21):
            part = data[pos]
            pos += 1
            size |= (part & 127) << shift
            if part < 128:
                require(shift == 0 or part != 0)
                break
        else:
            raise ValueError("length")
        require(pos + size <= len(data))
        items.append(data[pos:pos + size])
        pos += size
    return items


def only(data):
    value, = fields(data)
    return value


def vector(data):
    values = fields(data[8:])
    require(len(data) >= 8 and number(data[:8]) == len(values))
    return values


def blob(data):
    require(len(data) >= 8 and number(data[:8]) == len(data) - 8)
    return data[8:]


def payload(data):
    require(len(data) >= 40 and data[:6] == b"NRT0\0\0" and data[22] == 0 and data[39] == 2)
    require(number(data[23:31]) == len(data) - 40)
    return data[40:]


def bond(data):
    # Both original quantities have scale zero. BigInt always uses the fixed
    # four-byte length and minimal little-endian signed mantissa.
    integer, scale = fields(data)
    require(scale == bytes(4) and 4 < len(integer) <= 516 and number(integer[:4]) == len(integer) - 4)
    value = int.from_bytes(integer[4:], "little", signed=True)
    require(value > 0 and value.to_bytes((value.bit_length() + 8) // 8, "little", signed=True) == integer[4:])
    return value


def relevant(archive):
    for start, end, pin in PROOFS:
        digest = hashlib.sha256()
        selected = []
        for height in range(start, end + 1):
            data = bounded(archive / f"{height}.norito")
            digest.update(hashlib.sha256(data).digest())
            require(PERMISSION not in data)
            if height in (1, 17891, 21447) or ADD in data or DROP in data:
                require(len(selected) < 32)
                selected.append((height, data))
        require(digest.hexdigest() == pin)
        yield from selected


def instructions(height, raw):
    header, wire, _ = fields(payload(raw))
    require(number(fields(header)[0]) == height)
    block = blob(wire)
    require(block[0] == 1)
    _, body, result, _ = fields(payload(block[1:]))
    require(fields(body)[0] == header and result[0] == 1)
    inputs = vector(fields(body)[1])
    statuses = {}
    for event in vector(fields(only(result[1:]))[0]):
        tag = number(event[:4])
        if tag == 6:
            continue
        require(tag in (0, 3))
        content = only(event[4:])
        if tag == 3:
            content, _ = fields(content)
        position, outcome, _ = fields(content)
        index = number(position)
        require(index not in statuses and index < len(inputs))
        status = fields(outcome)[0]
        ok = status == b"\x00\x08" + bytes(8)
        require(ok or status[0] == 1)
        statuses[index] = ok
    require(len(statuses) == len(inputs))
    for index, tx in enumerate(inputs):
        if not any(tag in tx for tag in (ADD, DROP, PROPOSE)):
            continue
        require(tx[:4] == bytes(4))
        request = fields(fields(only(tx[4:]))[1])
        require(len(request) == 9 and request[3][:4] == bytes(4))
        for item in vector(only(request[3][4:])):
            name, wire = fields(item)
            yield only(name), wire, request[1], statuses[index]


def check(archive, evidence):
    require(evidence.is_dir() and not evidence.is_symlink() and evidence.stat().st_mode & 0o077 == 0)
    data = bounded(evidence / "rows.norito")
    require(hashlib.sha256(data).hexdigest() == ROWS)
    height, _, _, rows = fields(payload(data))
    require(number(height) == 22411)
    rows = vector(rows)
    require(len(rows) == 17)
    enrolled = {}
    actors = {}
    failed = 0
    initial = 0
    for h, raw in relevant(archive):
        for name, wire, who, success in instructions(h, raw):
            if name == PROPOSE:
                require(success and h in (17891, 21447) and h not in actors and who in enrolled)
                actors[h] = who
            elif name == ADD:
                require(h < 17891)
                if not success:
                    failed += 1
                    continue
                member, amount = fields(payload(blob(wire)))
                require(member not in enrolled)
                enrolled[member] = bond(amount)
                initial += int(h == 1)
            elif name == DROP:
                raise ValueError("unexpected unregistration")
            elif ADD in wire or DROP in wire:
                # A schedule publishes a definition and its binding. These
                # names occur in its descriptors, not as citizen instructions.
                require(name == b"iroha.runtime.taira_time_ironwood.schedule.v1")
    require(set(actors) == {17891, 21447} and (initial, len(enrolled), failed) == (16, 22, 1))
    for row in rows[:2]:
        _, value, _ = fields(row)
        require(value[0] == 1)
        attempt = fields(blob(only(value[1:])))
        generation, = vector(attempt[9])
        candidates = vector(fields(generation)[2])
        policy = fields(attempt[2])
        # Retained SCCP pipeline, with the conditional Confirmation Jury.
        pipeline = [number(fields(body)[0]) for body in vector(policy[1])]
        require(pipeline == [0, 1, 2, 3, 4, 6, 7, 8, 9])
        require(number(fields(attempt[1])[3]) == 2)
        floor = bond(fields(policy[2])[4])
        require(len(candidates) == len(enrolled) and set(candidates) == enrolled.keys())
        require(all(value >= floor for value in enrolled.values()))
    return {
        "through_height": 21669, "registration_inputs_at_genesis": initial,
        "subsequent_accepted_registrations": len(enrolled) - initial,
        "subsequent_failed_registrations": failed, "direct_unregistrations": 0,
        "literal_proposal_permission_occurrences": 0,
        "proposals_with_prior_accepted_registration": len(actors),
        "constitutional_sccp_pipelines": 2, "matching_candidate_sets": 2,
        "candidates_per_set": len(enrolled), "all_bonds_meet_frozen_sortition_floor": True,
        "permission_continuity_proven": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(check(args.archive, args.evidence), sort_keys=True, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, IndexError, OSError, OverflowError):
        sys.exit("Electorate comparison refused")

