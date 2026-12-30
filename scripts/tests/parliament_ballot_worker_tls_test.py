"""Synthetic ARM64 section layouts and independent worker/audit binding controls."""

import hashlib
import json
import struct

import pytest

import parliament_ballot_worker_tls as tls


BASE = 0x100000000
ENTRY = BASE + 0x400
DATA = 32 + 72 + 3 * 80 + 72


def image(worker, marker=1):
    """Inert parser input with a function-start entry and one TLS descriptor.

    Text contains zeros. The final 12 bytes exercise the parser's container
    extent check only. This fixture carries no executable code or signature.
    """
    data = bytearray(0x1200)

    def segment(name, offset, size, fields):
        command = struct.pack("<II16s4Q4I", 0x19, 72 + 80 * len(fields), name,
                              BASE + offset, size, offset, size, 3, 3, len(fields), 0)
        for section, start, length, kind in fields:
            command += struct.pack("<16s16sQQ8I", section, name, BASE + start, length,
                                   0 if kind == 18 else start, 3, 0, 0, kind, 0, 0, 0)
        return command

    commands = [
        segment(b"__TEXT", 0, 0x1000, [(b"__text", 0x400, 8, 0), (b"__unwind_info", 0x410, 8, 0),
                                      (b"__gcc_except_tab", 0x420, 8, 0)]),
        segment(b"__DATA", 0x1000, 0x100, [(b"__thread_vars", 0x1000, 24, 19),
                                           (b"__thread_data", 0x1018, 8, 17),
                                           (b"__thread_bss", 0x1020, 16, 18)]),
        segment(b"__LINKEDIT", 0x1100, 0x100, []),
        struct.pack("<4I", 0x26, 16, 0x1100, 3),
        struct.pack("<6I", 2, 24, 0x1110, 1, 0x1120, 128),
        struct.pack("<II16s", 0x1B, 24, bytes(16)),
        struct.pack("<4I", 0x1D, 16, len(data) - 12, 12),
    ]
    raw = b"".join(commands)
    struct.pack_into("<8I", data, 0, 0xFEEDFACF, 0x100000C, 0, 2, len(commands), len(raw), 0, 0)
    data[32:32 + len(raw)] = raw
    data[0x1018] = marker
    data[0x1100:0x1103] = b"\x80\x08\0"
    struct.pack_into("<IBBHQ", data, 0x1110, 1, 14, 1, 0, ENTRY)
    name = f"__RNvNtCs0123_{len(worker)}{worker}9workspace6worker".encode()
    data[0x1121:0x1121 + len(name)] = name
    struct.pack_into(">I", data, len(data) - 12, 0xFADE0CC0)
    return data


def sha(data):
    return hashlib.sha256(data).hexdigest()


@pytest.fixture
def inputs(tmp_path):
    """Encode four distinguishable non-executable images and their local records."""
    charged = {"build_passed": True, "failure": None, "source_changes": {}, "qualification": False,
               "binaries": {}}
    for family, worker in (("canonical", "canonical_resource_probe"), ("charged", "resource_contract")):
        for mode, tag in (("accel", 1), ("portable", 2)):
            directory = tmp_path / family / mode
            directory.mkdir(parents=True)
            binary = image(worker, tag)
            (directory / worker).write_bytes(binary)
            if family == "canonical":
                (directory / "build.json").write_text(json.dumps({
                    "mode": mode, "worker_sha256": sha(binary), "qualification": False, "profile": "release",
                }))
            else:
                charged["binaries"][mode] = {"sha256": sha(binary),
                                            "features": "diagnostics,accel" if tag == 1 else "diagnostics"}
            where = tmp_path / "stack" / family / mode
            (where / "raw").mkdir(parents=True)
            binding = {"binary_sha256": sha(binary), "objdump_sha256": sha(b"objdump"),
                       "analyzer_sha256": sha(b"analyzer")}
            identity = {"binary_sha256": sha(binary), "script_sha256": sha(b"analyzer"),
                        "objdump_sha256": sha(b"objdump"), "commands": [],
                        "binary_tool_and_analyzer_unchanged_during_capture": True}
            for name, key in (("disassembly", "disassembly"), ("starts", "function_starts"),
                              ("stubs", "native_stubs"), ("unwind", None)):
                raw = name.encode()
                (where / "raw" / f"{name}.txt").write_bytes(raw)
                identity["commands"].append({"sha256": sha(raw)})
                if key:
                    binding[key + "_sha256"] = sha(raw)
            symbol = f"{worker}::workspace::worker"
            audit = {"format": "parliament-arm64-stack-audit-v1", "profile_qualified": False,
                     "complete_workspace_certificate": False, "identity": identity, "image_binding": binding,
                     "image_binding_sha256": sha(json.dumps(binding, sort_keys=True, separators=(",", ":")).encode()),
                     "roots": [{"root": symbol, "address": hex(ENTRY)}],
                     "functions": [{"name": symbol, "address": hex(ENTRY)}]}
            (where / "audit.json").write_text(json.dumps(audit))
    (tmp_path / "charged/build.json").write_text(json.dumps(charged))
    return tmp_path


