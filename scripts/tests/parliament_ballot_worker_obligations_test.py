"""Adversarial controls for the actual worker ledger, using no executable fixtures."""

import json
import struct
import tomllib
from types import SimpleNamespace

import pytest

import parliament_ballot_worker_obligations as ledger
from check_parliament_ballot_canonical_resources_test import case, observed
from parliament_ballot_image_double import Image

probe, counts, shapes = ledger.probe, ledger.counts, ledger.worker_shapes


def test_transport_keeps_worker_aes_selection_explicit():
    """Cargo unifies the transport and proof provider even in a portable example build."""
    manifest = tomllib.loads((ledger.ROOT / "crates/iroha_crypto/Cargo.toml").read_text())
    dependencies = manifest["dependencies"]
    for name in ("aes", "aes-gcm"):
        assert dependencies[name]["default-features"] is False
        assert "zeroize" in dependencies[name]["features"]
    assert "hardware" not in dependencies["aes"]["features"]
    # The optional provider in aes-gcm enables aes/default, which includes hardware.
    assert "aes" not in dependencies["aes-gcm"]["features"]
    features = manifest["features"]
    assert {name for name, edges in features.items() if "aes-gcm/aes" in edges} == {"p2p-accel"}
    assert all("p2p-accel" not in edges for edges in features.values())


def test_initial_and_replayed_builds_require_six_distinct_example_binaries():
    assert ledger.BUILD_EXAMPLES == {
        "canonical_resource_probe": "worker_sha256",
        "canonical_resource_fixtures": "generator_sha256",
        "canonical_registration": "registration_sha256",
    }
    facts = {mode: {field: probe.digest(f"{mode} {name}".encode())
                    for name, field in ledger.BUILD_EXAMPLES.items()} for mode in ledger.MODES}
    ledger.check_example_identities(facts)
    with pytest.raises(ValueError, match="incomplete build modes"):
        ledger.check_example_identities({"accel": facts["accel"]})
    facts["portable"]["registration_sha256"] = facts["accel"]["registration_sha256"]
    with pytest.raises(ValueError, match="repeated executable"):
        ledger.check_example_identities(facts)


def test_missing_and_stale_worker_pairs_stay_open(tmp_path):
    for directory in (None, tmp_path):
        result = ledger.evaluate(directory)
        assert result["terms_remaining"] == list(ledger.model.OPEN_TERMS)
        assert len(result["obligations"]) == 13
        assert all(not row["closed"] and row["open_because"] for row in result["obligations"])
    for mode in ledger.MODES:
        directory = tmp_path / mode
        directory.mkdir()
        (directory / "canonical_resource_probe").write_bytes(mode.encode())
        (directory / "build-record.json").write_text(json.dumps({"worker_sha256": probe.digest(b"stale")}))
    # No native decoder may run before the worker itself matches its build.
    result = ledger.evaluate(tmp_path)
    assert result["terms_remaining"] == list(ledger.model.OPEN_TERMS)
    assert any("worker differs from its build record" in row.get("open_because", "") for row in result["obligations"])


def test_checked_manifest_refuses_decoys_and_missing_entries(tmp_path):
    payload = tmp_path / "sample"
    payload.write_bytes(b"input")
    digest = probe.digest(payload.read_bytes())
    entry = f"{digest}  sample\n".encode()
    (tmp_path / "SHA256SUMS").write_bytes(entry)
    assert ledger.checked_manifest(entry, tmp_path, exhaustive=True) == {"sample": digest}
    (tmp_path / "link").symlink_to(payload)
    for raw in (entry * 2, b"", *(f"{digest}  {name}\n".encode() for name in
                                    ("link", "a/../sample", str(payload), "./sample", "absent"))):
        with pytest.raises(ValueError):
            ledger.checked_manifest(raw, tmp_path, exhaustive=False)
    with pytest.raises(ValueError, match="omits"):
        ledger.checked_manifest(entry, tmp_path, exhaustive=True)
    (tmp_path / "link").unlink()
    (tmp_path / "dangling").symlink_to(tmp_path / "absent")
    with pytest.raises(ValueError, match="aliases"):
        ledger.checked_manifest(entry, tmp_path, exhaustive=True)
    payload.write_bytes(b"changed")
    with pytest.raises(ValueError, match="changed"):
        ledger.checked_manifest(entry, tmp_path, exhaustive=False)


