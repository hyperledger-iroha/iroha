"""Compare a Makoto observer with four disposable Rust validators across a disconnect."""

import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
sys.path.insert(0, str(ROOT.parent / "iroha-makoto/bins/iroha3_peer"))
import sync


def advance(network, height):
    network.stdin.write("advance\n")
    network.stdin.flush()
    if network.stdout.readline().strip() != f"committed {height}":
        raise RuntimeError(f"Rust validators did not commit height {height}")


def compare(args, network, work):
    info = {}
    for line in network.stdout:
        if line.strip() == "ready":
            break
        key, value = line.rstrip("\n").split(" ", 1)
        info[key] = value
    else:
        raise RuntimeError("network ended before publishing its configuration")
    net = Path(info["network"])
    genesis = net / "genesis.signed.nrt"
    command = [args.checkpoint, "--genesis", genesis, "--genesis-hash",
               (net / "genesis.expected_hash").read_text().strip(), "--chain-id",
               "makoto-local-observer"]
    advance(network, 2)
    anchor = work / "checkpoint.json"
    anchor.write_bytes(subprocess.check_output([*command, "--store", info["validator_store"], "--last-height", "3"], timeout=args.timeout))
    transport = ["--", args.transport, net / "observer.toml", genesis, info["remote"]]
    run = argparse.Namespace(binary=args.binary, store=work / "observer", checkpoint=anchor,
                             transport=transport, through=2, follow=False)
    for height in (2, 3):
        if height == 3:
            # The observer and its socket exited after h2. Advance Rust while it is offline.
            advance(network, height)
        run.through = height
        tip = sync.run(run)
        for index in range(4):
            store = net / f"nodes/peer{index}/state/kura/blocks/canonical"
            rust = json.loads(subprocess.check_output(
                [*command, "--store", store, "--tip", str(height)], timeout=args.timeout))
            if (rust["height"], rust["core_hash"], rust["result"]) != (
                    tip.height, tip.block_hash.hex(), tip.execution_result.hex()):
                raise AssertionError(f"Makoto differs from Rust validator {index} at height {height}")
    run.transport = ["--", work / "offline"]
    if sync.run(run) != tip:
        raise AssertionError("offline reconstruction differs from the live verified tip")
    print("Makoto matched four Rust validators through height 3 and reopened its store offline.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("irohad", "iroha", "kagami"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--checkpoint", type=Path, default=ROOT / "target/debug/examples/makoto_peer_checkpoint")
    parser.add_argument("--transport", type=Path, default=ROOT / "target/debug/examples/makoto_peer_transport")
    parser.add_argument("--binary", type=Path, default=sync.HERE / "target/debug/iroha3_peer")
    parser.add_argument("--timeout", type=int, default=240)
    args = parser.parse_args()
    command = [sys.executable, "-B", HERE / "validator_network.py", "--irohad", args.irohad,
               "--iroha", args.iroha, "--kagami", args.kagami, "--timeout", str(args.timeout)]
    with tempfile.TemporaryDirectory(prefix="makoto-live-peer-") as work:
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as network:
            try:
                compare(args, network, Path(work))
            finally:
                network.stdin.close()  # EOF stops this test's four disposable validators.
            if network.wait() != 0:
                raise RuntimeError("Rust network helper failed")


if __name__ == "__main__":
    main()