def test_four_image_publication_is_separate_from_live_memory(inputs):
    output = inputs / "receipt.json"
    args = ["--root", str(inputs), "--output", str(output)]
    assert tls.main(args) == 0
    report = json.loads(output.read_bytes())
    assert report == tls.report(inputs) and str(inputs) not in output.read_text()
    assert report["inputs_unchanged"]
    assert set(report["workers"]) == {"canonical/accel", "canonical/portable", "charged/accel", "charged/portable"}
    for key, row in report["workers"].items():
        assert row["template_bytes"] == 24 and row["descriptor_bytes_separate"] == 24
        assert row["initialized_bytes"] == 8 and row["zero_fill_bytes"] == 16
        assert row["descriptor_count"] == 1
        assert row["stack_audit_sha256"] == sha((inputs / "stack" / key / "audit.json").read_bytes())
        assert row["initialized_sha256"] == sha(bytes([1 if key.endswith("accel") else 2]) + bytes(7))
    for flag in ("complete_workspace_certificate", "profile_qualified", "production_qualified",
                 "independent_review", "complete_native_cost_certificate",
                 "worker_executed", "complete_stack_certificate", "external_allocations_covered"):
        assert report[flag] is False
    assert tls.main(args) == 1 and json.loads(output.read_bytes()) == report


@pytest.mark.parametrize("offset,fmt,value", [
    (4, "I", 0),                         # wrong architecture
    (DATA, "16s", b"__other"),            # disguised TLS section
    (DATA + 40, "Q", 16),                # incomplete descriptor
    (DATA + 80 + 64, "I", 20),           # unsupported TLS flags
    (DATA + 80 + 40, "Q", 0),            # empty template
    (DATA + 160 + 32, "Q", BASE + 0x1028),  # gap
    (DATA + 160 + 48, "I", 8),           # zero-fill offset
    (DATA + 160 + 40, "Q", 0x2000),      # outside segment
    (0x1110 + 5, "B", 2),                # symbol in non-text section
    (0x1110 + 8, "Q", ENTRY + 4),        # symbol and function start disagree
])
def test_unreviewed_image_geometry_refuses(offset, fmt, value):
    data = image("resource_contract")
    struct.pack_into("<" + fmt, data, offset, value)
    with pytest.raises(ValueError):
        tls.measure_image(data, "resource_contract", ENTRY)


@pytest.mark.parametrize("change", [
    "image", "family", "address", "hash", "binding", "raw", "duplicate", "missing",
    "qualified", "unstable", "mode", "charged", "extra-command", "invalid-json", "missing-hash",
])
def test_refuse_cross_binding_or_incomplete_evidence(inputs, change):
    path = inputs / "stack/canonical/accel/audit.json"
    audit = json.loads(path.read_bytes())
    if change == "image":
        (inputs / "canonical/accel/canonical_resource_probe").write_bytes(image("resource_contract"))
    elif change == "family":
        audit["roots"][0]["root"] = "resource_contract::workspace::worker"
    elif change == "address":
        audit["roots"][0]["address"] = hex(ENTRY + 4)
    elif change == "hash":
        audit["identity"]["binary_sha256"] = "0" * 64
    elif change == "binding":
        audit["image_binding_sha256"] = "0" * 64
    elif change == "raw":
        (path.parent / "raw/stubs.txt").write_bytes(b"changed")
    elif change == "duplicate":
        audit["roots"] *= 2
    elif change == "missing":
        (inputs / "stack/charged/portable/audit.json").unlink()
    elif change == "qualified":
        audit["profile_qualified"] = True
    elif change == "unstable":
        audit["identity"]["binary_tool_and_analyzer_unchanged_during_capture"] = False
    elif change == "mode":
        build = inputs / "canonical/accel/build.json"
        build.write_text(json.dumps({**json.loads(build.read_bytes()), "mode": "portable"}))
    elif change == "charged":
        build = inputs / "charged/build.json"
        build.write_text(json.dumps({**json.loads(build.read_bytes()), "build_passed": False}))
    elif change == "extra-command":
        audit["identity"]["commands"].append({})
    elif change == "missing-hash":
        audit["image_binding"]["objdump_sha256"] = ""
    path.write_text(json.dumps(audit) if change != "invalid-json" else '{"x":0,"x":1}')
    output = inputs / "receipt.json"
    assert tls.main(["--root", str(inputs), "--output", str(output)]) == 1
    assert not output.exists()


def test_refuse_source_drift_and_worker_name_substitution(inputs):
    cache = {}
    path = inputs / "charged/build.json"
    assert tls.read_bound(path, cache) == path.read_bytes()
    path.write_bytes(b"changed")
    with pytest.raises(ValueError, match="input changed"):
        tls.read_bound(path, cache)
    with pytest.raises(ValueError, match="unknown worker"):
        tls.inspect_worker(inputs, "other", "portable", {})
    with pytest.raises(ValueError, match="missing or ambiguous worker"):
        tls.measure_image(image("canonical_resource_probe"), "resource_contract", ENTRY)


def test_duplicate_image_cannot_supply_both_modes(inputs):
    portable = inputs / "canonical/portable"
    binary = (inputs / "canonical/accel/canonical_resource_probe").read_bytes()
    (portable / "canonical_resource_probe").write_bytes(binary)
    build = portable / "build.json"
    build.write_text(json.dumps({**json.loads(build.read_bytes()), "worker_sha256": sha(binary)}))
    stack = inputs / "stack/canonical"
    (stack / "portable/audit.json").write_bytes((stack / "accel/audit.json").read_bytes())
    with pytest.raises(ValueError, match="duplicate worker image"):
        tls.report(inputs)
