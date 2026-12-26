"""Profile attribution and A/B statistics of the transfer pipeline benchmark tools."""

import json
import re
import stat
import sys
import textwrap

import pytest

import transfer_pipeline_ab as ab
import transfer_pipeline_profile as profile

SAMPLE = textwrap.dedent(
    """\
    Analysis of sampling transfer_pipeline_bench (pid 1) every 10 milliseconds

    Call graph:
        10 Thread_11: transfer-bench
        + 10 std::sys::thread::Thread::new::thread_start::h0123456789abcdef  (in transfer_pipeline_bench) + 1  [0x1]
        +   6 iroha_core::sumeragi::payload::assemble::h0123456789abcdef  (in transfer_pipeline_bench) + 2  [0x2]
        +   ! 4 iroha_core::fees::charge_nexus_fee::h0123456789abcdef  (in transfer_pipeline_bench) + 3  [0x3]
        +   ! : 4 _platform_memmove  (in libsystem_platform.dylib) + 4  [0x4]
        +   ! 2 blake2b_compress  (in transfer_pipeline_bench) + 5  [0x5]
        +   4 __psynch_cvwait  (in libsystem_kernel.dylib) + 8  [0x8]
        3 Thread_12   DispatchQueue_1: com.apple.main-thread  (serial)
        + 3 iroha_core::sumeragi::executor::StateExecutor::run  (in transfer_pipeline_bench) + 6  [0x6]
        +   3 _xzm_free  (in libsystem_malloc.dylib) + 7  [0x7]

    Total number in stack (recursive counted multiple, when >=5):
    """
)


def test_normalize_strips_hashes_offsets_and_legacy_mangling():
    assert profile.normalize("a::b::h0123456789abcdef  (in x) + 3  [0x1]") == "a::b"
    assert profile.normalize("_$LT$T$u20$as$u20$U$GT$..f") == "_<T as U>::f"


def test_module_of_reads_image():
    assert profile.module_of("memmove  (in libsystem_platform.dylib) + 4") == "libsystem_platform.dylib"
    assert profile.module_of("???") == ""


def test_parse_call_graph_computes_self_samples_per_leaf():
    stacks = profile.parse_call_graph(SAMPLE)
    by_leaf = {(s.thread, s.frames[-1]): s.samples for s in stacks}
    assert by_leaf == {
        ("transfer-bench", "_platform_memmove"): 4,
        ("transfer-bench", "blake2b_compress"): 2,
        ("transfer-bench", "__psynch_cvwait"): 4,
        ("com.apple.main-thread", "_xzm_free"): 3,
    }
    memmove = next(s for s in stacks if s.frames[-1] == "_platform_memmove")
    assert memmove.frames[1] == "iroha_core::sumeragi::payload::assemble"
    assert memmove.modules[-1] == "libsystem_platform.dylib"


def test_is_idle_recognizes_blocking_leaves():
    idle = profile.Stack("t", ["x", "__psynch_cvwait"], ["", ""], 1)
    busy = profile.Stack("t", ["x", "blake2b_compress"], ["", ""], 1)
    assert profile.is_idle(idle)
    assert not profile.is_idle(busy)


def test_classify_prefers_the_deepest_matching_frame():
    families = profile.compile_families(profile.OWNER_FAMILIES)
    frames = ["iroha_core::sumeragi::payload::assemble", "iroha_core::fees::charge_nexus_fee", "memmove"]
    assert profile.classify(frames, families) == "fee_charging"
    assert profile.classify(["nothing"], families) is None


def test_payment_digest_workers_belong_to_fastpq():
    families = profile.compile_families(profile.OWNER_FAMILIES)
    for frame in (
        "hash_payment_chunk",
        "hash_payments",
        "iroha_core::fastpq::transfer_digest_plan::hash_payment_chunk",
    ):
        assert profile.classify([frame], families) == "fastpq_transcripts"
    assert profile.classify(["PayloadChunk"], families) == "availability_rs16"


def test_leaf_family_uses_leaf_and_image():
    families = profile.compile_families(profile.LEAF_FAMILIES)
    stack = profile.Stack("t", ["a", "_xzm_free"], ["", "libsystem_malloc.dylib"], 1)
    assert profile.leaf_family(stack, families) == "alloc_free"
    other = profile.Stack("t", ["a", "unknown_leaf"], ["", "bin"], 1)
    assert profile.leaf_family(other, families) == "other"