@pytest.mark.parametrize("name", ["sample", "SHA256SUMS"])
def test_campaign_manifest_requires_independent_files(tmp_path, name):
    root = tmp_path / "campaign"
    root.mkdir()
    payload = root / "sample"
    payload.write_bytes(b"sample")
    entry = f"{probe.digest(payload.read_bytes())}  sample\n".encode()
    manifest = root / "SHA256SUMS"
    manifest.write_bytes(entry)
    with pytest.raises(ValueError, match="differs from the recorded bytes"):
        ledger.checked_manifest(entry.rstrip(), root, exhaustive=True)
    (tmp_path / "alias").hardlink_to(root / name)
    with pytest.raises(ValueError, match="linked"):
        ledger.checked_manifest(entry, root, exhaustive=True)


def test_replay_refuses_aliases_before_loading_an_image_or_receipt(tmp_path):
    folder = tmp_path / "portable"
    folder.mkdir()
    worker = folder / "canonical_resource_probe"
    worker.write_bytes(b"worker")
    mode = ledger.Mode(tmp_path, "portable")
    (folder / "sites.json").hardlink_to(worker)
    with pytest.raises(ValueError, match="linked"):
        ledger.Mode(tmp_path, "portable")
    with pytest.raises(ValueError, match="linked"):
        mode.json("sites.json")
    (folder / "sites.json").unlink()
    assert ledger.evidence_member(worker, nonempty=True) == worker
    worker.write_bytes(b"")
    with pytest.raises(ValueError, match="invalid"):
        ledger.Mode(tmp_path, "portable")
    worker.unlink()
    worker.mkdir()
    with pytest.raises(ValueError, match="invalid"):
        ledger.evidence_member(worker)


def test_refusal_requires_the_actual_budget_and_exact_output_path(tmp_path):
    folder = tmp_path / "campaign/s3-valid/no_work_budget"
    child = case("no_work_budget")
    invocation = {"command": [str(tmp_path / "campaign/canonical_resource_probe"),
                  str(folder / "envelope.norito"), str(folder / "context.norito"),
                  "--network", "a", "--body", "b", "--units", "0", "--journal", str(folder / "journal.bin")],
                  "expected_exit": 2, "expected_outcome": "admission_rejected", "expected_stage": "work_budget",
                  "input_lengths": [3, 4]}
    manifest = {"network_id": "a", "body_instance_id": "b"}
    ledger.check_invocation(invocation, child, manifest, folder)
    for index, replacement in ((-3, "1"), (-1, "other"), (0, "other-worker")):
        command = invocation["command"][:]
        command[index] = replacement
        with pytest.raises(ValueError, match="invocation differs"):
            ledger.check_invocation({**invocation, "command": command}, child, manifest, folder)


@pytest.mark.parametrize("name", ["original", "empty_arena", "no_work_budget", "wrong_trusted_network"])
def test_page_and_raw_output_are_reconciled_even_on_fatal_refusal(name):
    child = case(name)
    expected = observed(child)
    raw = expected.supervisor_evidence
    assert shapes.replay_child(raw, child).stdout == expected.stdout
    for key, value in (("timeout", True), ("fatal_control", {}), ("refund_permitted", 0)):
        with pytest.raises(ValueError, match="supervisor record"):
            shapes.replay_child({**raw, key: value}, child)


def event(size, exponent, offset, release=False):
    return probe.EVENT.pack(size << 8 | exponent, offset | int(release))


def test_reuse_and_fragmentation_are_distinct_from_live_and_cumulative_bytes():
    raw = (event(1, 0, 0) + event(65, 3, 128) + event(1, 0, 0, True)
           + event(16, 4, 0) + event(65, 3, 128, True) + event(16, 4, 0, True))
    layouts, stats = probe.replay_journal(raw)
    assert layouts == [(1, 1), (65, 8), (16, 16)]
    assert stats["arena_peak_block_bytes"] == 192 and stats["arena_peak_requested_bytes"] == 81
    assert stats["arena_total_block_bytes"] == stats["arena_max_block_end"] == 256
    assert shapes.difference(raw, [("a", 1, 1), ("b", 65, 8), ("c", 16, 16)]) is None
    assert "request 0" in shapes.difference(raw, [("a", 2, 1)])
    assert "requests follow" in shapes.difference(raw, [])
    report = dict(stats, heap_limit_bytes=32 << 20, workspace_reserved_bytes=42 << 20,
                  native_allowance_bytes=22 << 20, native_storage_enforced=False, native_malloc_bytes=0,
                  native_mapping_bytes=1, stack_observed_bytes=64, stack_usable_bytes=8 << 20)
    probe.validate_journal(report, raw)
    for field, value in (("arena_max_block_end", 192), ("arena_live_exit_block_bytes", False),
                         ("stack_observed_bytes", 0), ("native_storage_enforced", True),
                         ("native_allowance_bytes", float(22 << 20)),
                         ("native_mapping_bytes", 22 << 20 | 1), ("cold_verification_ns", 1)):
        with pytest.raises(ValueError):
            probe.validate_journal({**report, field: value}, raw)


