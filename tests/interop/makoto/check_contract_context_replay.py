"""Compare a Makoto peer's certified contract execution with the four-validator Rust capture."""
import argparse
import json
import os
from shutil import copyfile
from pathlib import Path
import subprocess
import tempfile

from check_native_peer import receipts
from check_proof_receipt import altered_signature


def check(peer, evidence, rejected_evidence=None, authority=False, chain_id=False, boolean=False, identity=False):
    report = "identity.json" if identity else "boolean.json" if boolean else "chain-id.json" if chain_id else "authority.json" if authority else "context.json"
    command = "contract-identity" if identity else "contract-boolean" if boolean else "contract-chain-id" if chain_id else "contract-authority" if authority else "contract-context"
    context = json.loads((evidence / report).read_bytes())
    height = context["height"]
    gas = context["ivm_gas"]
    assert gas > 0 and height >= 3
    if identity:
        address, name = context["address"].encode(), context["entrypoint"].encode()
        assert len(address) == 60 and name
        expected = f"Identity {height} {gas} " + " ".join(map(str, address + name))
    elif boolean:
        assert context["approved"] is True
        expected = f"Boolean {height} {gas} true"
    elif chain_id:
        label = context["chain_id"].encode()
        expected = f"ChainId {height} {gas} " + " ".join(map(str, label))
    elif authority:
        key = bytes.fromhex(context["public_key"])
        assert len(key) == 32
        expected = f"Authority {height} {gas} " + " ".join(map(str, key))
    else:
        block_time = context["block_time_ms"]
        guest_time = context["guest_time_ms"]
        assert 0 < guest_time < block_time
        expected = f"Context {height} {block_time} {guest_time} {gas}"
    parent = height - 1
    genesis = evidence / "checkpoint.json"
    checkpoint = evidence / f"{parent}.checkpoint.json"

    def invoke(anchor, directory, code, output):
        ran = subprocess.run(
            [peer, command, anchor, directory, str(height)],
            env={**os.environ, "PATH": ""}, capture_output=True, text=True, timeout=300,
        )
        if (ran.returncode, ran.stdout.strip()) != (code, output):
            raise AssertionError((ran.args, ran.returncode, ran.stdout, ran.stderr, code, output))

    for anchor in [checkpoint, genesis]:
        invoke(anchor, evidence, 0, expected)
    files = [f"{n}.wire" for n in range(2, height + 1)]
    files.extend(f"{parent}.{suffix}" for suffix in [
        "artifact.bare", "code.bare", "manifest.bare", "signing.nrt", "world.nrt",
    ])
    with tempfile.TemporaryDirectory(prefix="makoto-contract-context-") as tmp:
        root = Path(tmp)
        for name in files:
            copyfile(evidence / name, root / name)
        invoke(genesis, root, 0, expected)
        if chain_id:
            changed = json.loads(genesis.read_bytes())
            changed["chain_id_hex"] = (label + b"X").hex()
            foreign = root / "different-chain.json"
            foreign.write_text(json.dumps(changed))
            invoke(foreign, root, 1, "")
            del changed["chain_id_hex"], changed["genesis_hash"]
            foreign.write_text(json.dumps(changed))
            invoke(foreign, root, 19, "")
        for name in files:
            target = root / name
            original = target.read_bytes()
            if name.endswith(".wire"):
                replacement = altered_signature(original)
            else:
                changed = bytearray(original)
                changed[-1] ^= 1
                replacement = changed
            try:
                target.write_bytes(replacement)
                invoke(genesis, root, 19, "")
                target.unlink()
                invoke(genesis, root, 19, "")
            finally:
                target.write_bytes(original)
    print(f"{expected} matched from both checkpoints. {2 * len(files)} corrupt or absent originals were refused.")
    if boolean:
        for failed in (4, 5, 6):
            previous = evidence / f"{failed - 1}.checkpoint.json"
            proof = subprocess.check_output(
                [peer, "replay-wire", previous, evidence, str(failed)],
                env={**os.environ, "PATH": ""}, text=True, timeout=300,
            )
            assert [h for h, _, _ in receipts(proof)] == [failed]
            attempted = subprocess.run([peer, command, previous, evidence, str(failed)],
                                       env={**os.environ, "PATH": ""}, text=True, capture_output=True, timeout=300)
            assert attempted.returncode == 19 and not attempted.stdout.strip()
        print("The replay authenticated three certified rejections and emitted no applied Boolean receipt.")
    if rejected_evidence is not None:
        # This separate four-validator run supplied the review address while
        # omitting the required code hash. Keep its own chain and checkpoint.
        anchor = rejected_evidence / f"{parent}.checkpoint.json"
        for name in files:
            assert (rejected_evidence / name).stat().st_size > 0
        certified = subprocess.check_output(
            [peer, "replay-wire", anchor, rejected_evidence, str(height)],
            env={**os.environ, "PATH": ""}, text=True, timeout=300,
        )
        assert [h for h, _, _ in receipts(certified)] == [height]
        invoke(anchor, rejected_evidence, 19, "")
        print("The certified Rust rejection produced no contract result.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--peer", required=True, type=Path)
    parser.add_argument("--evidence", required=True, type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--identity", action="store_true", help="verify the registered address and entrypoint Blobs")
    mode.add_argument("--boolean", action="store_true", help="compare a signed Boolean and the three typed rejected calls")
    mode.add_argument("--chain-id", action="store_true", help="compare the full Blob and the signed CoreHost receipt")
    mode.add_argument("--authority", action="store_true", help="compare the two authority handles and signed caller")
    parser.add_argument("--rejected-evidence", type=Path, help="optional retained stock rejection from a separate chain")
    args = parser.parse_args()
    check(args.peer.resolve(strict=True), args.evidence.resolve(strict=True),
          args.rejected_evidence.resolve(strict=True) if args.rejected_evidence else None, args.authority, args.chain_id, args.boolean, args.identity)
