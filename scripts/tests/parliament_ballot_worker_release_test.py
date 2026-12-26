"""Inert ARM64 native free guards and source, image and publication controls."""

import json
from pathlib import Path

import pytest

import parliament_ballot_measurement as measurement
import parliament_ballot_worker_release as audit
from parliament_ballot_measurement import historical_inputs, measured_digest, measured_tool_digest


@pytest.mark.parametrize("change", ["none", "name", "duplicate", "index", "zero", "width", "alignment"])
def test_arena_pointer_needs_unique_aligned_local_storage(monkeypatch, change):
    symbol = "__RNvNtCs123_24canonical_resource_probe9workspace5ARENA"
    row = (symbol + (".0" if change == "name" else ""), 30, int(change != "index"), 0,
           0x1000 + (change == "alignment"), 0, 0)
    section = ("__DATA", "__common", 0x1000, 7 if change == "width" else 16, 0, change != "zero")
    monkeypatch.setattr(audit.tls, "macho", lambda _: {
        "symbols": [row, row] if change == "duplicate" else [row], "sections": [section]})
    if change == "none":
        assert audit.arena_location(b"") == 0x1000
    else:
        with pytest.raises(ValueError, match="ARENA"):
            audit.arena_location(b"")


# Independent transcription of the canonical cleanup tail starting at LDAPR,
# then a worker call whose pointer is spilled and reloaded from [SP,#8].
DROP = (
    0xf8bfc129, 0xb4000249, 0x5280000c, 0x9101412d, 0x5280002b, 0x08ec7dab, 0x7100019f, 0x540000c0,
    0xd5033fdf, 0x5280000c, 0x9101412d, 0x08ec7dab, 0x35ffff8c, 0xf940012b, 0xf940092c, 0x1905013f,
    0xeb0b026b, 0xfa4c2162, 0x540000c3, 0xaa1303e0, 0xa9427bfd, 0xa9414ff4, 0xa8c357f6,
)
SPILL = (
    0xf8bfc100, 0xb4000260, 0x52800009, 0x9101400a, 0x52800028, 0x08e97d48, 0x7100013f, 0x540000c0,
    0xd5033fdf, 0x52800009, 0x9101400a, 0x08e97d48, 0x35ffff89, 0xf9400008, 0xf9400809, 0x1905001f,
    0xf94007ea, 0xeb080148, 0xfa492102, 0x54000083, 0xf94007e0,
)


