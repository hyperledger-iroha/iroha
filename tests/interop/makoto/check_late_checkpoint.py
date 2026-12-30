"""Compare a later trusted checkpoint with the four-validator transfer capture at its opening cut."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from check_transfer_state import compare_observations


def check(binary, checkpoint, capture, foreign_checkpoint, timeout):
    trusted = json.loads(checkpoint.read_text())
    opening = json.loads((capture / "opening.json").read_text())
    height = trusted["height"]
    assert height == opening["parent_height"] >= 2
    finality = json.loads((capture / "rust-finality.json").read_text())
    rows = json.loads((capture / "rust-effects.json").read_text())
    assert trusted["block_hash"] == opening["parent_hash"]
    assert trusted["execution_result"] == opening["parent_result"]
    with tempfile.TemporaryDirectory(prefix="makoto-late-checkpoint-") as temp:
        work = Path(temp).resolve()
        history, empty, evidence = [work / name for name in ("history", "empty", "evidence")]
        for directory in (history, empty, evidence):
            directory.mkdir(mode=0o700)
        for item in (capture / "history").glob("*.sync"):
            if int(item.stem) > height:
                shutil.copy2(item, history / item.name)
        for name in (f"{height}.wire", f"{height}.world.nrt"):
            shutil.copyfile(capture / name, evidence / name)
        # Only cached evidence is used. The runtime still requires an owner-only reader seed.
        seed = work / "reader.seed"
        with open(seed, "xb", opener=lambda path, flags: os.open(path, flags, 0o600)) as stream:
            stream.write(os.urandom(32))

        def invoke(*args, status=0):
            run = subprocess.run([binary, *args], cwd=work, stdin=subprocess.DEVNULL, text=True,
                                 capture_output=True, env={**os.environ, "PATH": ""}, timeout=timeout)
            if run.returncode != status:
                raise AssertionError(f"{args[0]} status {run.returncode}, expected {status}\n"
                                     f"{run.stdout}\n{run.stderr}")
            return run.stdout

        def fetch(pin, status=0, cut=height):
            output = invoke("fetch-evidence", pin, empty, str(cut), evidence,
                            "http://127.0.0.1:1", seed, status=status)
            receipts = [line for line in output.splitlines() if line.startswith("evidence ")]
            assert receipts == ([f"evidence {height}"] if status == 0 else [])

        fetch(checkpoint)
        fetch(checkpoint)  # Reopen the anchor-only archive in a fresh native process.
        fetch(checkpoint, 17, cut=height - 1)
        # At its terminal checkpoint cut the follower needs no live P2P session.
        follow_args = ("follow-evidence", checkpoint, empty, str(height), work / "unused.profile",
                       work / "unused.key", "http://127.0.0.1:1", evidence, seed)
        assert invoke(*follow_args, str(height)).splitlines() == [f"evidence {height}"]
        assert invoke(*follow_args, str(height - 1), status=64) == ""
        last = rows[-1]["height"]
        actual = invoke("transfer-effects", checkpoint, history, str(last), capture / "opening.json", capture)
        compare_observations(actual, [r for r in finality if r["height"] > height], rows)

        candidate = work / "modified.json"

        def write(**changes):
            doc = {**trusted, **changes}
            candidate.write_text(json.dumps({k: v for k, v in doc.items() if v is not None}))

        foreign = json.loads(foreign_checkpoint.read_text())
        other_genesis = foreign["genesis_hash"]
        assert other_genesis != trusted["genesis_hash"]
        write(genesis_hash=other_genesis)
        fetch(candidate, 1)
        write(chain_id_hex=trusted["chain_id_hex"] + "78")
        fetch(candidate, 1)
        for name in ("genesis_hash", "chain_id_hex"):
            write(**{name: None})
            fetch(candidate, 1)
        write(genesis_hash=None, chain_id_hex=None)
        fetch(candidate, 17)
        assert invoke("replay", candidate, empty) == ""
        for name in ("block_hash", "iroha_block_hash", "execution_result"):
            original = bytes.fromhex(trusted[name])
            write(**{name: (bytes([original[0] ^ 1]) + original[1:]).hex()})
            fetch(candidate, 19)
        # A complete foreign scope also parses, but cannot authenticate the original block.
        write(genesis_hash=other_genesis, instance=foreign["instance"],
              chain_id_hex=foreign["chain_id_hex"])
        fetch(candidate, 19)
    print(f"Late H{height} archival fetch, restart, H{last} transfer replay, "
          "deployment and original-header substitutions all passed.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("binary", "checkpoint", "capture"):
        parser.add_argument("--" + option, required=True, type=lambda s: Path(s).resolve())
    parser.add_argument("--foreign-checkpoint", type=lambda s: Path(s).resolve(), required=True,
                        help="a scoped later checkpoint from another deployment")
    parser.add_argument("--timeout", type=int, default=420)
    args = parser.parse_args()
    check(args.binary, args.checkpoint, args.capture, args.foreign_checkpoint, args.timeout)


if __name__ == "__main__":
    main()