@pytest.mark.parametrize("raw", [
    b"x", bytes(probe.JOURNAL_BYTES + 16), event(1, 1, 0), event(0, 1, 0), event(1, 17, 0),
    event(1, 1, 64), event(1, 1, 2), event(1, 1, 0, True),
    event(3, 1, 0) + event(3, 2, 0, True), event(3, 1, 0) + event(2, 1, 0, True),
])
def test_journal_rejects_incomplete_or_impossible_transitions(raw):
    with pytest.raises(ValueError):
        probe.read_journal(raw)


def test_counter_binds_addresses_hits_and_stale_refusal(tmp_path):
    env = ledger.build_environment(tmp_path, {"HOME": "/home/test", "PATH": "/bin"})
    for stage, (command, observer, status) in ledger.counter_commands(tmp_path, ledger.ROOT).items():
        (tmp_path / f"{stage}.exit").write_text(f"{status}\n")
        (tmp_path / f"{stage}.err").write_bytes(b"")
        (tmp_path / f"{stage}.out").write_text("Apple clang version 17.0.0\n" if stage == "clang" else "")
        probe.save_json(tmp_path / f"{stage}.command.json", {"argv": list(map(str, command)),
                        "env": {**env, **observer}, "cwd": str(ledger.ROOT)})
    (tmp_path / "test-address.out").write_text("4000\n")
    addresses = [0x4000 + 4 * i for i in range(counts.SLOTS)]
    page = bytearray(counts.page(addresses))
    for i in range(counts.SLOTS):
        struct.pack_into("<Q", page, 24 + 16 * i, 9)
    struct.pack_into("<Q", page, 16 + 16 * counts.SLOTS, 1)
    (tmp_path / "counter-test.bin").write_bytes(page)
    branch = bytearray(counts.page([0x4018]))
    struct.pack_into("<Q", branch, 16 + 16 * counts.SLOTS, 1)
    (tmp_path / "counter-branch.bin").write_bytes(branch)
    (tmp_path / "site_counter.dylib").write_bytes(b"observer")
    (tmp_path / "site_counter_test").write_bytes(b"test")
    counter = {"counter_sha256": probe.digest(b"observer"), "test_sha256": probe.digest(b"test"),
               "source_sha256": probe.digest((ledger.ROOT / ledger.WORKER / "site_counter.c").read_bytes()),
               "test_source_sha256": probe.digest((ledger.ROOT / ledger.WORKER / "site_counter_test.c").read_bytes()),
               "transcript_sha256": ledger.counter_transcript(tmp_path, ledger.ROOT),
               "counts": dict.fromkeys(addresses, 9)}
    (tmp_path / "counter.json").write_text(json.dumps(counter))
    assert ledger.checked_counter(tmp_path, ledger.ROOT) == counter["counter_sha256"]
    for name, old, new, error in (
        ("compile-counter.command.json", "-O2", "-O0", "counter command"),
        ("reject-branch.command.json", "counter-branch.bin", "counter-test.bin", "environment"),
        ("clang.out", "17.0.0", "17.0.1", "self-test"),
        ("clang.out", "Apple clang", "unknown", "clang version"),
        ("test-address.out", "4000", "+4000", "test address"),
        ("counter-test.out", "", "unexpected", "unexpected output"),
    ):
        path = tmp_path / name
        raw = path.read_text()
        assert old in raw
        path.write_text(raw.replace(old, new, 1))
        with pytest.raises(ValueError, match=error):
            ledger.checked_counter(tmp_path, ledger.ROOT)
        path.write_text(raw)
    (tmp_path / "reject-branch.exit").write_text("75\n")
    with pytest.raises(ValueError, match="reject-branch"):
        ledger.checked_counter(tmp_path, ledger.ROOT)
    (tmp_path / "reject-branch.exit").write_text("76\n")
    branch[24] = 1
    (tmp_path / "counter-branch.bin").write_bytes(branch)
    with pytest.raises(ValueError, match="non-fall-through"):
        ledger.checked_counter(tmp_path, ledger.ROOT)
    branch[24] = 0
    (tmp_path / "counter-branch.bin").write_bytes(branch)
    (tmp_path / "counter.json").write_text(json.dumps({**counter, "counts": dict.fromkeys(addresses, 9.0)}))
    with pytest.raises(ValueError, match="self-test"):
        ledger.checked_counter(tmp_path, ledger.ROOT)
    (tmp_path / "counter.json").write_text(json.dumps(counter))
    page[24] ^= 1
    (tmp_path / "counter-test.bin").write_bytes(page)
    with pytest.raises(ValueError, match="self-test"):
        ledger.checked_counter(tmp_path, ledger.ROOT)
    (tmp_path / "reject-stale.exit").write_text("0\n")
    with pytest.raises(ValueError, match="reject-stale"):
        ledger.checked_counter(tmp_path, ledger.ROOT)


