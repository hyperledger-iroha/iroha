"""Bind the canonical public fixture pairs to their generator, raw transcript and stamps.

The CLI supplies a writer only when mining. The ledger replays the retained
bytes independently and never starts a process or writes a receipt.
"""
from __future__ import annotations

from collections.abc import Callable
import hashlib
import os
from pathlib import Path

if __package__:
    from . import check_parliament_ballot_canonical_resources as probe
    from . import check_parliament_ballot_cold as cold
    from . import parliament_ballot_worker_shapes as wire
    from .parliament_ballot_exception_coverage import require
else:
    import check_parliament_ballot_canonical_resources as probe
    import check_parliament_ballot_cold as cold
    import parliament_ballot_worker_shapes as wire
    from parliament_ballot_exception_coverage import require

GENERATOR = "canonical_resource_fixtures"
MODES = ("accel", "portable")


def frame_digest(tag: bytes, first: bytes, second: bytes) -> bytes:
    """Both admission frames have two fields and no proof construction domain."""
    digest = hashlib.sha3_512()
    digest.update(len(tag).to_bytes(2, "little") + tag + b"\x02\x00")
    for field in (first, second):
        digest.update(len(field).to_bytes(4, "little"))
        digest.update(field)
    return digest.digest()


def check_stamp(manifest: dict, envelope: bytes, context: bytes, authorization: bytes) -> None:
    """Rebuild every authorization field and recompute payload and nonce work."""
    network, ballot = wire.split(envelope[wire.HEADER:])
    fields = wire.split(ballot)
    require([len(x) for x in fields] == [64, 4, 128, 64, 64, 33, 233_012]
            and len(network) == 32 and fields[5][:1] == b"\x20"
            and wire.frame("AnonymousBallotEnvelopeV1", envelope[wire.HEADER:]) == envelope,
            "invalid mining envelope")
    expected = wire.frame("AnonymousBallotAuthorizationV1", wire.join([network, *fields[:5], fields[6]]))
    require(authorization == expected, "mining authorization differs from envelope")
    try:
        checked = wire.Context.read(context)
        shape = checked.shape
        binding = wire.split(checked.policy[4])
        context_network = wire.split(checked.body)[0]
    except (IndexError, OverflowError) as error:
        raise ValueError("invalid mining context structure") from error
    require(shape[0] == manifest["seats"] and context_network == network and len(binding) == 5
            and fields[0].hex() == manifest["scope_hex"]
            and fields[4] == checked.profile == binding[0]
            and fields[4].hex() == manifest["profile_id_hex"]
            and binding[3] == b"\x1c",
            "inconsistent mining context or statement")
    payload = frame_digest(b"PARL/STAMP-PAYLOAD/v1", authorization, context)
    nonce = fields[5][1:]
    work = frame_digest(b"PARL/STAMP-WORK/v1", payload, nonce)
    bits = 512 - int.from_bytes(work, "big").bit_length()
    require(payload.hex() == manifest["stamp_payload_digest_hex"]
            and nonce.hex() == manifest["stamp_nonce_hex"]
            and bits == manifest["stamp_work_bits"] and bits >= manifest["stamp_difficulty_bits"] == 28,
            "mining payload digest or stamp work differs")


def unchanged(inputs: dict[Path, str]) -> bool:
    """Refuse path substitution even when the linked file contains the same bytes."""
    return all(path.is_file() and path.resolve() == path for path in inputs) and cold.unchanged(inputs)


def mining_command(root: Path, name: str, threads: int) -> list:
    """Use the accelerated generator for both workers and the largest applicable context."""
    count, variant = name[1:].split("-", 1)
    extra = ["--max-context"] if count == "1000" else []
    return [root / "accel" / GENERATOR, root / "fixtures" / name, count, threads, variant, *extra]


