"""Check Iroha's canonical transfer payload and signed envelope in Makoto."""

import argparse
import base64
import json
import shutil
import subprocess
import tempfile
from pathlib import Path


HERE = Path(__file__).resolve().parent
FIXTURES = HERE.parents[2] / "fixtures" / "norito_rpc"


def fixture_vectors() -> str:
    manifest = json.loads((FIXTURES / "transaction_fixtures.manifest.json").read_text())
    (entry,) = (row for row in manifest["fixtures"] if row["name"] == "transfer_asset")
    payload = (FIXTURES / "transfer_asset.norito").read_bytes()
    signed = base64.b64decode(entry["signed_base64"], validate=True)
    if (
        entry["encoded_file"] != "transfer_asset.norito"
        or payload != base64.b64decode(entry["payload_base64"], validate=True)
        or len(payload) != entry["encoded_len"]
        or len(signed) != entry["signed_len"]
    ):
        raise ValueError("transfer_asset manifest and frame disagree")

    functions = []
    for name, frame in (("transfer_payload", payload), ("signed_transfer", signed)):
        numbers = ", ".join(map(str, frame))
        functions.append(f"pub fn {name}() -> [u8; {len(frame)}] {{ [{numbers}] }}")
    size = max(len(payload), len(signed)) + 1
    functions.append(f"pub fn scratch() -> [u8; {size}] {{ [0; {size}] }}")
    return "\n".join(functions) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--makoto-root", type=Path, required=True,
                        help="Makoto checkout containing examples/norito and the built compiler")
    parser.add_argument("--kamotsu", type=Path, help="override target/debug/kamotsu from that checkout")
    parser.add_argument("--backend", choices=("both", "interpreter", "native"), default="both")
    args = parser.parse_args()
    root = args.makoto_root.resolve()
    kamotsu = (args.kamotsu or root / "target" / "debug" / "kamotsu").resolve()
    norito = root / "examples" / "norito"
    with tempfile.TemporaryDirectory(prefix="iroha-makoto-transfer-") as work:
        package = Path(work)
        src = package / "src"
        src.mkdir()
        shutil.copyfile(norito / "Kamotsu.toml", package / "Kamotsu.toml")
        for module in ("frame", "payload", "sha256"):
            for suffix in (".mkt", ".spec.mkt"):
                name = module + suffix
                shutil.copyfile(norito / "src" / name, src / name)
        shutil.copyfile(HERE / "transfer_frame.mkt", src / "main.mkt")
        (src / "vectors.mkt").write_text(fixture_vectors())
        if args.backend in ("both", "interpreter"):
            subprocess.run([kamotsu, "run"], cwd=package, check=True)
            print("Interpreter passed both transfer frame checks.", flush=True)
        if args.backend in ("both", "native"):
            subprocess.run([kamotsu, "build"], cwd=package, check=True)
            subprocess.run([package / "target" / "debug" / "norito"], cwd=package, check=True)
            print("Checked native executable passed both transfer frame checks.")


if __name__ == "__main__":
    main()
