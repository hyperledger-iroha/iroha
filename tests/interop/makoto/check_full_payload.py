"""Replay a Rust-signed 16 MiB availability fixture and reject corrupted full-size archives."""

import argparse
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[3]
HEIGHT_FILE = "00000000000000000002.sync"
PAYLOAD_SIZE = 16 * 1024 * 1024
ROW_SIZE = 256 * 1024
ROW_COUNT = 96


def crc64_xz(data):
    """Norito's reflected ECMA-182 checksum (CRC-64/XZ)."""
    table = []
    for byte in range(256):
        value = byte
        for _ in range(8):
            value = (value >> 1) ^ (0xC96C5795D7870F42 if value & 1 else 0)
        table.append(value)
    mask = (1 << 64) - 1
    acc = mask
    for byte in data:
        acc = table[(acc ^ byte) & 255] ^ (acc >> 8)
    return acc ^ mask


def frame_offsets(path):
    offsets = []
    with path.open("rb") as record:
        for _ in range(ROW_COUNT + 1):
            size, = struct.unpack("<I", record.read(4))
            offsets.append((record.tell(), size))
            record.seek(size, 1)
        assert path.stat().st_size - record.tell() == PAYLOAD_SIZE
    assert all(ROW_SIZE < length < ROW_SIZE + 1024 for _, length in offsets[1:])
    return offsets


def forge_frame(path, span):
    """Change a signature or a row byte, leaving the Norito frame structurally intact."""
    at, length = span
    with path.open("r+b") as stream:
        stream.seek(at)
        frame = bytearray(stream.read(length))
        assert frame[:4] == b"NRT0"
        size, crc = struct.unpack_from("<QQ", frame, 23)
        start = len(frame) - size
        assert start >= 40 and crc64_xz(frame[start:]) == crc
        frame[-1] ^= 1
        struct.pack_into("<Q", frame, 31, crc64_xz(frame[start:]))
        stream.seek(at)
        stream.write(frame)


def replay(peer, checkpoint, store, expected_code, timeout):
    proc = subprocess.run([peer, "replay", checkpoint, store], stdin=subprocess.DEVNULL,
                          capture_output=True, text=True, timeout=timeout)
    if proc.returncode != expected_code:
        raise AssertionError(f"{store.name} exited {proc.returncode}, expected {expected_code}\n"
                             f"{proc.stdout}\n{proc.stderr}")
    return proc.stdout.split()


def check(oracle, peer, work, timeout):
    source = work / "rust"
    summary = subprocess.check_output([oracle, source], text=True, timeout=timeout).split()
    assert summary[:2] == ["height", "2"]
    assert summary[3:] == ["payload", str(PAYLOAD_SIZE), "rows", str(ROW_COUNT),
                           "row", "width", str(ROW_SIZE)]
    checkpoint = source / "checkpoint.json"
    archive = source / "archive" / HEIGHT_FILE
    offsets = frame_offsets(archive)
    receipt = replay(peer, checkpoint, archive.parent, 0, timeout)
    assert len(receipt) == 66 and receipt[:2] == ["certified", "2"]
    assert bytes(map(int, receipt[2:34])).hex() == summary[2]
    assert bytes(map(int, receipt[34:])) == bytes([11]) * 32
    print(f"Verified Rust block {summary[2]} with all {ROW_COUNT} signed rows.", flush=True)

    # The observer distinguishes invalid certificates, invalid rows and failed body reconstruction.
    cases = [("forged-commit", 5), ("changed-row", 9), ("duplicate-row", 9),
             ("truncated", 10), ("changed-payload", 10)]
    for case, expected_code in cases:
        store = work / case
        store.mkdir()
        path = store / HEIGHT_FILE
        shutil.copyfile(archive, path)
        if case == "forged-commit":
            forge_frame(path, offsets[0])
        elif case == "changed-row":
            forge_frame(path, offsets[1])
        elif case == "duplicate-row":
            with path.open("r+b") as stream:
                first, size = offsets[1]
                second, other_size = offsets[2]
                assert other_size == size
                stream.seek(first)
                repeated = stream.read(size)
                stream.seek(second)
                stream.write(repeated)
        elif case == "truncated":
            with path.open("r+b") as stream:
                stream.truncate(path.stat().st_size - 1)
        else:
            with path.open("r+b") as stream:
                stream.seek(-1, 2)
                previous = stream.read(1)[0]
                stream.seek(-1, 2)
                stream.write(bytes([previous ^ 1]))
        assert replay(peer, checkpoint, store, expected_code, timeout) == []
        path.unlink()
        print(f"Rejected {case} before publishing a receipt.", flush=True)

    # Both variants have valid availability rows and a quorum over the changed body.
    for case in ("signed-outer", "foreign-parent"):
        alternate = work / case
        subprocess.run([oracle, alternate, case], check=True, stdout=subprocess.DEVNULL,
                       timeout=timeout)
        frame_offsets(alternate / "archive" / HEIGHT_FILE)
        assert replay(peer, alternate / "checkpoint.json", alternate / "archive", 10, timeout) == []
        print(f"Rejected {case} in a fully authenticated availability payload.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--oracle", type=Path,
                        default=ROOT / "target/debug/examples/makoto_full_payload")
    parser.add_argument("--peer", type=Path,
                        default=ROOT.parent / "iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer")
    parser.add_argument("--timeout", type=int, default=900)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="iroha-makoto-full-payload-") as directory:
        check(args.oracle.resolve(strict=True), args.peer.resolve(strict=True),
              Path(directory), args.timeout)


if __name__ == "__main__":
    main()