def mining_case(root: Path, repo: Path, name: str, threads: int, environment: dict) -> dict[Path, str]:
    """Bind the exact generation command, its exit and the four public output files."""
    log, folder = root / f"mine-{name}", root / "fixtures" / name
    inputs = {}

    def read(path: Path) -> bytes:
        require(path.is_file() and path.resolve() == path, f"{name}: missing or linked mining member: {path.name}")
        data = path.read_bytes()
        inputs[path] = probe.digest(data)
        return data

    command = probe.strict_json(read(log.with_suffix(".command.json")).decode())
    expected = list(map(str, mining_command(root, name, threads)))
    require(command == {"argv": expected, "cwd": str(repo), "env": environment}
            and read(log.with_suffix(".exit")) == b"0\n", f"{name}: wrong mining invocation or exit")
    read(log.with_suffix(".err"))
    manifest = probe.strict_json(read(folder / "manifest.json").decode())
    envelope = read(folder / "envelope.norito")
    context = read(folder / "context.norito")
    authorization = read(folder / "authorization.norito")
    require(isinstance(manifest, dict), f"{name}: invalid generator manifest")
    probe.validate_fixture(manifest, envelope, context)
    # The V1 envelope has its 32-byte nonce just before the three-byte
    # length of the proof. Both it and the authorization end in that proof.
    require(manifest["schema"] == "parliament-canonical-resource-fixture-v1"
            and name == f"s{manifest['seats']}-{manifest['variant']}"
            and type(manifest["threads"]) is int and manifest["threads"] == threads
            and type(manifest["stamp_attempts"]) is int and manifest["stamp_attempts"] > 0
            and manifest["stamp_nonce_hex"] == envelope[408:440].hex()
            and type(manifest["authorization_bytes"]) is int and len(authorization) == manifest["authorization_bytes"] > 0
            and type(manifest["proof_bytes"]) is int and manifest["proof_bytes"] == len(envelope) - cold.PROOF_START
            and authorization.endswith(envelope[cold.PROOF_START:])
            and all(manifest[key] is False for key in (
                "authenticated_chain_evidence", "native_execution_qualified", "current_candidate_qualified",
                "complete_64_mib_certificate", "full_profile_proved", "independent_external_cryptographic_review",
                "production_qualified")), f"{name}: inconsistent generator manifest")
    check_stamp(manifest, envelope, context, authorization)
    summary = (f"{folder}: seats={manifest['seats']}, proof={manifest['proof_bytes']} bytes, "
               f"envelope={len(envelope)} bytes, stamp={manifest['stamp_work_bits']} bits/"
               f"{manifest['stamp_attempts']} attempts, verifier={manifest['typed_verifier_result']}\n")
    require(read(log.with_suffix(".out")) == summary.encode(), f"{name}: mining summary differs")
    return inputs


def fixture_inputs(root: Path, repo: Path, originals: dict[Path, str], build_environment: Callable,
                   *, mine: int | None = None, run: Callable | None = None) -> dict:
    """Record or replay the six mining transcripts before using their shared fixtures."""
    require((mine is None) == (run is None), "missing or unexpected mining runner")
    directory, index, receipt = root / "fixtures", root / "fixtures.json", root / "mining.json"
    if mine is not None:
        directory.mkdir()
        threads = mine
        environment = build_environment(root, os.environ)
    else:
        require(receipt.resolve() == receipt and receipt.is_file(), "missing or linked mining receipt")
        raw = receipt.read_bytes()
        originals[receipt] = probe.digest(raw)
        recorded = probe.strict_json(raw.decode())
        require(isinstance(recorded, dict) and isinstance(recorded.get("env"), dict), "invalid mining receipt")
        threads = recorded["threads"]
        environment = build_environment(root, recorded["env"])
    require(type(threads) is int and threads > 0, "invalid mining thread count")
    generator = root / "accel" / GENERATOR
    inputs = {generator: originals[generator]}
    for mode in MODES:
        record = root / mode / "build-record.json"
        inputs[record] = originals[record]
    for name in cold.FULL:
        if mine is not None:
            require(unchanged(inputs), "generator or previous mining evidence changed before " + name)
            run(root / f"mine-{name}", mining_command(root, name, threads))
        inputs.update(mining_case(root, repo, name, threads, environment))
    fresh = {}
    fixtures = cold.load_fixtures([directory / name for name in cold.FULL], fresh)
    require(all(inputs[p] == digest for p, digest in fresh.items()), "fixture changed during pair validation")
    files = {str(p.relative_to(root)): h for p, h in fresh.items()}
    if mine is not None:
        probe.save_json(index, files)
    require(index.resolve() == index and index.is_file(), "missing or linked mining index")
    raw = index.read_bytes()
    require(probe.strict_json(raw.decode()) == files, "fixtures changed after mining")
    inputs[index] = probe.digest(raw)
    originals.update(inputs)
    require(unchanged(originals), "build or fixture inputs changed during mining or replay")
    expected = {"threads": threads, "env": environment,
                "sha256": {str(p.relative_to(root)): h for p, h in inputs.items()}}
    if mine is not None:
        probe.save_json(receipt, expected)
    else:
        require(recorded == expected, "mining evidence differs from generator build or transcripts")
    return fixtures