def test_thread_entry_must_reach_only_pthread_create():
    program = {"main": ["adr x2, {entry}", "bl {_pthread_create}", "ret"],
               "entry": ["bl {verify}", "ret"], "verify": ["ret"]}
    def check(functions, pads=None):
        image = Image(functions, pads=pads)
        sites = [counts.Site(image.at["verify"], "verify", 0, {"proof_verifications": 1})]
        return ledger.single_entry(image, sites)
    assert check(program)["thread_entry"] == "entry"
    assert check({**program, "main": [*program["main"], "ret"]}, {"main": [3]})["landing_pads"] == 1
    with pytest.raises(ValueError, match="landing pad.*launch"):
        check(program, {"main": [0]})
    with pytest.raises(ValueError, match="landing pad.*launch"):
        check({**program, "spawn": program["main"], "main": ["bl {spawn}", "ret"]}, {"main": [0]})
    for instructions in (["adr x1, {entry}"], ["adr x2, {entry}", "mov x2, x0"],
                         ["adr x2, {entry}", "str x2, [sp]"], ["adr x2, {entry}", "blr x4"],
                         ["adr x2, {entry}", "cbz x0, {main+2}"]):
        with pytest.raises(ValueError):
            check({**program, "main": [*instructions, "bl {_pthread_create}", "ret"]})
    with pytest.raises(ValueError, match="direct callers"):
        check({**program, "second": ["bl {entry}", "ret"]})
    with pytest.raises(ValueError, match="indirect calls"):
        check({**program, "landing": ["bl {cleanup}", "ret"], "cleanup": ["blr x4", "ret"]},
              {"landing": [0]})
    for operand in ("bl {entry+1}", "adr x5, {entry+1}"):
        with pytest.raises(ValueError, match="interior target"):
            check({**program, "alias": [operand, "ret"]})
    for body, reason in ((["bl {spawn}", "bl {spawn}", "ret"], "multiple calls"),
                         (["bl {spawn}", "cbnz x4, {main}", "ret"], "inside a loop")):
        with pytest.raises(ValueError, match=reason):
            check({**program, "spawn": program["main"], "main": body})


@pytest.mark.parametrize("instruction", ["add sp, x9, x10", "add sp, sp, x10", "mov wsp, w2", "ldr x0, [sp], x5"])
def test_variable_stack_writes_are_refused(instruction):
    with pytest.raises(ValueError, match="stack"):
        Image({"opaque": [instruction, "ret"]})


def test_stack_cycles_and_postindexed_decrement_are_visible():
    image = Image({"a": ["ldp x0, x1, [sp], #-32", "bl {b}", "ret"],
                   "b": ["sub sp, sp, #16", "ret"], "c": ["bl {d}", "ret"],
                   "d": ["bl {c}", "ret"]})
    graph = ledger.stack_graph(image)
    assert graph["maximum_acyclic_direct_bytes"] == 48 and graph["recursive_components"] == 1
    mixed = Image({"a": ["sub sp, sp, #32", "bl {b}", "bl {c}", "ret"],
                   "b": ["sub sp, sp, #16", "ret"], "c": ["bl {c}", "ret"]})
    graph = ledger.stack_graph(mixed)
    assert graph["maximum_acyclic_direct_bytes"] == 48 and graph["recursive_components"] == 1
    with pytest.raises(ValueError, match="inside a loop"):
        Image({"loop": ["sub sp, sp, #16", "cbnz x3, {loop}", "ret"]})


