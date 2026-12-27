"""Kernel inventory, exact schedules and refusals of the breakpoint campaign."""

from dataclasses import replace
from pathlib import Path
import random
import struct
from types import SimpleNamespace

import pytest

from check_parliament_ballot_canonical_resources_test import case as child_case, observed
from parliament_ballot_image_double import Image
import parliament_ballot_site_counts as counts

VERIFY = ("iroha_zkp_vole::proof::verify::<iroha_zkp_vole::field::Gf256, "
          "iroha_parliament_ballot_proof::vote::VoteRelation>")
# One Keccak round in a loop, one AES block and key, one field product and one checksum product.
ROUND = ["bcax.16b v0, v1, v2, v3"] * 25 + ["rax1.2d v0, v1, v2"] * 5
ACCEL = {
    VERIFY: ["ret"],
    "keccak::armv8::p1600": ["mov x0, #24", *ROUND, "cbnz x0, {keccak+1}", "ret"],
    "aes::armv8::encrypt": ["aese.16b v0, v1", "aesmc.16b v0, v0", "cbz x0, {aes+4}", "aese.16b v0, v1", "ret"],
    "field::mul": ["pmull.1q v0, v1, v2", "pmull2.1q v3, v1, v2", "bl {other}", "pmull.1q v0, v1, v2", "ret"],
    "crc64_nvme::fold": ["pmull.1q v0, v1, v2", "ret"],
    "sha2::compress": ["sha256h.4s q0, q1, v2", "ret"],
    "other": ["ret"],
}


def image(functions=None, **replaced):
    """Assemble the program. Branch targets use the first word of the function name."""
    functions = {**(functions or ACCEL), **replaced}
    short = {}
    for name in functions:
        prefix = name.split("::")[0].split("_")[0]
        short[prefix if prefix not in short else f"{prefix}_{len(short)}"] = name
    result = Image({key: body for key, body in ((key, functions[name]) for key, name in short.items())})
    for start, key in list(result.names.items()):
        result.functions[start].name = result.names[start] = short[key]
    return result


def by_function(sites):
    found = {}
    for site in sites:
        found.setdefault(site.function, []).append((site.depth, site.units))
    return found


def test_inventory_names_every_kernel_block_and_its_loop():
    found = by_function(counts.inventory(image(), "accel"))
    # A function whose first block is the verifier or a kernel keeps both units at one address.
    assert found[VERIFY] == [(0, {"proof_verifications": 1})]
    assert found["keccak::armv8::p1600"] == [
        (0, {"keccak_f1600": 1}), (1, {"keccak_round_bcax": 25, "keccak_round_rax1": 5})]
    assert found["aes::armv8::encrypt"] == [(0, {"aese": 1, "aesmc": 1}), (0, {"aese": 1})]
    # The call can unwind, so the product after it has its own count.
    assert found["field::mul"] == [(0, {"clmul64": 2}), (0, {"clmul64": 1})]
    assert found["crc64_nvme::fold"] == [(0, {"checksum_clmul64": 1})]
    assert found["sha2::compress"] == [(0, {"sha256": 1})]
    assert "other" not in found


def scalar_loop():
    """Construct an independent register schedule for the two 16-MUL halves."""
    masks = [f"#0x{digit * 16}" for digit in "1248"]
    program = ["rbit x3, x1"]
    for base, reg in ((4, 1), (8, 3)):
        program.extend(f"and x{base + i}, x{reg}, {mask}" for i, mask in enumerate(masks))
    program.append("ldr x22, [x0]")
    start = len(program)
    program.extend(["ldr x2, [x0, x23]", "rbit x3, x2", "add x24, x0, x23", "add x23, x23, #8"])
    for base, reg in ((8, 3), (4, 2)):
        program.extend(f"and x{12 + i}, x{reg}, {mask}" for i, mask in enumerate(masks))
        for k in range(4):
            program.append(f"mul x{16 + k}, x{base}, x{12 + k}")
            for i in range(1, 4):
                program.extend([f"mul x20, x{base + i}, x{12 + ((k-i) % 4)}",
                                f"eor x{16 + k}, x20, x{16 + k}"])
            program.append(f"and x{16 + k}, x{16 + k}, {masks[k]}")
        program.extend(f"orr x16, x16, x{i}" for i in range(17, 20))
        if reg == 3:
            program.append("rbit x21, x16")
    return [*program, "eor x16, x16, x22", "ldr x22, [x24, #8]", "eor x22, x22, x21, lsr #1",
            "stp x16, x22, [x24]", "cmp x23, #32", f"b.ne {{scalar+{start}}}", "ret"]


