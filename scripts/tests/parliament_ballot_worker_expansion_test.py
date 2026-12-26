"""Control mutations and source cross-checks for the retained ARM64 expansion paths."""

import json
from pathlib import Path
import struct

import pytest

from parliament_ballot_measurement import measured_tool_digest

import parliament_ballot_worker_expansion as audit

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222"


def test_arm_table_address_and_all_counter_branches(monkeypatch):
    # The only masked fields must reproduce this exact constant region,
    # even when the ADRP has a negative displacement.
    words = [0] * 206
    words[23:25] = [0xf0ffffea, 0x9102014a]
    words[29] = words[49] = 0x4e284801
    words[180:193] = [0x4e287802] * 13
    body = struct.pack("<206I", *words)
    words[23:25] = [0x9000000a, 0x9100014a]
    monkeypatch.setattr(audit, "ARM_PATH", audit.digest(struct.pack("<90I", *words[:54], *words[170:])))
    constants = struct.pack("<10I", *audit.CONSTANTS)
    section = {"address": 0x1080, "offset": 0, "size": 40, "zerofill": False}
    result = audit.arm_expansion(body, 0x2000, section, constants)
    assert result == {"instruction_visits": 15 + 52 * 12 + 6 * 3 + 7 * 11 + 39 + 36,
                      "sub_word_aese": 13, "inverse_mix_columns": 13}
    for index in (12, 29, 36, 42, 47, 52, 170, 205):
        changed = bytearray(body)
        changed[4 * index] ^= 1
        with pytest.raises(ValueError, match="instructions"):
            audit.arm_expansion(changed, 0x2000, section, constants)
    for altered in ({"size": 39}, {"offset": 1}, {"address": 0x1084}, {"zerofill": True}):
        with pytest.raises(ValueError, match="constant table"):
            audit.arm_expansion(body, 0x2000, {**section, **altered}, constants)
    for altered in (bytes(40), constants[:-1]):
        with pytest.raises(ValueError, match="constant table"):
            audit.arm_expansion(body, 0x2000, section, altered)
    with pytest.raises(ValueError, match="short"):
        audit.arm_expansion(body[:-1], 0x2000, section, constants)


def test_normalized_portable_body_rejects_retargeted_call(monkeypatch):
    normalized = struct.pack("<3I", 0x94000000, 0x94000000, 0xd65f03c0)
    monkeypatch.setitem(audit.PORTABLE, "fixture", (3, audit.digest(normalized)))
    monkeypatch.setitem(audit.CALLS, "fixture", {0: "before", 1: "after"})
    addr = {"fixture": 100, "before": 92, "after": 116}
    words = struct.pack("<3I", 0x97fffffe, 0x94000003, 0xd65f03c0)
    audit.check_portable_body("fixture", words, addr)
    for key in ("before", "after"):
        with pytest.raises(ValueError, match="target"):
            audit.check_portable_body("fixture", words, {**addr, key: addr[key] + 4})
    with pytest.raises(ValueError, match="instructions"):
        audit.check_portable_body("fixture", words[:-4] + bytes(4), addr)
    with pytest.raises(ValueError, match="size"):
        audit.check_portable_body("fixture", words[:-4], addr)


def retained_constructors(keys):
    """Independent operation counts for the archived 960-byte boxed providers only.

    Each 256-bit seed supplies the first two round keys. The remaining 13
    updates use the software word helpers or the ARM substitution instruction.
    The archived ARM constructor also prepared an inverse schedule.
    """
    updates = (15 - 2) * keys
    return {"provider_drops": keys, "alternative_provider_paths": {
        "soft_u64": {"forward_key_schedule_calls": keys,
                     "key_expansion": {"memshift32": updates, "xor_columns": updates,
                                       "bitslices": 2 * keys, "sub_bytes": updates}},
        "aarch64_aes": {"forward_key_schedule_calls": keys,
                        "key_expansion": {"inverse_mix_columns": updates, "sub_word_aese": updates}},
    }}


def test_portable_helpers_and_source_dispatch():
    result = audit.portable_expansion()
    schedule = 32 + len(range(0x80, 0x3b0, 0x88)) * 47 + 25 + 13
    schedule += len(range(0xf0, 0x3f0, 0x100)) * 124 + 156
    assert schedule == 880
    assert result["instruction_visits"] == 2 + schedule + 350 + 13 * (47 + 149 + 174)
    assert result["native_bzero_bytes"] == result["native_memcpy_bytes"] == 960
    detail = retained_constructors(2)
    assert audit.compose("portable", result, detail)["instruction_visits"] == 12_084
    for k in ("sub_bytes", "xor_columns", "bitslices", "memshift32"):
        with pytest.raises(ValueError, match="operation"):
            audit.compose("portable", {**result, k: result[k] - 1}, detail)
    with pytest.raises(ValueError, match="constructor"):
        audit.compose("portable", result, {**detail, "provider_drops": 1})