def test_finite_native_stack_and_refusal_evidence_retains_open_rows():
    report = dict(stack_usable_bytes=8 << 20, stack_observed_bytes=100, guard_bytes=2 * ledger.GUARD,
                  native_allowance_bytes=22 << 20, workspace_reserved_bytes=42 << 20,
                  native_malloc_bytes=17, native_mapping_bytes=23, native_storage_enforced=False)
    image = Image({"recur": ["bl {recur}", "ret"]}, imports=ledger.HOOKS)
    image.thread_storage = {"template_bytes": 24}
    sweep = {"shapes": 1, "largest_stamp_stack_sample_bytes": 110, "stamp_native_observations": 1,
             "largest_stamp_native_bytes": 27}
    mode = SimpleNamespace(name="accel", image=image, campaign=[{"case": case(), "report": report}],
                           stamp_sweep=sweep, boundaries=[])
    evidence = SimpleNamespace(modes=[mode], permutations={3: {"verification_panic": 1},
                                                           1000: {"complete": 10, "stamp": 3}})
    for check, key, value in ((ledger.stack_containment, "recursive_components", 1),
                              (ledger.native_storage, "largest_observed_bytes", 40),
                              (ledger.refusal_outcomes, "unwitnessed_campaign_stages", ["verification_panic"])):
        with pytest.raises(ledger.Unproven) as exc:
            check(evidence)
        assert exc.value.facts["accel"][key] == value
        if check is ledger.native_storage:
            assert exc.value.facts["accel"]["main_image_tls"] == image.thread_storage
            assert exc.value.facts["accel"]["observations"] == 2
        if check is ledger.stack_containment:
            assert exc.value.facts["accel"]["allocator_sample_bytes"] == 110
    sweep["largest_stamp_native_bytes"] = 41
    with pytest.raises(ledger.Unproven) as exc:
        ledger.native_storage(evidence)
    assert exc.value.facts["accel"]["largest_observed_bytes"] == 41
    sweep["stamp_native_observations"] = 0
    with pytest.raises(ValueError, match="missing native observations in stamp sweep"):
        ledger.native_storage(evidence)
    sweep["stamp_native_observations"] = 1
    report["native_allowance_bytes"] = float(22 << 20)
    with pytest.raises(ValueError, match="native allowance"):
        ledger.native_storage(evidence)
    report["native_allowance_bytes"] = 22 << 20
    image.thread_storage = {"template_bytes": (22 << 20) + 1}
    with pytest.raises(ValueError, match="TLS template"):
        ledger.native_storage(evidence)
    report["native_storage_enforced"] = True
    with pytest.raises(ValueError, match="pre-admission"):
        ledger.native_storage(evidence)


@pytest.mark.parametrize("seats,bodies,bond,limbs,policy_delta,stamp_delta", [
    (3, 9, 2, 1, 1, 0), (500, 9, 2, 1, 1, 0), (1000, 10, 17, 2, 0, 0),
    (3, 2, 1, 1, 3, 2), (1000, 2, 1, 1, 3, 2),
])
def test_counted_policy_and_stamp_use_real_widths(seats, bodies, bond, limbs, policy_delta, stamp_delta):
    from parliament_ballot_worker_shapes_test import structure

    context = shapes.synthesize(structure(), (seats, bodies, bond, limbs)).write()
    stages = ("envelope_decode", "envelope_scope", "stamp", "proof", "complete")
    upper = dict.fromkeys(stages, 30_000)
    for stage in stages:
        accepted = stage == "complete"
        child = probe.Case("original", b"e", context, (), int(not accepted),
                           "accepted" if accepted else "rejected", stage)
        result = ledger.fixture_permutations(child, seats, upper)
        delta = policy_delta + (0 if stage.startswith("envelope_") else stamp_delta)
        assert result == {**upper, stage: 30_000 - delta}
        assert upper == dict.fromkeys(stages, 30_000)
    with pytest.raises(ValueError, match="roster size"):
        ledger.fixture_permutations(child, seats + 1, upper)
    with pytest.raises(ValueError, match="inconsistent canonical hash schedule"):
        ledger.fixture_permutations(child, seats, {"complete": 1})


