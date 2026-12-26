"""Collect a genuine Rust block from two complementary authenticated row sources across restart."""

import argparse
import filecmp
from contextlib import contextmanager
import hashlib
import json
import os
import selectors
from pathlib import Path
import shutil
import subprocess
import struct
import sys
import tempfile
import time
import tomllib

import check_native_peer as live

BASE = f"{2:020d}"


def wait_for(path, proc, timeout):
    deadline = time.monotonic() + timeout
    while not path.is_file():
        if proc.poll() is not None or time.monotonic() > deadline:
            raise RuntimeError(f"did not create {path.name}; child exit {proc.returncode}")
        time.sleep(0.05)


@contextmanager
def source(args, work, network, seat, indices, *, height=2, queued=()):
    kura = network / f"nodes/peer{seat}/state/kura/blocks/canonical"
    cmd = [
        args.source,
        network / f"peer{seat}.toml",
        network / "observer.toml",
        network / "genesis.signed.nrt",
        kura,
        str(height),
        indices,
        *queued,
    ]
    with (work / f"source-{seat}.log").open("a") as log:
        proc = subprocess.Popen(
            cmd, cwd=network, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True
        )
        try:
            with selectors.DefaultSelector() as waiting:
                waiting.register(proc.stdout, selectors.EVENT_READ)
                if not waiting.select(args.timeout):
                    raise TimeoutError(f"source {seat} did not start within {args.timeout} seconds")
            if proc.stdout.readline().strip() != "ready":
                raise RuntimeError(
                    f"source {seat} exited {proc.poll()}: {(work/f'source-{seat}.log').read_text()[-2000:]}"
                )
            yield
        finally:
            proc.stdin.close()
            proc.wait(timeout=args.timeout)


def prepare(args, work, through=2):
    # The stock validators create the block. The test source only serves their
    # signed Kura data after they stop, using the same disposable pinned identities.
    root = work / "validators"
    cmd = [
        sys.executable,
        "-B",
        live.HERE / "validator_network.py",
        "--irohad",
        args.irohad,
        "--kagami",
        args.kagami,
        "--load-driver",
        args.load_driver,
        "--work-dir",
        root,
        "--timeout",
        str(args.timeout),
        "--wire-transaction-cap",
        str(args.wire_bytes),
    ]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as fleet:
        try:
            info = {}
            for line in fleet.stdout:
                if line.strip() == "ready":
                    break
                k, v = line.rstrip().split(" ", 1)
                info[k] = v
            else:
                raise RuntimeError("stock validators failed to start")
            net = Path(info["network"])
            live.advance(fleet, 2, wire_bytes=args.wire_bytes, wire_count=1)
            for height in range(3, through + 1):
                live.advance(fleet, height)
            genesis = net / "genesis.signed.nrt"
            checkpoint = [
                args.checkpoint,
                "--genesis",
                genesis,
                "--genesis-hash",
                (net / "genesis.expected_hash").read_text().strip(),
                "--chain-id",
                "makoto-local-observer",
            ]
            anchor = work / "checkpoint.json"
            anchor.write_bytes(
                subprocess.check_output(
                    [*checkpoint, "--store", info["validator_store"], "--last-height", str(max(3, through))],
                    timeout=args.timeout,
                )
            )
            receipts, sizes = {}, {}
            oracle = live.from_validators(
                args, checkpoint, net, 2, args.wire_bytes - 128, 0, sizes, receipts
            )
            profiles = []
            origins = []
            for seat in (0, 1):
                cfg = tomllib.loads((net / f"peer{seat}.toml").read_text())
                profile = work / f"seat{seat}.profile"
                key = work / f"seat{seat}.key"
                subprocess.run(
                    [args.profile, net / "observer.toml", genesis, cfg["public_key"], profile, key],
                    cwd=net,
                    check=True,
                    timeout=args.timeout,
                )
                profiles.append(profile)
                origins.append(
                    "http://" + cfg["torii"]["address"].removeprefix("addr:").split("#")[0]
                )
        finally:
            fleet.stdin.close()
            if fleet.wait(timeout=args.timeout) != 0:
                raise RuntimeError("stock validator teardown failed")
    return net, anchor, profiles, origins, oracle, sizes, receipts


def continuous_failover(args, work, net, run, first, second, anchor, certified, archive):
    """Lose only the first source while one native follower stays alive through publication."""
    steady = work / "uninterrupted"
    log = work / "uninterrupted.log"
    proc = None
    try:
        with log.open("w") as output:
            with source(args, work, net, 0, first):
                proc = subprocess.Popen(
                    run(steady),
                    cwd=work,
                    env={**os.environ, "PATH": ""},
                    stdin=subprocess.DEVNULL,
                    stdout=output,
                    stderr=output,
                )
                for index in map(int, first.split(",")):
                    wait_for(steady / f"{BASE}.r{index:03x}", proc, args.timeout)
                assert not (steady / archive.name).exists()
            with source(args, work, net, 1, second):
                exit_code = proc.wait(timeout=args.timeout)
        if exit_code:
            raise RuntimeError(
                f"uninterrupted follow exited {exit_code}: {log.read_text()[-2000:]}"
            )
    finally:
        if proc is not None and proc.poll() is None:
            proc.terminate()
            proc.wait(timeout=args.timeout)
    current = live.receipts(
        "\n".join(line for line in log.read_text().splitlines() if line.startswith("certified "))
    )
    assert current == certified and live.native(args, work, "replay", anchor, steady) == certified
    assert filecmp.cmp(archive, steady / archive.name, shallow=False)
    assert not list(steady.glob(f"{BASE}.r???"))
    print(
        "The running follower handled loss of its first source and published the same archive byte for byte.",
        flush=True,
    )