def test_compile_families_compiles_every_pattern():
    compiled = profile.compile_families([("x", "a+b")])
    assert compiled[0][0] == "x" and compiled[0][1].search("caab")


def test_attribute_collect_render_and_json(tmp_path):
    report = tmp_path / "disjoint-n2048-r0-h5-assemble.sample.txt"
    report.write_text(SAMPLE)
    profiles = profile.collect([tmp_path])
    phase = profiles[("disjoint", "assemble")]
    assert (phase.total, phase.idle) == (13, 4)
    assert phase.owners["fee_charging"] == 4
    assert phase.owners["payload_assembly"] == 2
    assert phase.owners["state_executor_worker"] == 3
    assert phase.leaves["memcpy_memset"] == 4
    assert phase.leaves["sha_blake_keccak"] == 2
    assert phase.inclusive["iroha_core::sumeragi::payload::assemble"] == 6
    text = profile.render(profiles, 5)
    assert "disjoint / assemble: 9 non-idle samples" in text
    data = profile.to_json(profiles, 5)
    assert data["disjoint"]["assemble"]["owner_families"]["fee_charging"] == 4


def test_attribute_counts_idle_separately():
    phase = profile.PhaseProfile()
    profile.attribute(profile.parse_call_graph(SAMPLE), phase)
    assert phase.idle == 4 and sum(phase.threads.values()) == 9


def test_attribute_and_main_keep_only_matching_threads(tmp_path, capsys):
    phase = profile.PhaseProfile()
    profile.attribute(profile.parse_call_graph(SAMPLE), phase, re.compile("main-thread"))
    assert (phase.total, phase.idle) == (3, 0)
    assert dict(phase.threads) == {"com.apple.main-thread": 3}
    assert phase.owners["state_executor_worker"] == 3
    report = tmp_path / "disjoint-n2048-r0-h0-run.sample.txt"
    report.write_text(SAMPLE)
    out = tmp_path / "attribution.json"
    assert profile.main([str(report), "--thread", "^transfer-bench$", "--json", str(out)]) == 0
    assert "disjoint / run: 6 non-idle samples (4 idle)" in capsys.readouterr().out
    assert json.loads(out.read_text())["disjoint"]["run"]["threads"] == {"transfer-bench": 6}


def test_profile_main_writes_json(tmp_path, capsys):
    report = tmp_path / "shared-n64-r1-h9-execute.sample.txt"
    report.write_text(SAMPLE)
    out = tmp_path / "attribution.json"
    assert profile.main([str(report), "--json", str(out), "--top", "3"]) == 0
    assert "shared / execute" in capsys.readouterr().out
    assert json.loads(out.read_text())["shared"]["execute"]["samples"] == 13
    empty = tmp_path / "empty"
    empty.mkdir()
    assert profile.main([str(empty)]) == 1


def test_sign_test_p_is_exact_and_two_sided():
    assert ab.sign_test_p(7, 0) == pytest.approx(2 / 128)
    assert ab.sign_test_p(0, 0) == 1.0
    assert ab.sign_test_p(4, 3) == 1.0


def test_load1_is_a_number():
    assert isinstance(ab.load1(), float)


def test_sysctl_and_host_state_read_the_host():
    state = ab.host_state()
    assert set(state) == {"load1", "swap_used_mib", "memory_free_percent"}
    assert isinstance(ab.sysctl("kern.ostype"), str)


def test_parse_time_l_reads_resource_lines():
    text = "  0.01 real 0.00 user\n     1064960  maximum resident set size\n   230  page reclaims\n" \
        "     7  page faults\n     0  swaps\n     2  block input operations\n"
    assert ab.parse_time_l(text) == {
        "max_rss_bytes": 1064960,
        "page_reclaims": 230,
        "page_faults": 7,
        "swaps": 0,
        "block_inputs": 2,
    }


def block_line(label, workload, n, cpu, measured=True):
    return json.dumps(
        {
            "kind": "block",
            "label": label,
            "workload": workload,
            "n": n,
            "measured": measured,
            "phases": {"execute": {"process_cpu_ms": cpu, "thread_cpu_ms": cpu / 2, "wall_ms": cpu}},
            "derived": {"block_path": {"process_cpu_ms": cpu * 2, "wall_ms": cpu}},
        }
    )


