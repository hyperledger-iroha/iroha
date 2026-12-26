"""Check the native proof-receipt command against certified Rust VerifyProof captures."""
import argparse
import json
import os
from pathlib import Path
from shutil import copyfile
import subprocess
import tempfile

from check_confidential_proofs import replace_frame_bytes
from check_shadow import field_span


def altered_signature(wire):
    """Change the last aggregate signature byte and repair both nested frame checksums."""
    cursor = 41
    for _ in range(4):
        start, cursor = field_span(wire, cursor)
    assert cursor == len(wire) and wire[start] == 1
    certificate, end = field_span(wire, start + 1)
    assert end == len(wire)
    _, after_header = field_span(wire, certificate)
    qc, end = field_span(wire, after_header)
    frame = qc + 8
    assert end - frame == int.from_bytes(wire[qc:frame], "little")
    source = wire[frame:end]
    changed = replace_frame_bytes(source, len(source) - 1, bytes([source[-1] ^ 1]))
    return wire[:1] + replace_frame_bytes(wire[1:], frame - 1, changed)


def run(peer, evidence, parameters, from_genesis):
    def check(anchor, directory, params, code, output="", height=None):
        args = [peer, "proof-receipt", anchor, directory, params]
        if height is not None:
            args.append(str(height))
        child = subprocess.run(args, capture_output=True,
                               text=True, env={**os.environ, "PATH": ""}, timeout=300)
        if child.returncode != code or child.stdout.strip() != output:
            raise ValueError((child.args, child.returncode, child.stdout, child.stderr, code, output))

    with tempfile.TemporaryDirectory(prefix="proof-receipt-") as tmp:
        work = Path(tmp)
        wrong_setup = work / "foreign.params"
        setup = bytearray(parameters.read_bytes())
        setup[-1] ^= 1
        wrong_setup.write_bytes(setup)
        for h, status in [(3, "Verified"), (4, "Rejected")]:
            anchor = evidence / f"{h-1}.checkpoint.json"
            check(anchor, evidence, parameters, 0, f"{status} {h}")
            if from_genesis:
                check(evidence / "checkpoint.json", evidence, parameters, 0, f"{status} {h}", h)
                with tempfile.TemporaryDirectory(dir=work) as cutoff:
                    damaged = Path(cutoff)
                    for f in evidence.glob("*"):
                        if f.is_file():
                            copyfile(f, damaged / f.name)
                    early = damaged / "2.wire"
                    early.write_bytes(altered_signature(early.read_bytes()))
                    check(evidence / "checkpoint.json", damaged, parameters, 19, height=h)
            check(anchor, evidence, wrong_setup, 19)
            cut = json.loads(anchor.read_text())
            value = bytearray.fromhex(cut["block_hash"])
            value[0] ^= 0x10
            cut["block_hash"] = value.hex()
            bad_parent = work / f"{h}-wrong-parent.json"
            bad_parent.write_text(json.dumps(cut))
            check(bad_parent, evidence, parameters, 19)
            for case, filename, substitute in [
                ("opposite receipt", f"{h}.receipt.bare", evidence / f"{7-h}.receipt.bare"),
                ("predecessor World", f"{h}.world.nrt", evidence / f"{h-1}.world.nrt"),
                ("successor World supplied as predecessor", f"{h-1}.world.nrt", evidence / f"{h}.world.nrt"),
                ("missing registry", f"{h-1}.registry.bare", None),
                ("altered commit signature", f"{h}.wire", altered_signature((evidence / f"{h}.wire").read_bytes())),
            ]:
                with tempfile.TemporaryDirectory(dir=work) as d:
                    directory = Path(d)
                    for f in [f"{h-1}.wire", f"{h}.wire", f"{h-1}.registry.bare",
                              f"{h-1}.world.nrt", f"{h}.world.nrt", f"{h}.receipt.bare"]:
                        if f != filename:
                            copyfile(evidence / f, directory / f)
                        elif isinstance(substitute, bytes):
                            (directory / f).write_bytes(substitute)
                        elif substitute is not None:
                            copyfile(substitute, directory / f)
                    try:
                        check(anchor, directory, parameters, 19)
                    except ValueError as err:
                        raise AssertionError(f"H{h} failed the {case} control") from err
            print(f"H{h}: native {status} agrees with four Rust validators and seven changed inputs refused.")
    print("Two retained verdicts and 14 direct predecessor refusal controls matched.")
    if from_genesis:
        print("Both verdicts matched from genesis and two altered earlier certificates were refused.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--from-genesis", action="store_true", help="also traverse from the signed-genesis checkpoint")
    parser.add_argument("--peer", type=Path, required=True)
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--parameters", type=Path, required=True)
    args = parser.parse_args()
    run(args.peer.resolve(strict=True), args.evidence.resolve(strict=True), args.parameters.resolve(strict=True),
        args.from_genesis)
