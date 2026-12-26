"""Stage the coefficient study from local inputs without touching a workspace target."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess

HERE = Path(__file__).resolve().parent
SUPPORT = "a955b03ac8c0bd53524bf9927fbeac7da5d82a02166d86a4e6ca8d5525e97a54"
LINK = """
akita_config akita_cpu_backend akita_challenges akita_error akita_params
akita_pcs akita_planner akita_transcript akita_types akita_zk akita_zk_verifier
akita_zk_prover akita_prover akita_serialization akita_verifier jolt_field
jolt_zk rand_core rand_chacha shake zeroize
""".split()


def checked(path: Path, digest: str) -> bytes:
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"unexpected file {path}")
    return data


def library(directory: Path, name: str) -> str:
    lib, = directory.glob(f"lib{name}-*.rlib")
    return f"{name}={lib}"


def generate(src: Path, params: Path, deps: Path) -> None:
    """Use the companion's profile and the pinned upstream planner offline."""
    source = (src / "main.rs").read_text()
    cfg = source[:source.index("// All catalogs")] + source[
        source.index("macro_rules! zk_test_config"):source.index("mod opening;")]
    root = src / "generate.rs"
    root.write_text(cfg + "mod plan;\nfn main() { plan::generate() }\n")
    exe = src / "generate"
    flags = ["rustc", "+1.99.1", "--edition=2021", str(root),
             "-L", f"dependency={deps}", "-o", str(exe)]
    for name in LINK:
        flags.extend(["--extern", library(deps, name)])
    subprocess.run(flags, cwd=src, check=True)
    params.mkdir(mode=0o700)
    subprocess.run([exe], cwd=params, check=True)


def stage(out: Path, sealed: Path, akita: Path, params: Path, deps: Path) -> Path:
    out.mkdir(mode=0o700)
    shutil.copytree(sealed, out / "stage", ignore=shutil.ignore_patterns("target"))
    wallet = out / "stage" / "wallet"
    for patch in ("wallet.patch", "public.patch"):
        subprocess.run(["git", "apply", "--whitespace=error", str(HERE / patch)],
                       cwd=wallet, check=True)
    src = out / "src"
    src.mkdir()
    for source in HERE.glob("*.rs"):
        shutil.copyfile(source, src / source.name)
    (src / "support").mkdir()
    fixture = checked(akita / "crates/akita-zk/tests/support/completion.rs", SUPPORT)
    # Keep the local prover pipe binary. Only the public diagnostic line moves.
    (src / "support/completion.rs").write_bytes(fixture.replace(b"println!(", b"eprintln!("))
    (src / "catalogs").mkdir()
    if not params.exists():
        generate(src, params, deps)
    for line in (HERE / "parameters.sha256").read_text().splitlines():
        digest, name = line.split()
        (src / "catalogs" / name).write_bytes(checked(params / name, digest))
    return src


def main() -> None:
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("out", "sealed", "akita", "catalogs", "deps", "norito"):
        parser.add_argument(key, type=Path)
    parser.add_argument("--check", action="store_true",
                        help="Type-check the companion without linking")
    args = parser.parse_args()
    out, sealed, akita, params, deps, norito = (
        p.resolve() for p in (args.out, args.sealed, args.akita, args.catalogs, args.deps, args.norito)
    )
    src = stage(out, sealed, akita, params, deps)
    flags = ["rustc", "+1.99.1", "--edition=2021", "--crate-name", "coeff_driver",
             "-C", "opt-level=1", "-C", "codegen-units=16", str(src / "main.rs")]
    for d in (deps, norito):
        flags.extend(["-L", f"dependency={d}"])
    for name in LINK:
        flags.extend(["--extern", library(deps, name)])
    flags.extend(["--extern", library(norito, "norito")])
    if args.check:
        flags.extend(["--emit=metadata", "--out-dir", str(out)])
    else:
        flags.extend(["-o", str(out / "coeff-driver")])
    subprocess.run(flags, cwd=out, check=True)


if __name__ == "__main__":
    main()
