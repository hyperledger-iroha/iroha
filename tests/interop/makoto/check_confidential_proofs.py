"""Compare the Makoto node's offline verifier against original Rust confidential proof envelopes."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import os
import struct
import subprocess
import tempfile

from check_full_payload import crc64_xz


def replace_frame_bytes(original, offset, replacement):
    """Change bytes inside one known-good Norito frame and recompute its recorded checksum."""
    size, checksum = struct.unpack_from("<QQ", original, 23)
    start = len(original) - size
    assert original[:4] == b"NRT0" and start >= 40 and crc64_xz(original[start:]) == checksum
    assert start <= offset <= len(original) - len(replacement)
    modified = bytearray(original)
    modified[offset:offset + len(replacement)] = replacement
    struct.pack_into("<Q", modified, 31, crc64_xz(modified[start:]))
    return bytes(modified)


def altered_proof(envelope, transcript):
    # The stock canonical NativePipaRProofV1 ends with its proof vector.
    nested = envelope.index(b"NRT0", 40)
    proof = envelope.index(transcript, nested + 40)
    assert envelope.count(transcript) == 1
    inner = envelope[nested:proof + len(transcript)]
    changed = replace_frame_bytes(inner, len(inner) - 1, bytes([inner[-1] ^ 1]))
    return replace_frame_bytes(envelope, nested, changed)


def compare(peer, stock, parameters, kaigi=None):
    family = "pipa-r/pasta"
    sources = {name: (stock, parameters) for name in ("transfer", "full", "change")}
    if kaigi:
        for name in ("authorization", "usage"):
            sources[name] = (kaigi, kaigi / "vesta-k12.params")
    variants = tuple(sources)

    def normal(name):
        directory, setup = sources[name]
        return [name, family, directory / f"{name}.envelope", family, directory / f"{name}.carrier",
                directory / f"{name}.inputs", setup]

    def run(case):
        label, args, code, expected = case
        result = subprocess.run([peer, "verify-confidential", *args], stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, timeout=300, env={**os.environ, "PATH": ""})
        if (result.returncode, result.stdout.strip()) != (code, expected):
            raise AssertionError(f"{label} returned {result.returncode}, {result.stdout!r}, {result.stderr!r}")
        return label

    with tempfile.TemporaryDirectory(prefix="makoto-stock-proof-") as temporary:
        work = Path(temporary)
        cases = [(name, normal(name), 0, "verified") for name in variants]
        for name in variants:
            args = normal(name)
            dst = work / f"{name}.changed"
            dst.write_bytes(altered_proof(args[2].read_bytes(), (sources[name][0] / f"{name}.proof").read_bytes()))
            args[2] = dst
            cases.append((f"{name} altered proof with two valid frame checksums", args, 3, "invalid proof"))
        changes = [(0, "full", "foreign relation", "invalid envelope or registered key"),
                   (1, "pipa-r/pasta/confidential-transfer-v1", "mismatched key label", "invalid envelope or registered key"),
                   (4, stock / "change.carrier", "foreign key", "invalid envelope or registered key"),
                   (5, stock / "change.inputs", "foreign statement", "public statement mismatch")]
        for pos, value, label, expected in changes:
            args = normal("transfer")
            args[pos] = value
            cases.append((label, args, 3, expected))
        setup = bytearray(parameters.read_bytes())
        assert len(setup) == 524356
        setup[-1] ^= 1
        wrong = work / "wrong.params"
        wrong.write_bytes(setup)
        args = normal("transfer")
        args[6] = wrong
        cases.append(("foreign setup", args, 3, "invalid verification parameters"))
        if kaigi:
            for name, other in [("authorization", "usage"), ("usage", "authorization")]:
                for position, suffix, message in [(4, "carrier", "invalid envelope or registered key"),
                                                   (5, "inputs", "public statement mismatch")]:
                    args = normal(name)
                    args[position] = kaigi / f"{other}.{suffix}"
                    cases.append((f"{name} foreign {suffix}", args, 3, message))
        with ThreadPoolExecutor(max_workers=2) as workers:
            for label in workers.map(run, cases):
                print(f"Matched {label}.", flush=True)
        print(f"{len(cases)} offline node verification decisions matched for {len(sources)} stock relations.")


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--peer", type=Path, required=True)
    args.add_argument("--stock-dir", type=Path, required=True)
    args.add_argument("--parameters", type=Path, required=True)
    args.add_argument("--kaigi-dir", type=Path, help="public authorization and usage proofs and vesta-k12.params")
    options = args.parse_args()
    compare(options.peer.resolve(strict=True), options.stock_dir.resolve(strict=True),
            options.parameters.resolve(strict=True), options.kaigi_dir.resolve(strict=True) if options.kaigi_dir else None)


if __name__ == "__main__":
    main()
