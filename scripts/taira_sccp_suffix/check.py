#!/usr/bin/env python3
"""Check the fixed H21670–22412 Taira window offline, without signing or writing.

Python 3.11+, original public HEIGHT.norito finality frames from H21669,
and the local native verifier built as in README.md. No environment overrides.
The exact archive digest is checked before parsing predecessor framing. Only
matched SCCP inputs pass in memory to the native checker. No individual records
are emitted. This checks a retained transcript, not fresh network finality.
"""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess


FIRST, LAST = 21670, 22412
ANCHOR = "0d1d2c45ada93f426f955471f4d798a162155ac306769d0f2b7234708eb74d04"
WINDOW = "03c2f65c850e51bdba1d3cc4bdab9f9267007ae0a712289e0f6122d7b01306e1"
FINAL_HEADER = "0bfd73c1fd2d38dcbd289a2bb52bca0df8d57b7ce5daf8939d538cfe21e06e15"
STREAM = "38d109b45c52f64b43ab1e2d299b2b2c761f73224a9023e83706f971a1020776"
EXPECTED = {
    "accepted_advances": 275,
    "rejected_advances": 2,
    "matched_state_guards": 275,
    "key_block_hops": 439,
    "outbound_count": 1,
    "inbound_count": 1,
    "liability_zero": True,
    "client_row_matched_at": 22411,
    "computed_client_sha256_at_22412": "b63590f957f71491463cd2092d90036c6e2ce34bdb5bac3313eac044ba7f621d",
    "last_input_height": 22412,
    "ton_consensus_verified": False,
    "v2_validator_rules_verified": False,
    "live_authority": False,
}
PREFIX = b"iroha.instruction.v1::sccp::"
TAGS = {PREFIX + name: i for i, name in enumerate((
    b"AdvanceSccpLightClientV1", b"RecordSccpMessage", b"SubmitSccpInboundMessageV1"
))}
U64 = struct.Struct("<Q")
RECORD = struct.Struct("<QQBBI")


def require(condition):
    if not condition:
        raise ValueError("Taira SCCP archive mismatch")


def original(directories, height):
    """Refuse conflicting copies, including any converted duplicate."""
    found = None
    for directory in directories:
        path = directory / f"{height}.norito"
        require(not path.is_symlink())
        if not path.exists():
            continue
        require(path.is_file())
        with path.open("rb") as stream:
            raw = stream.read(81921)
        require(40 <= len(raw) <= 81920 and found in (None, raw))
        found = raw
    require(found is not None)
    return found


def read_window(directories):
    require(all(d.is_dir() and not d.is_symlink() for d in directories))
    anchor = original(directories, FIRST - 1)
    require(hashlib.sha256(anchor).hexdigest() == ANCHOR)
    frames = []
    pin = hashlib.sha256()
    for height in range(FIRST, LAST + 1):
        raw = original(directories, height)
        pin.update(hashlib.sha256(raw).digest())
        frames.append(raw)
    require(pin.hexdigest() == WINDOW)
    return anchor, frames


def fields(raw):
    """Read the pinned archive's compact field lengths, never another layout."""
    offset = 0
    while offset < len(raw):
        size = 0
        for shift in (0, 7, 14):
            require(offset < len(raw))
            byte = raw[offset]
            offset += 1
            size |= (byte & 127) << shift
            if byte < 128:
                require(not shift or byte)
                break
        else:
            raise ValueError("Oversized field")
        require(offset + size <= len(raw))
        yield raw[offset:offset + size]
        offset += size


def only(raw):
    value, = fields(raw)
    return value


def vector(raw):
    items = list(fields(raw[8:]))
    require(raw[:8] == U64.pack(len(items)))
    return items


def payload(raw):
    # The archive digest covers the full headers and CRCs before this call.
    require(raw[:6] == b"NRT0\0\0" and raw[22:23] == b"\x00" and raw[39:40] == b"\x02")
    require(raw[23:31] == U64.pack(len(raw) - 40))
    return raw[40:]


def field(raw):
    size = len(raw)
    require(size < 16384)
    if size < 128:
        return bytes([size]) + raw
    return bytes([128 | (size & 127), size >> 7]) + raw