@pytest.mark.parametrize("seats,expected", [(3, 638), (500, 1522), (1000, 2411)])
def test_digest_mismatch_counts_only_the_verified_prefix(seats, expected, monkeypatch):
    from dataclasses import replace
    from parliament_ballot_worker_refusals_test import original
    from parliament_ballot_worker_shapes_test import structure

    upper = ledger.schedule.canonical_vote_permutations(ledger.ROOT, seats)
    for bodies, width, limbs in ((2, 1, 1), (10, 17, 2)):
        source = replace(original()[0], context=shapes.synthesize(structure(), (seats, bodies, width, limbs)).write())
        controls = ledger.refusals.semantic_cases(source)
        for child in controls:
            schedule = ledger.fixture_permutations(child, seats, upper, original=source)
            work = ledger.counts.required(child, schedule)
            assert work["proof_verifications"] == work["aes256_blocks"] == work["field_word_products"] == 0
            if child.name == "bad_body_digest":
                assert work["keccak_f1600"] == 631
            elif child.name == "bad_list_digest":
                # Nine maximum-policy and five scope permutations never execute.
                assert work["keccak_f1600"] == expected == upper["context_check"] - 14
            elif child.name == "bad_policy_hash":
                assert work["keccak_f1600"] == expected + (6 if bodies == 2 else 9)
            else:
                assert work["keccak_f1600"] == upper[child.stage] - (3 if bodies == 2 else 0)
        for mismatch in controls[2:5]:
            for wrong in (replace(mismatch, context=source.context), replace(mismatch, name="other_check"),
                          replace(mismatch, context=controls[3 if mismatch == controls[2] else 2].context)):
                with pytest.raises(ValueError, match="unrecognized derived"):
                    ledger.fixture_permutations(wrong, seats, upper, original=source)
    mismatch = controls[3]
    with pytest.raises(ValueError, match="roster size"):
        ledger.fixture_permutations(mismatch, seats + 1, upper, original=source)
    with pytest.raises(ValueError, match="inconsistent context"):
        ledger.fixture_permutations(mismatch, seats, {"context_check": 14}, original=source)
    monkeypatch.setattr(ledger.schedule, "_canonical", lambda *args: ([], [], {}))
    with pytest.raises(ValueError, match="hash order"):
        ledger.fixture_permutations(mismatch, seats, upper, original=source)


def test_no_count_is_inferred_from_a_partial_or_unknown_refusal():
    assert ledger.fixture_permutations(case("empty_arena"), 3, {}) == {}
    assert ledger.fixture_permutations(case("empty_context"), 3, {"context_decode": 0}) == {"context_decode": 0}
    for child in (probe.Case("short_peak", b"e", b"c", (), 73, "resource_exhausted", None),
                  probe.Case("panic", b"e", b"c", (), 4, "worker_error", "verification_panic")):
        with pytest.raises(ValueError, match="no exact kernel schedule"):
            ledger.fixture_permutations(child, 3, {"verification_panic": 123})


def test_both_candidate_roles_have_independent_source_bounds():
    evidence = SimpleNamespace(repo=ledger.ROOT, permutations={
        seats: ledger.schedule.canonical_vote_permutations(ledger.ROOT, seats) for seats in (3, 500, 1000)})
    result = ledger.kernel_maximum(evidence)
    assert result["registration"]["scalar_clmul64_calls_upper_bound"] == 8_250_072
    assert result["vote"]["vector_clmul64_calls_upper_bound"] == 13_909_439
    assert result["vote"]["keccak_f1600"] == evidence.permutations[1000]["complete"]
    assert result["registration"]["keccak_f1600"] > 0
    assert result["vote"]["roster_sizes_checked"] == 998
    assert result["vote"]["scheduled_outcomes"] == 26
    from parliament_ballot_worker_shapes_test import structure

    context = shapes.synthesize(structure(), (3, 9, 2, 1)).write()
    ordinary = probe.Case("original", b"e", context, (), 0, "accepted", "complete")
    assert ledger.fixture_permutations(ordinary, 3, evidence.permutations[3])["complete"] == 16_190
    assert evidence.permutations[3]["complete"] == 16_191
    evidence.permutations[500]["proof"] += 1
    with pytest.raises(ValueError, match="fixture hash schedule differs at 500"):
        ledger.kernel_maximum(evidence)


