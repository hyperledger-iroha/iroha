#!/usr/bin/env python3
"""Collect and independently replay candidate registration work on the charged diagnostic.

Use the preparation driver's registration stage on an idle Apple silicon host.
This uses public TEST_RECORD fixtures, never a credential or a timing sample.
The executable is the matching release resource_contract from the timing build.
"""
from __future__ import annotations

import argparse
from itertools import islice
import os
from pathlib import Path
import subprocess

if __package__:
    from . import (check_parliament_ballot_resource_contract as contract,
                   measure_parliament_ballot_cold as timing,
                   parliament_ballot_site_counts as sites,
                   parliament_ballot_verifier_schedule as schedule)
else:
    import check_parliament_ballot_resource_contract as contract
    import measure_parliament_ballot_cold as timing
    import parliament_ballot_site_counts as sites
    import parliament_ballot_verifier_schedule as schedule

probe, require = sites.probe, sites.require
CASES = ("valid", "late_invalid_coefficient", "truncated_record", "impossible_proof_length",
         "work_short", "byte_short", "arena_exhaustion")
SCHEMA = "parliament-registration-site-counts-v1"


def plans(repo: Path):
    """Specialize the reviewed cold schedule to the seven registration inputs."""
    stem, role, record, offset, fields = contract.fixture_record(repo, "candidate", 0)
    cases = list(islice(contract.cases(repo), len(CASES)))
    require(tuple(c["case"] for c in cases) == CASES and cases[0]["input"] == record
            and role == "registration" and all((c["row"], c["role"], c["fixture"], c["seats"]) ==
            ("candidate", role, stem, 0) for c in cases), "registration controls changed")
    source, = (c for c in schedule.report(repo)["cases"] if (c["row"], c["role"]) == ("candidate", role))
    path, = (p for p in source["paths"] if p["entry"] == "standalone_test_record")
    hashes = path["frontend_hashes"]
    profile = ["CRT_BYTES", "PARL/DESC/v1", "PARL/NS/v1", "PARL/NS/v1"]
    require([h["tag"] for h in hashes] == [*profile, "PARL/BODY/v1", *profile,
            "PARL/REG-AUTH/v1", "PARL/MU/REG/v1"], "standalone hash order changed")
    # verify_cold constructs the first profile *before* checking record lengths.
    prefix = sum(h["keccak_f1600"] for h in hashes[:4])
    body = len(fields["enc_body_context"])
    opaque = tuple(len(fields["enc_" + name]) for name in (
        "network_id", "authority", "assignment_id", "governance_attempt_id", "election_attempt_id", "body_role"))
    require(body <= 4096 and max(opaque) <= 256, "oversized registration statement")
    total = path["all_hashes_including_backend"]["keccak_f1600"]
    for index, lengths, suffix in (
        (4, (16, body), 0),
        (9, (16, 3, 64, body, *opaque, 64, 128), 0),
        (10, (body, *opaque, 64, 128, 64), 78),
    ):
        frame = hashes[index]
        size = schedule.front.frame_charge(frame["tag"].encode(), lengths, "vec" if suffix else "hash")["frame_bytes"]
        require(size + suffix <= frame["absorbed_bytes"], "registration frame exceeds the reviewed maximum")
        total += sites.model.sponge_permutations(size + suffix, 64, frame["rate"]) - frame["keccak_f1600"]
    phases = sites.field_products.verification("candidate", role)
    for i, case in enumerate(cases):
        full = i < 2
        work = {"aes256_keys": 0, "aes256_blocks": 0, "soft_aes256_encrypt": 0,
                "field_word_products": 0, "scalar_word_products": 0}
        if full:
            proof = case["input"][offset:]
            require(len(proof) == sum(sites.model.proof_layout("candidate", role).values()),
                    "wrong registration proof length")
            work.update(sites.proof_cipher_work(proof, role),
                        field_word_products=sites.field_products.word_products(phases),
                        scalar_word_products=sites.field_products.scalar_word_products(phases))
        yield case, {**work, "proof_verifications": int(full),
                     "keccak_f1600": total if full else prefix if i < 4 else 0}


def identity(root: Path, mode: str) -> tuple[dict, list[sites.Site]]:
    """Bind the approved standalone build, counter, exact image and decoded site table."""
    require(mode in timing.ledger.MODES, "invalid registration mode")
    folder = root / "timing"
    source = timing.bound(folder)
    timing.matched_sources(folder)
    binary = folder / f"release-{mode}-{timing.CHARGED}"
    for path in (binary, folder / "build.json", folder / "sources.json"):
        require(path.is_file() and path.resolve() == path and path.stat().st_nlink == 1,
                "missing or linked registration build member")
    counter = timing.ledger.checked_counter(root, timing.ROOT)
    image = sites.worker_image.Image.load(binary)
    require(image.sha256 == timing.read(folder / "build.json")["binaries"][mode]["sha256"],
            "registration image differs from the release build")
    table = sites.inventory(image, mode, registration_worker=True)
    return {"schema": SCHEMA, "mode": mode, "worker_sha256": image.sha256, "counter_sha256": counter,
            "build_sha256": timing.hash_file(folder / "build.json"), "source_sha256": source,
            "sites": sites.site_rows(table), "profile_qualified": False}, table