SOFT = {
    VERIFY: ["ret"], "keccak::armv8::p1600": ACCEL["keccak::armv8::p1600"],
    "aes::soft::fixslice::aes256::encrypt": ["ret"],
    "aes::backends::soft::fixslice::aes256::key_schedule::<u64>": ["ret"],
    "scalar": scalar_loop(),
}


def test_portable_inventory_counts_software_cipher_calls():
    found = by_function(counts.inventory(image(SOFT), "portable"))
    assert found["scalar"] == [(1, {"scalar_clmul64": 1})]
    assert found["aes::soft::fixslice::aes256::encrypt"] == [(0, {"soft_aes256_encrypt": 1})]
    assert found["aes::backends::soft::fixslice::aes256::key_schedule::<u64>"] == [
        (0, {"soft_aes256_key_schedule": 1})]
    with pytest.raises(ValueError, match="AES provider is absent"):
        counts.inventory(image({name: body for name, body in SOFT.items() if "aes" not in name}), "portable")
    for missing in ("key_schedule", "encrypt"):
        with pytest.raises(ValueError, match="AES provider is absent"):
            counts.inventory(image({name: body for name, body in SOFT.items() if missing not in name}), "portable")


@pytest.mark.parametrize("before,after", [
    ("mul x16, x8, x12", "mul x16, x8, x13"),
    ("rbit x21, x16", "rbit x21, x17"),
    ("eor x16, x16, x22", "eor x16, x16, x2"),
    ("eor x22, x22, x21, lsr #1", "eor x22, x2, x21, lsr #1"),
    ("ldr x22, [x0]", "ldr x21, [x0]"),
    ("mul x16, x8, x12", "mul x16, x8, w12"),
    ("eor x22, x22, x21, lsr #1", "eor x22, x22, x21, lsr #2"),
    ("stp x16, x22, [x24]", "stp x22, x16, [x24]"),
    ("add x24, x0, x23", "add x4, x0, x23"),
    ("and x4, x1, #0x1111111111111111", "and x4, x1, #0x2222222222222222"),
    ("mul x16, x4, x12", "bl {scalar}"),
    ("b.ne {scalar+10}", "b.ne {scalar+11}"),
])
def test_scalar_inventory_checks_the_expression_and_control_flow(before, after):
    body = scalar_loop()
    body[body.index(before)] = after
    with pytest.raises(ValueError, match="scalar"):
        counts.inventory(image(SOFT, scalar=body), "portable")


def test_missing_scalar_provider_and_partial_kernels_are_refused():
    with pytest.raises(ValueError, match="scalar provider"):
        counts.inventory(image(SOFT, scalar=["ret"]), "portable")
    with pytest.raises(ValueError, match="scalar masks"):
        counts.inventory(image(SOFT, other=["and x4, x1, #0x1111111111111111", "ret"]), "portable")
    with pytest.raises(ValueError, match="reduction width"):
        counts.scalar.combine("eor", *(("x", i) for i in range(5)))


@pytest.mark.parametrize("change,mode,message", [
    ({"aes::armv8::encrypt": ["ret"]}, "accel", "AES provider is absent"),
    ({"other": ["aesd.16b v0, v1", "ret"]}, "accel", "unexpected AES"),
    ({"other": ["pmull.8h v0, v1, v2", "ret"]}, "accel", "multiplication width"),
    ({"crc64_nvme::fold": ["pmull.1q v0, v1, v2", "aese.16b v0, v1", "ret"]}, "accel", "mixed checksum"),
    ({"aes::backends::soft::fixslice::aes256::encrypt::<u32>": ["ret"]}, "accel", "word size"),
    ({}, "portable", "unexpected AES"),
    ({"other": ROUND + ["ret"]}, "accel", "one compiled Keccak"),
    ({"keccak::armv8::p1600": ["ret"]}, "accel", "one compiled Keccak"),
    ({"keccak::armv8::p1600": [*ROUND, "pmull.1q v0, v1, v2", "ret"]}, "accel", "mixed Keccak"),
    ({VERIFY: None}, "accel", "one compiled verifier"),
    ({"second::p": ["ret"]}, "accel", "one compiled verifier"),
    ({"soft::keccak": ["ret"]}, "accel", "software Keccak"),
    ({}, "debug", "unknown build mode"),
])
def test_another_program_is_refused(change, mode, message):
    functions = {name: body for name, body in {**ACCEL, **change}.items() if body is not None}
    program = image(functions)
    for function in program.functions.values():
        if function.name == "second::p":
            function.name = VERIFY.replace("Relation", "Other")
        if function.name == "soft::keccak":
            function.name = "keccak::soft::f1600"
    with pytest.raises(ValueError, match=message):
        counts.inventory(program, mode)


