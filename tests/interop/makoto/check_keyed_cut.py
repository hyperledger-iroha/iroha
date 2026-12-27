"""Exercise the native lookup-state CLI against the Rust certified keyed State fixture."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess


def exercise(binary: Path, cut: Path, origin: str) -> None:
    evidence = cut / "evidence"
    evidence.mkdir(mode=0o700)
    environment = {**os.environ, "PATH": ""}
    # The operator supplies the deployment schema pin independently. Use the emitted native
    # directory as the actual lookup input for every signed HTTP and offline replay below.
    export_dir = cut / "native-schema"
    export_dir.mkdir(mode=0o700)
    bundle_command = [binary, "keyed-directory", cut / "schema.pin", cut / "schema.bundle.nrt", export_dir]
    subprocess.run(bundle_command, capture_output=True, env=environment, timeout=90, check=True)
    directory = export_dir / "directory.bin"
    assert directory.read_bytes() == (cut / "directory").read_bytes()
    (cut / "foreign.pin").write_bytes(bytes(32))
    refused_dir = cut / "refused-schema"
    refused_dir.mkdir(mode=0o700)
    invalid = subprocess.run([*bundle_command[:2], cut / "foreign.pin", bundle_command[3], refused_dir],
                             capture_output=True, env=environment, timeout=90)
    assert invalid.returncode != 0 and not (refused_dir / "directory.bin").exists()
    session = [binary, "lookup-state", cut / "checkpoint.json", cut / "history", "2", evidence]

    def lookup(name, endpoint=origin, succeed=True, invocation=session):
        args = [*invocation, endpoint, cut / "reader.seed", cut / "selection", directory,
                "world.accounts", cut / (name + ".key")]
        result = subprocess.run(args, env=environment, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
        rows = [line for line in result.stdout.decode().splitlines() if line.startswith("row ")]
        if succeed:
            expected = "row 2 absent" if name == "absent" else None
            if name == "member" and len(rows) == 1:
                fields = rows[0].split()
                if len(fields) == 5 and fields[:3] == ["row", "2", "present"]:
                    start, length = map(int, fields[3:])
                    value = (cut / "member.value").read_bytes()
                    reference = (cut / "member.reference").read_bytes()
                    if len(value) == length and reference[start:start + length] == value:
                        expected = rows[0]
            if result.returncode != 0 or expected is None or rows != [expected]:
                raise AssertionError(f"{name} status={result.returncode}, rows={rows}, stderr={result.stderr.decode()}")
        elif result.returncode == 0 or rows:
            raise AssertionError(f"invalid {name} evidence released a row (status={result.returncode}, rows={rows})")
        return rows

    member = lookup("member")
    absent = lookup("absent")
    if (evidence / "2.wire").read_bytes() != (cut / "certified.wire").read_bytes():
        raise AssertionError("the signed executed-block GET differs from the independently verified Rust original")
    found = list(evidence.glob("2.*.row.nrt"))
    expected = {name: (cut / f"{name}.reference").read_bytes() for name in ("member", "absent")}
    cache = {name: path for name, original in expected.items() for path in found if path.read_bytes() == original}
    if set(cache) != set(expected) or len(found) != 2:
        raise AssertionError("the two signed keyed POSTs differ from independently verified Rust replies")

    # The complete 32-row cut must be received together, authenticated in caller order and
    # atomically published. No individual replies can fill missing rows.
    positions = sorted(cut.glob("batch-*.key"))
    if len(positions) != 32 or [p.read_bytes() for p in positions] != sorted(p.read_bytes() for p in positions):
        raise AssertionError("the Rust batch fixture must provide exactly 32 distinct ordered keys")
    fixture_batch = (cut / "batch.reference").read_bytes()
    member_key = (cut / "member.key").read_bytes()
    member_value = (cut / "member.value").read_bytes()

    def batch(keys, endpoint, succeed, invocation=session):
        args = [*invocation, endpoint, cut / "reader.seed", cut / "selection", directory]
        for key in keys:
            args.extend(["world.accounts", key])
        result = subprocess.run(args, env=environment, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=120)
        rows = [line.split() for line in result.stdout.decode().splitlines() if line.startswith("row ")]
        if not succeed:
            if result.returncode == 0 or rows:
                raise AssertionError("an invalid or incomplete batch exposed a row")
            return
        if result.returncode or len(rows) != len(keys):
            raise AssertionError(f"batch status {result.returncode}, {len(rows)} rows, {result.stderr.decode()}")
        for line, key in zip(rows, keys, strict=True):
            if key.read_bytes() == member_key:
                if len(line) != 5 or line[:3] != ["row", "2", "present"]:
                    raise AssertionError("batch lost the existing account")
                at, length = map(int, line[3:])
                if length != len(member_value) or fixture_batch[at:at + length] != member_value:
                    raise AssertionError("membership output does not address the original verified row")
            elif line != ["row", "2", "absent"]:
                raise AssertionError("batch failed to prove absence")

    batch(positions, origin, True)
    new_entries = set(evidence.glob("2.*.row.nrt")) - set(cache.values())
    if len(new_entries) != 1:
        raise AssertionError("the signed HTTP batch must populate exactly one original response")
    batch_path = new_entries.pop()
    if batch_path.read_bytes() != fixture_batch:
        raise AssertionError("the original signed Rust batch differs from the native response")
    # The cache is sufficient for a fresh process with an unavailable loopback origin.
    offline = "http://127.0.0.1:1"
    batch(positions, offline, True)
    batch([positions[0], positions[0]], offline, False)
    batch(positions[::-1], offline, False)
    batch(positions + [positions[-1]], offline, False)
    batch(positions[:-1], offline, False)
    try:
        batch_path.write_bytes((cut / "batch-swapped.reference").read_bytes())
        batch(positions, offline, False)
        batch_path.write_bytes(fixture_batch[:-1])
        batch(positions, offline, False)
    finally:
        batch_path.write_bytes(fixture_batch)
    if lookup("member", offline) != member or lookup("absent", offline) != absent:
        raise AssertionError("restart changed the verified receipts")
    (cut / "late-history").mkdir(mode=0o700)
    late = [binary, "lookup-state", cut / "late-checkpoint.json", cut / "late-history", "2", evidence]
    batch(positions, offline, True, invocation=late)
    if lookup("member", offline, invocation=late) != member or lookup("absent", offline, invocation=late) != absent:
        raise AssertionError("an independently verified H2 checkpoint and empty successor history changed the receipts")
    try:
        cache["member"].write_bytes(expected["absent"])
        lookup("member", offline, succeed=False)
        cache["member"].write_bytes(expected["member"])
        original = (evidence / "2.wire").read_bytes()
        (evidence / "2.wire").write_bytes(original[:-1])
        lookup("absent", offline, succeed=False)
        (evidence / "2.wire").write_bytes((cut / "genesis.nrt").read_bytes())
        lookup("member", offline, succeed=False)
        (evidence / "2.wire").write_bytes(original)
        pair = (cut / "selection").read_bytes()
        (cut / "selection").write_bytes(pair[:-1] + bytes([pair[-1] ^ 1]))
        lookup("member", offline, succeed=False)
        (cut / "selection").write_bytes(pair)
        lookup("member", offline)
    finally:
        cache["member"].write_bytes(expected["member"])
    print(json.dumps({"height": 2, "stock_torii": True, "member": member[0], "absence": absent[0],
                      "restart": True, "late_checkpoint": True, "wrong_row_refused": True, "truncated_block_refused": True,
                      "wrong_block_refused": True, "wrong_schema_refused": True, "batch_rows": 32,
                      "native_schema_bundle": True, "wrong_bundle_pin_refused": True, "batch_all_or_nothing": True, "batch_restart": True, "batch_late_checkpoint": True}, sort_keys=True))
    output = os.environ.get("MAKOTO_KEYED_PUBLIC_EVIDENCE")
    if output:
        public = Path(output)
        public.mkdir(parents=True, exist_ok=False)
        for name in ("checkpoint.json", "late-checkpoint.json", "genesis.nrt", "certified.wire", "directory", "selection",
                     "schema.pin", "schema.bundle.nrt", "member.key", "absent.key", "member.value", "member.reference", "absent.reference"):
            shutil.copyfile(cut / name, public / name)
        for item in [*positions, cut / "batch.reference", cut / "batch-swapped.reference"]:
            shutil.copyfile(item, public / item.name)
        shutil.copytree(cut / "history", public / "history", ignore=shutil.ignore_patterns(".writer.lock"))
        shutil.copytree(evidence, public / "evidence", ignore=shutil.ignore_patterns(".*lock"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("cut", type=Path)
    parser.add_argument("origin")
    args = parser.parse_args()
    exercise(args.binary.resolve(), args.cut.resolve(), args.origin)


if __name__ == "__main__":
    main()