def test_run_medians_uses_measured_blocks_only(tmp_path):
    path = tmp_path / "run.jsonl"
    lines = [block_line("x", "disjoint", 2048, value) for value in (10.0, 30.0, 20.0)]
    lines.append(block_line("x", "disjoint", 2048, 999.0, measured=False))
    lines.append(json.dumps({"kind": "summary"}))
    path.write_text("\n".join(lines) + "\n")
    medians = ab.run_medians(path, "process_cpu_ms")
    assert medians[("disjoint", 2048, "execute")] == 20.0
    assert medians[("disjoint", 2048, "derived:block_path")] == 40.0
    thread = ab.run_medians(path, "thread_cpu_ms")
    assert thread == {("disjoint", 2048, "execute"): 10.0}


def budget_block(height, elapsed, path, *, measured=True):
    block = json.loads(block_line("run", "shared", 20_000, 4000, measured))
    block.update(height=height, rep=height - 2, max_inputs=20_000, cadence_ms=1000,
                 wire_hash=f"{height:064x}", settled=True)
    block["phases"]["execute"].update(wall_ms=elapsed, threads=[
        ["sumeragi-state-exec", 800, 1], ["pipeline-worker-0", 50, 1],
        ["pipeline-worker-1", 70, 1], ["unrelated", 90, 1],
    ])
    block["derived"]["block_path"]["wall_ms"] = path
    return block


def test_transfer_budgets_compare_elapsed_time_and_keep_cpu_separate(tmp_path):
    a, b = tmp_path / "a", tmp_path / "b"
    blocks = [
        budget_block(2, 5000, 6000, measured=False),
        budget_block(3, 1000, 1100),
        budget_block(4, 800, 1000),
        budget_block(5, 1001, 1002),
    ]
    a.write_text("\n".join(map(json.dumps, blocks)))
    blocks[-1]["phases"]["execute"]["threads"] = []
    blocks[-1]["settled"] = False
    b.write_text("\n".join(map(json.dumps, blocks)))
    left, right = ab.transfer_budgets([(a, b)])
    assert left["arm"] == "A" and right["arm"] == "B"
    assert left["blocks"] == 3
    assert (left["within_50us"], left["within_cadence"]) == (2, 1)
    assert left["execute_us_per_transfer"] == 50
    assert left["state_cpu_us_per_transfer"] == 40
    assert left["pool_cpu_us_per_transfer"] == 6
    # Subtract within each block before taking the median.
    assert left["other_path_ms"] == 100 and left["block_path_ms"] == 1002
    assert right["unsettled"] == 1
    assert right["state_cpu_us_per_transfer"] is right["pool_cpu_us_per_transfer"] is None
    assert "n/a" in ab.render_budgets([left, right])


def test_full_block_budgets_count_joint_successes_on_settled_blocks_only(tmp_path):
    a, b = tmp_path / "a", tmp_path / "b"
    blocks = [
        budget_block(2, 9000, 9500, measured=False),
        budget_block(3, 500, 1000),
        budget_block(4, 490, 1001),
        budget_block(5, 501, 990),
        {**budget_block(6, 480, 900), "settled": False},
        {**budget_block(7, 1500, 1600), "settled": False},
    ]
    a.write_text("\n".join(map(json.dumps, blocks)))
    b.write_text("\n".join(json.dumps({**block, "settled": False}) for block in blocks))
    left, right = ab.transfer_budgets([(a, b)])
    assert (left["within_50us"], left["within_cadence"], left["unsettled"]) == (4, 3, 2)
    assert left["full_block"] == {
        "settled": 3, "proposal_hint_ms": 500, "max_execute_ms": 501,
        "max_block_path_ms": 1001, "within_hint": 2, "within_hint_and_cadence": 1,
    }
    assert right["full_block"] == {
        "settled": 0, "proposal_hint_ms": 500, "max_execute_ms": None,
        "max_block_path_ms": None, "within_hint": 0, "within_hint_and_cadence": 0,
    }
    report = ab.render_budgets([left, right])
    assert "Settled 20,000-transfer blocks (in-process only" in report
    assert "shared A 3 501.00 1001.00 500 2 1" in " ".join(report.split())
    assert "no settled blocks" in report


