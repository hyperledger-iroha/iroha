"""Recover stock Rust proposals from different signed row subsets and sync consecutive heights."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import tomllib

import check_full_payload as full
import check_native_peer as live


def row_record(archive, spans, indices, path):
    """The signed Rust example emits index 95 first and index zero last."""
    path.parent.mkdir()
    with archive.open("rb") as source, path.open("xb") as target:
        for span in [spans[0], *(spans[full.ROW_COUNT - i] for i in indices)]:
            offset, size = span
            source.seek(offset - 4)
            frame = source.read(4 + size)
            assert len(frame) == 4 + size
            target.write(frame)
        source.seek(-full.PAYLOAD_SIZE, 2)
        shutil.copyfileobj(source, target)


def compare_partial(peer, checkpoint, path, expected, timeout):
    receipt = full.replay(peer, checkpoint, path.parent, 0, timeout)
    assert receipt == expected, "recovery differs from the all-original Rust archive"


def rejected(peer, checkpoint, path, codes, timeout):
    p = subprocess.run(
        [peer, "replay", checkpoint, path.parent],
        capture_output=True,
        text=True,
        timeout=timeout,
        stdin=subprocess.DEVNULL,
    )
    if p.stdout or p.returncode not in codes:
        raise AssertionError(
            f"{path.parent.name}: expected refusal {codes}, got {p.returncode} {p.stdout} {p.stderr}"
        )
    print(f"{path.parent.name}: refused ({p.returncode})", flush=True)


def full_size(args, work):
    source = work / "rust"
    subprocess.run([args.oracle, source], check=True, timeout=args.timeout)
    archive = source / "archive" / full.HEIGHT_FILE
    spans = full.frame_offsets(archive)
    checkpoint = source / "checkpoint.json"
    receipt = full.replay(args.binary, checkpoint, archive.parent, 0, args.timeout)
    assert len(receipt) == 66 and receipt[:2] == ["certified", "2"]
    # Read column-major in reverse stripe order. Each stripe chooses a different
    # four-row basis. Across the whole payload every data and parity index is used.
    n, stripes = 6, 16
    assert n * stripes == full.ROW_COUNT
    rows = [s * n + (s + r) % n for r in range(4) for s in reversed(range(stripes))]
    assert len(set(rows)) == 64
    partial = work / "minimal" / full.HEIGHT_FILE
    row_record(archive, spans, rows, partial)
    compare_partial(args.binary, checkpoint, partial, receipt, args.timeout)
    hashes = bytes(map(int, receipt[2:34])).hex()
    print(f"Rust H2 {hashes}: recovered 16 MiB from 64 originals in 16 stripes.", flush=True)
    extra = [s * n + (s + 4) % n for s in range(0, stripes, 2)]
    additional = work / "additional" / full.HEIGHT_FILE
    row_record(archive, spans, rows + extra, additional)
    compare_partial(args.binary, checkpoint, additional, receipt, args.timeout)
    print(
        "Rechecked eight original surplus rows recorded after every stripe reached threshold.",
        flush=True,
    )

    insufficient = work / "insufficient" / full.HEIGHT_FILE
    row_record(archive, spans, rows[:-1], insufficient)
    rejected(args.binary, checkpoint, insufficient, {2, 9, 10}, args.timeout)
    duplicate = work / "duplicate-after-threshold" / full.HEIGHT_FILE
    row_record(archive, spans, rows + [rows[-1]], duplicate)
    rejected(args.binary, checkpoint, duplicate, {9}, args.timeout)
    damaged = work / "altered-extra-row" / full.HEIGHT_FILE
    row_record(archive, spans, rows + [extra[0]], damaged)
    offset = spans[0][0] + spans[0][1] + sum(4 + spans[full.ROW_COUNT - i][1] for i in rows) + 4
    full.forge_frame(damaged, (offset, spans[full.ROW_COUNT - extra[0]][1]))
    rejected(args.binary, checkpoint, damaged, {9}, args.timeout)
    for case in ("long-tail", "short-tail", "altered-body", "changed-row-length"):
        path = work / case / full.HEIGHT_FILE
        path.parent.mkdir()
        shutil.copyfile(partial, path)
        with path.open("r+b") as stream:
            if case == "long-tail":
                stream.seek(0, 2)
                stream.write(b"x")
            elif case == "short-tail":
                stream.truncate(path.stat().st_size - 1)
            elif case == "altered-body":
                stream.seek(-1, 2)
                b = stream.read(1)[0]
                stream.seek(-1, 2)
                stream.write(bytes([b ^ 1]))
            else:
                stream.seek(spans[0][0] + spans[0][1])
                _, size = spans[full.ROW_COUNT - rows[0]]
                stream.write(struct.pack("<I", size - 1))
        rejected(args.binary, checkpoint, path, {2, 9, 10}, args.timeout)
    bad = work / "rust-inconsistent"
    subprocess.run([args.oracle, bad, "inconsistent-omitted-row"], check=True, timeout=args.timeout)
    bad_arc = bad / "archive" / full.HEIGHT_FILE
    bad_path = work / "signed-inconsistent-omitted-row" / full.HEIGHT_FILE
    assert 5 not in rows
    row_record(bad_arc, full.frame_offsets(bad_arc), rows, bad_path)
    rejected(args.binary, bad / "checkpoint.json", bad_path, {10}, args.timeout)
    if args.capture:
        if checkpoint.read_bytes() != (bad / "checkpoint.json").read_bytes():
            raise AssertionError("the honest and inconsistent fixtures must share one anchor")
        with tempfile.TemporaryDirectory(
            dir=args.capture.parent, prefix=".erasure-capture-"
        ) as tmp:
            out = Path(tmp) / "archive"
            out.mkdir()
            shutil.copyfile(checkpoint, out / "checkpoint.json")
            for name, path in (
                ("all-96", archive),
                ("selected-64", partial),
                ("surplus-72", additional),
                ("inconsistent-omitted", bad_path),
            ):
                (out / name).mkdir()
                shutil.copyfile(path, out / name / full.HEIGHT_FILE)
            (out / "comparison.json").write_text(
                json.dumps(
                    {
                        "oracle_sha256": hashlib.sha256(args.oracle.read_bytes()).hexdigest(),
                        "native_sha256": hashlib.sha256(args.binary.read_bytes()).hexdigest(),
                        "payload_bytes": full.PAYLOAD_SIZE,
                        "stripe_width": n,
                        "required_rows": 4,
                        "stripes": stripes,
                        "minimum_indices": rows,
                        "additional_indices": extra,
                        "inconsistent_row": 5,
                        "refusal_exit": 10,
                        "receipt": " ".join(receipt),
                    },
                    indent=2,
                )
                + "\n"
            )
            files = sorted(f for f in out.rglob("*") if f.is_file())
            with (out / "SHA256SUMS").open("w") as sums:
                for f in files:
                    with f.open("rb") as src:
                        digest = hashlib.file_digest(src, "sha256").hexdigest()
                    sums.write(f"{digest}  {f.relative_to(out)}\n")
            if args.capture.exists():
                raise FileExistsError(args.capture)
            out.rename(args.capture)


def count_originals(path, size):
    """Count complete original messages up to the independently observed Rust proposal size."""
    end = path.stat().st_size - size
    tags = []
    with path.open("rb") as f:
        while f.tell() < end:
            (length,) = struct.unpack("<I", f.read(4))
            frame = f.read(length)
            assert len(frame) == length and frame[:4] == b"NRT0"
            tags.append(int.from_bytes(frame[40:44], "little"))
        assert f.tell() == end and len(f.read()) == size
    assert tags[0] == 7 and all(t == 11 for t in tags[1:])
    return len(tags) - 1


def two_heights(args, work):
    args.wire_load_bytes = 4096
    args.npos_epoch_blocks = None
    args.iroha = None
    history, anchor = work / "history", work / "checkpoint.json"
    (work / "empty").mkdir()
    with live.validators(args) as (network, info):
        net = Path(info["network"])
        genesis = net / "genesis.signed.nrt"
        cmd = [
            args.checkpoint,
            "--genesis",
            genesis,
            "--genesis-hash",
            (net / "genesis.expected_hash").read_text().strip(),
            "--chain-id",
            "makoto-local-observer",
        ]
        profile, key = work / "profile", work / "key"
        subprocess.run(
            [args.profile, net / "observer.toml", genesis, info["remote"], profile, key],
            cwd=net,
            check=True,
            timeout=args.timeout,
        )
        height = int(info.get("height", 1))
        assert height in (1, 2), height
        if height == 1:
            live.advance(network, 2, wire_bytes=2048)
        anchor.write_bytes(
            subprocess.check_output(
                [*cmd, "--store", info["validator_store"], "--last-height", "3"],
                timeout=args.timeout,
            )
        )
        live.advance(network, 3, wire_bytes=4096)
        epoch = json.loads(anchor.read_bytes())["epochs"][0]
        assert epoch["last"] >= 3
        receipts, sizes = {}, {}
        expected = [
            live.from_validators(args, cmd, net, h, 1, epoch["epoch"], sizes, receipts)
            for h in (2, 3)
        ]
        torii = (
            tomllib.loads((net / "peer0.toml").read_text())["torii"]["address"]
            .removeprefix("addr:")
            .split("#")[0]
        )
        result = live.native(
            args, work, "sync", anchor, history, "3", profile, key, "http://" + torii
        )
        assert result == expected
        for h in (2, 3):
            assert sizes[h] <= epoch["layout"]["chunk_size"] * epoch["layout"]["data_shards"]
            originals = count_originals(history / f"{h:020d}.sync", sizes[h])
            k, m = epoch["layout"]["data_shards"], epoch["layout"]["parity_shards"]
            assert originals == k and m > 0, (originals, k, m)
            print(
                f"H{h}: archived {k} of {k+m} actual rows and matched all four Rust Kura receipts.",
                flush=True,
            )
    assert live.native(args, work, "replay", anchor, history) == expected
    if args.capture:
        live.capture_public_history(
            args.capture, anchor, history, args.binary, expected, sizes, receipts
        )
    print(
        "Single pinned P2P session acquired H2 and H3 with the stock full-row sender; offline replay agreed.",
        flush=True,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("full-size", "two-heights"))
    parser.add_argument(
        "--binary", type=Path, default=live.ROOT.parent / "iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer"
    )
    parser.add_argument(
        "--oracle", type=Path, default=live.ROOT / "target/debug/examples/makoto_full_payload"
    )
    parser.add_argument(
        "--capture",
        type=Path,
        help="retain the public checkpoint, selected archives and comparison",
    )
    for option, bin_name in (
        ("irohad", "iroha3d"),
        ("kagami", "kagami"),
        ("profile", "examples/makoto_peer_profile"),
        ("checkpoint", "examples/makoto_peer_checkpoint"),
        ("load-driver", "examples/makoto_block_workload"),
    ):
        parser.add_argument("--" + option, type=Path, default=live.ROOT / "target/debug" / bin_name)
    parser.add_argument("--timeout", type=int, default=600)
    args = parser.parse_args()
    for name in [
        "binary",
        *(
            ["oracle"]
            if args.mode == "full-size"
            else ["irohad", "kagami", "profile", "checkpoint", "load_driver"]
        ),
    ]:
        setattr(args, name, getattr(args, name).resolve(strict=True))
    if args.capture and (args.capture.exists() or not args.capture.parent.is_dir()):
        parser.error("--capture needs a new directory in an existing parent")
    with tempfile.TemporaryDirectory(prefix="makoto-erasure-") as tmp:
        (full_size if args.mode == "full-size" else two_heights)(args, Path(tmp))


if __name__ == "__main__":
    main()
