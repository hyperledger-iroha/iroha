"""Fetch a near-limit executed block by height after four Rust validators have advanced."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

from check_native_peer import ROOT, advance, validators
from check_transfer_state import reader_seed, stored_block, wait_applied


DRIVER = """mod auth_get;
mod ledger_read;

fn exact(name: &[u8], mode: u8, out: &mut [u8]) -> bool uses io {
    let fd = os_open(&name, name.len(), mode);
    if fd < 0 { return false; }
    let mut at: usize = 0;
    let mut ok = true;
    while at < out.len() && ok decreases out.len() - at {
        let remaining = out.len() - at;
        let n = os_read(fd, &mut out, at, remaining);
        if n <= 0 { ok = false; } else { at += n as usize; }
    }
    let mut extra = [0u8; 1];
    let eof = os_read(fd, &mut extra, 0, 1);
    let closed = os_close(fd);
    ok && eof == 0 && closed == 0
}

fn main() -> u8 uses io {
    let outcome = probe(&mut scratch_bytes(33554432));
    outcome
}

fn probe(out: &mut [u8]) -> u8 uses io {
    let mut reader = auth_get::Reader { network: [0u8;32], seed:[0u8;32],
        account:[0u8;256], account_len:0 };
    let seed_file = b"reader.seed";
    let network_file = b"network";
    let seed = exact(&seed_file, 4, &mut reader.seed);
    let network = exact(&network_file, 0, &mut reader.network);
    if !seed || !network { return 2; }
    let key = ed25519_dalek::public_key(&reader.seed);
    let length = canonical_get::ed25519_account(&key, &mut reader.account);
    reader.account_len = match length { Some(v) => v, None => { return 2; } };
    let mut origin = [0u8;512];
    let used = os_arg(1, &mut origin);
    if used <= 0 { return 2; }
    let response = ledger_read::block(&origin, used as usize, &reader, 2, &mut out);
    let wiped = os_wipe(&mut reader.seed);
    if wiped != 0 { return 2; }
    let n = match response { Some(v) => v, None => { return 1; } };
    let mut digest = [0u8;32];
    let hashed = blake2::blake2b_prefix(&out, n, &mut digest);
    if !hashed { return 2; }
    print_uint(n as u64); println();
    let mut i: usize = 0;
    while i < 32 decreases 32 - i { print_uint(digest[i] as u64); println(); i += 1; }
    0
}
"""


def build(args, work):
    src = work / "src"
    src.mkdir()
    peer = ROOT.parent / "iroha-makoto/bins/iroha3_peer/src"
    for module in ("auth_get", "ledger_read"):
        for ext in ("mkt", "spec.mkt"):
            shutil.copyfile(peer / f"{module}.{ext}", src / f"{module}.{ext}")
    (src / "main.mkt").write_text(DRIVER)
    libs = ("iroha", "iroha_torii_shared", "ed25519_dalek", "blake2")
    (work / "Kamotsu.toml").write_text(
        '[package]\nname = "wire_probe"\nversion = "0.1.0"\nedition = "2027"\n'
        '[toolchain]\nmakoto="0.1.0"\n[capabilities]\nio=true\n[dependencies]\n'
        + "".join(f'{n}={{path={json.dumps(os.path.relpath(args.makoto_root / "libraries" / n, work))}}}\n'
                  for n in libs)
    )
    subprocess.run([args.kamotsu, "--package", work, "build"], check=True)
    return work / "target/debug/wire_probe"


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--makoto-root", type=Path, default=ROOT.parent / "makoto")
    p.add_argument("--kamotsu", type=Path, required=True)
    p.add_argument("--timeout", type=int, default=300)
    p.add_argument("--wire-load-bytes", type=int, default=16711680)
    for name, rel in (("irohad", "iroha3d"), ("kagami", "kagami"),
                      ("checkpoint", "examples/makoto_peer_checkpoint"),
                      ("load_driver", "examples/makoto_block_workload")):
        p.add_argument("--" + name.replace("_", "-"), dest=name, type=Path, default=ROOT / "target/debug" / rel)
    args = p.parse_args()
    for field in ("makoto_root", "kamotsu", "irohad", "kagami", "checkpoint", "load_driver"):
        setattr(args, field, getattr(args, field).resolve(strict=True))
    if not 1024 <= args.wire_load_bytes <= 16711680:
        p.error("--wire-load-bytes must be between 1024 and 16711680")
    args.iroha, args.npos_epoch_blocks, args.sample_asset = None, None, True
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix="makoto-historical-wire-") as temp:
        work = Path(temp).resolve()
        binary = build(args, work)
        with validators(args) as (controller, info):
            net = Path(info["network"])
            ports = [int(tomllib.loads((net / f"peer{i}.toml").read_text())["torii"]["address"]
                         .split("#")[0].rsplit(":", 1)[1]) for i in range(4)]
            stores = [net / f"nodes/peer{i}/state/kura/blocks/canonical" for i in range(4)]
            advance(controller, 2, wire_bytes=args.wire_load_bytes)
            advance(controller, 3, wire_bytes=65536)
            wait_applied(ports, 3, args.timeout)
            checkpoint = json.loads(subprocess.check_output([
                args.checkpoint, "--genesis", net / "genesis.signed.nrt", "--genesis-hash",
                (net / "genesis.expected_hash").read_text().strip(), "--chain-id", "makoto-local-observer",
                "--store", stores[0], "--last-height", "2",
            ], timeout=args.timeout))
            (work / "network").write_bytes(bytes.fromhex(checkpoint["block_hash"]))
            seed = work / "reader.seed"
            reader_seed(net / "client.toml", seed)

            def read(port):
                return subprocess.run([binary, f"http://127.0.0.1:{port}"], cwd=work,
                                      env=dict(os.environ, PATH=str(work / "empty")),
                                      stdin=subprocess.DEVNULL, capture_output=True, timeout=args.timeout)

            for index, (port, store) in enumerate(zip(ports, stores, strict=True)):
                wire = stored_block(store, 2, args.timeout)
                reply = read(port)
                reply.check_returncode()
                numbers = list(map(int, reply.stdout.splitlines()))
                if (len(wire) <= args.wire_load_bytes or numbers[:1] != [len(wire)]
                        or bytes(numbers[1:]) != hashlib.blake2b(wire, digest_size=32).digest()):
                    raise AssertionError(f"historical executed wire differs from validator {index} Kura")
                print(f"Validator {index} at H3 served {len(wire):,} canonical H2 bytes.", flush=True)
            seed.write_bytes(os.urandom(32))
            denied = read(ports[0])
            if denied.returncode != 1 or denied.stdout:
                raise AssertionError("unregistered reader must receive no historical bytes")
            print("Unregistered reader refused.")


if __name__ == "__main__":
    main()