def window(body=DROP, pc=0x1100):
    """Place one complete native transfer and its three control joins in a synthetic image."""
    reg = 9 if body == DROP else 8
    words = {pc - 8: 0x90000000 | reg, pc - 4: 0x91000000 | (reg << 5) | reg}
    words.update({pc + 4 * i: word for i, word in enumerate(body)})
    site = pc + 4 * len(body)
    words[site] = (0x14000000 if body == DROP else 0x94000000) | ((0x2000 - site) // 4)
    pred = {q: {q - 4} for q in range(pc - 4, site + 4, 4)}
    pred[pc + 0x20].add(pc + 0x30)
    pred[pc + 0x34].add(pc + 0x1c)
    pred[pc + (0x4c if body == DROP else 0x50)].add(pc + 4)
    return site, words, pred, set(), 0x1000, 0x2000


@pytest.mark.parametrize("body,argument,transfer", [(DROP, "x19", "b"), (SPILL, "[sp+8]", "bl")])
def test_cleanup_tail_and_worker_stack_reload(body, argument, transfer):
    args = window(body)
    record = audit.checked_site(*args)
    assert record["acquire"] == "0x1100" and record["argument"] == argument
    assert record["native_transfer"] == transfer and int(record["bypass"], 16) > args[0]
    for pc in args[1]:
        altered = {**args[1], pc: args[1][pc] ^ 1}
        with pytest.raises(ValueError):
            audit.checked_site(args[0], altered, *args[2:])


@pytest.mark.parametrize("base,length", [(64, 0), (64, 1), (0, 4096), (1024, 1 << 25), (2**64 - 8, 8)])
def test_unsigned_range_flags_at_boundaries(base, length):
    _, words, _, _, arena, _ = window()
    skip, register, stacked = audit.range_guard(words, 0x1100, arena)
    assert register == 19 and not stacked
    # Check the conditional compare's carry inputs and the branch condition
    # independently against the source interval, including unsigned underflow.
    ccmp = words[skip - 4]
    assert (ccmp >> 12) & 15 == 2 and words[skip] & 15 == 3  # HS then LO
    for address in (0, base - 1, base, base + length - 1, base + length, 2**64 - 1):
        address %= 2**64
        difference = (address - base) % 2**64
        carry = difference >= length if address >= base else bool(ccmp & 2)
        assert (not carry) == (base <= address < base + length)


@pytest.mark.parametrize("offset", range(-4, 0x60, 4))
def test_no_direct_or_landing_entry_after_address_setup(offset):
    args = window()
    pc = 0x1100 + offset
    args[3].add(pc)
    with pytest.raises(ValueError, match="alternate"):
        audit.checked_site(*args)
    args[3].clear()
    args[2][pc].add(0x3000)
    with pytest.raises(ValueError, match="alternate"):
        audit.checked_site(*args)


def test_native_site_requires_correct_stub_and_arena_and_forward_bypass():
    site, words, pred, landing, arena, stub = window()
    with pytest.raises(ValueError, match="free target"):
        audit.checked_site(site, words, pred, landing, arena, stub + 4)
    with pytest.raises(ValueError, match="address|activation"):
        audit.checked_site(site, words, pred, landing, arena + 8, stub)
    for invalid in (0x540000a3, 0x54ffffe3):  # skip to native transfer or branch backwards
        words[0x1148] = invalid
        with pytest.raises(ValueError, match="bypass"):
            audit.checked_site(site, words, pred, landing, arena, stub)
    words[0x1140] = 0xeb0b012b  # compared pointer register is overwritten by LDAPR
    with pytest.raises(ValueError, match="clobbered"):
        audit.checked_site(site, words, pred, landing, arena, stub)


def test_worker_and_verifier_partition_preserves_uncovered_system_sites():
    graph = {"edges": [], "landing_pad_seeds": [], "frontiers": []}
    words, sites = {}, []
    for i in range(14):
        site, block, pred, _, arena, stub = window(pc=0x1100 + 0x80 * i)
        words.update(block)
        graph["edges"].extend((src, target, "edge") for target, origins in pred.items() for src in origins)
        sites.append(site)
    owners = ["guard"] * 14 + sorted(audit.SYSTEM_DROPS)
    sites.extend((0x1800, 0x1810))
    graph["frontiers"] = [{"address": pc, "kind": "native_edge", "detail": "_free", "owner_name": name}
                          for pc, name in zip(sites, owners, strict=True)]
    ordinary, verifier = set(sites[2:]), set(sites[8:])
    args = graph, ordinary, verifier, words, arena, stub
    result = audit.free_inventory(*args)
    assert len(result["guarded_sites"]) == 14
    assert result["additional_worker_sites"] == list(map(hex, sites[:2]))
    assert set(result["system_drops_outside_guard"].values()) == audit.SYSTEM_DROPS
    with pytest.raises(ValueError, match="partition"):
        audit.free_inventory(graph, ordinary, verifier | {sites[0]}, words, arena, stub)
    graph["frontiers"][-1]["owner_name"] = "other"
    with pytest.raises(ValueError, match="System"):
        audit.free_inventory(*args)


def test_worker_refuses_a_mismatched_image(monkeypatch, tmp_path):
    binding = dict.fromkeys(audit.IDENTITY, "reviewed")
    monkeypatch.setattr(audit.tls, "inspect_worker", lambda *_: {**binding, "binary_sha256": "other"})
    with pytest.raises(ValueError, match="wrong canonical"):
        audit.inspect_worker(tmp_path, "accel", binding, {})


def test_report_checks_pinned_inputs_distinct_images_and_fresh_output(monkeypatch, tmp_path):
    out = tmp_path / "new.json"
    args = ["--root", str(tmp_path), "--output", str(out)]
    assert audit.main(args) == 1 and not out.exists()
    with pytest.raises(ValueError, match="canonical workspace source changed"):
        audit.report(tmp_path)
    historical_inputs(monkeypatch, tmp_path, audit, runtime=audit)
    monkeypatch.setattr(audit, "inspect_worker", lambda *_: {"binary_sha256": "duplicate"})
    with pytest.raises(ValueError, match="duplicate"):
        audit.report(tmp_path)
    monkeypatch.setattr(audit, "inspect_worker", lambda root, mode, *_: {"binary_sha256": mode})
    assert audit.main(args) == 0
    raw = out.read_bytes()
    report = json.loads(raw)
    assert report["routing_sha256"] == audit.digest(audit.PRIOR.read_bytes())
    assert report["inputs_unchanged"]
    assert report["tool_sha256"] == {
        name: audit.digest((Path(audit.__file__).parent / name).read_bytes()) for name in audit.TOOLS}
    for key in ("production_qualified", "profile_qualified", "independent_review", "worker_executed",
                "complete_workspace_certificate", "complete_allocation_coverage", "complete_native_cost_certificate"):
        assert report[key] is False
    assert audit.main(args) == 1 and out.read_bytes() == raw
    monkeypatch.setattr(audit, "PRIOR", out)
    with pytest.raises(ValueError, match="routing receipt"):
        audit.report(tmp_path)


@pytest.mark.parametrize("member", ["workspace", "tool", "runtime.sha256", "cold.json"])
def test_measured_input_refuses_live_or_frozen_drift(monkeypatch, member):
    source, = audit.SOURCES
    tool = "scripts/check_parliament_ballot_canonical_resources.py"
    target = {"workspace": audit.ROOT / source, "tool": audit.ROOT / tool}.get(member, measurement.FOLDER / member)
    original = Path.read_bytes
    monkeypatch.setattr(Path, "read_bytes", lambda path: original(path) + (b" " if path == target else b""))
    with pytest.raises(AssertionError):
        measured_digest(tool if member == "tool" else source)


def test_unverified_archive_bytes_cannot_stand_in_for_measured_inputs(monkeypatch, tmp_path):
    monkeypatch.setattr(measurement.subprocess, "check_output", lambda *args, **kwargs: b"altered")
    with pytest.raises(AssertionError):
        historical_inputs(monkeypatch, tmp_path, audit, runtime=audit)


def test_retained_free_sites_belong_to_the_rebuilt_timed_images():
    """Both added cleanup sites must use the guard and both System drops must remain explicit."""
    raw = audit.PRIOR.with_name("worker-release.json").read_bytes()
    assert audit.digest(raw) == "e6dbf634d0de793a865614b083c6e848f1e5f2f22d547946516907603d009e79"
    report = json.loads(raw)
    assert report["inputs_unchanged"]
    for key in ("production_qualified", "profile_qualified", "worker_executed", "independent_review",
                "complete_allocation_coverage", "complete_workspace_certificate", "complete_native_cost_certificate"):
        assert report[key] is False
    assert set(report["tool_sha256"]) == set(audit.TOOLS)
    for tool, sha in report["tool_sha256"].items():
        assert measured_tool_digest(tool) == sha
    assert report["source_sha256"] == audit.SOURCES
    for source, sha in report["source_sha256"].items():
        assert measured_digest(source) == sha
    timing = json.loads(audit.PRIOR.with_name("timing.json").read_bytes())
    assert report["routing_sha256"] == audit.digest(audit.PRIOR.read_bytes()) == timing["workers_sha256"]["routing"]
    prior = json.loads(audit.PRIOR.read_bytes())
    assert report["workers"].keys() == {"accel", "portable"}
    for mode, worker in report["workers"].items():
        assert timing["builds"][mode]["build"]["worker_sha256"] == worker["binary_sha256"]
        reference = prior["workers"]["canonical/" + mode]
        for field in audit.IDENTITY:
            assert worker[field] == reference[field]
        for traversal, sha in worker["graph_sha256"].items():
            kind, path = traversal.split("/")
            assert reference[kind][path]["graph_sha256"] == sha
        additional = worker["additional_worker_sites"]
        assert [[pc, "_free"] for pc in additional] == reference["worker"]["with_landing_pads"]["additional_sites"]
        assert len(additional) == 2
        guarded = set(worker["guarded_sites"])
        system = worker["system_drops_outside_guard"]
        verifier = set(worker["verifier_sites"])
        assert len(guarded) == 14 and len(system) == 2
        assert len(verifier) == 8 and len(verifier & guarded) == 6
        assert set(system.values()) == audit.SYSTEM_DROPS and system.keys() == verifier - guarded
        assert set(additional) <= guarded - verifier