@pytest.mark.parametrize("overrides", [
    {"n": 19_999},
    {"max_inputs": 20_001},
    {"cadence_ms": 100},
    {"n": 2048, "max_inputs": 2048, "cadence_ms": 100},
])
def test_full_block_budgets_require_the_full_one_second_profile(tmp_path, overrides):
    path = tmp_path / "run.jsonl"
    path.write_text(json.dumps({**budget_block(2, 100, 200), **overrides}))
    rows = ab.transfer_budgets([(path, path)])
    assert all("full_block" not in row for row in rows)
    assert "fresh hint" not in ab.render_budgets(rows)


def test_transfer_budgets_require_paired_blocks_including_warmup(tmp_path):
    a, b = tmp_path / "a", tmp_path / "b"
    warm = budget_block(2, 1000, 2000, measured=False)
    paid = budget_block(3, 800, 900)
    a.write_text(json.dumps(warm))
    b.write_text(a.read_text())
    with pytest.raises(ValueError, match="no measured"):
        ab.transfer_budgets([(a, b)])
    a.write_text("\n".join(map(json.dumps, [warm, paid])))
    with pytest.raises(ValueError, match="block counts"):
        ab.transfer_budgets([(a, b)])
    for field, value in (("wire_hash", "f" * 64), ("cadence_ms", 100), ("measured", True)):
        b.write_text("\n".join(map(json.dumps, [{**warm, field: value}, paid])))
        with pytest.raises(ValueError, match=field):
            ab.transfer_budgets([(a, b)])


def test_summarize_and_render_pair_statistics():
    key = ("shared", 2048, "execute")
    pairs = [({key: 100.0}, {key: 90.0 + i}) for i in range(7)]
    rows = ab.summarize(pairs, "process_cpu_ms")
    assert len(rows) == 1
    row = rows[0]
    assert row["b_cheaper"] == 7 and row["b_dearer"] == 0
    assert row["median_delta_ms"] == pytest.approx(-7.0)
    assert row["sign_test_p"] == pytest.approx(2 / 128)
    host = {"load1": 1.0, "swap_used_mib": 2.0, "memory_free_percent": 40.0}
    loads = [
        {
            "pair": 0,
            "order": "AB",
            "a": {"before": host, "after": host, "page_faults": 3, "paging": False},
            "b": {"before": host, "after": host, "page_faults": 5000, "paging": True},
        }
    ]
    text = ab.render(rows, loads, "a-bin", "b-bin")
    assert "shared" in text and "execute" in text and "0.0156" in text
    assert "PAGING" in text and "pagefaults 3" in text


def fake_bench(path, cpu):
    path.write_text(
        textwrap.dedent(
            f"""\
            #!{sys.executable}
            import json, sys
            args = sys.argv[1:]
            out = args[args.index("--json") + 1]
            label = args[args.index("--label") + 1]
            with open(out, "a") as f:
                f.write(json.dumps({{"kind": "block", "label": label, "workload": "disjoint", "n": 2048,
                    "height": 2, "rep": 0, "wire_hash": "0"*64, "max_inputs": 2048, "cadence_ms": 100,
                    "settled": True, "measured": True, "phases": {{"execute": {{"process_cpu_ms": {cpu},
                    "thread_cpu_ms": 1, "wall_ms": 1, "threads": []}}}},
                    "derived": {{"block_path": {{"process_cpu_ms": {cpu}+1, "wall_ms": 2}}}}}}) + "\\n")
            """
        )
    )
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


def test_run_once_and_main_alternate_two_binaries(tmp_path, capsys):
    a, b = tmp_path / "a.py", tmp_path / "b.py"
    fake_bench(a, 100.0)
    fake_bench(b, 80.0)
    json_path, host = ab.run_once(a, ["--sizes", "2048"], tmp_path, "probe")
    assert json_path.exists() and "before" in host and "after" in host
    assert "page_faults" in host
    out = tmp_path / "ab"
    assert ab.main(["--a", str(a), "--b", str(b), "--pairs", "7", "--out", str(out), "--", "--sizes", "2048"]) == 0
    summary = json.loads((out / "summary.json").read_text())
    assert [load["order"] for load in summary["loads"]][:2] == ["AB", "BA"]
    assert summary["loads"][0]["a"]["paging"] is False
    assert [r["within_cadence"] for r in summary["budgets"]] == [7, 7]
    row = summary["rows"][0]
    assert row["median_delta_ms"] == pytest.approx(-20.0) and row["b_cheaper"] == 7
    assert "execute" in capsys.readouterr().out
    with pytest.raises(SystemExit):
        ab.main(["--a", str(a), "--b", str(b), "--pairs", "3"])
