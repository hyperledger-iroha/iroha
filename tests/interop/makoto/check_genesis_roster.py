"""Check the native genesis roster against the checkpoint used by a real Rust validator network."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def anchor_command(checkpoint):
    """Choose the reader from the trusted checkpoint, without probing genesis.

    >>> anchor_command({})
    'genesis-anchor'
    >>> anchor_command({"wire_profile": 2})
    'genesis-anchor-current'
    >>> anchor_command({"wire_profile": 2.0})
    Traceback (most recent call last):
        ...
    ValueError: unsupported checkpoint wire_profile
    """
    if "wire_profile" not in checkpoint:
        return "genesis-anchor"
    profile = checkpoint["wire_profile"]
    if type(profile) is not int or profile != 2:
        raise ValueError("unsupported checkpoint wire_profile")
    return "genesis-anchor-current"


def check(binary, genesis, checkpoint, other_genesis=None, issuer=None):
    anchor = json.loads(checkpoint.read_bytes())
    current = anchor_command(anchor) == "genesis-anchor-current"
    if current and issuer is None:
        raise ValueError("--issuer is required for the current genesis roster")
    original = genesis.read_bytes()
    digest = hashlib.sha256(original).hexdigest()
    count = len(anchor["epochs"][0]["roster"])
    with tempfile.TemporaryDirectory() as name:
        work = Path(name)

        def verify(label, cp, block, pin, expected, key=issuer):
            args = [binary, "genesis-roster", cp, block, pin]
            if key is not None:
                args.append(key)
            proc = subprocess.run(args, capture_output=True, cwd=work,
                                  env={**os.environ, "PATH": ""}, timeout=120)
            if expected:
                assert proc.returncode == 0 and proc.stdout == f"genesis roster {count}\n".encode(), (label, proc)
            else:
                assert proc.returncode != 0 and not proc.stdout, (label, proc)
            print(f"{label}: {'matched Rust' if expected else 'refused'}")

        # A committed authority requires an independently pinned issuer. Keep
        # that issuer on all mutation cases so they reach the intended check.
        verify("roster without issuer", checkpoint, genesis, digest, not current, None)
        if issuer is not None:
            verify("pinned Ed25519 genesis issuer", checkpoint, genesis, digest, True, issuer)
            verify("different genesis issuer", checkpoint, genesis, digest, False, "00"*32)
        verify("foreign SHA-256", checkpoint, genesis, "0"*64, False)
        modified = work / "modified.nrt"
        damaged = original[:-1] + bytes([original[-1] ^ 1])
        modified.write_bytes(damaged)
        verify("damaged original and retained pin", checkpoint, modified, digest, False)
        verify("damaged original with its own digest", checkpoint, modified, hashlib.sha256(damaged).hexdigest(), False)
        for label in ("proof", "header", "late-height", "epoch", "last-height", "context", *anchor["epochs"][0]["layout"]):
            document = json.loads(checkpoint.read_bytes())
            epoch = document["epochs"][0]
            if label == "proof":
                roster = epoch["roster"]
                roster[0]["pop"] = roster[1]["pop"]
            elif label == "header":
                document["iroha_block_hash"] = bytes([23]*32).hex()
            elif label == "late-height":
                document["height"] = 2
            elif label == "epoch":
                epoch["epoch"] += 1
            elif label == "last-height":
                epoch["last"] = epoch["last"] - 1 if epoch["last"] > 2 else 3
            elif label == "context":
                epoch["context"] = bytes([19]*32).hex()
            else:
                epoch["layout"][label] += 1
            altered = work / (label + ".json")
            altered.write_text(json.dumps(document))
            verify(label, altered, genesis, digest, False)
        if other_genesis:
            verify("different stock deployment", checkpoint, other_genesis,
                   hashlib.sha256(other_genesis.read_bytes()).hexdigest(), False)


def check_anchor(binary, genesis, checkpoint, issuer, chain_label, history=None):
    expected = json.loads(checkpoint.read_bytes())
    command = anchor_command(expected)
    digest = hashlib.sha256(genesis.read_bytes()).hexdigest()
    clean = {**os.environ, "PATH": ""}
    with tempfile.TemporaryDirectory() as name:
        work = Path(name)

        def create(folder, *, sha=digest, signer=issuer, result=expected["execution_result"],
                   label=chain_label, routing=None, success=True):
            folder.mkdir(exist_ok=True)
            args = [binary, command, genesis, sha, result, folder, label, signer]
            if routing is not None:
                args.append(str(routing))
            proc = subprocess.run(args, env=clean, cwd=work, capture_output=True, timeout=120)
            assert (proc.returncode == 0) == success, (folder, proc)
            return folder / "checkpoint.json"

        directory = work / "native"
        routing = expected.get("chain_discriminant")
        native_file = create(directory, routing=routing)
        original = native_file.read_bytes()
        actual = json.loads(original)
        for key, value in expected.items():
            assert actual[key] == value, key
        assert actual["iroha_block_hash"] == actual["genesis_hash"] == expected["block_hash"]
        assert bytes.fromhex(actual["chain_id_hex"]).decode() == chain_label
        print("Native genesis anchor matched the independently exported Rust checkpoint.")
        create(directory, result="00"*32, success=False)
        assert native_file.read_bytes() == original
        for case, changed in [
            ("signer", dict(signer="00"*32)), ("digest", dict(sha="00"*32)),
            ("result-format", dict(result="bad")), ("label", dict(label="bad\nlabel")),
            ("routing", dict(routing=65536)),
        ]:
            assert not create(work / case, success=False, **changed).exists(), case
        print("Refused five invalid bootstrap inputs and preserved an existing anchor.")

        if history is not None:
            first = work / "h2"
            first.mkdir()
            stored = history / "00000000000000000002.sync"
            shutil.copyfile(stored, first / stored.name)
            def replay(cp):
                return subprocess.run([binary, "replay", cp, first], env=clean, cwd=work,
                                      capture_output=True, timeout=120)
            baseline = replay(checkpoint)
            derived = replay(native_file)
            assert baseline.returncode == derived.returncode == 0 and derived.stdout == baseline.stdout
            assert baseline.stdout.startswith(b"certified 2 ")
            for case, changed in [("wrong-result", dict(result="00"*32)),
                                  ("wrong-chain", dict(label=chain_label + "-other"))]:
                refused = replay(create(work / case, **changed))
                assert refused.returncode != 0 and not refused.stdout, case
            print("Height 2 matched Rust; a substituted initial result or chain label refused replay.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("binary", "genesis", "checkpoint"):
        parser.add_argument("--" + option, type=lambda p: Path(p).resolve(strict=True), required=True)
    parser.add_argument("--other-genesis", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--issuer", help="trusted 32-byte Ed25519 public key in hex")
    parser.add_argument("--chain-label", help="also build a native anchor from this independently selected chain label")
    parser.add_argument("--history", type=lambda p: Path(p).resolve(strict=True), help="verify height two from the new anchor")
    args = parser.parse_args()
    if args.chain_label is not None and args.issuer is None:
        parser.error("--chain-label requires --issuer")
    if args.history is not None and args.chain_label is None:
        parser.error("--history requires --chain-label")
    check(args.binary, args.genesis, args.checkpoint, args.other_genesis, args.issuer)
    if args.chain_label is not None:
        check_anchor(args.binary, args.genesis, args.checkpoint, args.issuer, args.chain_label, args.history)