def test_largest_shape_requires_success_and_partial_sweep_cannot_certify_all_inputs(tmp_path, monkeypatch):
    from parliament_ballot_worker_shapes_test import structure, trace

    shape = (1000, 10, 17, 2)
    context = shapes.synthesize(structure(), shape).write()
    layouts = ledger.allocations.requests(*shape)
    journal = tmp_path / "accepted.bin"
    journal.write_bytes(trace(layouts))
    _, report = probe.replay_journal(journal.read_bytes())
    report["heap_reserved_bytes"] = 32 << 20
    whole = probe.Case("original", bytes(ledger.allocations.ENVELOPE), context, (), 0, "accepted", "complete")
    row = {"fixture": "s1000-valid", "case": whole, "report": report, "journal": journal}
    mode = SimpleNamespace(name="portable", campaign=[row], boundaries=[], stamp_sweep={
        "shapes": len(shapes.shapes()), "all_shape_combinations_observed": False,
        "largest_stamp_prefix_bytes": 1024, "largest_stamp_total_block_bytes": 2048})
    evidence = SimpleNamespace(repo=ledger.ROOT, modes=[mode])
    monkeypatch.setattr(ledger, "FIXTURES", {"s1000-valid": 1000})
    bound = ledger.allocations.maximum()
    monkeypatch.setattr(ledger.allocations, "maximum", lambda: bound)
    assert ledger.largest_ballot(evidence)["portable"] == {
        "completed": 1, "headroom_bytes": (32 << 20) - bound["prefix_upper_bytes"]}
    assert ledger.heap_containment(evidence)["portable"]["largest_prefix_bytes"] == report["arena_max_block_end"]
    mode.stamp_sweep.update(largest_stamp_prefix_bytes=32 << 20, largest_stamp_total_block_bytes=33 << 20)
    heap = ledger.heap_containment(evidence)["portable"]
    assert heap["largest_prefix_bytes"] == 32 << 20 and heap["largest_sum_of_requests_bytes"] == 33 << 20
    mode.stamp_sweep["largest_stamp_prefix_bytes"] += 64
    with pytest.raises(ValueError, match="stamp prefix"):
        ledger.heap_containment(evidence)
    with pytest.raises(ledger.Unproven, match="stamp refusal") as error:
        ledger.allocation_sequence(evidence)
    assert error.value.facts["portable"]["whole_inputs"]["s1000-valid/original"]["requests"] == len(layouts)
    journal.write_bytes(trace(layouts[:-1]))
    with pytest.raises(ValueError, match="request 125"):
        ledger.allocation_sequence(evidence)
    report["arena_total_block_bytes"] += 64
    with pytest.raises(ValueError, match="derived"):
        ledger.largest_ballot(evidence)
    row["case"] = probe.Case("original", whole.envelope, context, (), 1, "rejected", "proof")
    with pytest.raises(ValueError, match="no fixture"):
        ledger.largest_ballot(evidence)


def test_refusal_replay_stops_at_the_exact_checked_prefix(tmp_path, monkeypatch):
    from parliament_ballot_worker_shapes_test import structure, trace

    shape = (3, 9, 2, 1)
    context = shapes.synthesize(structure(), shape).write()
    envelope = bytes(ledger.allocations.ENVELOPE)
    fixture = "s3-valid"
    monkeypatch.setattr(ledger, "FIXTURES", {fixture: 3})
    monkeypatch.setattr(ledger.allocations, "report", lambda _: {})
    original = probe.Case("original", envelope, context, (), 0, "accepted", "complete")
    healthy = tmp_path / "accepted"
    healthy.write_bytes(trace(ledger.allocations.requests(*shape)))
    original_row = {"case": original, "fixture": fixture, "journal": healthy}
    mode = SimpleNamespace(name="accel", campaign=[original_row], boundaries=[],
                           stamp_sweep={"all_shape_combinations_observed": False})
    evidence = SimpleNamespace(repo=ledger.ROOT, modes=[mode])
    for name, stage, code in (("wrong_trusted_network", "context_network", 4),
                              ("wrong_trusted_body", "envelope_scope", 1),
                              ("other_network", "envelope_network", 1),
                              ("other_profile", "envelope_profile", 1),
                              ("bad_body_digest", "context_check", 4),
                              ("bad_list_digest", "context_check", 4),
                              ("bad_policy_hash", "context_check", 4)):
        path = tmp_path / name
        frames = shapes.split(context[shapes.HEADER:])
        if stage == "context_check":
            frames[ledger.refusals.DIGEST_FIELDS[name[4:]]] = bytes(64)
        data = shapes.frame("AuthenticatedBallotContextV1", shapes.join(frames))
        child = probe.Case(name, envelope, data, (), code, "worker_error" if code == 4 else "rejected", stage)
        group = mode.campaign if name.startswith("wrong_trusted_") else mode.boundaries
        group.append({"case": child, "fixture": fixture, "journal": path})
        layouts = ledger.allocations.requests(*shape, name[4:] if stage == "context_check" else stage)
        path.write_bytes(trace(layouts + [("unexpected", 1, 1)]))
        with pytest.raises(ValueError, match=f"{name}: 1 requests follow"):
            ledger.allocation_sequence(evidence)
        path.write_bytes(trace(layouts))
    with pytest.raises(ledger.Unproven) as exc:
        ledger.allocation_sequence(evidence)
    facts = exc.value.facts["accel"]["refusal_prefixes"]
    assert len(facts) == 7
    for field in ("body_digest", "list_digest", "policy_hash"):
        assert facts[f"{fixture}/bad_{field}"]["stage"] == field
    mode.boundaries[-1]["journal"] = None
    with pytest.raises(ValueError, match="missing typed journal"):
        ledger.allocation_sequence(evidence)
    monkeypatch.setattr(ledger, "FIXTURES", {fixture: 500})
    with pytest.raises(ValueError, match="wrong roster size"):
        ledger.allocation_sequence(evidence)


