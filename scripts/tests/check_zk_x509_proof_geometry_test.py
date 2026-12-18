"""Non-Cargo source consistency tests for the blocked zk-X509 proof layout."""

from fractions import Fraction
from itertools import combinations
from math import prod
from pathlib import Path
from runpy import run_path

import pytest


SCREEN = run_path(
    str(Path(__file__).resolve().parents[1] / "check_zk_x509_proof_geometry.py")
)


def _sources() -> tuple[str, str, str, str, str]:
    return tuple(path.read_text() for path in (
        SCREEN["PROFILE"],
        SCREEN["STARK"],
        SCREEN["CREDENTIAL"],
        SCREEN["ACCUMULATOR"],
        SCREEN["NATIVE_TEST"],
    ))


def test_current_source_complete_relation_exact_wire_bound() -> None:
    result = SCREEN["screen"](*_sources())
    assert result["proof_cap_bytes"] == 9_437_184
    assert result["combined_current_max_bytes"] == 9_436_144
    assert result["headroom_bytes"] == 1_040
    assert result["current_trace_columns"] == 5_831
    assert result["current_trace_opening_bytes"] == 6_344_128
    assert result["complete_deep_opening_bytes"] == 426_176
    assert result["main_section_cap_bytes"] == 7_934_010
    assert result["logical_main_groups"] == 6
    assert result["physical_main_base_roots"] == 1
    assert result["p256_signature_count"] == 5
    assert result["p256_all_group_trace_columns"] == 4_000
    assert result["remaining_non_p256_trace_columns"] == 1_831
    assert result["production_qualified"] is False
    assert result["implemented_paired_fri_saving_bytes"] == 867_456
    assert result["current_main_inner_max_bytes"] == 7_931_808
    assert result["current_ca_inner_max_bytes"] == 1_498_816
    assert result["main_frame_bytes"] == 10 + 36 * 32 == 1_162
    assert result["ca_frame_bytes"] == 10
    assert result["public_terminal_product_fields"] == 0


def test_joint_weighted_fri_inequalities_through_both_terminal_domains() -> None:
    """Check the conditional X.3 arithmetic exactly, including threshold ties."""
    profile = SCREEN["PROFILE"].read_text()
    constant = SCREEN["_constant"]
    q = constant(profile, "ZK_X509_FRI_QUERY_COUNT_V1")
    m = constant(profile, "ZK_X509_FRI_BATCHING_PARAMETER_M_V1")
    assert (q, m) == (136, 3)
    field = (2**64 - 2**32 + 1) ** 4
    root_rate = Fraction(3, 8)
    rate = root_rate**2
    a = root_rate * (1 + Fraction(1, 2 * m))
    assert (a - rate) / (a**2 - rate) == Fraction(76, 13) < 8
    for side, log, bits in (
        ("", constant(profile, "ZK_X509_SHARED_STARK_MAIN_LDE_LOG2_V1"), 188),
        ("CA_", constant(profile, "ZK_X509_CA_FRI_LDE_LOG2_V1"), 200),
    ):
        prefix = f"ZK_X509_{side}FRI_"
        folds = constant(profile, prefix + "ROUNDS_V1")
        terminal = constant(profile, prefix + "TERMINAL_DEGREE_BOUND_V1") + 1
        length = 1 << log
        assert length >> folds == 1024
        assert Fraction(terminal, 1024) == rate
        for depth in range(folds + 1):
            n = length >> depth
            denominator = 1 << depth
            assert n * denominator == length
            # Also check the looser strict-threshold version at m+1. All
            # weighted agreements lie on multiples of 1/length.
            for parameter in (m, m + 1):
                if parameter > m:
                    assert root_rate * (1 + Fraction(1, 2 * parameter)) < a - Fraction(1, length)
                first = (parameter + Fraction(1, 2)) ** 7 * n**2 / (3 * root_rate**3)
                second = (2 * parameter + 1) * (denominator * n + 1) / root_rate
                assert (first + second) / field < Fraction(1, 2**bits)
        assert (a * length).denominator == 1
        surviving = int(a * length) - 1
        hit = prod(Fraction(surviving - i, length - i) for i in range(q))
        assert hit < a**q < Fraction(1, 2**160)