def test_control_page_round_trip_and_refusals():
    addresses = [0x100004000, 0x100004010]
    raw = bytearray(counts.page(addresses))
    armed = 16 + 16 * counts.SLOTS
    with pytest.raises(ValueError, match="not armed"):
        counts.read_page(bytes(raw), addresses)
    struct.pack_into("<Q", raw, armed, 1)
    struct.pack_into("<Q", raw, 24, 5)
    assert counts.read_page(bytes(raw), addresses) == {0x100004000: 5, 0x100004010: 0}
    with pytest.raises(ValueError, match="differs from its request"):
        counts.read_page(bytes(raw), addresses[::-1])
    for wrong in ([], [4, 4], [0], [False], [-4], [5], [1 << 64], list(range(4, 32, 4))):
        with pytest.raises(ValueError, match="invalid breakpoint set"):
            counts.page(wrong)
        with pytest.raises(ValueError, match="invalid breakpoint set"):
            counts.read_page(bytes(raw), wrong)


def armed_page(addresses):
    raw = bytearray(counts.page(addresses))
    for index, address in enumerate(addresses):
        struct.pack_into("<Q", raw, 24 + 16 * index, address % 7)
    struct.pack_into("<Q", raw, 16 + 16 * counts.SLOTS, 1)
    return bytes(raw)


def test_every_site_needs_a_count():
    sites = [counts.Site(16, "f", 0, {"aese": 2, "aesmc": 1}), counts.Site(32, "g", 1, {"aese": 1})]
    assert counts.totals(sites, {16: 3, 32: 4}) == {"aese": 10, "aesmc": 3}
    for partial in ({16: 3}, {16: 3, 32: 4, 48: 1}):
        with pytest.raises(ValueError, match="was not counted"):
            counts.totals(sites, partial)


def challenge(seed):
    """A random third challenge with cleared grinding bits."""
    grind = counts.model.ROWS["candidate"][1]
    return random.Random(seed).getrandbits(256 - grind).to_bytes(32, "little")


