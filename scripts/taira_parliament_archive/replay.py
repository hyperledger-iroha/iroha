#!/usr/bin/env python3
"""Verify the two Taira Parliament enactments offline with the retained native release.

Requires Python 3.11+, the original proof directory, three owner-only state replies,
and the trusted matching Rust toolchain and debug artifacts. No sockets or wallet
configuration are needed. Writes nothing persistent unless --emit-proposals is set.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
PINS = "d4a2a8eb6aba8357bbce255aa1c05a8c465fba88c0ac27bcdf0adc9d5191f108"
TOOLCHAIN = "1ba7bb8e273bd64125f4048d2ecce530e0a6470e565ab1b3aecf0b82b532f7b1"
LIBS = {
    "iroha_allocation-10d4a0f9721ad576": "cbf06c05253d0484e90d4ed0ff530c69a402af4069d206a1c1e1419e35904aa1",
    "iroha_primitives-7206370d81ff86ff": "0fe1f063d412c05df4de13b48f73df019aee1862098f7f7e28f56bb64334cb5b",
    "iroha_model_base-22cb8e9bb52e02b9": "3773c026cba523f10c26ca42609e2475c58daa5911de4062b0b500cf03643edc",
    "iroha_executor_data_model-9c4e92608de15cc5": "8f3506d9e343386df79b91d5f5b2956a36fac613cf97043b63522f333fe03097",
    "iroha_config-39d5005f51c62e3e": "bf14e38cc17b26098d4176fb987d375b9be49333f0a82ab357453d8f2173bdb8",
    "iroha_sumeragi-d82641988d9ff8b9": "f773608575281c3c8f219dab1a84213565e344a5c22fcafc73397dbcbdc8f1b0",
    "hex-fa420b10f2b66d09": "8bbf2e1899782951ba7123f31ca0515de19bb61ad62780008da0c946efa954f5",
    "iroha_core-6cd2985efefd1833": "2d964dd8ee6f9ad633771ae3224beb0224b968b1438eacae0293480cdf1e773e",
    "iroha_crypto-b58d14be25fb99a4": "9f46d76093e8c8b36982106b30eb9e572f1c25477fbf214398d42596ed2b5aec",
    "iroha_data_model-e7425c959f53f0d4": "3eb702971d9def4df25dc7dbff7b8678cabeac2ade489b44b396d9069e0fe871",
    "iroha_parliament_ballot-51d8dd8d7528eda6": "df2f774c10fe1d7f999967f09ad72287909cf5ef3a93880ce573e27806ae14e1",
    "iroha_parliament_ballot_proof-a4f9fbc900cfc50a": "67a26e4d1b2cebee64f79c9c9c6ccc4602c14752548ce801e0b10b5c9e7974b1",
    "norito-91edd8b342fd7232": "f184d64d3210020447111c3ff0f612182146d2d559e063ba5b632c669f201653",
    "sha2-2bd3fa9570a8ca2d": "62efafbb3b9355b759f6b5ce0804760b40782e735406172d48af69e7f9c2a2b6",
}
DRAW = {
    "draw.rs": "5b59ab1040ec4da5086ba2d0458f10be7e279c8473d3a9c259e7458582d9439b",
    "draw/checked.rs": "5dec098231a8546cf82c5a53cfa5ff32f8f337b08d4a14a54e1dd52009453d39",
    "draw/matching.rs": "46b822eb8762b56b3fb81cb854ac976c90fc636f1056d299024b725690115381",
}


def pinned(path: Path, digest: str) -> Path:
    if not path.is_file() or path.is_symlink():
        raise ValueError("Missing regular archive dependency")
    with path.open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
    if actual != digest:
        raise ValueError("Archive dependency digest mismatch")
    return path


def build(work: Path, compiler: Path, debug: Path, *, test: bool = False,
          source: Path | None = None) -> Path:
    source = source or HERE / "main.rs"
    if source not in (HERE / "main.rs", HERE / "successor.rs"):
        raise ValueError("Unknown verifier source")
    binary = work / "archive"
    command = [str(pinned(compiler, TOOLCHAIN)), "--edition=2024", str(source),
               "-C", "debuginfo=0", "-L", f"dependency={debug / 'deps'}", "-o", str(binary)]
    for folder in sorted({p.parent for p in debug.glob("build/*/out/*.a")}):
        command.extend(["-L", f"native={folder}"])
    libs = dict(LIBS)
    if source == HERE / "main.rs":
        # The admission inventory uses the original executable decoder. Leave
        # the standalone finality verifier's dependency set unchanged.
        libs["ivm-f7ab863f87a06d83"] = "241b5366b0f581c38621609ed7af03da72c840fda51156c1e343de1673cea1a9"
    for name, digest in libs.items():
        library = pinned(debug / "deps" / f"lib{name}.rlib", digest)
        command.extend(["--extern", f"{name.split('-')[0]}={library}"])
    env = dict(os.environ, TMPDIR=str(work))
    if source == HERE / "successor.rs":
        if test:
            command.append("--test")
        subprocess.run(command, cwd=work, timeout=1200, check=True, env=env)
        return binary
    # The allocation reducer is crate-private. Reuse the complete original files
    # under their own module tree, without modifying or rebuilding Core.
    governance = debug.parents[1] / "source/iroha/crates/iroha_core/src/governance"
    (work / "draw").mkdir()
    for name, digest in DRAW.items():
        data = (governance / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError("Retained allocation source digest mismatch")
        (work / name).write_bytes(data)
    (work / "owner_draw.rs").write_bytes((HERE / "owner_draw.rs").read_bytes())
    lib = work / "libowner_draw.rlib"
    auxiliary = [str(lib) if arg == str(binary) else arg for arg in command]
    auxiliary[2] = str(work / "owner_draw.rs")
    auxiliary.extend(["--crate-type", "rlib"])
    subprocess.run(auxiliary, cwd=work, timeout=1200, check=True, env=env)
    command.extend(["--extern", f"owner_draw={lib}"])
    if test:
        command.append("--test")
    subprocess.run(command, cwd=work, timeout=1200, check=True, env=env)
    return binary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rustc", type=Path, required=True, help="Retained compiler executable")
    parser.add_argument("--debug", type=Path, required=True, help="Trusted cached native debug directory")
    parser.add_argument("--archive", type=Path, help="Original finality proofs named HEIGHT.norito")
    parser.add_argument("--evidence", type=Path, help="Restricted directory of the three state replies")
    parser.add_argument("--tip-archive", type=Path,
                        help="Original 22410 and 22411 proof directory (default --archive)")
    parser.add_argument("--successor", type=Path,
                        help="Original proof of 22412 (default 22412.norito in --tip-archive)")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--emit-proposals", action="store_true",
                      help="Install the two original proposals and plan.bin without overwriting prior data")
    mode.add_argument("--self-test", action="store_true",
                      help="Exercise the adapter against synthetic inputs without reading the archive")
    args = parser.parse_args()
    os.umask(0o077)
    pinned(HERE / "pins.json", PINS)
    if args.self_test:
        with tempfile.TemporaryDirectory(prefix="taira-parliament-test-") as temp:
            work = Path(temp)
            binary = build(work, args.rustc.absolute(), args.debug.absolute(), test=True)
            subprocess.run([str(binary), "--test-threads=1"], cwd=work, timeout=180, check=True)
        return
    if args.evidence is None or args.archive is None:
        parser.error("--archive and --evidence are required for verification")
    evidence = args.evidence.absolute()
    if not evidence.is_dir() or evidence.is_symlink() or evidence.stat().st_mode & 0o077:
        parser.error("Evidence must be a restricted regular directory")
    with tempfile.TemporaryDirectory(prefix="taira-parliament-") as temp:
        work = Path(temp)
        binary = build(work, args.rustc.absolute(), args.debug.absolute())
        tip = (args.tip_archive or args.archive).absolute()
        successor = (args.successor or tip / "22412.norito").absolute()
        command = [str(binary), str(args.archive.absolute()), str(evidence), str(tip), str(successor)]
        if args.emit_proposals:
            command.append("--emit-proposals")
        result = subprocess.run(command, cwd=work, stdout=subprocess.PIPE, timeout=7200, check=True,
                                env={"TMPDIR": str(work), "RUST_BACKTRACE": "0"})
        manifest = json.loads((HERE / "pins.json").read_bytes())
        if json.loads(result.stdout) != manifest:
            raise ValueError("Native commitments differ from the pinned original execution")
        print(json.dumps(manifest, sort_keys=True, indent=2))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        sys.exit(f"Historical verification refused ({type(exc).__name__})")