def test_joint_conditional_work_budget_and_hiding_terms() -> None:
    """Arithmetic under the documented slot, schedule, entropy and AIR hypotheses."""
    p = 2**64 - 2**32 + 1
    d = p - 1
    n = 2**19
    local = 43 * n**4 + (3 * n)**4 + (2**18)**4 + 2 * (2**15)**4
    assert 64 * Fraction(local, d**4) < Fraction(1, 2**164)
    # DER stack, SET, input, node and distinct comparator denominators.
    parser, comparator = 65_536, 262_144
    lookup_degree = parser + 2 * comparator - 1
    assert lookup_degree == 589_823
    assert 3 * parser**4 + comparator**4 + lookup_degree**4 <= 4 * n**4 + (3 * n)**4
    assert 64 * 25 * Fraction(2**20 - 1, d)**4 < Fraction(1, 2**165)
    copied = 14_828 * 48
    value = copied + 850 * 16 + 5 * 32
    external = 111_808 + 128 * 272 * 3 + 16 + 32 + 64 + 16
    assert (copied, value, external) == (711_744, 725_504, 216_384)
    p256 = 5 * (value**4 + copied**4 + 2 * 512**4) + 4 * external**4 + (external + 32)**4
    assert 64 * Fraction(p256, d**4) < Fraction(1, 2**168)
    sha = 2 * Fraction(1_316_240, d)**4 + Fraction(10_088 + 3647, d)**4 + Fraction(440, d)**3
    assert 64 * sha < Fraction(1, 2**158)
    excluded = 1 + 741 * (n + 2**22) + 110 * (2**12 + 2**16)
    degree = 32 * 589_824 + n + 4 * 9216 + 2**12
    assert excluded == 3_504_136_193
    assert 64 * degree == 1_244_135_424
    # A flag can arise on either alpha chain. Both use the same z, so
    # charge the sum of the two degrees against one admissible support.
    cancellation = Fraction(2 * 64, p**4)
    point = Fraction(64 * degree, p**4 - excluded)
    assert cancellation < Fraction(1, 2**245)
    assert point < Fraction(1, 2**220)
    joint = cancellation + point
    assert joint < Fraction(1, 2**219)
    assert Fraction(1, 2**188) + Fraction(1, 2**220) + joint < Fraction(1, 2**187)
    allowances = (160, 187, 160, 199, 164, 165, 158)
    assert sum(Fraction(1, 2**b) for b in allowances) < Fraction(1, 2**157)

    fields = 2 * (49 * 65535 + 350) + 2 * 272 + 1363 + 11728 + 108 + 1758 + 1 + 18
    plans = 2 * (193 + 30 + 123) + 240 + 2 * 241
    ordinary = 10 + 9 + 2 + 2 + 2 + 1 + 2 + 20 + 2
    assert (plans, ordinary) == (1414, 50)
    assert 2 * (ordinary + plans) + 2 + 1 + 2 + 4 + 2 + 2 + 2 < 2**20
    # Even duplicate, conflicting openings can each cost a leaf hash.
    assert 26 * (136 + 2**22 - 1) + 2 * (512 + 511) <= 28 * 2**23
    assert 17 * fields + 2 * 136 * 256 + 28 * 2**23 + 2**20 == 345_456_282 < 2**29
    attempts = 2**64
    entries = 2**31 * attempts
    slots = 2**19 + (2**32 - 1) * (8 + 2**64 - 1)
    assert slots < 2**97
    bad = Fraction(entries * (entries - 1) + 2**97 * entries * (entries + 1), 2 * 2**384)
    assert bad / attempts < Fraction(1, 2**161)
    assert bad / attempts + Fraction(27, 2**157) < Fraction(1, 2**128)
    # Normalizing by work matters. This upper bound cannot certify
    # absolute 128-bit soundness for the maximum number of attempts.
    assert Fraction(attempts + 26, 2**157) > Fraction(1, 2**128)
    hidden = 2 * Fraction(1, p**8) + 4 * Fraction(1, p**4) + Fraction(4, 2**384)
    first_hit = attempts * (Fraction(1, 2**256) + (2**22 + 2**16) * hidden)
    assert first_hit < Fraction(1, 2**160)


