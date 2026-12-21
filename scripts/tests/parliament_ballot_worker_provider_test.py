"""Inert ARM64 words, synthetic build receipts and independently counted slice paths."""

import hashlib
import json
import struct

import pytest

import parliament_ballot_worker_provider as provider


def test_local_path_and_both_direct_call_directions(monkeypatch):
    drop = struct.pack("<6I", 0xd2800008, 0x3828681f, 0x91000508, 0xf10f011f, 0x54ffffa1, 0xd65f03c0)
    assert provider.checked_body("drop", drop, {})[3] == 0xf10f011f
    with pytest.raises(ValueError, match="instruction path"):
        provider.checked_body("drop", drop[:16] + bytes(4) + drop[20:], {})
    with pytest.raises(ValueError, match="length"):
        provider.checked_body("drop", drop[4:], {})
    normalized = struct.pack("<2I", 0x94000000, 0x94000000)
    monkeypatch.setitem(provider.BODIES, "caller", (2, hashlib.sha256(normalized).hexdigest()))
    monkeypatch.setitem(provider.CALLS, "caller", {0: "before", 1: "after"})
    addresses = {"caller": 100, "before": 92, "after": 116}
    words = struct.pack("<2I", 0x97fffffe, 0x94000003)
    assert len(provider.checked_body("caller", words, addresses)) == 2
    with pytest.raises(ValueError, match="direct call"):
        provider.checked_body("caller", words, {**addresses, "after": 120})


@pytest.mark.parametrize("mode,i,last,alignment", [("accel", 216, 262, 16), ("portable", 25, 57, 8)])
def test_constructor_table_and_store(mode, i, last, alignment):
    words = [0] * (last + 1)
    words[i - 9:i - 7] = [0x52807800, 0x52800001 | alignment << 5]
    words[i - 3], words[i - 1] = 0x52807802, 0x52800048
    # ADRP x9, PC-1 page and ADD x9, x9, #128.
    words[i:i + 3] = [0xf0ffffe9, 0x91020129, 0x14000000 | (last - i - 2)]
    words[last] = 0xa900a674
    constructor = struct.pack(f"<{len(words)}I", *words)
    section = {"address": 0x1080, "size": 32, "offset": 0, "zerofill": False}
    addresses = {"ctor": 0x2000, "drop": 256, mode: 320}
    table = struct.pack("<4Q", 256, 960, alignment, 320)
    measured = provider.provider_table(mode, table, section, constructor, addresses)
    assert measured["unslid_address"] == "0x1080" and measured["alignment"] == alignment
    for slot in range(4):
        changed = bytearray(table)
        changed[slot * 8] ^= 4
        with pytest.raises(ValueError, match="slots"):
            provider.provider_table(mode, changed, section, constructor, addresses)
    with pytest.raises(ValueError, match="store"):
        provider.provider_table(mode, table, section, constructor[:-4] + bytes(4), addresses)
    with pytest.raises(ValueError, match="outside"):
        provider.provider_table(mode, table, {**section, "size": 31}, constructor, addresses)


def synthetic_words():
    """Only opcode classes are used after the separate instruction identity check."""
    words = [0] * 720
    for start, blocks in [(83, 8), *((396 + 46 * i, 1) for i in range(7))]:
        words[start:start + 27 * blocks] = [0x4e284801, 0x4e286802] * (13 * blocks) + [0x4e284803] * blocks
    return tuple(words)


def test_all_eight_vector_and_tail_paths():
    instructions = synthetic_words()
    accel = [provider.slice_counts("accel", n, instructions) for n in range(1, 9)]
    assert [s["encrypt_instructions"] for s in accel] == [91, 143, 195, 247, 299, 351, 401, 430]
    assert [s["helper_instructions"] for s in accel] == [6 * n for n in range(1, 9)]
    soft = [provider.slice_counts("portable", n, ()) for n in range(1, 9)]
    assert [s["fixslice_calls"] for s in soft] == [1, 2, 3, 1, 2, 3, 4, 2]
    assert [s["encrypt_instructions"] for s in soft] == [4027, 8033, 12037, 4024, 8032, 12038, 16042, 8028]
    for n in (0, 9, True):
        with pytest.raises(ValueError, match="invalid"):
            provider.slice_counts("accel", n, instructions)
    with pytest.raises(ValueError, match="operation count"):
        provider.slice_counts("accel", 8, (0,) * len(instructions))


def case():
    # Three outputs of 64, 144 and 256 bytes, including the empty-tail branch.
    details = {
        "encrypt_calls_by_slice_length_1_to_8": [1, 0, 0, 1, 0, 0, 0, 3],
        "alternative_provider_paths": {
            "aarch64_aes": {"parallel_calls": 3, "tail_single_calls": 5, "lane_rounds": 29 * 14},
            "soft_u64": {"parallel_calls": 7, "tail_single_calls": 1, "lane_rounds": 32 * 14},
        },
        "full_batches_in_place": 3, "provider_drops": 3, "output_piece_copies": 2, "output_copy_bytes": 80,
    }
    return {"backend": {"prg_detail": details, "bounded_loops": {"internal_node_tests": 1},
                        "prg": {"aes256_input_blocks_upper_bound": 29}}}


