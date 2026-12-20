"""Replay Rust-certified NPoS histories through committee retention and activation."""

import argparse
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[3]


def replay(binary, checkpoint, history, expected_code, expected, timeout, *, wire_through=None):
    command = ([binary, "replay", checkpoint, history] if wire_through is None else
               [binary, "replay-wire", checkpoint, history, str(wire_through)])
    result = subprocess.run(command, capture_output=True, text=True, timeout=timeout)
    if result.returncode != expected_code:
        raise AssertionError(f"exit {result.returncode} (expected {expected_code})\n"
                             f"{result.stdout}\n{result.stderr}")
    receipts = []
    for line in result.stdout.splitlines():
        action, height, *digest = line.split()
        assert action == "certified" and len(digest) == 64
        receipts.append({
            "height": int(height),
            "core_hash": bytes(map(int, digest[:32])).hex(),
            "result": bytes(map(int, digest[32:])).hex(),
        })
    assert receipts == expected, receipts


def check(binary, source, work, timeout, expected_committees=None, *, expect_retention=None):
    checkpoint = source / "checkpoint.json"
    archive = source / "archive"
    rust = json.loads((source / "receipts.json").read_text())
    if expected_committees is not None:
        assert [(r["epoch"], r["seats"]) for r in rust] == expected_committees
    expected = [{key: row[key] for key in ("height", "core_hash", "result")} for row in rust]
    heights = [v["height"] for v in expected]
    assert heights in [list(range(2, last + 1)) for last in (4, 7, 10)]
    nominated = json.loads(checkpoint.read_text())
    # Keep the future entry individually well-formed, including the old validators'
    # genuine credentials, while attempting to extend their authority without H3.
    future = dict(nominated["epochs"][0], epoch=1, context="a3" * 32, first=4, last=6)
    nominated["epochs"].append(future)
    injected = work / "future-committee.json"
    injected.write_text(json.dumps(nominated))
    replay(binary, injected, archive, 1, [], timeout)
    print("Native Makoto rejected a future committee appended to the checkpoint.", flush=True)

    replay(binary, checkpoint, archive, 0, expected, timeout)
    print(f"Native Makoto matched each Rust receipt from H2 through H{heights[-1]}.", flush=True)

    wires = work / "executed-wires"
    wires.mkdir()
    for height in heights:
        shutil.copyfile(source / f"block-{height}.wire", wires / f"{height}.wire")
    last = heights[-1]
    replay(binary, checkpoint, wires, 0, expected, timeout, wire_through=last)
    with (wires / f"{last}.wire").open("r+b") as stream:
        stream.seek(-1, 2)
        stream.truncate()
    replay(binary, checkpoint, wires, 19, expected[:-1], timeout, wire_through=last)
    print(f"Executed-wire replay matched through H{last} and refused a truncated H{last}.",
          flush=True)

    # The new preparation epoch keeps the original roster through H6.
    # Older 4→7→4 exports already changed seat count at H4.
    challenge = 7 if last >= 7 and rust[2]["seats"] == rust[0]["seats"] else 4
    record = archive / f"{challenge:020d}.sync"
    with record.open("rb") as stream:
        length, = struct.unpack("<I", stream.read(4))
        stream.seek(length, 1)
        response_size, = struct.unpack("<I", stream.read(4))
        response_at = stream.tell()
        certified = stream.read(response_size)
    incumbent = (source / "old-roster-response.nrt").read_bytes()
    assert len(certified) == response_size == len(incumbent)
    # Both Rust signatures use the first quorum in canonical key order on the
    # same vote. Retention preserves these exact keys and signature bytes.
    retained = certified == incumbent
    if expect_retention is not None:
        assert retained == expect_retention, f"unexpected incumbent quorum at H{challenge}"
    if retained:
        print(f"The certified H{challenge} matched the retained committee's signed response.", flush=True)
    else:
        changed = work / "expired-keys"
        shutil.copytree(archive, changed)
        with (changed / record.name).open("r+b") as stream:
            stream.seek(response_at)
            stream.write(incumbent)
        replay(binary, checkpoint, changed, 5, expected[:challenge - 2], timeout)
        print(f"Native Makoto rejected H{challenge} signed by the former committee's quorum.", flush=True)

    successors = range(4, last + 1, 3)
    for height in successors:
        altered = work / f"altered-boundary-{height}"
        shutil.copytree(archive, altered)
        with (altered / f"{height:020d}.sync").open("r+b") as stream:
            length, = struct.unpack("<I", stream.read(4))
            assert length > 261
            stream.seek(4 + length - 1)
            value = stream.read(1)[0]
            stream.seek(-1, 1)
            stream.write(bytes([value ^ 1]))
        replay(binary, checkpoint, altered, 15, expected[:height - 2], timeout)
        print(f"Native Makoto rejected an altered decision before H{height}.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, help="reuse a signed Rust oracle export")
    parser.add_argument("--oracle", type=Path,
                        default=ROOT / "target/debug/examples/makoto_epoch_boundary")
    parser.add_argument("--peer", type=Path,
                        default=ROOT.parent / "iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer")
    parser.add_argument("--timeout", type=int, default=900, help="seconds per native replay")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="iroha-makoto-npos-") as tmp:
        work = Path(tmp)
        peer = args.peer.resolve(strict=True)
        if args.source:
            check(peer, args.source, work, args.timeout)
            return
        for incumbent, successor in [(4, 4), (4, 7), (7, 4)]:
            case = work / f"{incumbent}-to-{successor}"
            case.mkdir()
            source = case / "rust"
            subprocess.run([args.oracle, source, "activate", str(incumbent), str(successor)],
                           cwd=ROOT, check=True)
            print(f"Checking {incumbent} to {successor} validators.", flush=True)
            check(peer, source, case, args.timeout,
                  [(0, incumbent)] * 2 + [(1, incumbent)] * 3 + [(2, successor)],
                  expect_retention=False)
        case = work / "four-seven-four"
        case.mkdir()
        source = case / "rust"
        subprocess.run([args.oracle, source, "rotate"], cwd=ROOT, check=True)
        print("Checking two consecutive activations from the signed genesis.", flush=True)
        check(peer, source, case, args.timeout, [(0, 4)] * 2 + [(1, 4)] * 3 + [(2, 7)] * 3 + [(3, 4)],
              expect_retention=False)
        case = work / "retained-four"
        case.mkdir()
        source = case / "rust"
        subprocess.run([args.oracle, source, "retain"], cwd=ROOT, check=True)
        print("Checking retention of the four incumbent validators.", flush=True)
        check(peer, source, case, args.timeout, [(0, 4), (0, 4), (1, 4)], expect_retention=True)


if __name__ == "__main__":
    main()
