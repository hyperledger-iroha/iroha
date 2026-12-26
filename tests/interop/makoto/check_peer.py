"""Sync the first-release capture over authenticated P2P. Replay and damage local evidence."""

import argparse
from dataclasses import replace
from io import BytesIO
import json
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT.parent / "iroha-makoto/bins/iroha3_peer"))
import sync


def corrupt(frame, offset):
    """Change a byte while preserving the Norito CRC and all outer lengths."""
    data = bytearray(frame)
    data[offset] ^= 1
    crc = (1 << 64) - 1
    for b in data[40:]:
        crc ^= b
        for _ in range(8):
            crc = (crc >> 1) ^ (0xC96C5795D7870F42 if crc & 1 else 0)
    data[31:39] = (crc ^ ((1 << 64) - 1)).to_bytes(8, "little")
    return bytes(data)


def records(buf):
    stream = BytesIO(buf)
    while stream.tell() < len(buf):
        yield sync.read_frame(stream)


def run_case(binary, checkpoint, tip, frames, code):
    result = subprocess.run([binary], input=checkpoint.bootstrap(tip) + b"".join(map(sync.pack, frames)),
                            stdout=subprocess.PIPE, timeout=80)
    if result.returncode != code or b"certified " in result.stdout:
        raise AssertionError(f"expected refusal {code}, got {result.returncode}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=sync.HERE / "target/debug/iroha3_peer")
    parser.add_argument("--adapter", type=Path, default=ROOT / "target/debug/examples/makoto_peer_loopback")
    args = parser.parse_args()
    manifest = json.loads((ROOT / "fixtures/core/first_release_history/manifest.json").read_bytes())
    anchor = manifest["observer_checkpoint"]
    checkpoint = sync.Checkpoint(anchor)
    genesis = manifest["blocks"][0]["block_hash"]
    if (checkpoint.tip.height != 1 or checkpoint.tip.block_hash.hex() != genesis
            or anchor["genesis_hash"] != genesis or anchor["wire_profile"] != 2
            or anchor["chain_id_hex"] != manifest["chain_id"].encode().hex()):
        raise ValueError("observer checkpoint and stored history disagree on chain, genesis or profile")
    with tempfile.TemporaryDirectory(prefix="makoto-peer-check-") as work:
        checkpoint_file = Path(work) / "observer_checkpoint.json"
        checkpoint_file.write_text(json.dumps(anchor))
        store = Path(work) / "observer"
        options = argparse.Namespace(store=store, binary=args.binary, checkpoint=checkpoint_file,
                                     transport=["--", str(args.adapter.resolve())], through=2, follow=False)
        second = sync.run(options)
        options.through = 3
        tip = sync.run(options)  # restart from disk with a new connection and worker
        rust = manifest["execution_tip"]
        if (tip.height != rust["height"] or tip.block_hash.hex() != rust["core_hash"].lower()
                or tip.execution_result.hex() != rust["result"].lower()):
            raise AssertionError("tip differs from Rust's captured execution tip")
        options.transport = ["--", str(Path(work) / "offline")]
        assert sync.run(options) == tip
        exported = Path(work) / "export"
        subprocess.run([args.adapter, "--export", exported], check=True)
        requests = list(records((exported / "requests.bin").read_bytes()))
        responses = list(records((exported / "responses.bin").read_bytes()))
        assert len(requests) == 4 and len(responses) == 14
        for index, start in enumerate((checkpoint.tip, second)):
            group = responses[7 * index:7 * index + 7]
            class CompareRequests(sync.Saved):
                def __init__(self):
                    super().__init__(BytesIO(b"".join(map(sync.pack, group))))
                    self.expected = iter(requests[2 * index:2 * index + 2])

                def send(self, request):
                    assert request == next(self.expected), "Makoto request differs from Rust"
            client = CompareRequests()
            assert sync.transfer(args.binary, checkpoint, start, client)[0] == (second, tip)[index]
            assert next(client.expected, None) is None
        h = checkpoint.tip
        group = responses[:7]
        wrong = replace(h, execution_result=bytes(32))
        run_case(args.binary, checkpoint, wrong, group, 4)
        run_case(args.binary, checkpoint, h, [corrupt(group[0], -1), *group[1:]], 5)
        run_case(args.binary, checkpoint, h, [group[0], corrupt(group[1], -1), *group[2:]], 9)
        run_case(args.binary, checkpoint, h, [group[0], group[1], group[1], *group[3:]], 9)
        run_case(args.binary, checkpoint, h, [group[0], *responses[8:]], 9)
        run_case(args.binary, checkpoint, h, group[:-1], 2)
        last = store / f"{tip.height:020}.sync"
        intact = last.read_bytes()
        last.write_bytes(intact[:-1] + bytes([intact[-1] ^ 1]))
        try:
            sync.run(options)
        except ValueError as exc:
            assert "stored payload" in str(exc)
        else:
            raise AssertionError("accepted a modified local payload")
        print("Two certified payloads matched Rust through disconnect, catch-up and offline restart.")
        print("Rejected changes to ancestry, QC, rows and disk, including incomplete delivery.")


if __name__ == "__main__":
    main()