@pytest.mark.parametrize("seed", range(6))
def test_exact_cipher_work_matches_a_walk_of_the_whole_tree(seed):
    tau, grind, _, _ = counts.model.ROWS["candidate"]
    layout = counts.model.proof_layout("candidate", "vote")
    assert list(layout).index("challenge") > 0
    before = sum(list(layout.values())[:list(layout).index("challenge")])
    raw = challenge(seed)
    found = counts.expected(bytes(counts.PROOF_START + before) + raw + bytes(64))
    parts = counts.model.work_components("candidate", "vote")
    leaves, hidden = parts["leaf_slots"], set(counts.hidden_leaves(raw, tau, grind))
    assert len(hidden) == tau and all(leaves - 1 <= node < 2 * leaves - 1 for node in hidden)
    # Walk down from the root. A node is known unless a hidden leaf is below it.
    blind = [node in hidden for node in range(2 * leaves - 1)]
    for node in range(leaves - 2, -1, -1):
        blind[node] = blind[2 * node + 1] or blind[2 * node + 2]
    nodes = sum(not blind[node] for node in range(leaves - 1))
    revealed = sum(not blind[node] for node in range(leaves - 1, 2 * leaves - 1))
    width = parts["column_bytes"]
    assert found["internal_nodes_expanded"] == nodes and found["leaves_revealed"] == revealed == leaves - tau
    assert found["aes256_keys"] == nodes + 2 * revealed
    assert found["aes256_blocks"] == 4 * nodes + 9 * revealed + -(-width // 16) * revealed
    # Independently split each PRG call into batches of eight and then count
    # four-block fixslice groups plus the unbatched tail blocks.
    calls = 0
    for n, size in ((nodes, 64), (revealed, 144), (revealed, width)):
        while size:
            batch = min(128, size)
            blocks = (batch + 15) // 16
            calls += n * (blocks // 4 + blocks % 4)
            size -= batch
    assert found["soft_aes256_encrypt"] == calls
    bound = counts.maximum()
    assert all(found[name] <= bound[name] for name in ("aes256_keys", "aes256_blocks"))


def test_hidden_leaves_follow_the_interleaved_vector_order():
    tau, grind, _, _ = counts.model.ROWS["candidate"]
    first = counts.hidden_leaves(bytes(32), tau, grind)
    leaves = counts.model.work_components("candidate", "vote")["leaf_slots"]
    assert first == list(range(leaves - 1, leaves - 1 + tau))
    with pytest.raises(ValueError, match="grinding bits"):
        counts.hidden_leaves(b"\xff" * 32, tau, grind)


WANTED = {"proof_verifications": 1, "keccak_f1600": 7, "aes256_keys": 5, "aes256_blocks": 40,
          "soft_aes256_encrypt": 11, "field_word_products": 100, "scalar_word_products": 80}
MEASURED = {"proof_verifications": 1, "keccak_f1600": 7, "keccak_round_bcax": 7 * 600, "keccak_round_rax1": 7 * 120,
            "aesmc": 40 * 13, "aese": 40 * 14 + 5 * 13, "clmul64": 100, "checksum_clmul64": 9, "sha256": 3,
            "soft_aes256_encrypt": 0}
SOFT_MEASURED = {**{name: value for name, value in MEASURED.items() if name not in ("aesmc", "aese", "clmul64")},
                 "soft_aes256_encrypt": 11, "soft_aes256_key_schedule": 5, "scalar_clmul64": 80}


def test_compare_accepts_exact_work_only():
    wanted = {"aes256_keys": 5, "aes256_blocks": 40, "keccak_f1600": 7, "checksum_clmul64": 9, "sha256": 3}
    assert counts.compare("accel", MEASURED, WANTED) == {
        **wanted, "field_word_products": 100, "soft_aes256_encrypt": 0, "scalar_word_products": 0}
    assert counts.compare("portable", SOFT_MEASURED, WANTED) == {
        **wanted, "field_word_products": 0, "soft_aes256_encrypt": 11, "scalar_word_products": 80}
    with pytest.raises(ValueError, match="unknown build"):
        counts.compare("debug", SOFT_MEASURED, WANTED)
    for invalid in (True, -1, 1.0):
        with pytest.raises(ValueError, match="invalid kernel"):
            counts.compare("accel", {**MEASURED, "proof_verifications": invalid}, WANTED)


UNITS = {
    "accel": ("proof_verifications", "keccak_f1600", "keccak_round_bcax", "keccak_round_rax1", "aesmc", "aese", "clmul64",
              "soft_aes256_encrypt", "soft_aes128_encrypt", "aesimc", "soft_aes256_key_schedule", "scalar_clmul64"),
    "portable": ("soft_aes256_encrypt", "soft_aes256_key_schedule", "clmul64", "aese", "soft_aes256_decrypt",
                 "scalar_clmul64"),
}


@pytest.mark.parametrize("mode,unit,change", [
    (mode, unit, change) for mode, units in UNITS.items() for unit in units for change in (-1, 1)
    if (MEASURED if mode == "accel" else SOFT_MEASURED).get(unit, 0) + change >= 0])
def test_one_operation_more_or_less_is_refused(mode, unit, change):
    measured = dict(MEASURED if mode == "accel" else SOFT_MEASURED)
    measured[unit] = measured.get(unit, 0) + change
    with pytest.raises(ValueError):
        counts.compare(mode, measured, WANTED)


def test_counter_adds_only_the_seven_semantic_refusals_to_valid_inputs(tmp_path):
    from check_parliament_ballot_canonical_resources_test import fixture
    from parliament_ballot_worker_refusals_test import original

    source, _, _ = original()
    manifest = dict(fixture(), envelope_bytes=len(source.envelope), context_bytes=len(source.context))
    (tmp_path / "envelope.norito").write_bytes(source.envelope)
    (tmp_path / "context.norito").write_bytes(source.context)
    (tmp_path / "manifest.json").write_bytes(counts.canonical(manifest))
    name, _, cases = counts.fixture(tmp_path)
    assert name == "s3-valid" and len(cases) == 25
    assert cases[:18] == counts.probe.cases(source.envelope, source.context, "valid", "other")
    assert tuple(cases[18:]) == counts.refusals.semantic_cases(source)
    assert [c.name for c in cases[18:]] == [
        "other_network", "other_profile", "bad_body_digest", "bad_list_digest", "bad_policy_hash",
        "short_proof", "long_proof"]
    manifest.update(variant="late-invalid", typed_verifier_result="BallotProofErrorV1::Rejected",
                    observed_backend_stage="ProofError::ChallengeMismatch")
    (tmp_path / "manifest.json").write_bytes(counts.canonical(manifest))
    name, _, cases = counts.fixture(tmp_path)
    assert name == "s3-late-invalid" and len(cases) == 1 and cases[0].stage == "proof"


def test_schedule_of_a_case_depends_on_the_stage(monkeypatch):
    permutations = {"complete": 30, "proof": 20, "envelope_decode": 0, "stamp": 10}
    monkeypatch.setattr(counts.worker_shapes.Context, "read",
                        lambda raw: SimpleNamespace(commitments=(b"\xff" * 128,) * 3))
    monkeypatch.setattr(counts, "expected", lambda envelope: {"aes256_keys": 1, "aes256_blocks": 2, "soft_aes256_encrypt": 3})
    products = counts.field_products
    whole = products.word_products(products.verification("candidate", "vote", 3))
    scalar = products.scalar_word_products(products.verification("candidate", "vote", 3))
    assert 0 < scalar < whole

    def case(stage):
        return counts.probe.Case("x", b"e", b"c", (), 0, "accepted", stage)

    assert counts.required(case("complete"), permutations) == {
        "aes256_keys": 1, "aes256_blocks": 2, "soft_aes256_encrypt": 3, "field_word_products": whole,
        "proof_verifications": 1, "keccak_f1600": 30, "scalar_word_products": scalar}
    assert counts.required(case("proof"), permutations)["keccak_f1600"] == 20
    nothing = {"aes256_keys": 0, "aes256_blocks": 0, "soft_aes256_encrypt": 0, "field_word_products": 0,
               "proof_verifications": 0, "scalar_word_products": 0}
    assert counts.required(case("envelope_decode"), permutations) == {**nothing, "keccak_f1600": 0}
    assert counts.required(case("stamp"), permutations) == {**nothing, "keccak_f1600": 10}
    # Exhaustion at the first request has no stage and does no work.
    assert counts.required(case(None), permutations) == {**nothing, "keccak_f1600": 0}
    with pytest.raises(KeyError):
        counts.required(case("unknown"), permutations)


def test_campaign_counts_all_blocks_in_groups_of_six(monkeypatch, tmp_path):
    worker, library = tmp_path / "worker", tmp_path / "library"
    worker.write_bytes(b"program")
    library.write_bytes(b"library")
    program = image()
    program.sha256 = counts.probe.digest(b"program")
    monkeypatch.setattr(counts.worker_image.Image, "load", lambda path: program)
    cases = [counts.probe.Case("one", b"e", None, (), 2, "admission_rejected", "context_size"),
             counts.probe.Case("two", b"e", b"c", (), 0, "accepted", "complete")]
    monkeypatch.setattr(counts, "fixture", lambda directory: ("s3-valid", {"seats": 3}, cases))
    asked = []

    def run(executable, counter, manifest, case, addresses, timeout):
        asked.append((case.name, len(addresses)))
        return armed_page(addresses), observed(case).supervisor_evidence

    monkeypatch.setattr(counts, "run", run)
    result = counts.campaign(worker, "accel", library, [Path("fixture")], 1)
    total = len(counts.inventory(program, "accel"))
    assert total > counts.SLOTS
    assert [size for name, size in asked if name == "one"] == [counts.SLOTS, total - counts.SLOTS]
    assert [len(row["counts"]) for row in result["cases"]] == [total, total]
    assert result["cases"][0]["context_sha256"] is None and result["worker_sha256"] == program.sha256
    assert result["schema"] == "parliament-ballot-site-counts-v2"
    sites = counts.inventory(program, "accel")
    for row, case in zip(result["cases"], cases, strict=True):
        assert counts.verify_pages(row, sites, case, result) == {site.address: site.address % 7 for site in sites}
    with pytest.raises(ValueError, match="duplicate campaign"):
        counts.campaign(worker, "accel", library, [Path("fixture")] * 2, 1)
    with pytest.raises(ValueError, match="missing fixtures"):
        counts.campaign(worker, "accel", library, [], 1)
    monkeypatch.setattr(counts, "fixture", lambda directory: ("s3-valid", {"seats": 3}, []))
    with pytest.raises(ValueError, match="missing or duplicate"):
        counts.campaign(worker, "accel", library, [Path("fixture")], 1)
    monkeypatch.setattr(counts, "fixture", lambda directory: ("s3-valid", {"seats": 3}, cases))
    program.sha256 = "another"
    with pytest.raises(ValueError, match="worker changed"):
        counts.campaign(worker, "accel", library, [Path("fixture")], 1)


def test_run_refuses_a_second_observer_and_clears_its_environment(monkeypatch, tmp_path):
    worker, library = tmp_path / "worker", tmp_path / "library"
    worker.write_bytes(b"")
    library.write_bytes(b"")
    case = counts.probe.Case("one", b"envelope", b"context", ("--units", "0"), 0, "accepted", "complete")
    manifest = {"network_id": "n", "body_instance_id": "b"}
    seen = {}

    def supervise(command, input_bytes, timeout):
        seen.update(command=command, library=counts.os.environ["DYLD_INSERT_LIBRARIES"], length=input_bytes)
        control = Path(counts.os.environ["SITE_COUNTER_FILE"])
        raw = bytearray(control.read_bytes())
        struct.pack_into("<Q", raw, 24, 9)
        struct.pack_into("<Q", raw, 16 + 16 * counts.SLOTS, 1)
        control.write_bytes(raw)
        return observed(case)

    monkeypatch.setattr(counts.probe, "supervisor", SimpleNamespace(run=supervise))
    monkeypatch.delenv("DYLD_INSERT_LIBRARIES", raising=False)
    monkeypatch.delenv("SITE_COUNTER_FILE", raising=False)
    raw, child = counts.run(worker, library, manifest, case, [64], 1)
    assert counts.read_page(raw, [64]) == {64: 9} and child == observed(case).supervisor_evidence
    assert seen["command"][3:] == ["--network", "n", "--body", "b", "--units", "0"]
    assert seen["length"] == 15 and seen["library"] == str(library.resolve())
    assert "DYLD_INSERT_LIBRARIES" not in counts.os.environ and "SITE_COUNTER_FILE" not in counts.os.environ
    monkeypatch.setenv("DYLD_INSERT_LIBRARIES", "other")
    with pytest.raises(ValueError, match="another observer"):
        counts.run(worker, library, manifest, case, [64], 1)


@pytest.fixture
def capture(monkeypatch, tmp_path):
    """Only the executable and native observation are simulated here."""
    worker, library = tmp_path / "worker", tmp_path / "library"
    worker.write_bytes(b"program")
    library.write_bytes(b"observer")
    program = image()
    program.sha256 = counts.probe.digest(worker.read_bytes())
    monkeypatch.setattr(counts.worker_image.Image, "load", lambda path: program)
    cases = [child_case(name) for name in ("original", "empty_arena", "empty_context", "no_work_budget")]
    monkeypatch.setattr(counts, "fixture", lambda directory: ("s3-valid", {"seats": 3}, cases))

    def run(executable, counter, manifest, case, addresses, timeout):
        return armed_page(addresses), observed(case).supervisor_evidence

    monkeypatch.setattr(counts, "run", run)
    output = tmp_path / "sites.json"
    args = ["--worker", str(worker), "--mode", "accel", "--counter", str(library),
            "--fixture", str(tmp_path), "--output", str(output)]
    assert counts.main(args) == 0
    data = counts.probe.strict_json(output.read_text())
    return SimpleNamespace(args=args, output=output, sites=counts.inventory(program, "accel"),
                           cases=cases, data=data, rows=data["cases"])


def test_raw_sites_survive_disk_round_trip_and_fatal_exit(capture):
    for row, case in zip(capture.rows, capture.cases, strict=True):
        hits = counts.verify_pages(row, capture.sites, case, capture.data)
        assert hits == {site.address: site.address % 7 for site in capture.sites}
        for batch in row["pages"]:
            assert batch["child"]["raw_exit"] == case.code
            assert batch["child"]["fatal_report_synthesized"] == (case.code == 73)
    with pytest.raises(SystemExit):
        counts.main(capture.args)


@pytest.mark.parametrize("offset", [0, 8, 16, 24, 16 + 16 * counts.SLOTS, -1])
def test_corrupt_raw_header_count_or_reserved_byte_is_refused(capture, offset):
    row = capture.rows[0]
    batch = row["pages"][0]
    page = bytearray.fromhex(batch["page_hex"])
    page[offset] ^= 1
    batch["page_hex"] = page.hex()
    # Even with a recomputed checksum, the page must agree with the independently
    # reconstructed request, reserved bytes, and the published counts.
    batch["sha256"] = counts.batch_digest(capture.data, row, capture.cases[0], capture.sites[:counts.SLOTS], 0, batch)
    with pytest.raises(ValueError):
        counts.verify_pages(row, capture.sites, capture.cases[0], capture.data)


@pytest.mark.parametrize("key,value", [
    ("schema", counts.SCHEMA + "-failed"), ("mode", "portable"),
    ("worker_sha256", "11" * 32), ("counter_sha256", "22" * 32),
])
def test_replayed_build_header_is_refused(capture, key, value):
    with pytest.raises(ValueError, match="identity|checksum"):
        counts.verify_pages(capture.rows[0], capture.sites, capture.cases[0], {**capture.data, key: value})


@pytest.mark.parametrize("change", [
    "count", "bool", "extra_site", "page_order", "stale_case", "missing_page", "extra_page", "empty",
    "unrequested_slot", "page_length", "page_case", "digest", "raw_exit", "fatal_page", "stage",
    "raw_stage", "supervisor", "case", "envelope", "options", "sites", "context",
])
def test_cannot_substitute_counts_cases_or_child_evidence(capture, change):
    row, case, sites = capture.rows[0], capture.cases[0], capture.sites
    batch = row["pages"][0]
    if change == "count":
        row["counts"][next(iter(row["counts"]))] += 1
    elif change == "bool":
        address = next(key for key, count in row["counts"].items() if count in (0, 1))
        row["counts"][address] = bool(row["counts"][address])
    elif change == "extra_site":
        row["counts"]["0x4"] = 0
    elif change == "page_order":
        row["pages"].reverse()
    elif change == "stale_case":
        row["pages"] = capture.rows[1]["pages"]
    elif change == "missing_page":
        row["pages"].pop()
    elif change == "extra_page":
        row["pages"].append(batch)
    elif change == "empty":
        del row["pages"]
    elif change == "unrequested_slot":
        tail = row["pages"][-1]
        page = bytearray.fromhex(tail["page_hex"])
        page[16 * counts.SLOTS] = 4
        tail["page_hex"] = page.hex()
    elif change == "page_length":
        batch["page_hex"] = batch["page_hex"][:-2]
    elif change == "page_case":
        batch["page_hex"] = batch["page_hex"].upper()
    elif change == "digest":
        batch["sha256"] = capture.rows[1]["pages"][0]["sha256"]
    elif change == "raw_exit":
        batch["child"]["raw_exit"] = False
    elif change == "fatal_page":
        batch["child"]["fatal_control_hex"] = capture.rows[1]["pages"][0]["child"]["fatal_control_hex"]
    elif change == "stage":
        row["stage"] = "proof"
    elif change == "raw_stage":
        batch["child"] = observed(case, {"verifier_stage": "proof"}).supervisor_evidence
        batch["sha256"] = counts.batch_digest(capture.data, row, case, sites[:counts.SLOTS], 0, batch)
    elif change == "supervisor":
        batch["child"]["refund_permitted"] = 0
    elif change == "case":
        row["case"] = "different"
    elif change == "envelope":
        case = replace(case, envelope=b"abcx")
    elif change == "context":
        case = replace(case, context=b"1234")
    elif change == "options":
        case = replace(case, options=("--units", "1"))
    elif change == "sites":
        sites = [replace(sites[0], function="different"), *sites[1:]]
    with pytest.raises(ValueError):
        counts.verify_pages(row, sites, case, capture.data)


def test_failed_stage_retains_the_offending_evidence(monkeypatch, capture):
    def wrong_stage(executable, counter, manifest, case, addresses, timeout):
        return armed_page(addresses), observed(case, {"verifier_stage": "proof"}).supervisor_evidence

    monkeypatch.setattr(counts, "run", wrong_stage)
    failed = capture.output.with_name("failed.json")
    with pytest.raises(ValueError, match="stage"):
        counts.main([*capture.args[:-1], str(failed)])
    report = counts.probe.strict_json(failed.read_text())
    assert report["schema"] == counts.SCHEMA + "-failed"
    batch = report["cases"][0]["pages"][0]
    assert counts.probe.strict_json(batch["child"]["raw_stdout"])["verifier_stage"] == "proof"
    assert batch["page_hex"] == capture.rows[0]["pages"][0]["page_hex"]


@pytest.mark.parametrize("duplicate", [False, True])
def test_ledger_refuses_missing_and_duplicated_cases(monkeypatch, capture, duplicate):
    import parliament_ballot_worker_obligations as ledger

    monkeypatch.setattr(ledger, "checked_counter", lambda root, repo: capture.data["counter_sha256"])
    expected = [{"fixture": "s3-valid", "seats": 3, "case": case} for case in capture.cases]
    mode = SimpleNamespace(name="accel", json=lambda _: capture.data,
                           image=SimpleNamespace(sha256=capture.data["worker_sha256"]),
                           sites=capture.sites, campaign=expected)
    if duplicate:
        capture.rows.append(capture.rows[0])
    else:
        capture.rows.pop()
    with pytest.raises(ValueError, match="cases are missing"):
        ledger.kernel_counts(SimpleNamespace(modes=[mode], root=Path("test"), repo=ledger.ROOT))


@pytest.mark.parametrize("mode", ["accel", "portable"])
def test_ledger_requires_semantic_controls_even_when_primary_cases_match(mode, monkeypatch, capture):
    from parliament_ballot_worker_refusals_test import original
    import parliament_ballot_worker_obligations as ledger

    source, _, _ = original()
    monkeypatch.setattr(ledger, "checked_counter", lambda root, repo: capture.data["counter_sha256"])
    primary = [{"fixture": "s3-valid", "seats": 3, "case": source}]
    data = {**capture.data, "mode": mode, "cases": [capture.rows[0]]}
    build = SimpleNamespace(name=mode, json=lambda _: data, image=SimpleNamespace(sha256=data["worker_sha256"]),
                            sites=capture.sites, campaign=primary)
    with pytest.raises(ValueError, match="semantic controls missing"):
        ledger.kernel_counts(SimpleNamespace(modes=[build], root=Path("test"), repo=ledger.ROOT))


@pytest.mark.parametrize("mode", ["accel", "portable"])
def test_ledger_reconstructs_early_refusal_without_any_backend_work(mode, tmp_path, monkeypatch):
    import parliament_ballot_worker_obligations as ledger

    program = image(ACCEL if mode == "accel" else SOFT)
    case = child_case("no_work_budget")
    worker, library = tmp_path / "worker", tmp_path / "library"
    worker.write_bytes(b"program")
    library.write_bytes(b"observer")
    program.sha256 = counts.probe.digest(worker.read_bytes())
    monkeypatch.setattr(counts.worker_image.Image, "load", lambda path: program)
    monkeypatch.setattr(counts, "fixture", lambda directory: ("s3-valid", {"seats": 3}, [case]))

    def run(executable, counter, manifest, value, addresses, timeout):
        raw = bytearray(counts.page(addresses))
        struct.pack_into("<Q", raw, 16 + 16 * counts.SLOTS, 1)
        return bytes(raw), observed(value).supervisor_evidence

    monkeypatch.setattr(counts, "run", run)
    monkeypatch.setattr(ledger, "checked_counter", lambda root, repo: counts.probe.digest(library.read_bytes()))
    data = counts.campaign(worker, mode, library, [Path("fixture")], 1)
    build = SimpleNamespace(name=mode, json=lambda _: data, image=program, sites=counts.inventory(program, mode),
                            campaign=[{"fixture": "s3-valid", "seats": 3, "case": case}])
    evidence = SimpleNamespace(modes=[build], root=tmp_path, repo=ledger.ROOT, permutations={3: {"work_budget": 0}})
    with pytest.raises(ledger.Unproven, match="Compiled registration") as error:
        ledger.kernel_counts(evidence)
    result = error.value.facts[mode]["s3-valid/no_work_budget"]
    assert result["field_word_products"] == result["scalar_word_products"] == 0
    assert result["aes256_blocks"] == result["soft_aes256_encrypt"] == result["keccak_f1600"] == 0
    data["sites"][0]["depth"] = False  # False compares equal to 0 unless types are checked.
    with pytest.raises(ValueError, match="inventory|sites differ"):
        ledger.kernel_counts(evidence)
