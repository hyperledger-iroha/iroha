"""Exercise one running Makoto header follower against a real Rust Kura writer."""

import argparse
import hashlib
import json
from pathlib import Path
import selectors
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT.parent / "iroha-makoto/bins/iroha3_shadow"))
import follow


def publish(writer, command, store, entries):
    """Advance the Rust store one block at a time while Makoto retains its tip."""
    genesis = bytes.fromhex(entries[0]["block_hash"])
    markers = []
    with subprocess.Popen([writer, store], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as rust:
        try:
            with follow.process(command, genesis) as child:
                tip = (0, bytes(32))
                for entry in entries:
                    rust.stdin.write(b"\n")
                    rust.stdin.flush()
                    if rust.stdout.readline() != f"{entry['height']}\n".encode():
                        raise ValueError("Rust did not publish the expected height")
                    marker = follow.marker_bytes(store)
                    markers.append(marker)
                    tip = follow.observe(child, store, marker, tip)
                    if tip != (entry["height"], bytes.fromhex(entry["block_hash"])):
                        raise ValueError(f"wrong observed header at height {entry['height']}")
                    print(f"Rust and Makoto agree at height {tip[0]} {tip[1].hex()}", flush=True)
        finally:
            rust.stdin.close()
        if rust.wait():
            raise ValueError("Rust Kura writer failed")
    return markers


def reseal(data, offset):
    """Refresh only CRC64-XZ so a changed field tests a deeper check."""
    size = int.from_bytes(data[offset + 23:offset + 31], "little")
    mask = (1 << 64) - 1
    crc = mask
    for byte in data[offset + 40:offset + 40 + size]:
        crc ^= byte
        for _ in range(8):
            crc = (crc >> 1) ^ (0xC96C5795D7870F42 if crc & 1 else 0)
    data[offset + 31:offset + 39] = (crc ^ mask).to_bytes(8, "little")


def refuse(command, store, genesis, reason):
    try:
        follow.follow(command, store, genesis, False)
    except ValueError as exc:
        if reason not in str(exc):
            raise
        return
    raise AssertionError(f"expected rejection for {reason}")


def negative_cases(command, store, entries, markers):
    genesis = bytes.fromhex(entries[0]["block_hash"])
    refuse(command, store, bytes.fromhex(entries[1]["block_hash"]), follow.ERRORS[7])
    # Exercise the public polling command on the disposable copy. Atomic
    # marker replacement mimics Kura publication without racing a file write.
    path = store / "blocks.count.norito"
    staging = store / "next-marker"
    path.write_bytes(markers[0])
    args = [sys.executable, "-B", follow.__file__, "--store", store, "--genesis",
            genesis.hex(), "--binary", command[0], "--follow"]
    with subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        try:
            with selectors.DefaultSelector() as ready:
                ready.register(child.stdout, selectors.EVENT_READ)
                for marker, entry in zip(markers, entries, strict=True):
                    staging.write_bytes(marker)
                    staging.replace(path)
                    if not ready.select(timeout=60):
                        raise TimeoutError("no observation after Kura publication")
                    expected = f"observed_header height={entry['height']} hash={entry['block_hash']}\n"
                    if child.stdout.readline() != expected.encode():
                        raise ValueError("polling command reported the wrong tip")
            staging.write_bytes(markers[0])
            staging.replace(path)
            out, err = child.communicate(timeout=60)
            if child.returncode != 1 or out or follow.ERRORS[4].encode() not in err:
                raise AssertionError(f"expected refusal on regression, got {out!r} {err!r}")
        finally:
            if child.poll() is None:
                # Only this test owns the polling subprocess and its copy.
                child.terminate()
            path.write_bytes(markers[-1])


def field_span(data, offset):
    """Return one compact field span in a pinned fixture."""
    size = 0
    for shift in range(0, 64, 7):
        byte = data[offset]
        offset += 1
        size |= (byte & 127) << shift
        if byte < 128:
            return offset, offset + size
    raise ValueError("invalid fixture field length")


def bundle_end(data, block_start, index):
    """Find a present optional payload field without changing any lengths."""
    _, after_signatures = field_span(data, block_start + 41)
    cursor, _ = field_span(data, after_signatures)
    for _ in range(index + 1):
        start, cursor = field_span(data, cursor)
    if data[start] != 1 or cursor - start < 3:
        raise ValueError("expected a present bundle in the pinned history")
    return cursor - 1


def first_transaction(data):
    """Locate independent mutation sites in the first compact genesis entry."""
    _, after_signatures = field_span(data, 41)
    proposal, _ = field_span(data, after_signatures)
    _, after_header = field_span(data, proposal)
    count, _ = field_span(data, after_header)
    variant, _ = field_span(data, count + 8)
    envelope, _ = field_span(data, variant + 4)
    signature, after_signature = field_span(data, envelope)
    payload, end = field_span(data, after_signature)
    if end <= payload or data[variant:variant + 4] != bytes(4):
        raise ValueError("expected a nonempty external transaction")
    extra, _ = field_span(data, end)
    return {
        "count": count, "variant": variant, "payload": end - 1,
        # Change only a scalar byte, leaving every compact length and the
        # external entrypoint projection intact. The other cases break framing.
        "signature": after_signature - 1, "signature_length": signature,
        "multisig": extra,
    }


def corruptions(command, store, entries):
    genesis = bytes.fromhex(entries[0]["block_hash"])
    marker = "blocks.count.norito"
    for name, field, reason in (
        ("blocks.index", "evicted", follow.ERRORS[5]),
        ("blocks.hashes", "journal", follow.ERRORS[7]),
        ("blocks.data", "version", follow.ERRORS[6]),
        ("blocks.data", "checksum", follow.ERRORS[6]),
        ("blocks.data", "parent", follow.ERRORS[7]),
        ("blocks.data", "count", follow.ERRORS[6]),
        ("blocks.data", "variant", follow.ERRORS[6]),
        ("blocks.data", "payload", follow.ERRORS[6]),
        ("blocks.data", "order", follow.ERRORS[6]),
        ("blocks.data", "signature", follow.ERRORS[6]),
        ("blocks.data", "signature_length", follow.ERRORS[6]),
        ("blocks.data", "multisig", follow.ERRORS[6]),
        ("blocks.data", "proof_policy", follow.ERRORS[6]),
        ("blocks.data", "npos_effects", follow.ERRORS[6]),
        ("blocks.data", "execution_context", follow.ERRORS[6]),
        ("blocks.data", "truncated", "short journal or block read"),
        (marker, "tip", follow.ERRORS[8]),
        (marker, "marker_crc", follow.ERRORS[3]),
    ):
        path = store / name
        original = path.read_bytes()
        data = bytearray(original)
        if field == "evicted":
            data[:8] = bytes([255]) * 8
        elif field == "parent":
            # Locate the unique parent hash in block two's header and preserve
            # its marker bit. The outer checksum is recomputed independently.
            offset = int.from_bytes((store / "blocks.index").read_bytes()[16:24], "little")
            parent = data.index(genesis, offset, offset + 512)
            data[parent] ^= 1
            reseal(data, offset + 1)
        elif field == "order":
            # Preserve every signed byte and its deployment. Only the ordered
            # entrypoint commitment can distinguish these two valid envelopes.
            first = first_transaction(data)["count"] + 8
            _, second = field_span(data, first)
            _, end = field_span(data, second)
            data[first:end] = data[second:end] + data[first:second]
            reseal(data, 1)
        elif field in ("count", "variant", "payload", "signature", "signature_length", "multisig"):
            # The header, journal and publication marker stay byte-identical.
            # Repair the checksum to exercise transaction validation.
            data[first_transaction(data)[field]] ^= 3 if field == "variant" else 1
            reseal(data, 1)
        elif field in ("proof_policy", "npos_effects", "execution_context"):
            # Block three carries all three directly hashed bundles.
            index = (store / "blocks.index").read_bytes()
            offset = int.from_bytes(index[32:40], "little")
            slot = {"proof_policy": 3, "npos_effects": 5, "execution_context": 7}[field]
            data[bundle_end(data, offset, slot)] ^= 1
            reseal(data, offset + 1)
        elif field == "truncated":
            data.pop()
        elif field == "tip":
            data[-2] ^= 1
            reseal(data, 0)
        elif field == "checksum":
            data[-1] ^= 1
        elif field == "marker_crc":
            data[31] ^= 1
        else:
            data[0] ^= 1
        try:
            path.write_bytes(data)
            refuse(command, store, genesis, reason)
        finally:
            path.write_bytes(original)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--writer", type=Path, default=ROOT / "target/debug/examples/makoto_shadow_history")
    parser.add_argument("--binary", type=Path, default=follow.DEFAULT_BINARY)
    args = parser.parse_args()
    corpus = ROOT / "fixtures/core/first_release_history"
    entries = json.loads((corpus / "manifest.json").read_text())["blocks"]
    if [row["height"] for row in entries] != [1, 2, 3]:
        raise ValueError("expected the pinned three-block history")
    for entry in entries:
        wire = (corpus / entry["file"]).read_bytes()
        if len(wire) != entry["bytes"] or hashlib.sha256(wire).hexdigest() != entry["sha256"]:
            raise ValueError("history differs from the pinned manifest")
    command = [args.binary.resolve()]
    with tempfile.TemporaryDirectory(prefix="iroha-shadow-") as tmp:
        store = Path(tmp) / "kura"
        markers = publish(args.writer.resolve(), command, store, entries)
        # Mutate only a disposable copy after the writer has exited.
        copy = Path(tmp) / "copy"
        shutil.copytree(store, copy)
        negative_cases(command, copy, entries, markers)
        corruptions(command, copy, entries)
        # A later journal slot alone must not advance the published count.
        (copy / "blocks.count.norito").write_bytes(markers[0])
        genesis = bytes.fromhex(entries[0]["block_hash"])
        with follow.process(command, genesis) as child:
            tip = follow.observe(child, copy, markers[0], (0, bytes(32)))
            if tip != (1, genesis):
                raise AssertionError("followed an unpublished journal tail")
        print("Rejected twenty invalid histories and ignored an unpublished tail.")


if __name__ == "__main__":
    main()