def request(root: Path, mode: str, folder: Path, case: dict, part: list[sites.Site], index: int) -> dict:
    """Bind the ordered batch to a fixed local executable, input, observer and control page."""
    worker = root / "timing" / f"release-{mode}-{timing.CHARGED}"
    return {"command": [str(worker), "candidate", "registration", str(folder / "record.bin"), *case["flags"]],
            "input_sha256": probe.digest(case["input"]), "ordinal": index,
            "addresses": [s.address for s in part], "cwd": str(folder),
            "env": {"DYLD_INSERT_LIBRARIES": str(root / timing.driver.COUNTER),
                    "SITE_COUNTER_FILE": str(folder / f"{index}.bin")}}


def launch(req: dict, header: dict) -> None:
    """Record the raw child response before making any interpretation."""
    timing.driver.wait_for_idle()
    require(not any(name in os.environ for name in req["env"]), "another observer is active")
    worker = Path(req["command"][0])
    library = Path(req["env"]["DYLD_INSERT_LIBRARIES"])
    require(worker.resolve() == worker and library.resolve() == library
            and timing.hash_file(worker) == header["worker_sha256"]
            and timing.hash_file(library) == header["counter_sha256"]
            and timing.hash_file(Path(req["command"][3])) == req["input_sha256"],
            "registration input, worker or observer changed")
    page = Path(req["env"]["SITE_COUNTER_FILE"])
    with page.open("xb") as stream:
        os.fchmod(stream.fileno(), 0o600)
        stream.write(sites.page(req["addresses"]))
    child = subprocess.run(req["command"], cwd=req["cwd"], env=req["env"], capture_output=True)
    probe.save_json(page.with_suffix(".json"), {"request": req, "exit": child.returncode,
                    "stdout_hex": child.stdout.hex(), "stderr_hex": child.stderr.hex()})


def replay_child(req: dict, mode: str, case: dict) -> dict[int, int]:
    """Check each count against the actual child's exit, verdict, charge and reservation."""
    page = Path(req["env"]["SITE_COUNTER_FILE"])
    row = timing.read(page.with_suffix(".json"))
    require(isinstance(row, dict) and row.keys() == {"request", "exit", "stdout_hex", "stderr_hex"}
            and sites.canonical(row["request"]) == sites.canonical(req)
            and row["stderr_hex"] == "" and type(row["exit"]) is int, "wrong registration child")
    raw = bytes.fromhex(row["stdout_hex"])
    require(raw.hex() == row["stdout_hex"], "noncanonical worker output")
    timing.worker_identity(case, mode, row["exit"], raw.decode(), {})
    return sites.read_page(page.read_bytes(), req["addresses"])


def campaign(root: Path, mode: str, *, collect: bool = False) -> dict:
    """Replay all controls from the files produced by the release worker, with no timing credits."""
    header, table = identity(root, mode)
    base = root / mode / "registration"
    manifest = base / "SHA256SUMS"
    if collect:
        base.mkdir(mode=0o700)
        probe.save_json(base / "identity.json", header)
    else:
        require(base.resolve() == base, "linked registration folder")
        original = timing.ledger.evidence_member(manifest).read_bytes()
        timing.ledger.checked_manifest(original, base, exhaustive=True)
    require(sites.canonical(header) == sites.canonical(timing.read(base / "identity.json")),
            "registration build, counter or site table differs")
    members = {"identity.json"}
    facts = {}
    for case, wanted in plans(timing.ROOT):
        folder = base / case["case"]
        record = folder / "record.bin"
        if collect:
            folder.mkdir()
            with record.open("xb") as stream:
                stream.write(case["input"])
        members.add(record.relative_to(base).as_posix())
        require(record.read_bytes() == case["input"], "wrong registration input")
        observed = {}
        for index, start in enumerate(range(0, len(table), sites.SLOTS)):
            part = table[start:start + sites.SLOTS]
            req = request(root, mode, folder, case, part, index)
            if collect:
                launch(req, header)
            observed.update(replay_child(req, mode, case))
            members.update(f"{case['case']}/{index}.{ext}" for ext in ("bin", "json"))
        facts[case["case"]] = sites.compare(mode, sites.totals(table, observed), wanted)
    if collect:
        with manifest.open("x") as stream:
            for name in sorted(members):
                stream.write(f"{timing.hash_file(base / name)}  {name}\n")
    else:
        require(original == manifest.read_bytes(), "registration manifest changed during replay")
    listed = timing.ledger.checked_manifest(timing.ledger.evidence_member(manifest).read_bytes(), base, exhaustive=True)
    require(listed.keys() == members,
            "unexpected or linked registration files")
    require(identity(root, mode)[0] == header, "registration inputs changed during campaign")
    return facts


def main(argv: list[str] | None = None) -> int:
    """Collect one release mode in a private worker directory."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workers", type=Path, required=True)
    parser.add_argument("--mode", choices=timing.ledger.MODES, required=True)
    args = parser.parse_args(argv)
    root = timing.ledger.evidence_root(args.workers)
    os.umask(0o077)
    require(not root.is_relative_to(timing.ROOT) and root.stat().st_uid == os.geteuid()
            and not root.stat().st_mode & 0o077 and (root / args.mode).resolve() == root / args.mode,
            "requires private worker directory")
    timing.driver.wait_for_idle()
    print(sites.canonical(campaign(root, args.mode, collect=True)).decode())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