def collect(args, work, trusted):
    net, anchor, profiles, origins, oracle, sizes, receipts = trusted
    (work / "empty").mkdir(exist_ok=True)
    history = work / "history"

    geometry = json.loads(anchor.read_text())["epochs"][0]["layout"]
    assert (geometry["data_shards"], geometry["parity_shards"]) == (4, 2)
    stripe_bytes = 4 * geometry["chunk_size"]
    stripes = (sizes[2] + stripe_bytes - 1) // stripe_bytes
    # Rotate the basis within each stripe. The second source repeats one row
    # already received before the interruption, including at the terminal stripe.
    first, second, added = [], [], []
    for stripe in range(stripes):
        shift = stripe % 6
        indexes = [stripe * 6 + (i + shift) % 6 for i in (0, 4, 1, 5)]
        first.extend(indexes[:2])
        second.extend([indexes[1], *indexes[2:]])
        added.extend(indexes[2:])

    def as_argument(indices):
        return ",".join(str(i) for i in indices)

    def run(history):
        return [
            args.binary,
            "follow",
            anchor,
            history,
            "2",
            profiles[0],
            work / "seat0.key",
            origins[0],
            profiles[1],
            origins[1],
        ]

    with source(args, work, net, 0, as_argument(first)), (work / "interrupted.log").open(
        "w"
    ) as log:
        proc = subprocess.Popen(
            run(history),
            cwd=work,
            env={**os.environ, "PATH": ""},
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=log,
        )
        try:
            for index in first:
                wait_for(history / f"{BASE}.r{index:03x}", proc, args.timeout)
            assert not (history / f"{BASE}.sync").exists()
        finally:
            proc.terminate()
            proc.wait(timeout=args.timeout)
    print(
        f"First authenticated source supplied {len(first)} rows across {stripes} stripes. Stopped the observer below threshold.",
        flush=True,
    )
    # Keep exact pre-publication private staged rows for the crash-after-link cases.
    before_cleanup = work / "published-before-cleanup"
    before_cleanup.mkdir()
    for row in history.glob(f"{BASE}.r???"):
        shutil.copy2(row, before_cleanup / row.name)
    with source(args, work, net, 1, as_argument(second)):
        for kind in ("scope", "source", "original", "slot"):
            damaged = work / kind
            shutil.copytree(history, damaged)
            row = damaged / f"{BASE}.r004"
            data = bytearray(row.read_bytes())
            if kind == "source":
                data[32:80] = profiles[1].read_bytes()[36:84]
            elif kind == "scope":
                data[0] ^= 1
            elif kind == "slot":
                # A complete, independently valid original from this same certified cut.
                data = (damaged / f"{BASE}.r000").read_bytes()
            else:
                data[-1] ^= 1
            row.write_bytes(data)
            p = subprocess.run(
                run(damaged),
                stdin=subprocess.DEVNULL,
                env={**os.environ, "PATH": ""},
                capture_output=True,
                text=True,
                timeout=args.timeout,
            )
            if p.returncode != 9 or "certified" in p.stdout or (damaged / f"{BASE}.sync").exists():
                raise AssertionError(f"substitution {kind}: {p.returncode} {p.stdout} {p.stderr}")
            print(
                f"Refused substituted {kind} before approving the second source's rows.", flush=True
            )
        r = subprocess.run(
            run(history),
            cwd=work,
            stdin=subprocess.DEVNULL,
            env={**os.environ, "PATH": ""},
            check=True,
            capture_output=True,
            text=True,
            timeout=args.timeout,
        )
    certified = live.receipts(
        "\n".join(line for line in r.stdout.splitlines() if line.startswith("certified "))
    )
    if certified != [oracle] or live.native(args, work, "replay", anchor, history) != certified:
        raise AssertionError("cross-source replay differs from four-validator certification")
    archive = history / f"{BASE}.sync"
    crash = before_cleanup / archive.name
    shutil.copy2(archive, crash)
    # A damaged published file cannot cause the remaining originals to be dropped.
    with crash.open("r+b") as f:
        f.seek(-1, os.SEEK_END)
        last = f.read(1)[0]
        f.seek(-1, os.SEEK_END)
        f.write(bytes([last ^ 1]))
    corrupt = subprocess.run(
        [args.binary, "replay", anchor, before_cleanup],
        env={**os.environ, "PATH": ""},
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=args.timeout,
    )
    assert corrupt.returncode and not corrupt.stdout
    assert len(list(before_cleanup.glob(f"{BASE}.r???"))) == len(first)
    shutil.copy2(archive, crash)
    assert live.native(args, work, "replay", anchor, before_cleanup) == certified
    assert not list(before_cleanup.glob(f"{BASE}.r???"))
    frames = []
    with archive.open("rb") as f:
        stop = archive.stat().st_size - sizes[2]
        while f.tell() < stop:
            (length,) = struct.unpack("<I", f.read(4))
            at = f.tell()
            data = f.read(length)
            assert len(data) == length
            frames.append((at, data))
        assert f.tell() == stop
    marker = b"IROHA3_OBSERVER_LOCAL_ORIGINAL_ROW_SOURCES_V1"
    label = b"IROHA3_OBSERVER_ROW_ORIGINS_V1"
    assert frames[0][1] == marker and frames[1][1][40:44] == b"\x07\0\0\0"
    assert len(frames) == 3 + 4 * stripes and all(
        f[1][40:44] == b"\x0b\0\0\0" for f in frames[2:-1]
    )
    at, metadata = frames[-1]
    assert metadata.startswith(label)
    header = len(label) + 64
    assert len(metadata) == header + 6 * stripes * 48
    keys = [p.read_bytes()[36:84] for p in profiles]
    expected_sources = {**dict.fromkeys(first, keys[0]), **dict.fromkeys(added, keys[1])}
    assert all(
        metadata[header + 48 * i : header + 48 * (i + 1)] == expected_sources.get(i, bytes(48))
        for i in range(6 * stripes)
    )
    # The map is an explicitly declared local frame within the same durable archive.
    # Altering or removing that frame must invalidate replay.
    for case in ("map-source", "map-cut", "removed-map"):
        bad = work / case
        bad.mkdir()
        path = bad / archive.name
        raw = bytearray(archive.read_bytes())
        if case == "removed-map":
            del raw[at - 4 : at + len(metadata)]
        else:
            raw[at + (header if case == "map-source" else len(label))] ^= 1
        path.write_bytes(raw)
        p = subprocess.run(
            [args.binary, "replay", anchor, bad],
            check=False,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=args.timeout,
        )
        assert p.returncode != 0 and not p.stdout, (case, p.returncode, p.stdout)
    assert not list(history.glob(f"{BASE}.r???"))
    continuous_failover(
        args, work, net, run, as_argument(first), as_argument(second), anchor, certified, archive
    )
    if args.capture:
        observed = {
            "certified_cut_binding": metadata[len(label) : len(label) + 32].hex(),
            "rows": {str(i): v.hex() for i, v in expected_sources.items()},
            "original_frames": len(expected_sources),
            "stripes": stripes,
            "stock_sources": [k.hex() for k in keys],
            "uninterrupted_archive_equal": True,
            "verified_after_publication_before_stage_cleanup": True,
            "refused_substitutions": [
                "scope",
                "source",
                "original",
                "slot",
                "map-source",
                "map-cut",
                "removed-map",
            ],
        }
        with tempfile.TemporaryDirectory(
            prefix=".makoto-row-origins-", dir=args.capture.parent
        ) as tmp:
            out = Path(tmp) / "capture"
            live.capture_public_history(
                out, anchor, history, args.binary, certified, sizes, receipts
            )
            dest = out / "transport-origins.json"
            dest.write_text(json.dumps(observed, indent=2) + "\n")
            with (out / "SHA256SUMS").open("a") as manifest:
                manifest.write(f"{hashlib.sha256(dest.read_bytes()).hexdigest()}  {dest.name}\n")
            out.rename(args.capture)
    print(
        f"Reopened after the interruption, authenticated the second source, preserved {len(first)} original rows per source, and matched all four Rust receipts.",
        flush=True,
    )


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name, rel in (
        ("irohad", "iroha3d"),
        ("kagami", "kagami"),
        ("load-driver", "examples/makoto_block_workload"),
        ("profile", "examples/makoto_peer_profile"),
        ("checkpoint", "examples/makoto_peer_checkpoint"),
        ("source", "examples/makoto_row_source"),
    ):
        p.add_argument("--" + name, type=Path, default=live.ROOT / "target/debug" / rel)
    p.add_argument(
        "--binary", type=Path, default=live.ROOT.parent / "iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer"
    )
    p.add_argument("--capture", type=Path)
    p.add_argument(
        "--wire-bytes",
        type=int,
        default=2048,
        help="canonical bytes in the single signed Rust workload transaction",
    )
    p.add_argument("--timeout", type=int, default=600)
    args = p.parse_args()
    for name in ("irohad", "kagami", "load_driver", "profile", "checkpoint", "source", "binary"):
        setattr(args, name, getattr(args, name).resolve(strict=True))
    if not 512 <= args.wire_bytes <= live.TX_BUDGET:
        p.error(f"--wire-bytes must be between 512 and {live.TX_BUDGET}")
    if args.capture and (args.capture.exists() or not args.capture.parent.is_dir()):
        p.error("--capture needs a new directory in an existing parent")
    with tempfile.TemporaryDirectory(prefix="makoto-cross-source-") as tmp:
        collect(args, Path(tmp), prepare(args, Path(tmp)))


if __name__ == "__main__":
    main()