@pytest.mark.parametrize("mode", ["accel", "portable"])
def test_allocation_and_publication_path_checks_every_instruction(mode):
    arm = mode == "accel"
    begin, store, end = (206, 262, 274) if arm else (15, 57, 69)
    addr = {"ctor": 0x2000, "alloc": 0x1000, "shim": 0x400, "memcpy": 0x8000}
    shim = struct.pack("<I", 0xd65f03c0)
    words = [0] * end
    words[begin:begin + 10] = [
        0, 0x52807800, 0x52800201 if arm else 0x52800101, 0, 0xb4000880 if arm else 0xb4000740,
        0xaa0003f4, 0x910003e1 if arm else 0x911803e1, 0x52807802, 0, 0x52800048,
    ]
    for offset, target in ((0, "shim"), (3, "alloc"), (8, "memcpy")):
        i = begin + offset
        words[i] = 0x94000000 + (((addr[target] - addr["ctor"]) // 4 - i) % 2**26)
    ret = list(audit.RETURN_PATHS[mode])
    if not arm:
        ret.insert(6, 0)  # skipped invalid-length store
    words[store:] = ret
    code = bytearray(struct.pack(f"<{end}I", *words))
    assert audit.allocation_path(mode, code, addr, shim) == {
        "constructor_overhead_instructions": 39 if arm else 38, "box_requests": 1,
        "box_requested_bytes": 960, "box_memcpy_bytes": 960,
    }
    for i in [*range(begin, begin + 10), *range(store, end)]:
        if i != 63:
            code[4 * i] ^= 1
            with pytest.raises(ValueError):
                audit.allocation_path(mode, code, addr, shim)
            code[4 * i] ^= 1
    for delta in (1, 1 << 28, -(1 << 28)):
        with pytest.raises(ValueError, match="target"):
            audit.allocation_path(mode, code, {**addr, "alloc": addr["alloc"] + delta}, shim)
    with pytest.raises(ValueError, match="truncated"):
        audit.allocation_path(mode, code[:-1], addr, shim)
    with pytest.raises(ValueError, match="shim"):
        audit.allocation_path(mode, code, addr, bytes(4))


def test_refuse_ambiguous_or_truncated_routines(monkeypatch):
    binary = bytes(16)
    label = "00000010 <aes::backends::soft::fixslice::aes256::key_schedule::<u64>>:\n"
    record = {"binary_sha256": audit.digest(binary), "disassembly_sha256": audit.digest((label * 2).encode()),
              "entries": {"ctor": "0x10"}}
    image = {"sections": {("__TEXT", "__text"): {"address": 16, "size": 16, "offset": 0},
                          ("__TEXT", "__const"): {}}, "function_starts": [16]}
    monkeypatch.setattr(audit, "parse_macho", lambda _: image)
    for b, dis in ((b"", label * 2), (binary, label)):
        with pytest.raises(ValueError, match="unexpected"):
            audit.inspect(b, dis, "", record, "portable")
    with pytest.raises(ValueError, match="ambiguous"):
        audit.inspect(binary, label * 2, "", record, "portable")
    with pytest.raises(ValueError, match="outside"):
        audit.inspect(binary, label * 2, "", record, "accel")


def test_measured_cases_and_analysis_sources_match():
    result = json.loads((DATA / "worker-expansion.json").read_bytes())
    original = json.loads((DATA / "worker-provider.json").read_bytes())
    assert result["proof_and_provider_sha256"] == original["proof_and_provider_sha256"]
    assert not any(result[field] for field in ("worker_executed", "actual_dispatch_verified", "independent_review",
                                               "production_qualified", "complete_workspace_certificate",
                                               "complete_native_cost_certificate"))
    for name in (*audit.provider.TOOLS, Path(audit.__file__).name):
        assert result["tool_sha256"][name] == measured_tool_digest(name)
    # The tree's key bound is still comparable. Current workers have no
    # provider boxes, so the historical constructor costs stay in this test.
    schedule = audit.provider.schedule.report()
    assert schedule["source"]["proof_and_provider_sha256"] != result["proof_and_provider_sha256"]
    assert all("prg_detail" not in c["backend"] for c in schedule["cases"])
    cases = {c["row"] + "/" + c["role"]: retained_constructors(c["backend"]["prg"]["aes256_keys_upper_bound"])
             for c in schedule["cases"]}
    assert len(result["workers"]) == 4
    for key, record in result["workers"].items():
        family, mode = key.split("/")
        baseline = original["workers"][key]
        assert record["binary_sha256"] == baseline["binary_sha256"]
        totals = record["ordinary_case_ceilings"]
        assert totals.keys() == baseline["ordinary_case_ceilings"].keys()
        assert len(totals) == (4 if family == "charged" else 1)
        for label, case in totals.items():
            assert case == audit.compose(mode, record["per_key"], cases[label])
            assert case["instruction_visits"] == (809 if mode == "accel" else 6042) * case["keys"]
            assert case["constructor_overhead_instructions"] == (39 if mode == "accel" else 38) * case["keys"]
            assert case["box_requests"] == case["keys"]
            assert case["box_requested_bytes"] == case["box_memcpy_bytes"] == case["keys"] * 960
            assert case["box_requested_bytes"] == baseline["ordinary_case_ceilings"][label]["drop_byte_stores"]
        assert totals["candidate/vote"]["keys"] == 19_133


def test_refuse_absent_images_and_preserve_output(tmp_path, monkeypatch):
    output = tmp_path / "existing"
    output.write_bytes(b"existing")
    # Current source cannot produce this historical audit. Exercise the
    # missing-image check separately with an inert fixture of the old shape.
    fresh = tmp_path / "new"
    assert audit.main(["--root", str(tmp_path), "--output", str(fresh)]) == 1 and not fresh.exists()
    assert audit.main(["--root", str(tmp_path), "--output", str(output)]) == 1
    assert output.read_bytes() == b"existing"
    case = {"row": "candidate", "role": "vote", "backend": {"prg_detail": retained_constructors(2)}}
    monkeypatch.setattr(audit.provider.schedule, "report", lambda: {"cases": [case]})
    with pytest.raises(OSError):
        audit.report(tmp_path)
    assert audit.main(["--root", str(tmp_path), "--output", str(output)]) == 1
    assert output.read_bytes() == b"existing"
