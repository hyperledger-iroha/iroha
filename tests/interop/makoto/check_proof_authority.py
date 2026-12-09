"""Compare registered VerifyProof signers and the Initial executor with Rust World records."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from check_proof_receipt import run as check_certified_receipts

HERE = Path(__file__).resolve().parent


def rust_probe(signature, directory):
    deps = signature.parents[2] / "deps"
    fingerprints = deps.parent / ".fingerprint"
    records = {name: stamp.to_bytes(8, "little").hex()
               for _, name, _, stamp in json.loads(signature.read_bytes())["deps"]}
    exe = directory / "reference"
    command = ["rustc", "--edition=2024", HERE / "proof_authority/reference.rs",
               "-L", f"dependency={deps}"]
    for name in ("iroha_crypto", "iroha_data_model", "norito"):
        for tag in fingerprints.glob(f"*/lib-{name}"):
            library = deps / f"lib{tag.parent.name}.rlib"
            if library.is_file() and tag.read_text().strip() == records[name]:
                command.extend(["--extern", f"{name}={library}"])
                break
        else:
            raise ValueError(f"missing matching {name} rlib for {signature}")
    subprocess.run([*command, "-o", exe], check=True)
    return exe


def native_probe(node, libraries, kamotsu, directory):
    project = directory / "probe"
    source = project / "src"
    source.mkdir(parents=True)
    for name in ("proof_authority.mkt", "proof_authority.spec.mkt"):
        shutil.copyfile(node / "src" / name, source / name)
    shutil.copyfile(HERE / "proof_authority/driver.mkt", source / "main.mkt")
    core = os.path.relpath(libraries / "iroha_core", project)
    (project / "Kamotsu.toml").write_text(
        '[package]\nname="proof_account"\nversion="0.1.0"\nedition="2027"\n'
        '[toolchain]\nmakoto="0.1.0"\n[dependencies]\n'
        f'iroha_core={{path={json.dumps(core)}}}\n[capabilities]\nio=true\n'
    )
    subprocess.run([kamotsu, "--package", project, "build"], check=True)
    return project / "target/debug/proof_account"


def compare(args):
    # The public source and pinned dependencies must be those used to build --peer.
    check_certified_receipts(args.peer, args.evidence, args.parameters, True)
    with tempfile.TemporaryDirectory(prefix="proof-authority-") as temporary:
        work = Path(temporary).resolve()
        stock = rust_probe(args.fingerprint, work)
        probe = native_probe(args.node, args.libraries, args.kamotsu, work)
        for height in (3, 4):
            cuts = work / str(height)
            cuts.mkdir()
            signed = args.evidence / f"{height}.instruction.signed.nrt"
            world = args.evidence / f"{height - 1}.world.nrt"
            report = subprocess.check_output([stock, signed, world, cuts], text=True)
            assert (cuts / "original.world").read_bytes() == world.read_bytes()
            assert (cuts / "original.root").read_bytes() == (args.evidence / f"{height - 1}.root").read_bytes()
            cases = dict(line.split() for line in report.splitlines())
            assert cases == {"original": "true", "unknown-account": "false",
                             "foreign-executor": "false", "other-account-details": "true"}
            for name, eligible in cases.items():
                result = subprocess.run([probe, cuts / "account", cuts / f"{name}.root", cuts / f"{name}.world"],
                                        env={**os.environ, "PATH": ""}, capture_output=True, timeout=120)
                if result.returncode != (0 if eligible == "true" else 1):
                    raise AssertionError((height, name, result.returncode, result.stderr))
            print(f"H{height}: all four independently rooted World cases matched stock Rust.")
    print("Verified executable SHA-256", hashlib.sha256(args.peer.read_bytes()).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("peer", "evidence", "parameters", "kamotsu", "fingerprint", "node", "libraries"):
        parser.add_argument("--" + name, type=lambda path: Path(path).resolve(strict=True), required=True)
    compare(parser.parse_args())