def header_id(raw, height, parent):
    # Retained BlockHeaderConsensusProjectionV1 in block/header.rs. The
    # proposal hash covers version + the twelve original compact fields in
    # projection order. Execution results have separate certificate coverage.
    pieces = list(fields(next(fields(payload(raw)))))
    require(len(pieces) == 12 and pieces[0] == U64.pack(height))
    if parent is None:
        require(height == FIRST - 1 and pieces[7] == U64.pack(1_796_964_541_177))
    else:
        require(pieces[1] == b"\x01" + field(parent))
    order = (0, 1, 2, 3, 4, 5, 6, 11, 10, 7, 8, 9)
    projection = field(b"\x01\0") + b"".join(field(pieces[i]) for i in order)
    digest = bytearray(hashlib.blake2b(projection, digest_size=32).digest())
    digest[-1] |= 1  # iroha_crypto::Hash::prehashed
    return bytes(digest)


def execution_rejected(height, kind, status):
    """Keep the two original guard failures distinct from arbitrary rejections."""
    if status == b"\x00\x08" + bytes(8):
        return False
    # Both retained execution statuses are byte-identical. Confirm the
    # reason on this instruction's own indexed result, never a block search.
    require(kind == 0 and height in (21674, 21764) and status[:1] == b"\x01")
    require(hashlib.sha256(status).hexdigest() ==
            "ac2f63b918b6e55b07e7acafae5f9dee7a3e493d587af3dd7342428f7275c342")
    require(status[37:] == b"the light client moved since the advance was built")
    return True


def entries(height, raw):
    header, block, _ = fields(payload(raw))
    pieces = list(fields(header))
    require(pieces[0] == U64.pack(height) and block[:9] == U64.pack(len(block) - 8) + b"\x01")
    now, = U64.unpack(pieces[7])
    _, body, result, _ = fields(payload(block[9:]))
    parts = list(fields(body))
    require(parts[0] == header and result[0] == 1)
    inputs = vector(parts[1])
    outcomes = {}
    for output in vector(next(fields(only(result[1:])))):
        if output[:4] == b"\x06\0\0\0":
            require(not outcomes)
            continue  # Parliament lifecycle output
        require(output[:4] == b"\x03\0\0\0")
        network, _ = fields(only(output[4:]))
        index, execution, _ = fields(network)
        i, = struct.unpack("<I", index)
        status, _, _, _ = fields(execution)
        require(i not in outcomes and i < len(inputs) and status[0] in (0, 1))
        outcomes[i] = status
    require(len(outcomes) == len(inputs))
    for i, entry in enumerate(inputs):
        require(entry[:4] == bytes(4))
        tx = list(fields(list(fields(only(entry[4:])))[1]))
        require(len(tx) == 9)
        exe = tx[3]
        if exe[:4] == b"\x01\0\0\0":
            continue  # Contract invocations are outside the native ISI scope.
        require(exe[:4] == bytes(4))
        for instruction in vector(only(exe[4:])):
            label, frame = fields(instruction)
            name = only(label)
            if not name.startswith(PREFIX):
                continue
            require(name in TAGS and frame[:8] == U64.pack(len(frame) - 8))
            rejected = execution_rejected(height, TAGS[name], outcomes[i])
            wire = payload(frame[8:])
            yield RECORD.pack(height, now, TAGS[name], rejected, len(wire)) + wire


def pack(directories):
    anchor, frames = read_window(directories)
    parent = header_id(anchor, FIRST - 1, None)
    records = []
    for height, raw in enumerate(frames, FIRST):
        parent = header_id(raw, height, parent)
        records.extend(entries(height, raw))
    require(parent.hex() == FINAL_HEADER)
    data = b"".join(records)
    require(len(records) == 279 and hashlib.sha256(data).hexdigest() == STREAM)
    return data


def aggregate(stdout):
    # Accept exactly the pinned public schema and types. No child-provided
    # diagnostics, transaction bodies or arbitrary fields reach our output.
    require(json.dumps(json.loads(stdout), sort_keys=True) == json.dumps(EXPECTED, sort_keys=True))
    return dict(EXPECTED, window_sha256=WINDOW, input_stream_sha256=STREAM,
                blocks=LAST - FIRST + 1, anchor_height=FIRST - 1, last_header=FINAL_HEADER,
                taira_certificates_reverified=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True, action="append",
                        help="Directory of public finality originals. Repeat for split archives.")
    parser.add_argument("--native", type=Path, required=True, help="Trusted local checker binary")
    args = parser.parse_args()
    try:
        data = pack(args.archive)
        result = subprocess.run(
            [str(args.native.resolve(strict=True))], input=data, capture_output=True,
            check=True, timeout=300,
        )
        print(json.dumps(aggregate(result.stdout), sort_keys=True))
    except (ValueError, IndexError, StopIteration, OSError, struct.error, subprocess.SubprocessError):
        parser.exit(1, "SCCP archive or native replay refused\n")


if __name__ == "__main__":
    main()