def test_stamp_sweep_must_replay_the_verified_original(tmp_path, monkeypatch):
    folder = tmp_path / "portable"
    folder.mkdir()
    (folder / "canonical_resource_probe").write_bytes(b"test-only")
    mode = ledger.Mode(tmp_path, "portable")
    mode.campaign = [{"fixture": "s3-valid", "case": case()}]
    mode.image = SimpleNamespace(sha256="test")
    probe.save_json(folder / "shapes.json", {"schema": "parliament-ballot-worker-shapes-v1",
                    "worker_sha256": "test", "base_context_sha256": "wrong"})
    with pytest.raises(ValueError, match="another worker or fixture"):
        _ = mode.stamp_sweep


def test_worker_root_alias_is_refused_before_any_member_is_opened(tmp_path):
    root = tmp_path.resolve() / "workers"
    root.mkdir()
    assert ledger.evidence_root(root) == root
    alias = root.parent / "alias"
    alias.symlink_to(root, target_is_directory=True)
    for path in (alias, alias / "nested", root / ".." / "workers"):
        with pytest.raises(ValueError, match="worker root"):
            ledger.evidence_root(path)
        result = ledger.evaluate(path)
        assert len(result["obligations"]) == 13
        assert all(not row["closed"] and "worker root" in row["open_because"]
                   for row in result["obligations"])
    loop = root.parent / "cycle"
    loop.symlink_to(loop, target_is_directory=True)
    with pytest.raises((ValueError, OSError)):
        ledger.evidence_root(loop)


def test_registration_counts_require_distinct_campaigns_and_matched_public_inputs(tmp_path, monkeypatch):
    import parliament_ballot_registration_sites as standalone
    import parliament_ballot_signed_sites as signed

    evidence = SimpleNamespace(root=tmp_path.resolve(), repo=ledger.ROOT)
    votes = {mode: {"case": "counted"} for mode in ledger.MODES}
    for mode in ledger.MODES:
        folder = evidence.root / mode / "registration"
        folder.mkdir(parents=True)
        (folder / "SHA256SUMS").touch()
    monkeypatch.setattr(standalone, "campaign", lambda root, name: {"record": name})
    with pytest.raises(ValueError, match="both vote builds"):
        ledger.registration_counts(evidence, {"accel": {}})
    with pytest.raises(ledger.Unproven, match="Canonical signed") as err:
        ledger.registration_counts(evidence, votes)
    assert err.value.facts["registration_test_record"]["portable"] == {"record": "portable"}
    for mode in ledger.MODES:
        folder = evidence.root / mode / "signed-registration"
        folder.mkdir()
        (folder / "SHA256SUMS").touch()
    monkeypatch.setattr(signed, "campaign", lambda root, name: {"inputs": name})
    with pytest.raises(ValueError, match="differ between modes"):
        ledger.registration_counts(evidence, votes)
    monkeypatch.setattr(signed, "campaign", lambda root, name: {"inputs": "same", "mode": name})
    observed = ledger.registration_counts(evidence, votes)
    assert observed["signed_registration"]["accel"] == {"inputs": "same", "mode": "accel"}
    assert observed.keys() == {*ledger.MODES, "signed_registration", "registration_test_record"}
