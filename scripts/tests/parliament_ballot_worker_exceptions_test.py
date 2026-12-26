"""Local ARM64 graph regressions using inert sections and independent LSDA fixtures."""

from collections import Counter
import hashlib
import json
from pathlib import Path
import struct

import pytest

import parliament_ballot_exception_coverage_independent_test as fixture
import parliament_ballot_worker_exceptions as analyzer
from parliament_ballot_measurement import measured_tool_digest


@pytest.mark.parametrize("word,op,args,kind", [
    (0x17FFFFFF, "b", "0xfc", "b"),
    (0x94000002, "bl", "0x108", "bl"),
    (0x54FFFFE2, "b.cs", "0xfc", "b.cond"),
    (0x54000023, "b.lo", "0x104", "b.cond"),
    (0xB4FFFFE0, "cbz", "x0, 0xfc", "cbz"),
    (0x35000040, "cbnz", "w0, 0x108", "cbnz"),
    (0x3607FFE0, "tbz", "w0, #0, 0xfc", "tbz"),
    (0x37000040, "tbnz", "w0, #0, 0x108", "tbnz"),
    (0xD61F0020, "br", "x1", "br"),
    (0xD63F0020, "blr", "x1", "blr"),
    (0xD65F03C0, "ret", "", "ret"),
])
def test_arm64_signed_displacements_and_transfer_kinds(word, op, args, kind):
    # An inline data word after the transfer is outside the reached set.
    text = struct.pack("<2I", word, 0xD6990624)
    insns = {0x100: (op, args), 0x104: ("<unknown>", "")}
    assert analyzer.check_branches(text, 0x100, insns, [0x100]) == {kind: 1}
    with pytest.raises(ValueError, match="unreviewed branch"):
        analyzer.check_branches(text, 0x100, insns, [0x100, 0x104])


@pytest.mark.parametrize("word,op,args", [
    (0xD503201F, "bl", "0x100"),
    (0xD503201F, "braa", "x1, x2"),
    (0x94000000, "nop", ""),
    (0x94000000, "bl", "0x104"),
    (0x94000000, "b", "0x100"),
    (0x54000001, "b.eq", "0x100"),
    (0xD63F0000, "br", "x0"),
    (0xD65F0000, "ret", ""),
    (0xD65F03C0, "ret", "x1"),
])
def test_disagreement_or_alternate_return_refuses(word, op, args):
    with pytest.raises(ValueError):
        analyzer.check_branches(struct.pack("<I", word), 0x100, {0x100: (op, args)}, [0x100])


@pytest.fixture
def campaign(tmp_path, monkeypatch):
    """Join compact metadata, a DWARF fallback and cleanup into an inert test capture.

    The container and worker identity checks have independent tests in
    parliament_ballot_worker_tls_test. Here the parsed section map stands
    in for that outer container. All inner parser inputs are raw bytes.
    """
    base, start = fixture.BASE, fixture.OWNER
    compact, image = fixture.compact_fixture()
    eh_frame, positions = fixture.eh_fixture()
    struct.pack_into("<I", compact, 92, 0x53000000 | positions["fde"])
    table = fixture.lsda([(0, 4, 0x10, 0)])
    image["function_starts"] = [start, start + 0x80]
    stub = start + 0x100
    code = bytearray(struct.pack("<I", 0xD65F03C0) * 64)
    lines = ["ret"] * 64
    for i, word, insn in [
        (0, 0x94000040, f"bl {stub:#x} <_native>"),
        (4, 0x9400001C, f"bl {start + 0x80:#x} <<Drop<[u8; 8], B> as Drop>::drop>"),
        (5, 0x9400003B, f"bl {stub:#x} <_native>"),
        (32, 0xD63F0000, "blr x0"),
    ]:
        struct.pack_into("<I", code, 4 * i, word)
        lines[i] = insn
    binary = bytearray()
    for seg, label, address, body in [
        ("__TEXT", "__text", start, code),
        ("__TEXT", "__stubs", stub, bytes(12)),
        ("__TEXT", "__unwind_info", base + 0x2000, compact),
        ("__TEXT", "__gcc_except_tab", fixture.LSDA_ADDRESS, table),
        ("__DATA_CONST", "__got", fixture.SLOT_ADDRESS, bytes(8)),
        ("__TEXT", "__eh_frame", fixture.EH_ADDRESS, eh_frame),
    ]:
        image["sections"][seg, label] = {"address": address, "size": len(body), "offset": len(binary),
                                         "zerofill": False, "flags": 8 if label == "__stubs" else 0}
        binary.extend(body)
    monkeypatch.setattr(analyzer.eh, "parse_macho", lambda data: image)

    def identity(root, family, mode, inputs):
        worker = analyzer.tls.WORKERS[family]
        data = analyzer.tls.read_bound(root / family / mode / worker, inputs)
        return {"binary_sha256": hashlib.sha256(data).hexdigest(), "worker_address": hex(start),
                "worker_root": worker + "::workspace::worker", "stack_audit_sha256": "1" * 64,
                "build_record_sha256": "2" * 64, "image_binding_sha256": "3" * 64}

    monkeypatch.setattr(analyzer.tls, "inspect_worker", identity)
    for family, worker in analyzer.tls.WORKERS.items():
        for mode in analyzer.tls.MODES:
            file = tmp_path / family / mode / worker
            file.parent.mkdir(parents=True)
            file.write_bytes(binary + (family + mode).encode())
            folder = tmp_path / "stack" / family / mode / "raw"
            folder.mkdir(parents=True)
            (folder / "disassembly.txt").write_text(
                f"Disassembly of section __TEXT,__text:\n{start:x} <{worker}::workspace::worker>:\n"
                + "\n".join(f"{start + i * 4:x}: {insn}" for i, insn in enumerate(lines)))
            (folder / "starts.txt").write_text(f"{start:016x} _worker\n{start + 0x80:016x} _helper\n")
            (folder / "stubs.txt").write_text(f"Indirect symbols for (__TEXT,__stubs)\n{stub:#x} 17 _native\n")
            (folder / "unwind.txt").write_text("function offset=0x1000, LSDA offset=0x3000\n")
    return tmp_path