def test_joint_serial_hiding_ideal_attempt_budget() -> None:
    """Evaluate only the explicit ideal terms, including failures and retries."""
    p = 2**64 - 2**32 + 1
    masks = 5831 * 1816 + 823 * 2100 + 4 * ((5 + 3) * 137 + 589823 + 9215)
    assert masks == 14_717_932
    assert masks * Fraction(2**64 - p, 2**64)**16 < Fraction(1, 2**488)
    # An illustrative budget, with no claim about actual entropy or visible failures.
    m, a, frames = 2**32, 2**64, 2**66
    assert 2 * 2**64 + 2**29 < frames
    scopes = Fraction(m * a + m * (m - 1) // 2, 2**256)
    labels = Fraction(frames * (frames - 1), 2 * 2**384)
    health = 2 * Fraction(1, 2**248) + Fraction(1, 2**256)
    hidden = 2 * Fraction(1, p**8) + 4 * Fraction(1, p**4) + Fraction(4, 2**384)
    explicit = scopes + m * (labels + health + Fraction(1, 2**488))
    explicit += m * a * (2**22 + 2**16) * hidden
    assert Fraction(1, 2**136) < explicit < Fraction(1, 2**135)


def test_closed_frontier_bound_matches_exhaustive_small_trees() -> None:
    def actual_frontier(leaves: tuple[int, ...], count: int) -> int:
        nodes = set(leaves)
        total = 0
        while count > 1:
            total += sum((index ^ 1) not in nodes for index in nodes)
            nodes = {index // 2 for index in nodes}
            count //= 2
        return total

    for count in (1, 2, 4, 8, 16):
        maximum = 0
        for opened in range(1, count + 1):
            maximum = max(maximum, max(actual_frontier(leaves, count)
                for leaves in combinations(range(count), opened)))
            assert SCREEN["_maximum_frontier"](count, opened) == maximum


def test_candidate_cannot_assume_unimplemented_pair_commitments() -> None:
    profile, stark, credential, accumulator, native_test = _sources()
    changed = accumulator.replace("AggregateFriCommitmentLayoutV1::Paired", "AggregateFriCommitmentLayoutV1::Scalar")
    assert changed != accumulator
    with pytest.raises(SCREEN["GeometryError"], match="paired FRI commitment layout is missing"):
        SCREEN["screen"](profile, stark, credential, changed, native_test)


def test_source_drift_cannot_silently_reuse_old_component_bound() -> None:
    profile, stark, credential, accumulator, native_test = _sources()
    changed = profile.replace(
        "ZK_X509_MAXIMUM_ENCODED_X5S1_BYTES_V1: u32 = 9_436_144;",
        "ZK_X509_MAXIMUM_ENCODED_X5S1_BYTES_V1: u32 = 9_436_145;",
        1,
    )
    assert changed != profile
    with pytest.raises(SCREEN["GeometryError"], match="component sizes disagree"):
        SCREEN["screen"](changed, stark, credential, accumulator, native_test)


def test_opening_width_must_match_independent_rust_budget_assertion() -> None:
    profile, stark, credential, accumulator, native_test = _sources()
    changed = profile.replace(
        "ZK_X509_SHARED_STARK_WIDE_MAIN_TRACE_OPENING_BYTES_V1: u32 = 6_344_128;",
        "ZK_X509_SHARED_STARK_WIDE_MAIN_TRACE_OPENING_BYTES_V1: u32 = 6_345_216;",
        1,
    )
    assert changed != profile
    with pytest.raises(SCREEN["GeometryError"], match="trace opening width disagrees"):
        SCREEN["screen"](changed, stark, credential, accumulator, native_test)


def test_fixed_proof_ceiling_cannot_be_increased_in_screen() -> None:
    profile, stark, credential, accumulator, native_test = _sources()
    changed = profile.replace(
        "ZK_X509_MAX_PROOF_BYTES_V1: u32 = 9 * 1024 * 1024;",
        "ZK_X509_MAX_PROOF_BYTES_V1: u32 = 10 * 1024 * 1024;",
        1,
    )
    assert changed != profile
    with pytest.raises(SCREEN["GeometryError"], match="9 MiB contract changed"):
        SCREEN["screen"](changed, stark, credential, accumulator, native_test)


def test_all_p256_width_must_match_independent_rust_assertion() -> None:
    profile, stark, credential, accumulator, native_test = _sources()
    changed = stark.replace(
        "assert!(P256_MAIN_LOG16_AUX_WIDTH_V1 == 375);",
        "assert!(P256_MAIN_LOG16_AUX_WIDTH_V1 == 374);",
        1,
    )
    assert changed != stark
    with pytest.raises(SCREEN["GeometryError"], match="all-group width changed"):
        SCREEN["screen"](profile, changed, credential, accumulator, native_test)


def test_current_rows_require_the_implemented_reduced_layout() -> None:
    profile, stark, credential, accumulator, native_test = _sources()
    changed = accumulator.replace("AggregateTraceLayoutV1::GroupedCurrent", "AggregateTraceLayoutV1::GroupedCurrentNext")
    with pytest.raises(SCREEN["GeometryError"], match="current-only commitment layout is missing"):
        SCREEN["screen"](profile, stark, credential, changed, native_test)


def test_calendar_and_projection_sha_bindings_keep_each_column_and_the_same_ceiling() -> None:
    result = SCREEN["screen"](*_sources())
    added_base = 285 - 113
    added_aux = 280 - 264
    # Four original product columns in Projection and each of four SHA segments.
    projection_sha_products = 4 + 4 * 4
    per_column = 136 * 8 + 2 * 32
    added_columns = added_base + added_aux + projection_sha_products
    assert result["current_trace_columns"] == 5_623 + added_columns
    # The Projection join opening and the four signature-scalar join openings
    # in the MAIN frame.
    assert result["combined_current_max_bytes"] == 9_204_362 + added_columns * per_column - 7_532 - 4_718 + 4_224 + 32 + 32 + 4 * 32
    assert result["headroom_bytes"] == 1_040


def test_numeric_constants_accept_public_owner_visibility() -> None:
    assert SCREEN["_constant"]("pub const OWNER_BYTES: u32 = 123;", "OWNER_BYTES") == 123
    assert SCREEN["_constant"]("pub(crate) const OWNER_BYTES: u32 = 123;", "OWNER_BYTES") == 123


def test_joint_original_openings_cannot_be_omitted_or_repriced() -> None:
    profile, stark, credential, accumulator, native_test = _sources()
    for count in [0, 24, 108, 131, 133]:
        changed = credential.replace("JOINT_OPENING_BYTES_V1: usize = 132 * 32", f"JOINT_OPENING_BYTES_V1: usize = {count} * 32")
        assert changed != credential
        with pytest.raises(SCREEN["GeometryError"], match="component sizes disagree"):
            SCREEN["screen"](profile, stark, changed, accumulator, native_test)
    result = SCREEN["screen"](profile, stark, credential, accumulator, native_test)
    assert result["public_terminal_product_fields"] == 0
    assert result["joint_original_opening_bytes"] == 4224
    assert result["outer_framing_bytes"] == 4348


def test_required_nonce_cannot_be_omitted_or_repriced() -> None:
    profile, stark, credential, accumulator, native_test = _sources()
    result = SCREEN["screen"](profile, stark, credential, accumulator, native_test)
    assert result["proof_instance_nonce_bytes"] == 32
    for count in [0, 16, 31, 33, 64]:
        changed = credential.replace(
            "PROOF_INSTANCE_BYTES_V1: usize = 32", f"PROOF_INSTANCE_BYTES_V1: usize = {count}"
        )
        assert changed != credential
        with pytest.raises(SCREEN["GeometryError"], match="component sizes disagree"):
            SCREEN["screen"](profile, stark, changed, accumulator, native_test)
    changed = credential.replace(
        "PUBLIC_HEADER_BYTES_V1: usize = 4 + 2 + 2 + 32 + 32 + 32 + 4",
        "PUBLIC_HEADER_BYTES_V1: usize = 4 + 2 + 2 + 32 + 32 + 4",
    )
    assert changed != credential
    with pytest.raises(SCREEN["GeometryError"], match="component sizes disagree"):
        SCREEN["screen"](profile, stark, changed, accumulator, native_test)


def test_main_frame_must_match_independent_native_codec_accounting() -> None:
    profile, stark, credential, accumulator, native_test = _sources()
    repriced_profile = profile.replace(
        "ZK_X509_MAIN_FRAME_BYTES_V1: u32 = 1_162;",
        "ZK_X509_MAIN_FRAME_BYTES_V1: u32 = 1_163;",
        1,
    ).replace(
        "ZK_X509_MAXIMUM_ENCODED_X5S1_BYTES_V1: u32 = 9_436_144;",
        "ZK_X509_MAXIMUM_ENCODED_X5S1_BYTES_V1: u32 = 9_436_145;",
        1,
    )
    repriced_native = stark.replace(
        "assert!(ZK_X509_MAIN_PROOF_ENVELOPE_FIXED_BYTES_V1 == 1_162);",
        "assert!(ZK_X509_MAIN_PROOF_ENVELOPE_FIXED_BYTES_V1 == 1_163);",
        1,
    )
    assert repriced_profile != profile
    assert repriced_native != stark
    for candidate_profile, candidate_stark in (
        (repriced_profile, stark),
        (profile, repriced_native),
    ):
        with pytest.raises(
            SCREEN["GeometryError"],
            match="MAIN frame disagrees with independent native codec accounting",
        ):
            SCREEN["screen"](
                candidate_profile, candidate_stark, credential, accumulator, native_test
            )


def test_pull_requests_and_local_guards_check_current_proof_geometry() -> None:
    root = Path(__file__).resolve().parents[2]
    workflow = (root / ".github/workflows/pr.yml").read_text(encoding="utf-8")
    assert workflow.count("scripts/tests/check_zk_x509_proof_geometry_test.py") == 1
    assert workflow.count("python3 -I -S scripts/check_zk_x509_proof_geometry.py\n") == 1
    makefile = (root / "Makefile").read_text(encoding="utf-8")
    guards = makefile.split("\nguards:\n", 1)[1].split("\n\n", 1)[0]
    assert "\t@python3 scripts/run_guards.py" in guards.split("\n")
    runner = run_path(str(root / "scripts/run_guards.py"))
    assert runner["GUARDS"].count(
        ("python3", "scripts/check_zk_x509_proof_geometry.py")
    ) == 1