@pytest.mark.parametrize("mode,encrypt", [("accel", 91 + 247 + 3 * 430),
                                          ("portable", 4027 + 4024 + 3 * 8028)])
def test_grouping_and_empty_tail(mode, encrypt):
    slices = [provider.slice_counts(mode, n, synthetic_words()) for n in range(1, 9)]
    workload = case()
    counts = provider.compose(workload, mode, slices)
    assert counts["encrypt_instructions"] == encrypt
    assert counts["fill_instructions"] == 216 + 230 + 107
    assert counts["normal_drop_instructions"] == 3 * 3842
    assert counts["indirect_encrypt_calls"] == 5 and counts["excluded_memcpy_bytes"] == 80
    workload["backend"]["prg"]["aes256_input_blocks_upper_bound"] -= 1
    with pytest.raises(ValueError, match="grouping"):
        provider.compose(workload, mode, slices)
    slices[3]["parallel_calls"] += 1
    with pytest.raises(ValueError, match="batching"):
        provider.compose(workload, mode, slices)


def test_refuse_ambiguous_capture_label(monkeypatch):
    image = {"function_starts": [16], "sections": {("__TEXT", "__text"): {},
             ("__TEXT", "__stubs"): {"address": 32, "size": 4}}}
    monkeypatch.setattr(provider, "parse_macho", lambda _: image)
    labels = "0010 <<iroha_zkp_vole::prg::Prg>::fill>:\n" * 2
    with pytest.raises(ValueError, match="ambiguous fill"):
        provider.inspect_paths(b"", labels, "0x20  1  _memcpy\n", "accel")
    with pytest.raises(ValueError, match="memcpy"):
        provider.inspect_paths(b"", labels, "0x24  1  _memcpy\n", "accel")


def test_build_source_custody(tmp_path):
    directory = tmp_path / "canonical/portable"
    directory.mkdir(parents=True)
    sha = "a" * 64
    raw = f"{sha}  main.rs\n".encode()
    for manifest in (raw, raw + raw):
        (directory / "source.sha256").write_bytes(manifest)
        (directory / "build.json").write_text(json.dumps({
            "source_manifest_sha256": hashlib.sha256(manifest).hexdigest()}))
        with pytest.raises(ValueError, match="repeated" if manifest != raw else "inputs differ"):
            provider.match_source(tmp_path, "canonical", "portable", {"main.rs": "b" * 64}, {})
    (directory / "source.sha256").write_bytes(raw)
    with pytest.raises(ValueError, match="manifest changed"):
        provider.match_source(tmp_path, "canonical", "portable", {"main.rs": sha}, {})


def test_four_worker_cli_fresh_output_and_source_match(tmp_path, monkeypatch):
    expected = {"proof.rs": "a" * 64}
    inventory = {"aggregate_sha256": "b" * 64, "files": expected}
    monkeypatch.setattr(provider.schedule.model, "reviewed_source_inventory", lambda repo: inventory)
    monkeypatch.setattr(provider.schedule, "report", lambda: {
        "source": {"proof_and_provider_sha256": "b" * 64},
        "cases": [dict(case(), row=row, role=role) for row in ("candidate", "comparator")
                  for role in ("vote", "registration")]})
    monkeypatch.setattr(provider.tls, "inspect_worker", lambda root, family, mode, inputs: {
        "binary_sha256": hashlib.sha256((family + mode).encode()).hexdigest(), "build_record_sha256": "",
        "stack_audit_sha256": "", "image_binding_sha256": "", "worker_root": "", "worker_address": ""})
    monkeypatch.setattr(provider, "inspect_paths", lambda image, dis, stubs, mode: (
        {}, [provider.slice_counts(mode, n, synthetic_words()) for n in range(1, 9)]))
    for family, worker in provider.tls.WORKERS.items():
        for mode in provider.tls.MODES:
            path = tmp_path / family / mode
            path.mkdir(parents=True)
            (path / worker).write_bytes(b"")
            raw = tmp_path / "stack" / family / mode / "raw"
            raw.mkdir(parents=True)
            for file in ["disassembly", "stubs"]:
                (raw / (file + ".txt")).write_text("")
            if family == "canonical":
                source = ("a" * 64 + "  proof.rs\n").encode()
                (path / "source.sha256").write_bytes(source)
                (path / "build.json").write_text(json.dumps({
                    "source_manifest_sha256": hashlib.sha256(source).hexdigest()}))
    build = tmp_path / "charged/build.json"
    build.write_text(json.dumps({"started_source_sha256": expected}))
    output = tmp_path / "receipt.json"
    args = ["--root", str(tmp_path), "--output", str(output)]
    assert provider.main(args) == 0
    receipt = json.loads(output.read_bytes())
    assert len(receipt["workers"]) == 4 and not receipt["actual_dispatch_verified"]
    assert not receipt["production_qualified"] and not receipt["profile_qualified"]
    assert len(receipt["workers"]["charged/portable"]["ordinary_case_ceilings"]) == 4
    assert list(receipt["workers"]["canonical/accel"]["ordinary_case_ceilings"]) == ["candidate/vote"]
    assert provider.main(args) == 1 and json.loads(output.read_bytes()) == receipt
    build.write_text(json.dumps({"started_source_sha256": {}}))
    with pytest.raises(ValueError, match="inputs differ"):
        provider.report(tmp_path)
