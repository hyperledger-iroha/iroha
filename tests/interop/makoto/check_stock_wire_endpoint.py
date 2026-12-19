"""Compare signed Torii historical-block responses and canonical Kura on four stock validators."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time
import tomllib

from check_live_rotation import from_kura, loopback
from check_native_peer import retain_public_kura
from check_transfer_state import same_except_commit_qc, stored_block


def write(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def qualify(args):
    dst = args.capture
    dst.mkdir(mode=0o700)
    net = args.network
    stores = [net / f"nodes/peer{i}/state/kura/blocks/canonical" for i in range(4)]
    deadline = time.monotonic() + args.timeout
    pin = net / "genesis.expected_hash"
    while not all((p / "blocks.index").exists() and (p / "blocks.index").stat().st_size >= 32 for p in stores):
        if time.monotonic() > deadline:
            raise TimeoutError("validators did not certify height 2")
        time.sleep(1)
    command = [args.checkpoint, "--genesis", net / "genesis.signed.nrt", "--genesis-hash",
               pin.read_text().strip(), "--chain-id", "makoto-local-observer"]
    for name in ("genesis.signed.nrt", "genesis.expected_hash"):
        shutil.copyfile(net / name, dst / name)
    anchor = json.loads(from_kura(deadline, stores[0], command, "--last-height", "2"))
    anchor.update(iroha_block_hash=anchor["block_hash"], genesis_hash=anchor["block_hash"],
                  chain_id_hex=b"makoto-local-observer".hex())
    write(dst / "checkpoint.json", anchor)
    ports = [loopback(tomllib.loads((net / f"peer{i}.toml").read_text())["torii"]["address"])[1] for i in range(4)]
    public = dst / "responses"
    public.mkdir()
    reports, statuses = {}, {}
    (dst / "wires").mkdir()
    for h in range(2, args.through + 1):
        while not all((p / "blocks.index").stat().st_size >= 16 * h for p in stores):
            if time.monotonic() > deadline:
                raise TimeoutError(f"validators did not publish height {h}")
            time.sleep(0.5)
        originals = [stored_block(p, h, args.timeout) for p in stores]
        original = originals[0]
        for i, wire in enumerate(originals):
            if not same_except_commit_qc(original, wire):
                raise ValueError(f"H{h} Kura fields other than the decision QC differ")
            if i == 0 or wire != original:
                folder = dst / ("wires" if i == 0 else f"wires-peer{i}")
                folder.mkdir(exist_ok=True)
                (folder / f"{h}.wire").write_bytes(wire)
        reports[h] = [json.loads(from_kura(deadline, store, command, "--tip", str(h))) for store in stores]
        row = reports[h][0]
        if any(r != row for r in reports[h]) or row["height"] != h:
            raise ValueError(f"H{h} finality differs between the four Kuras")
        write(dst / "rust-kura-receipts.json", reports)
        if h < args.from_height:
            continue
        write(dst / f"{h}.checkpoint.json", json.loads(from_kura(deadline, stores[0], command, "--anchor", str(h))))

        def signed(i):
            body = public / f"{h}.peer{i}.response"
            result = subprocess.check_output([args.sdk, net / "client.toml", str(ports[i]), str(h), body],
                                             text=True, timeout=args.timeout)
            report = json.loads(result)
            payload = body.read_bytes()
            report["body_sha256"] = hashlib.sha256(payload).hexdigest()
            report["local_kura_sha256"] = hashlib.sha256(originals[i]).hexdigest()
            if report["status"] == 200:
                if originals[i] != payload:
                    raise ValueError(f"H{h} signed Torii body differs from validator {i} Kura")
                # The same canonical bytes already exist in the public wire directory.
                body.unlink()
            write(public / f"{h}.peer{i}.json", report)
            return report

        with ThreadPoolExecutor(max_workers=4) as pool:
            statuses[h] = list(pool.map(signed, range(4)))
        write(dst / "http-results.json", statuses)
        print(f"H{h} proposal {row['payload_len']:,} bytes, original {len(original):,} bytes, "
              f"signed HTTP statuses {[r['status'] for r in statuses[h]]}.", flush=True)
    retain_public_kura(args, net, stores[0], dst / "kura", args.through, reports)
    with (dst / "SHA256SUMS").open("x") as listing:
        for path in sorted(dst.rglob("*")):
            if path.is_file() and path.name != "SHA256SUMS":
                with path.open("rb") as f:
                    digest = hashlib.file_digest(f, "sha256").hexdigest()
                listing.write(f"{digest}  {path.relative_to(dst)}\n")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("network", "capture", "sdk", "checkpoint"):
        p.add_argument("--" + name, required=True, type=lambda s: Path(s).resolve())
    p.add_argument("--from-height", type=int, default=7)
    p.add_argument("--through", type=int, required=True)
    p.add_argument("--timeout", type=int, default=4500)
    args = p.parse_args()
    if not 2 <= args.from_height <= args.through:
        p.error("expected 2 <= --from-height <= --through")
    os.umask(0o077)
    qualify(args)
