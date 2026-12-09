"""Check Rust transaction fixtures and their signed envelopes in Makoto."""

import argparse
import base64
import json
import os
import subprocess
import tempfile
from pathlib import Path


HERE = Path(__file__).resolve().parent
FIXTURES = HERE.parents[2] / "fixtures" / "norito_rpc"


def integer(value, bits, optional=False):
    if optional and value is None:
        return "None"
    if type(value) is not int or not int(optional) <= value < 1 << bits:
        raise ValueError(f"invalid transaction integer {value!r}")
    return f"Some({value}u{bits})" if optional else f"{value}u{bits}"


def fixture_case(entry, index, *, authenticate=False):
    name = entry["name"]
    filename = entry["encoded_file"]
    if filename != f"{name}.norito" or Path(filename).name != filename:
        raise ValueError(f"unexpected fixture file {filename!r}")
    payload = (FIXTURES / filename).read_bytes()
    signed = base64.b64decode(entry["signed_base64"], validate=True)
    if (
        payload != base64.b64decode(entry["payload_base64"], validate=True)
        or len(payload) != entry["encoded_len"]
        or len(signed) != entry["signed_len"]
    ):
        raise ValueError(f"{name} manifest and frame disagree")

    def array(data):
        return "[" + ", ".join(f"{byte}u8" for byte in data) + "]"

    size = max(len(payload), len(signed)) + 1
    # Allocate exactly the expected compact projection. Makoto writes the tag,
    # length and body independently and must consume the whole buffer.
    body_len = len(payload) - 40
    if body_len <= 0:
        raise ValueError(f"{name} is missing its payload")
    preimage_len = 4 + (body_len.bit_length() + 6) // 7 + body_len
    signature_check = ""
    if authenticate:
        network = bytes.fromhex(entry["network_id"].removeprefix("hash:").split("#")[0])
        if len(network) != 32:
            raise ValueError(f"{name} invalid deployment hash")
        signature_check = f"""
    let mut pin = {array(network)};
    let valid = transaction::verify_single(&signed, pin);
    if !valid {{ return 20; }}
    pin[0] ^= 1;
    let wrong_network = transaction::verify_single(&signed, pin);
    if wrong_network {{ return 21; }}"""
    return f"""fn case_{index}() -> u8 {{
    let mut body = {array(payload)};
    let encoded = {array(entry['signed_base64'].encode('ascii'))};
    let digest = {array(entry['payload_hash'].encode('ascii'))};
    let identity = {array(entry['signed_hash'].encode('ascii'))};
    let mut network = {array(entry['network_id'].encode('ascii'))};
    let mut preimage = [0u8; {preimage_len}];
    let mut signed = [0u8; {len(signed)}];
    let mut scratch = [0u8; {size}];
    let code = check_transaction(&mut body, &encoded, &mut signed, &mut scratch, &digest, &identity, &mut preimage, &mut network,
        {integer(entry['creation_time_ms'], 64)}, {integer(entry['time_to_live_ms'], 64, True)},
        {integer(entry['nonce'], 32, True)});
    if code != 0 {{ return code; }}{signature_check}
    0
}}

#[test]
fn fixture_{index}() {{
    let code = case_{index}();
    assert code == 0;
}}
"""


def fixture_program(entries, *, authenticate=False):
    if not entries:
        raise ValueError("no matching transaction fixtures")
    source = [(HERE / "transfer_frame.mkt").read_text()]
    source.extend(fixture_case(entry, i, authenticate=authenticate) for i, entry in enumerate(entries))
    source.append("fn main() -> u8 {")
    for i in range(len(entries)):
        source.append(f"    let result_{i} = case_{i}();")
        source.append(f"    if result_{i} != 0 {{ return result_{i}; }}")
    source.append("    0\n}\n")
    return "\n".join(source)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--makoto-root", type=Path, required=True,
                        help="Makoto checkout containing libraries/norito and the built compiler")
    parser.add_argument("--kamotsu", type=Path, help="override target/debug/kamotsu from that checkout")
    parser.add_argument("--backend", choices=("both", "interpreter", "native"), default="both")
    parser.add_argument("--fixture", default="transfer_asset", help="manifest name or 'all'")
    args = parser.parse_args()
    manifest = json.loads((FIXTURES / "transaction_fixtures.manifest.json").read_text())
    entries = [e for e in manifest["fixtures"] if args.fixture in ("all", e["name"])]
    if not entries or len({e["name"] for e in entries}) != len(entries):
        parser.error("unknown or duplicate transaction fixture")
    root = args.makoto_root.resolve()
    kamotsu = (args.kamotsu or root / "target" / "debug" / "kamotsu").resolve()
    with tempfile.TemporaryDirectory(prefix="iroha-makoto-transfer-") as work:
        package = Path(work)
        src = package / "src"
        src.mkdir()
        paths = {
            name: json.dumps(os.path.relpath(root / "libraries" / name, package.resolve()), ensure_ascii=False)
            for name in ("iroha_data_model", "iroha_crypto", "hex", "base64")
        }
        (package / "Kamotsu.toml").write_text(
            '[package]\nname = "transfer_frames"\nversion = "0.1.0"\nedition = "2027"\n'
            '\n[toolchain]\nmakoto = "0.1.0"\n'
            '\n[dependencies]\n'
            + "".join(f"{name} = {{ path = {path} }}\n" for name, path in paths.items())
        )
        if args.backend in ("both", "interpreter"):
            (src / "main.mkt").write_text(fixture_program(entries))
            # Each interpreter test gets its own execution budget.
            command = "run" if len(entries) == 1 else "test"
            subprocess.run([kamotsu, command], cwd=package, check=True)
            print(f"Interpreter passed transaction framing and projection checks ({len(entries)}).", flush=True)
        if args.backend in ("both", "native"):
            # Full curve verification exceeds the interpreter step budget.
            (src / "main.mkt").write_text(fixture_program(entries, authenticate=True))
            subprocess.run([kamotsu, "build"], cwd=package, check=True)
            subprocess.run([package / "target" / "debug" / "transfer_frames"], cwd=package, check=True)
            print(f"Checked native executable passed transaction and signature checks ({len(entries)}).")


if __name__ == "__main__":
    main()