def test_four_images_include_cleanup_only_calls_and_retain_frontiers(campaign):
    dest = campaign / "receipt.json"
    args = ["--root", str(campaign), "--output", str(dest)]
    assert analyzer.main(args) == 0
    result = json.loads(dest.read_bytes())
    assert result == analyzer.report(campaign)
    assert len(result["workers"]) == 4
    for row in result["workers"].values():
        assert row["landing_pad_seeds"] == row["reached_lsda_owners"] == row["fde_count"] == 1
        assert row["protected_rows_by_first_action"] == {"cleanup": 1}
        assert row["ordinary"]["instructions"] == 2 and row["ordinary"]["functions"] == 1
        assert row["with_landing_pads"]["instructions"] == 7 and row["with_landing_pads"]["functions"] == 2
        assert row["additional_frontiers"] == {"native_edge": 1, "indirect_call": 1}
        assert row["additional_native_sites"] == {"_native": 1}
        assert row["reached_branch_counts"] == {"bl": 3, "blr": 1, "ret": 3}
    assert analyzer.main(args) == 1 and json.loads(dest.read_bytes()) == result


@pytest.mark.parametrize("mutation", [
    "image", "target", "root", "annotation", "stub", "fde", "lsda", "pad", "extent", "duplicate",
])
def test_reject_partial_misbinding_or_missing_cleanup(campaign, mutation):
    folder = campaign / "stack/canonical/accel/raw"
    binary = campaign / "canonical/accel/canonical_resource_probe"
    if mutation == "image":
        data = bytearray(binary.read_bytes())
        data[16] ^= 1
        binary.write_bytes(data)
    elif mutation == "duplicate":
        binary.write_bytes((campaign / "canonical/portable/canonical_resource_probe").read_bytes())
    elif mutation in ("target", "root", "annotation", "extent"):
        file = folder / "disassembly.txt"
        old, new = {
            "target": ("0x100001080", "0x100001084"),
            "root": ("canonical_resource_probe", "resource_contract"),
            "annotation": ("::drop>", "::drop"),
            "extent": ("100001010:", ""),
        }[mutation]
        file.write_text(file.read_text().replace(old, new))
    elif mutation == "stub":
        (folder / "stubs.txt").write_text("Indirect symbols for (__TEXT,__stubs)\n0x100001000 17 _shadow\n")
    elif mutation == "fde":
        data = bytearray(binary.read_bytes())
        data[256 + 12 + 92] ^= 1
        binary.write_bytes(data)
    elif mutation == "lsda":
        path = folder / "unwind.txt"
        path.write_text(path.read_text() * 2)
    elif mutation == "pad":
        data = bytearray(binary.read_bytes())
        data[256 + 12 + 160 + 6] = 0
        binary.write_bytes(data)
    dest = campaign / "receipt.json"
    assert analyzer.main(["--root", str(campaign), "--output", str(dest)]) == 1
    assert not dest.exists()


def test_retained_exception_graphs_are_for_the_measured_workers():
    root = Path(__file__).resolve().parents[2]
    folder = root / "docs/validation/parliament_ballot_resource_bindings_20261222"
    report, tls, provider = (analyzer.tls.strict_json((folder / f"worker-{name}.json").read_text())
                             for name in ("exceptions", "tls", "provider"))
    assert report["schema"] == "parliament-arm64-worker-exceptions-v1" and report["inputs_unchanged"]
    for flag in ("worker_executed", "complete_exception_semantics", "complete_stack_certificate",
                 "complete_workspace_certificate", "complete_native_cost_certificate",
                 "profile_qualified", "production_qualified", "independent_review"):
        assert report[flag] is False
    assert report["tool_sha256"] == {name: measured_tool_digest(name) for name in analyzer.TOOLS}
    expected = {
        # Landing-pad seeds, added instructions, added functions, added native call/branch sites.
        "canonical/accel": (873, 5629, 48, 199), "canonical/portable": (878, 5541, 47, 198),
        "charged/accel": (276, 1730, 12, 65), "charged/portable": (281, 1660, 11, 64),
    }
    assert report["workers"].keys() == tls["workers"].keys() == provider["workers"].keys() == expected.keys()
    for name, row in report["workers"].items():
        for key in ("binary_sha256", "build_record_sha256", "stack_audit_sha256",
                    "image_binding_sha256", "worker_root", "worker_address"):
            assert row[key] == tls["workers"][name][key] == provider["workers"][name][key]
        assert row["raw_sha256"]["disassembly"] == provider["workers"][name]["disassembly_sha256"]
        before, after = row["ordinary"], row["with_landing_pads"]
        assert before["graph_sha256"] != after["graph_sha256"]
        assert 0 < row["reached_lsda_owners"] <= row["lsda_owners"] and row["fde_count"] > 0
        assert sum(row["reached_branch_counts"].values()) < after["instructions"]
        assert Counter(before["frontiers"]) + Counter(row["additional_frontiers"]) == after["frontiers"]
        assert row["additional_frontiers"]["native_edge"] == sum(row["additional_native_sites"].values())
        assert (row["landing_pad_seeds"], after["instructions"] - before["instructions"],
                after["functions"] - before["functions"], row["additional_frontiers"]["native_edge"]) == expected[name]
