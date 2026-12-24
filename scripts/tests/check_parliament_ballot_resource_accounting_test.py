"""Independent boundary, fixture and loop checks for B6 resource accounting."""

import hashlib
import importlib.util
import json
from pathlib import Path
import re
import shutil
import struct
import sys

import pytest

from parliament_ballot_measurement import measured_tool_digest

SCRIPT = Path(__file__).resolve().parents[1] / "check_parliament_ballot_resource_accounting.py"
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location("ballot_resource_accounting", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
EVIDENCE = MODULE.ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222"
LOCK = """version = 4

[[package]]
name = "iroha_parliament_ballot_proof"
version = "2.0.0"
dependencies = [
 "iroha_zkp_vole",
 "leaf",
]

[[package]]
name = "iroha_zkp_vole"
version = "2.0.0"
dependencies = [
 "middle",
]

[[package]]
name = "leaf"
version = "1.0.0"
source = "registry+https://example.test/index"
checksum = "aa"

[[package]]
name = "middle"
version = "1.0.0"
source = "registry+https://example.test/index"
checksum = "bb"
dependencies = [
 "leaf",
]

[[package]]
name = "unrelated"
version = "1.0.0"
"""


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def measured_source_identity():
    """Rebuild the exact-byte identity of the timed sources and relate it to this tree.

    The compiled receipts recorded one digest over 92 whole files. Only the
    workspace manifest and the lockfile have changed since. The lockfile is
    compared by the packages it resolves, through the retained measured copy.
    """
    manifest = (EVIDENCE / "runtime.sha256").read_bytes()
    assert sha256(manifest) == json.loads((EVIDENCE / "cold.json").read_bytes())["runtime_source_list_sha256"]
    frozen = dict(reversed(line.split("  ", 1)) for line in manifest.decode().splitlines())
    current = MODULE.reviewed_source_inventory(MODULE.ROOT)
    measured = {path: frozen[path] for path in current["files"]}
    assert len(measured) == 92
    assert {path for path in measured if measured[path] != current["files"][path]} == {"Cargo.toml", "Cargo.lock"}
    lock = json.loads((EVIDENCE / "codec-scope.json").read_bytes())["lockfile"]
    retained = (EVIDENCE / lock["retained_copy"]).read_bytes()
    assert sha256(retained) == lock["measured_sha256"] == measured["Cargo.lock"]
    assert MODULE.locked_dependency_closure(retained.decode()) == lock["measured_packages"]
    assert current["locked_packages"] == lock["locked_packages"]
    return sha256(json.dumps(measured, sort_keys=True, separators=(",", ":")).encode())


def test_frame_lengths_match_independent_serialized_bytes():
    tag = b"test"
    fields = (b"", bytes(16), bytes(256))
    encoded = struct.pack("<H", len(tag)) + tag + struct.pack("<H", len(fields))
    encoded += b"".join(struct.pack("<I", len(part)) + part for part in fields)
    assert MODULE.frame_size(tag, tuple(map(len, fields))) == len(encoded)
    for invalid in ((-1,), (1 << 32,)):
        with pytest.raises(ValueError):
            MODULE.frame_size(tag, invalid)
    with pytest.raises(ValueError):
        MODULE.frame_size(b"\xff", ())


def test_all_four_proof_lengths_and_actual_independent_fixtures():
    expected = [160148, 233012, 109498, 158074]
    actual = [sum(MODULE.proof_layout(row, role).values()) for row in MODULE.ROWS for role in MODULE.ROLES]
    assert actual == expected
    result = MODULE.report()
    assert [case["proof_bytes"] for case in result["cases"]] == expected
    assert result["combined_input_cap"] == 425984
    assert result["cases"][1]["envelope_budget_after_fixed_crypto_fields"] == 28665
    assert "Standalone" in result["cases_scope"]
    assert result["production_inventory"]["wire_and_admission"]["envelope_headroom_bytes"] == 28689


def test_exact_maximum_frame_inventory_is_not_a_production_envelope():
    data = MODULE.encoding_inventory(1000)
    assert data["registration_mu_frame_max"] == 5946
    assert data["registration_test_statement_max"] == 6016
    assert data["vote_mu_frame"] == 128506
    assert data["vote_test_statement"] == 128576
    assert data["list_digest_frame"] == 128114
    assert data["list_frame_sha3_permutations"] == 1780
    assert data["vote_authorization_digest_sha3_permutations"] == 1786
    for invalid in (0, 2, 1001):
        with pytest.raises(ValueError):
            MODULE.encoding_inventory(invalid)


def test_fold_xor_formula_counts_actual_binary_merge_schedule():
    for depth in range(2, 9):
        count = 0
        for leaf in range(1 << depth):
            level = 0
            while (leaf >> level) & 1:
                count += 2
                level += 1
        assert count == 2 * ((1 << depth) - 1)
    vote = MODULE.work_components("candidate", "vote")
    assert vote["conversion_fold_byte_xors"] == 85292332
    assert vote["conversion_scratch_payload_max"] == 60282
    assert vote["aes_blocks_conservative"] == 2750672
    assert vote["backend_shake_calls_including_mu"] == 744
    small = MODULE.work_components("comparator", "vote")
    assert small["leaf_slots"] == 61440
    assert small["small_vole_max_depth"] == 12


def test_completeness_request_fails_closed(capsys):
    assert MODULE.main(["--require-complete"]) == 1
    data = json.loads(capsys.readouterr().out)
    assert not data["complete_certificate"]
    assert not data["profile_qualified"]
    assert data["production_terms_remaining"] == list(MODULE.OPEN_TERMS)
    production = data["production_inventory"]
    assert production["wire_and_admission"]["pair_max_bytes"] == 364450
    assert production["registration_and_seal"]["context_max_bytes"] == 130995
    assert len(production["verifier_schedule"]["cases"]) == 4
    assert len(production["workspace"]["cases"]) == 8
    assert not production["workspace"]["complete_workspace_certificate"]
    assert MODULE.main([]) == 0


def test_sponge_boundaries_follow_absorb_pad_and_delayed_squeeze():
    # Independently walk the byte interfaces: absorption permutes on filling a
    # block, finalization always permutes, squeezing waits for another byte.
    for rate in (72, 136):
        for size in (0, rate - 1, rate, rate + 1, 2 * rate):
            for output in (0, 1, rate, rate + 1, 2 * rate):
                position = calls = 0
                for _ in range(size):
                    position += 1
                    if position == rate:
                        calls += 1
                        position = 0
                calls += 1
                position = 0
                for _ in range(output):
                    if position == rate:
                        calls += 1
                        position = 0
                    position += 1
                assert MODULE.sponge_permutations(size, output, rate) == calls
    with pytest.raises(ValueError):
        MODULE.sponge_permutations(0, 0, 0)


def test_matrix_weight_counts_actual_selected_byte_xors_and_rejects_padding():
    # Three rows and 70 columns cross a word boundary; compare every output
    # byte against a direct bit-list matrix multiplication.
    matrix = [[(r + c) % 3 == 0 for c in range(70)] for r in range(3)]
    words = [sum(int(bit) << i for i, bit in enumerate(row[start:start + 64]))
             for row in matrix for start in (0, 64)]
    width = 5
    columns = [bytes((c + i) % 256 for i in range(width)) for c in range(70)]
    xor_count = 0
    for row in matrix:
        out = bytearray(width)
        for select, column in zip(row, columns):
            if select:
                for index, value in enumerate(column):
                    out[index] ^= value
                    xor_count += 1
    assert MODULE.matrix_weight(words, 3, 70) * width == xor_count
    assert xor_count <= 3 * 70 * width
    bad = words.copy()
    bad[-1] |= 1 << 6
    with pytest.raises(ValueError, match="padding"):
        MODULE.matrix_weight(bad, 3, 70)
    with pytest.raises(ValueError, match="shape"):
        MODULE.matrix_weight(words[:-1], 3, 70)
    assert MODULE.parse_rust_array("pub static T: [u64; 2] = [0x01, 0x2_0,];", "T") == [1, 32]
    for malformed in ("", "pub static T: [u64; 2] = [0x01];", "pub static T: [u64; 1] = [evil()];"):
        with pytest.raises(ValueError):
            MODULE.parse_rust_array(malformed, "T")


def test_pinned_frame_capacity_schedules_and_conservative_reallocation_bound():
    reg = (4096,) + (256,) * 6 + (64, 128, 64)
    assert MODULE.frame_allocation(b"PARL/MU/REG/v1", reg)["capacity_bytes"] == 8236
    for seats, capacity in ((3, 1392), (500, 128466), (1000, 256466)):
        fields = (64, 64, 64, 2, 128 * seats, 128, 64, 1, 64)
        allocation = MODULE.frame_allocation(b"PARL/MU/VOTE/v1", fields)
        assert allocation["capacity_bytes"] == capacity
        assert allocation["with_realloc_overlap_bytes"] <= MODULE.growing_vec_bound(
            allocation["length_bytes"], reallocating=True)
    # Exhaust every ordered composition of up to eight elements; this also
    # covers exact-fill, one-element growth and large single appends.
    for length in range(1, 9):
        for cuts in range(1 << (length - 1)):
            parts, current = [], 1
            for index in range(length - 1):
                if cuts & (1 << index):
                    parts.append(current)
                    current = 1
                else:
                    current += 1
            parts.append(current)
            for element in (1, 8, 128):
                allocation = MODULE.vec_append_schedule(tuple(parts), element)
                assert allocation["capacity_bytes"] <= MODULE.growing_vec_bound(length, element)
                assert allocation["with_realloc_overlap_bytes"] <= MODULE.growing_vec_bound(length, element, True)
    assert MODULE.growing_vec_bound(0) == 0
    with pytest.raises(ValueError):
        MODULE.vec_append_schedule((-1,))


def test_full_field_counts_keep_leaf_product_scalar_and_alignment_separate():
    tables = MODULE.table_inventory(MODULE.ROOT, "candidate")
    schedule = MODULE.backend_schedule("candidate", "registration", 3, tables)
    arithmetic = schedule["arithmetic"]
    relation = MODULE.relation_operations("registration")
    ell, constraints, revealed = 35840, 72576, 6400 - 33
    relation_full = 75136 + 192044 + 36736
    assert relation_full == 303916
    assert relation["constraints"] + ell == constraints
    # Explicit distinct contributions: affine leaves, VOLE hash, D_tilde,
    # powers, Booleanity, relation, constraint lifting, ZK hash, final masks.
    expected = (revealed + 4 * (ell + 6) + 4 + 4 + 7 + ell
                + 75136 + 192044 + constraints + constraints + 2 + 6 + 6)
    assert arithmetic["gf256_full_multiply_upper_bound"] == expected
    assert arithmetic["gf256_mul_u64"] == ell + 6 + constraints
    assert arithmetic["gf256_mul_bit"] == ell + 35968 + 79276
    assert arithmetic["gf256_times_gf768"] == revealed
    assert arithmetic["clmul64_calls_upper_bound"] == 16 * expected + 4 * (ell + 6 + constraints) + 48 * revealed
    assert schedule["sponges"]["H5"]["keccak_f1600"] == 2 * 704
    assert schedule["prg"]["aes256_box_allocations_upper_bound"] == 6399 + 2 * revealed


def test_all_eight_shapes_lifetimes_and_fail_closed_source_binding(tmp_path):
    model = MODULE.standalone_inventory(MODULE.ROOT)
    assert len(model["cases"]) == 8
    assert not model["complete_production_certificate"]
    for case in model["cases"]:
        phases = case["allocation"]["phases"]
        assert max(p["provider_boxes"] for p in phases.values()) == 1
        assert "columns" not in phases["transpose_rows"]["buffers"]
        assert "seeds" not in phases["lift_columns"]["buffers"]
        assert "heads" not in phases["mask_tags"]["buffers"]
        for phase in phases.values():
            assert phase["requested_bytes_excluding_provider"] == sum(phase["buffers"].values())
        assert case["cold_keccak_f1600_total"] > case["ordinary_keccak_f1600_total"]
        loops = case["backend"]["bounded_loops"]
        assert loops["matrix_column_byte_xors_fixed_tables"] <= loops["matrix_column_byte_xors_all_bits_bound"]
    # A partial/different checkout must not silently reuse frozen formulas.
    with pytest.raises(ValueError, match="source changed"):
        MODULE.reviewed_source_inventory(tmp_path)


@pytest.mark.parametrize("name", [
    "Cargo.toml",
    "crates/iroha_zkp_vole/src/field.rs",
    "crates/iroha_zkp_vole/src/field/accel.rs",
    "crates/iroha_parliament_ballot_proof/src/lib.rs",
])
def test_resource_model_refuses_drift_in_each_reviewed_input(tmp_path, name):
    reviewed = MODULE.reviewed_source_inventory(MODULE.ROOT)
    assert name in reviewed["files"]
    for relative in reviewed["files"]:
        destination = tmp_path / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(MODULE.ROOT / relative, destination)
    assert MODULE.reviewed_source_inventory(tmp_path) == reviewed

    # Even an innocuous byte change requires a new source review.
    changed = tmp_path / name
    changed.write_bytes(changed.read_bytes() + b"\n")
    with pytest.raises(ValueError, match="source changed"):
        MODULE.reviewed_source_inventory(tmp_path)


def test_lock_closure_ignores_packages_the_covered_crates_cannot_reach():
    reviewed = MODULE.locked_dependency_closure(LOCK)
    assert reviewed["packages"] == 4
    # A second version elsewhere makes Cargo spell out the version on every edge.
    # The selected packages stay the same.
    respelled = LOCK.replace(' "leaf",\n', ' "leaf 1.0.0",\n') + """dependencies = [
 "leaf 2.0.0",
]

[[package]]
name = "leaf"
version = "2.0.0"
source = "registry+https://example.test/index"
checksum = "cc"
"""
    assert MODULE.locked_dependency_closure(respelled) == reviewed


@pytest.mark.parametrize("before, after", [
    ('checksum = "aa"', 'checksum = "ab"'),
    ('checksum = "bb"\n', ""),
    ('name = "leaf"\nversion = "1.0.0"', 'name = "leaf"\nversion = "1.0.1"'),
    ('name = "leaf"\nversion = "1.0.0"\nsource = "registry+https://example.test/index"',
     'name = "leaf"\nversion = "1.0.0"\nsource = "git+https://example.test/leaf"'),
    ('name = "middle"\nversion = "1.0.0"\nsource = "registry+https://example.test/index"\n',
     'name = "middle"\nversion = "1.0.0"\n'),
    (' "iroha_zkp_vole",\n "leaf",\n', ' "iroha_zkp_vole",\n'),
    (' "middle",\n]', ' "middle",\n "unrelated",\n]'),
])
def test_lock_closure_binds_versions_sources_checksums_and_edges(before, after):
    assert LOCK.count(before) == 1
    assert MODULE.locked_dependency_closure(LOCK.replace(before, after)) != MODULE.locked_dependency_closure(LOCK)


@pytest.mark.parametrize("lock", [
    LOCK.replace("version = 4", "version = 3", 1),
    LOCK.replace("version = 4\n", "", 1),
    LOCK.replace('name = "iroha_zkp_vole"', 'name = "renamed"'),
    LOCK.replace(' "middle",\n]', ' "absent",\n]'),
    LOCK.replace(' "middle",\n]', ' "middle 9.9.9",\n]'),
    LOCK.replace(' "middle",\n]', ' "middle 1.0.0 (registry+https://other.test/index)",\n]'),
    LOCK + '\n[[package]]\nname = "leaf"\nversion = "2.0.0"\n',
    LOCK + '\n[[package]]\nname = "iroha_zkp_vole"\nversion = "3.0.0"\n',
    LOCK.replace(' "middle",\n]', " 7,\n]"),
    "not a lockfile", "",
])
def test_lock_closure_refuses_unknown_or_ambiguous_lockfiles(lock):
    with pytest.raises(ValueError):
        MODULE.locked_dependency_closure(lock)


def test_only_a_covered_lock_change_invalidates_the_model(tmp_path):
    """Replay the merge that invalidated the whole-file pin, then change covered packages."""
    for entry in MODULE.ROOT.iterdir():
        if entry.name not in ("Cargo.lock", ".git"):
            (tmp_path / entry.name).symlink_to(entry)
    lock = (MODULE.ROOT / "Cargo.lock").read_text()
    reviewed = MODULE.reviewed_source_inventory(MODULE.ROOT)
    changed = tmp_path / "Cargo.lock"
    changed.write_text(lock + '\n[[package]]\nname = "unrelated-to-the-ballot"\nversion = "1.0.0"\n')
    unrelated = MODULE.reviewed_source_inventory(tmp_path)
    assert unrelated["aggregate_sha256"] == reviewed["aggregate_sha256"]
    assert unrelated["files"]["Cargo.lock"] != reviewed["files"]["Cargo.lock"]
    assert MODULE.report(tmp_path) == MODULE.report()
    # Move a direct dependency, the vendored provider, and a transitive
    # dependency of a dev-dependency to another source. Some names have
    # several locked versions, so move every entry.
    for name in ("keccak", "aes", "zstd-sys"):
        moved, count = re.subn(rf'(name = "{name}"\nversion = "[^"]+"\n)(source = "[^"]+"\n)?',
                               r'\1source = "git+https://example.test/moved"\n', lock)
        assert count
        changed.write_text(moved)
        with pytest.raises(ValueError, match="source changed"):
            MODULE.reviewed_source_inventory(tmp_path)


def test_provider_layout_receipt_checks_source_identity_and_target_uniqueness(tmp_path, monkeypatch):
    evidence = tmp_path / MODULE.PROVIDER_LAYOUT_RECEIPT.parent
    evidence.mkdir(parents=True)
    source = tmp_path / "provider.rs"
    source.write_text("reviewed provider")
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    ir = evidence / "probe.ll.txt"
    ir.write_text("@B6_SOFT_SIZE = constant [960 x i8] zeroinitializer\n@B6_AUTO_SIZE = constant [960 x i8] zeroinitializer\n@B6_SOFT_ALIGN = constant [8 x i8] zeroinitializer\n@B6_AUTO_ALIGN = constant [8 x i8] zeroinitializer\n")
    target = {"target": "aarch64-apple-darwin", "mode": "portable",
              "bytes": {"SOFT_SIZE": 960, "AUTO_SIZE": 960, "SOFT_ALIGN": 8, "AUTO_ALIGN": 8}, "llvm_ir_file": ir.name,
              "llvm_ir_sha256": hashlib.sha256(ir.read_bytes()).hexdigest()}
    receipt = {"source_sha256": {source.name: digest}, "targets": [target, target],
               "maximum_simultaneous_verifier_provider_boxes": 1}
    path = evidence / "provider-layout.json"
    path.write_text(json.dumps(receipt))
    monkeypatch.setattr(MODULE, "REVIEWED_PROVIDER_LAYOUT_SHA256", hashlib.sha256(path.read_bytes()).hexdigest())
    with pytest.raises(ValueError, match="duplicate"):
        MODULE.provider_layout_inventory(tmp_path)
    source.write_text("changed provider")
    with pytest.raises(ValueError, match="source changed"):
        MODULE.provider_layout_inventory(tmp_path)


@pytest.mark.parametrize("mutation", [
    "size", "alignment", "duplicate_global", "missing_global", "declared_size",
    "declared_alignment", "missing_target", "unexpected_target", "receipt",
])
def test_provider_measurement_mutations_refuse_even_with_rebound_ir_hashes(tmp_path, monkeypatch, mutation):
    evidence = tmp_path / MODULE.PROVIDER_LAYOUT_RECEIPT.parent
    evidence.mkdir(parents=True)
    rows = []
    for target in ("aarch64-apple-darwin", "aarch64-apple-ios", "aarch64-linux-android", "x86_64-unknown-linux-musl"):
        for mode in ("portable", "accel"):
            sizes = {"SOFT_SIZE": 960, "AUTO_SIZE": 960, "SOFT_ALIGN": 8,
                     "AUTO_ALIGN": 8 if mode == "portable" else 16}
            ir = evidence / f"{target}-{mode}.ll.txt"
            ir.write_text("".join(f"@B6_{name} = constant [{size} x i8] zeroinitializer\n"
                                  for name, size in sizes.items()))
            rows.append({"target": target, "mode": mode, "bytes": sizes,
                         "llvm_ir_file": ir.name, "llvm_ir_sha256": hashlib.sha256(ir.read_bytes()).hexdigest()})
    receipt = {"source_sha256": {}, "targets": rows, "maximum_simultaneous_verifier_provider_boxes": 1}
    path = evidence / "provider-layout.json"
    path.write_text(json.dumps(receipt))
    monkeypatch.setattr(MODULE, "REVIEWED_PROVIDER_LAYOUT_SHA256", hashlib.sha256(path.read_bytes()).hexdigest())
    assert MODULE.provider_layout_inventory(tmp_path)["bytes_per_box"] == 960

    ir = evidence / rows[0]["llvm_ir_file"]
    content = ir.read_text()
    if mutation == "size":
        content = content.replace("[960 x i8]", "[976 x i8]", 1)
    elif mutation == "alignment":
        content = content.replace("[8 x i8]", "[16 x i8]", 1)
    elif mutation == "duplicate_global":
        content += "@B6_AUTO_SIZE = constant [960 x i8] zeroinitializer\n"
    elif mutation == "missing_global":
        content = "\n".join(line for line in content.splitlines() if "AUTO_ALIGN" not in line)
    elif mutation == "declared_size":
        rows[0]["bytes"]["SOFT_SIZE"] = 976
    elif mutation == "declared_alignment":
        rows[0]["bytes"]["AUTO_ALIGN"] = 16
    elif mutation == "missing_target":
        rows.pop()
    elif mutation == "unexpected_target":
        rows[0]["target"] = "unmeasured-target"
    ir.write_text(content)
    rows[0]["llvm_ir_sha256"] = hashlib.sha256(ir.read_bytes()).hexdigest()
    path.write_text(json.dumps(receipt) + "\n")
    if mutation != "receipt":
        monkeypatch.setattr(MODULE, "REVIEWED_PROVIDER_LAYOUT_SHA256", hashlib.sha256(path.read_bytes()).hexdigest())
    with pytest.raises(ValueError):
        MODULE.provider_layout_inventory(tmp_path)


def test_current_bindings_preserve_every_historical_numeric_case():
    historical = json.loads((MODULE.ROOT / "docs/validation/parliament_ballot_b6/resource_accounting.json").read_text())
    current = MODULE.report()
    assert current["cases"] == historical["cases"]
    assert current["standalone_symbolic_bounds"]["cases"] == historical["standalone_symbolic_bounds"]["cases"]
    assert not current["complete_certificate"]
    assert not current["profile_qualified"]


@pytest.mark.parametrize("mode", ["portable", "accel"])
def test_charged_peaks_and_timing_statement_ownership(mode):
    """Compare the two observed boundaries without hiding the timing runner's Box."""
    path = MODULE.ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222/charged-peaks.json"
    receipt = json.loads(path.read_bytes())
    timing = json.loads((path.parent / "cold.json").read_bytes())
    assert hashlib.sha256(path.read_bytes()).hexdigest() == timing["charged_peaks_sha256"]
    assert receipt["profile_qualified"] is receipt["complete_workspace_certificate"] is False
    assert receipt["campaign_observations"] == 2 * receipt["campaign_pairs"] == 120
    for relative, expected in receipt["worker_source_sha256"].items():
        assert hashlib.sha256((MODULE.ROOT / relative).read_bytes()).hexdigest() == expected
    assert receipt["source_sha256"] == measured_source_identity()
    model = MODULE.standalone_inventory(MODULE.ROOT)
    schedules = {(c["row"], c["role"], c["seats"]): c["allocation"] for c in model["cases"]}
    worker = receipt["workers"][mode]
    if mode == "accel":
        assert worker["timing_binary_sha256"] == timing["standalone"]["runner_sha256"]
        assert worker["timing_records_sha256"] == timing["standalone"]["raw_sha256"]
        assert worker["charged_binary_sha256"] == timing["charged_standalone"]["worker_sha256"]
    assert len(worker["cases"]) == len(schedules) == 8
    for sample in worker["cases"]:
        row, role, seats = sample["row"], sample["role"], sample["seats"]
        allocation = schedules.pop((row, role, seats))
        limit = allocation["provider_specialized_requested_bytes_upper_bound"]
        record = sample["charged_input_bytes"]
        assert 0 < record <= allocation["canonical_exact_capacity_record_bytes_optional"]
        peaks = sample["charged_worker_peaks"]
        assert set(peaks) == {"valid", "late_invalid_coefficient"}
        for peak in peaks.values():
            assert record < peak <= record + limit
            if row == "candidate" and role == "vote":
                assert peak == record + limit
        if row == "candidate":
            assert sample["timing_calls"] == 62
            layout = worker["statement_layout_bytes"][role]
            assert layout == {"registration": 424, "vote": 480}[role]
            assert sample["timing_incremental_peak"] == limit + layout
    assert not schedules


@pytest.mark.parametrize("mutation", ["context", "typed", "provider", "missing", "duplicate", "claim"])
def test_cross_boundary_mismatches_refuse(monkeypatch, mutation):
    import parliament_ballot_registration_accounting as registration
    import parliament_ballot_workspace_accounting as workspace

    if mutation in ("context", "typed"):
        data = registration.report(MODULE.ROOT)
        if mutation == "context":
            data["context_max_bytes"] -= 1
        else:
            data["registration"]["body_context_frame_bytes"] -= 1
        monkeypatch.setattr(registration, "report", lambda repo: data)
    else:
        data = workspace.report(MODULE.ROOT)
        if mutation == "provider":
            data["cases"][0]["with_frontend"]["provider_constructions_upper_bound"] -= 1
        elif mutation == "missing":
            data["cases"].pop()
        elif mutation == "duplicate":
            data["cases"].append(data["cases"][0])
        else:
            data["profile_qualified"] = True
        monkeypatch.setattr(workspace, "report", lambda repo: data)
    with pytest.raises(ValueError):
        MODULE.production_inventory(MODULE.ROOT)


@pytest.mark.parametrize("edition", ["inventory", "optimized/intermediate", "optimized", "current"])
def test_inventory_refresh_is_bound_to_its_sources_and_retains_timing_failures(edition):
    """Require the current source inventory and recompute every accelerated timing verdict."""
    import check_parliament_ballot_cold as cold

    parent = MODULE.ROOT / "docs/validation/parliament_ballot_resource_bindings_20261221"
    previous = json.loads((parent / "cold.json").read_bytes())
    assert previous["charged_peaks_sha256"] == hashlib.sha256((parent / "charged-peaks.json").read_bytes()).hexdigest()
    folder = (parent.with_name("parliament_ballot_resource_bindings_20261222")
              if edition == "current" else parent / edition)
    current = json.loads((folder / "cold.json").read_bytes())
    assert current["fixtures"] == previous["fixtures"]
    assert not current["production_qualified"] and not current["independent_review"]
    assert not current["complete_workspace_certificate"]
    manifest = (folder / "runtime.sha256").read_bytes()
    assert hashlib.sha256(manifest).hexdigest() == current["runtime_source_list_sha256"]
    assert current["runtime_source_list_sha256"] != previous["runtime_source_list_sha256"]
    assert current["charged_peaks_sha256"] == hashlib.sha256((folder / "charged-peaks.json").read_bytes()).hexdigest()
    if edition == "current":
        # Preserve the binary run and its exact failed timings. The later
        # codec refactor and logical inventory have a separate source delta.
        raw = (folder / "model-update.json").read_bytes()
        assert hashlib.sha256(raw).hexdigest() == "b3ad049f0cdb6f4e29395cc2123dc3e5f1a64b8182f61c0b9d51f143038a299e"
        update = json.loads(raw)
        assert update["frozen_timing_receipt_sha256"] == hashlib.sha256((folder / "cold.json").read_bytes()).hexdigest()
        assert not update["production_qualified"] and not update["independent_review"]
        assert not update["compiled_correspondence"] and not update["complete_workspace_certificate"]
        sources = dict(current["tool_sha256"])
        for line in manifest.decode().splitlines():
            expected, relative = line.split("  ", 1)
            assert sources.setdefault(relative, expected) == expected
        for relative, expected in update["updated_sha256"].items():
            assert sources[relative] != expected
            sources[relative] = expected
        assert sources.keys().isdisjoint(update["additional_sha256"])
        sources.update(update["additional_sha256"])
        assert len(sources) == 185
        assert update["logical_accounting_sha256"] != current["accounting_sha256"]
        revised = (folder / "codec-scope.json").read_bytes()
        assert hashlib.sha256(revised).hexdigest() == "d9ed87cf1ea6cf2972b3f22bb9785d209714cd14f7d6009f2a5ec9a3d6b1d807"
        scope = json.loads(revised)
        assert scope["previous_update_sha256"] == hashlib.sha256(raw).hexdigest()
        assert not scope["production_qualified"] and not scope["independent_review"]
        assert not scope["compiled_correspondence"] and not scope["complete_workspace_certificate"]
        for relative, expected in scope["updated_sha256"].items():
            assert sources[relative] != expected
            sources[relative] = expected
        assert sources.keys().isdisjoint(scope["additional_sha256"])
        sources.update(scope["additional_sha256"])
        assert len(sources) == 195
        # Cargo.lock is compared by the packages it resolves, not by its bytes.
        lock = scope["lockfile"]
        assert sources.pop("Cargo.lock") == lock["measured_sha256"]
        assert measured_source_identity() == json.loads((folder / "charged-peaks.json").read_bytes())["source_sha256"]
        # The derive split added one workspace crate. Nothing else that the
        # ballot crates can reach resolves differently from the timed build.
        assert lock["locked_packages"]["packages"] == lock["measured_packages"]["packages"] + 1
        resolved = (MODULE.ROOT / "Cargo.lock").read_text()
        assert MODULE.locked_dependency_closure(
            resolved.replace(' "norito_derive_syntax",\n', "")) == lock["measured_packages"]
        for relative, expected in sources.items():
            assert hashlib.sha256((MODULE.ROOT / relative).read_bytes()).hexdigest() == expected
        encoded = (json.dumps(MODULE.report(), indent=2, sort_keys=True) + "\n").encode()
        assert hashlib.sha256(encoded).hexdigest() == scope["logical_accounting_sha256"]
        assert scope["logical_accounting_sha256"] != update["logical_accounting_sha256"]
    elif edition == "optimized":
        # Freeze the prior receipt. Its workspace manifest predates the payment split.
        assert hashlib.sha256((folder / "cold.json").read_bytes()).hexdigest() == (
            "602163f51e4e60a9268cd0f617b24d144faf87409d0abba5272c6befc17fe37a"
        )
    elif edition == "optimized/intermediate":
        assert [run["misses"] for run in current["standalone_deploy_runs"]] == [
            [], [["vote3", "cold_input_valid", 1, 253650875]], [],
        ]
    else:
        # Bind the unmodified pre-optimization receipt, including the failed repetitions.
        assert current["runtime_source_list_sha256"] == "112a0da77dbcca1ebc8bd0169eb61919d2e6e0b664aea144e7c400ddc8580783"
        assert [len(r["misses"]) for r in current["standalone_deploy_runs"]] == [0, 3, 11]
    samples = current["canonical_cold"]["observations"]
    assert [name for name, _, _ in samples] == list(cold.FULL) * 31
    assert all(0 < elapsed <= process for _, elapsed, process in samples)
    for idx, key in enumerate(("cold_verification_ns", "supervised_ns"), 1):
        assert cold.distribution([row[idx] for row in samples]) == current["canonical_cold"]["aggregate"][key]
    below = max(row[1] for row in samples) < cold.LIMIT_NS
    charged = current["charged_standalone"]["samples"]
    assert len(charged) == 8
    for sample in charged:
        assert sample["observations"] == 31
        assert (sample["maximum_ms"] < 250) is (sample["ge250ms"] == 0)
        below &= sample["ge250ms"] == 0
    deploy = current["standalone_deploy_runs"]
    assert len(deploy) == 3 and len({item["timing_binary_sha256"] for item in deploy}) == 1
    for item in [current["standalone"], *deploy]:
        assert set(item["cases"]) == {"registration", "vote3", "vote500", "vote1000"}
        misses = []
        for name, shape in item["cases"].items():
            for phase in ("cold_input_valid", "cold_input_late_invalid"):
                series = shape[phase]["values_ns"]
                assert len(series) == 31 and 0 < min(series) <= max(series) == shape[phase]["maximum_ns"]
                misses.extend([name, phase, i, n] for i, n in enumerate(series) if n >= cold.LIMIT_NS)
        assert sorted(misses) == sorted(item["misses"])
        assert item["all_observed_cold_below_limit"] is (not misses)
        below &= not misses
    assert current["all_accelerated_calls_below_limit"] is below


@pytest.mark.parametrize("edition", ["optimized", "current"])
def test_optimized_deploy_repeats_the_same_proofs_including_every_previous_miss(edition):
    """Check all three full repeats, matching proof identities, counters and both verdicts."""
    base = MODULE.ROOT / "docs/validation/parliament_ballot_resource_bindings_20261221"
    folder = (base.with_name("parliament_ballot_resource_bindings_20261222")
              if edition == "current" else base / edition)
    before = json.loads((base / "inventory/cold.json").read_bytes())
    after = json.loads((folder / "cold.json").read_bytes())
    assert before["standalone_case_manifest_sha256"] == after["standalone_case_manifest_sha256"]
    assert before["fixtures"] == after["fixtures"]
    assert before["standalone"]["runner_sha256"] != after["standalone"]["runner_sha256"]
    pairs = list(zip(before["standalone_deploy_runs"], after["standalone_deploy_runs"], strict=True))
    assert len(pairs) == 3
    matched = []
    for index, (old, new) in enumerate(pairs):
        assert old["timing_binary_sha256"] != new["timing_binary_sha256"]
        assert old["source_id"] != new["source_id"]
        assert not new["qualified"]
        for name, phase, sample, ns in old["misses"]:
            assert old["cases"][name][phase]["values_ns"][sample] == ns
            elapsed = new["cases"][name][phase]["values_ns"][sample]
            matched.append([index + 1, name, phase, sample, ns, elapsed])
    assert len(matched) == 14
    assert after["previous_deploy_misses_replayed"] == matched
    intermediate = (base / "optimized/intermediate/cold.json").read_bytes()
    assert hashlib.sha256(intermediate).hexdigest() == after["intermediate_receipt_sha256"]
    trial = json.loads(intermediate)
    assert trial["standalone_case_manifest_sha256"] == after["standalone_case_manifest_sha256"]
    assert trial["fixtures"] == after["fixtures"]
    replayed = []
    for i, (old, new) in enumerate(zip(trial["standalone_deploy_runs"], after["standalone_deploy_runs"], strict=True)):
        assert old["timing_binary_sha256"] != new["timing_binary_sha256"]
        for name, phase, sample, ns in old["misses"]:
            replayed.append([i + 1, name, phase, sample, ns, new["cases"][name][phase]["values_ns"][sample]])
    assert len(replayed) == 1
    assert after["intermediate_misses_replayed"] == replayed


def test_compiled_worker_measurements_use_the_timed_builds():
    """Tie each native observation to the mode, worker, audit and source calculations."""
    import parliament_ballot_worker_provider as audit

    folder = MODULE.ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222"
    timing = json.loads((folder / "cold.json").read_bytes())
    charged = json.loads((folder / "charged-peaks.json").read_bytes())
    tls = json.loads((folder / "worker-tls.json").read_bytes())
    provider = json.loads((folder / "worker-provider.json").read_bytes())
    exceptions = json.loads((folder / "worker-exceptions.json").read_bytes())
    routing = json.loads((folder / "worker-routing.json").read_bytes())
    assert not routing["unconditional_activation"] and not routing["complete_allocation_coverage"]
    assert timing["worker_routing_sha256"] == hashlib.sha256((folder / "worker-routing.json").read_bytes()).hexdigest()
    assert timing["worker_exceptions_sha256"] == hashlib.sha256((folder / "worker-exceptions.json").read_bytes()).hexdigest()
    assert timing["pre_analysis_inventory_sha256"] != timing["accounting_sha256"]
    assert timing["pre_analysis_runtime_source_list_sha256"] != timing["runtime_source_list_sha256"]
    for mode in ("accel", "portable"):
        assert timing["builds"][mode]["build"]["overlay_sha256"] == timing["build_overlay_sha256"]
    assert not exceptions["complete_exception_semantics"] and not exceptions["complete_stack_certificate"]
    assert provider["proof_and_provider_sha256"] == measured_source_identity() == charged["source_sha256"]
    assert provider["matched_source_files_per_build"] == 92
    schedule = {case["row"] + "/" + case["role"]: case for case in audit.schedule.report()["cases"]}
    assert not provider["actual_dispatch_verified"]
    assert not tls["external_allocations_covered"] and not tls["complete_stack_certificate"]
    modes = ("accel", "portable")
    images = {f"canonical/{m}": timing["builds"][m]["build"]["worker_sha256"] for m in modes}
    images.update({f"charged/{m}": charged["workers"][m]["charged_binary_sha256"] for m in modes})
    assert len(set(images.values())) == 4
    for receipt in (tls, provider, exceptions, routing):
        assert receipt["inputs_unchanged"] and not receipt["worker_executed"]
        assert not receipt["production_qualified"] and not receipt["profile_qualified"]
        assert not receipt["independent_review"] and not receipt["complete_workspace_certificate"]
        assert not receipt["complete_native_cost_certificate"]
        assert set(receipt["workers"]) == set(images)
        for tool, expected in receipt["tool_sha256"].items():
            assert measured_tool_digest(tool) == expected
    for name, expected in images.items():
        memory, path = tls["workers"][name], provider["workers"][name]
        exceptional = exceptions["workers"][name]
        routed = routing["workers"][name]
        for graph in ("ordinary", "with_landing_pads"):
            assert routed["worker"][graph]["graph_sha256"] == exceptional[graph]["graph_sha256"]
            sites = routed["verifier"][graph]["conditional_allocation"]
            assert sites["unrestricted"] == sites["ordinary_guarded"] + sites["remaining_if_active"]
            assert sites["remaining_if_active"] == 4
            outside = 4 if name.startswith("canonical/") else 0
            assert sites["remaining_if_active_outside_failure_entries"] == outside
        assert exceptional["landing_pad_seeds"] > 0
        assert exceptional["with_landing_pads"]["functions"] > exceptional["ordinary"]["functions"]
        assert exceptional["additional_frontiers"]["native_edge"] > 0
        if name.startswith("canonical/"):
            assert exceptional["additional_native_sites"]["_free"] == 2
        for key in ("binary_sha256", "build_record_sha256", "image_binding_sha256",
                    "stack_audit_sha256", "worker_address", "worker_root"):
            assert memory[key] == path[key] == exceptional[key] == routed[key]
        assert memory["binary_sha256"] == expected
        assert memory["initialized_bytes"] + memory["zero_fill_bytes"] == memory["template_bytes"]
        canonical = name.startswith("canonical/")
        assert memory["template_bytes"] == (6488 if canonical else 96)
        assert memory["descriptor_bytes_separate"] == (336 if canonical else 168)
        # Recompose the retained slice observations under the current schedule.
        assert path["ordinary_case_ceilings"] == {
            label: audit.compose(schedule[label], name.split("/")[1], path["slice_lengths_1_to_8"])
            for label in path["ordinary_case_ceilings"]}
        vote = path["ordinary_case_ceilings"]["candidate/vote"]
        assert vote["indirect_encrypt_calls"] == 356584
        assert vote["drop_byte_stores"] == 19133 * 960
        assert vote["aese"] == (14 * 2750672 if name.endswith("/accel") else 0)


def test_cpu_diagnostic_keeps_every_wall_clock_miss_separate():
    """Keep the independent launch sequence and whole-child CPU comparison intact."""
    import statistics

    import check_parliament_ballot_cold as cold

    folder = MODULE.ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222"
    timing = json.loads((folder / "cold.json").read_bytes())
    raw = (folder / "cpu-diagnostic.json").read_bytes()
    assert hashlib.sha256(raw).hexdigest() == "a8e4545e2f524463645b7aca816223061edaa277e3d34b1787bdb7a153998f73"
    diagnostic = json.loads(raw)
    assert diagnostic["worker_sha256"] == timing["builds"]["accel"]["build"]["worker_sha256"]
    assert diagnostic["primary_summary_sha256"] == timing["canonical_cold"]["summary_sha256"]
    assert not diagnostic["qualified"] and not diagnostic["protocol_effect"]
    rows = diagnostic["observations"]
    assert [r[0] for r in rows] == list(cold.FULL) * 31
    assert all(0 < n <= wall and min(user, system) >= 0 for _, n, wall, user, system in rows)
    cpu = [user + system for _, _, _, user, system in rows]
    assert diagnostic["process_cpu_ns"] == {"median": statistics.median(cpu), "maximum": max(cpu)}
    times = cold.distribution([r[1] for r in rows])
    assert times == diagnostic["wall_verification"]
    assert times["misses"] == 5 and timing["canonical_cold"]["aggregate"]["cold_verification_ns"]["misses"] == 3
    assert max(cpu) < cold.LIMIT_NS < times["max"] - max(cpu)
    assert not diagnostic["timing_pass"] and not timing["all_accelerated_calls_below_limit"]


def test_load_comparison_retains_failed_calls_and_paired_positions():
    """Recompute the comparison against the same proofs, modes and missed indices."""
    import check_parliament_ballot_cold as cold

    folder = MODULE.ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222"
    primary = (folder / "cold.json").read_bytes()
    before = json.loads(primary)
    study = json.loads((folder / "load-study.json").read_bytes())
    assert study["raw_baseline_sha256"] == hashlib.sha256(primary).hexdigest()
    assert not study["qualifies"] and not study["production_qualified"]
    assert max(study["launch_load"][:2]) <= 65
    assert study["canonical_worker"] == before["builds"]["accel"]["build"]["worker_sha256"]
    rows = study["canonical_cases"]
    assert [r[0] for r in rows] == list(cold.FULL) * 31
    assert all(0 < elapsed <= wall for _, elapsed, wall in rows)
    aggregate = study["canonical"]
    assert cold.distribution([row[1] for row in rows]) == aggregate["cold_verification_ns"]
    assert cold.distribution([row[2] for row in rows]) == aggregate["supervised_ns"]
    misses = aggregate["cold_verification_ns"]["misses"]
    runs = study["runs"]
    assert [run["mode"] for run in runs] == ["accelerated", "deploy", "deploy", "deploy"]
    for i, run in enumerate(runs):
        expected = (before["standalone"]["runner_sha256"] if i == 0
                    else before["standalone_deploy_runs"][i - 1]["timing_binary_sha256"])
        assert run["run"] == i and run["worker"] == expected
        assert run["proof_manifest_sha256"] == before["standalone_case_manifest_sha256"]
        values = run["values_ns"]
        assert set(values) == {"registration", "vote3", "vote500", "vote1000"}
        elapsed = []
        for phases in values.values():
            assert set(phases) == {"cold_input_valid", "cold_input_late_invalid"}
            for series in phases.values():
                assert len(series) == 31 and min(series) > 0
                elapsed.extend(series)
        assert len(elapsed) == run["samples"] and max(elapsed) == run["maximum"]
        assert sum(n >= cold.LIMIT_NS for n in elapsed) == run["misses"]
        misses += run["misses"]
    matched = [[i, case, phase, j, runs[i]["values_ns"][case][phase][j]]
               for i, case, phase, j, *_ in before["previous_deploy_misses_replayed"]]
    assert study["earlier_14"] == matched and len(matched) == 14
    assert sum(r[-1] >= cold.LIMIT_NS for r in matched) == 1
    assert misses == study["misses"] == 13
    assert len(rows) + sum(r["samples"] for r in runs) == study["observations"] == 1178


def test_rebuilt_workers_preserve_all_timing_misses_and_proof_identities():
    """A pass at every previously missed position cannot hide a new miss."""
    import check_parliament_ballot_cold as cold

    folder = MODULE.ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222"
    previous = (folder / "cold.json").read_bytes()
    before = json.loads(previous)
    recheck = json.loads((folder / "recheck/timing.json").read_bytes())
    assert recheck["compared"] == hashlib.sha256(previous).hexdigest()
    assert recheck["proof_manifest_sha256"] == before["standalone_case_manifest_sha256"]
    assert recheck["fixtures"] == before["fixtures"]
    assert recheck["limit_exclusive_ns"] == cold.LIMIT_NS
    assert not any(recheck[key] for key in ("independent_review", "complete_workspace_certificate",
                                           "strict_time_pass", "production_qualified"))
    canonical = recheck["canonical_cases"]
    assert [x[0] for x in canonical] == list(cold.FULL) * 31
    assert all(0 < verify <= wall for _, verify, wall in canonical)
    assert cold.distribution([x[1] for x in canonical]) == recheck["canonical"]["cold_verification_ns"]
    assert cold.distribution([x[2] for x in canonical]) == recheck["canonical"]["supervised_ns"]
    charged = recheck["charged"]
    assert not charged["qualified"] and len(charged["times_ns"]) == 248
    assert cold.distribution(charged["times_ns"])["misses"] == sum(x["ge250ms"] for x in charged["samples"])
    runs = recheck["runs"]
    assert [r["name"] for r in runs] == ["accelerated", "deploy", "rep-2", "rep-3"]
    assert len({r["binary"] for r in runs[1:]}) == 1
    times = [x[1] for x in canonical] + charged["times_ns"]
    for run in runs:
        assert set(run["cases"]) == {"registration", "vote3", "vote500", "vote1000"}
        elapsed, failed = [], []
        for case, phases in run["cases"].items():
            assert set(phases) == {"cold_input_valid", "cold_input_late_invalid"}
            for phase, series in phases.items():
                assert len(series) == 31 and min(series) > 0
                elapsed.extend(series)
                failed.extend([case, phase, j, ns] for j, ns in enumerate(series) if ns >= cold.LIMIT_NS)
        assert len(elapsed) == run["sample_count"] == 248 and max(elapsed) == run["maximum_ns"]
        assert sorted(failed) == sorted(run["misses"])
        times.extend(elapsed)
    positions = [row + [runs[row[0]]["cases"][row[1]][row[2]][row[3]]]
                 for row in before["previous_deploy_misses_replayed"]]
    assert positions == recheck["positions"] and len(positions) == 14
    assert max(row[-1] for row in positions) == 190_610_875 < cold.LIMIT_NS
    assert runs[2]["misses"] == [["registration", "cold_input_late_invalid", 2, 297_246_500]]
    assert len(times) == recheck["observations"] == 1426
    assert cold.distribution(times)["misses"] == recheck["misses"] == 1


def test_rebuilt_images_match_their_own_timing_and_work_receipts():
    """The recheck uses different native images and the same logical schedules."""
    root = MODULE.ROOT / "docs/validation/parliament_ballot_resource_bindings_20261222"
    folder = root / "recheck"
    timing = json.loads((folder / "timing.json").read_bytes())
    model = json.loads((root / "model-update.json").read_bytes())
    assert timing["model_sha256"] == model["logical_accounting_sha256"]
    raw = (folder / "charged-peaks.json").read_bytes()
    assert hashlib.sha256(raw).hexdigest() == timing["charged_peaks_sha256"]
    charged = json.loads(raw)
    assert charged["campaign_pairs"] == 60 and charged["campaign_observations"] == 120
    assert not charged["complete_workspace_certificate"] and not charged["profile_qualified"]
    images = {}
    for mode in ("accel", "portable"):
        build = timing["builds"][mode]
        assert build["controls"] == 55 and build["build"]["head"] == timing["head"]
        assert not build["build"]["qualification"]
        images["canonical/" + mode] = build["build"]["worker_sha256"]
        images["charged/" + mode] = charged["workers"][mode]["charged_binary_sha256"]
    assert images["charged/accel"] == timing["charged"]["worker_sha256"]
    assert charged["workers"]["accel"]["timing_binary_sha256"] == timing["runs"][0]["binary"]
    assert len(set(images.values())) == 4
    assert set(timing["workers_sha256"]) == {"provider", "exceptions", "routing", "registration", "tls", "expansion"}
    for name, expected in timing["workers_sha256"].items():
        raw = (folder / f"worker-{name}.json").read_bytes()
        assert hashlib.sha256(raw).hexdigest() == expected
        record = json.loads(raw)
        for tool, sha in record["tool_sha256"].items():
            assert measured_tool_digest(tool) == sha
        for flag in ("worker_executed", "complete_workspace_certificate", "complete_native_cost_certificate",
                     "production_qualified", "independent_review"):
            assert record[flag] is False
        if name == "registration":
            assert set(record["workers"]) == {"accel", "portable"}
            for mode, case in record["workers"].items():
                assert case["binary_sha256"] == images["canonical/" + mode]
            continue
        assert set(record["workers"]) == set(images)
        for key, image in images.items():
            assert record["workers"][key]["binary_sha256"] == image
        if name in ("provider", "expansion"):
            original = json.loads((root / f"worker-{name}.json").read_bytes())
            assert record["proof_and_provider_sha256"] == charged["source_sha256"]
            for key, worker in record["workers"].items():
                assert worker["ordinary_case_ceilings"] == original["workers"][key]["ordinary_case_ceilings"]
