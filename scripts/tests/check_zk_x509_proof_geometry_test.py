"""Non-Cargo source consistency tests for the blocked zk-X509 proof layout."""

from fractions import Fraction
from itertools import combinations
from math import factorial, gcd, isqrt, prod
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


def test_joint_ca_fixed_selectors_fit_the_cleared_degree() -> None:
    profile, _, _, accumulator, _ = _sources()
    constant = SCREEN["_constant"]
    rows = 1 << constant(profile, "ZK_X509_SHARED_STARK_CA_PADDED_TRACE_LOG2_V1")
    masked = rows + constant(profile, "ZK_X509_CA_TRACE_MASK_DEGREE_V1")
    factors = constant(accumulator, "ZK_X509_CA_ACCUMULATOR_CONSTRAINT_DEGREE_V1")
    terminal = constant(profile, "ZK_X509_CA_FRI_TERMINAL_DEGREE_BOUND_V1")
    cap = (1 + terminal) << constant(profile, "ZK_X509_CA_FRI_ROUNDS_V1")
    chunks = constant(profile, "ZK_X509_CA_COMPOSITION_DEGREE_CHUNKS_V1")
    stride = cap - 1 - constant(profile, "ZK_X509_FRI_QUERY_COUNT_V1")
    # Each dynamic source word carries its own interpolated node selector.
    selectors = 2 * (rows - 1)
    assert factors * masked + selectors - rows == 22_679 < chunks * stride
    numerator = factors * cap + selectors
    assert numerator == 35_838 < 4 * cap
    recomposed = cap + (chunks - 1) * stride + rows
    assert recomposed == 40_549
    assert max(numerator, recomposed) < 4 * cap + rows == 40_960


def test_joint_terminal_coset_orders_and_squaring() -> None:
    """Check the field certificate and all physical roots independently of Rust."""
    constant = SCREEN["_constant"]
    source = (SCREEN["PROFILE"].parents[1] / "transparent_stark.rs").read_text()
    p = constant(source, "GOLDILOCKS_MODULUS_V1")
    g = constant(source, "GOLDILOCKS_GENERATOR_V1")
    factors = (2, 3, 5, 17, 257, 65537)
    assert all(r % k for r in factors for k in range(2, isqrt(r) + 1))
    assert p - 1 == 2**31 * prod(factors)
    assert pow(g, p - 1, p) == 1
    residues = [pow(g, (p - 1) // r, p) for r in factors]
    assert residues == [
        18_446_744_069_414_584_320, 18_446_744_065_119_617_025, 1_373_043_270_956_696_022,
        16_301_593_560_560_007_290, 995_085_315_851_368_103, 8_478_886_009_461_009_681,
    ]
    assert all(gcd(v - 1, p) == 1 for v in residues)
    assert pow(pow(g, (p - 1) // 4, p), 2, p) == p - 1
    profile = SCREEN["PROFILE"].read_text()
    for side, domain in (("", "SHARED_STARK_MAIN"), ("CA_", "CA_FRI")):
        log = constant(profile, f"ZK_X509_{domain}_LDE_LOG2_V1")
        depth = constant(profile, f"ZK_X509_{side}FRI_ROUNDS_V1")
        length = 2**log
        root, shift = pow(g, (p - 1) // length, p), g
        for i in range(depth + 1):
            assert root == pow(g, (p - 1) // length, p)
            assert pow(root, length // 2, p) == p - 1
            assert shift == pow(g, 2**i, p)
            assert pow(shift, 2**32, p) != 1
            if i < depth:
                length //= 2
                root, shift = root**2 % p, shift**2 % p
        assert length == 1024


def test_joint_conditional_boundary_extension_at_full_query_count() -> None:
    """Extend a DEEP reply through all q136 queries in each X509 geometry."""
    profile = SCREEN["PROFILE"].read_text()
    constant = SCREEN["_constant"]
    source = (SCREEN["PROFILE"].parents[1] / "transparent_stark.rs").read_text()
    p = constant(source, "GOLDILOCKS_MODULUS_V1")
    g = constant(source, "GOLDILOCKS_GENERATOR_V1")
    q = constant(profile, "ZK_X509_FRI_QUERY_COUNT_V1")
    assert q == 136
    for side, domain, native, maps in (
        ("", "SHARED_STARK_MAIN", "MAX_NATIVE_TRACE", 8),
        ("CA_", "CA_FRI", "SHARED_STARK_CA_PADDED_TRACE", 15),
    ):
        length = 2 ** constant(profile, f"ZK_X509_{domain}_LDE_LOG2_V1")
        root = pow(g, (p - 1) // length, p)
        rows = 2 ** constant(profile, f"ZK_X509_{native}_LOG2_V1")
        masks = 1 + constant(profile, f"ZK_X509_{side}TRACE_MASK_DEGREE_V1")
        rounds = constant(profile, f"ZK_X509_{side}FRI_ROUNDS_V1")
        degree = constant(profile, f"ZK_X509_{side}FRI_TERMINAL_DEGREE_BOUND_V1")
        chunks = constant(profile, f"ZK_X509_{side}COMPOSITION_DEGREE_CHUNKS_V1")
        cap = (degree + 1) << rounds
        stride = cap - (q + 1)
        assert (chunks, stride) == ((4, 9079) if side else (6, 589687))
        assert masks - maps * (q + 4) == (0 if side else 696)
        assert max(rows + masks, stride + q + 1) == cap
        # One explicit base-field DEEP point and distinct positions on both
        # halves of the coset. Newton pivots check every successive prefix.
        points = [g * g] + [
            g * pow(root, (i // 2 + (i % 2) * (length // 2)), p) % p for i in range(q)
        ]
        newton = []
        for j, x in enumerate(points):
            assert pow(x, rows, p) != 1
            pivot = prod(x - prior for prior in points[:j]) % p
            assert pivot != 0
            value = 0
            for i in reversed(range(j)):
                value = (newton[i] + (x - points[i]) * value) % p
            newton.append(((j + 1) ** 3 - value) * pow(pivot, -1, p) % p)
            # Solve backwards for all boundary values from each basis
            # vector of changes to chunks 1..c-1. No division by x^stride.
            scale = pow(x, stride, p)
            for chosen in range(1, chunks):
                right = 0
                shifts = [0] * chunks
                for k in range(chunks - 1, 0, -1):
                    left = (scale * right - int(k == chosen)) % p
                    shifts[k] = (scale * right - left) % p
                    right = left
                shifts[0] = scale * right % p
                assert shifts[1:] == [int(k == chosen) for k in range(1, chunks)]
                assert sum(v * pow(scale, k, p) for k, v in enumerate(shifts)) % p == 0
        # All 137 coefficients can be needed. Re-evaluate from the completed
        # polynomial, including the DEEP point after every query was added.
        assert len(newton) == cap - stride and newton[-1] != 0
        for j, x in enumerate(points):
            value = 0
            for i in reversed(range(len(newton))):
                value = (newton[i] + (x - points[i]) * value) % p
            assert value == (j + 1) ** 3


def test_joint_interleaved_attempt_work_and_grinding() -> None:
    """Check the conditional work bound without truncating a real search."""
    constant = SCREEN["_constant"]
    source = (SCREEN["PROFILE"].parents[1] / "transparent_stark.rs").read_text()
    chunk = constant(source, "GRINDING_PARALLEL_CHUNK_SIZE_V1")
    bits = constant(SCREEN["PROFILE"].read_text(), "ZK_X509_GRINDING_BITS_V1")
    limit = 2**28
    assert (chunk, bits) == (4096, 20)
    assert limit % chunk == 0 and limit // 2**bits == 256
    # A finite lower bound on e suffices for exp(-256) < 2^-369.
    assert sum(Fraction(1, factorial(k)) for k in range(7)) ** 256 > 2**369
    assert 2**29 + 2 * limit + 32 * 2**29 < 2**35
    for work in (1, 2**64):
        entries = 2**35 * work
        conflicts = entries * (entries - 1) + 2**97 * entries * (entries + 1)
        dynamic = Fraction(conflicts, 2 * 2**384 * work)
        public = Fraction(4 * work + 10, 2**256)
        grinding = Fraction(entries, 2**369 * work)
        assert dynamic < Fraction(1, 2**152)
        assert public < Fraction(1, 2**189)
        assert grinding == Fraction(1, 2**334)
        assert Fraction(26, 2**157) + dynamic + public + grinding < Fraction(1, 2**128)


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
    io = 55_922 + 4_736 * 4
    copy, compaction = 2**15, 7 * 2048
    assert io == 74_866 < 2**18 and compaction <= copy
    assert 64 * Fraction(io**4 + copy**4 + compaction**4, d**4) < Fraction(1, 2**185)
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
    memory = 2136 * 616 + 16 * 29
    calls, projection = 16 * 616 + 8 * 29, 7 * (512 + 1 + 8)
    folded = 200 + 38 + 96 + 56 + 40 + 11
    assert (memory, calls, projection, folded) == (1_316_240, 10_088, 3647, 441)
    sha = 2 * Fraction(memory, d)**4 + Fraction(calls + projection, d)**4 + Fraction(folded - 1, d)**3
    assert 64 * sha < Fraction(1, 2**158)
    excluded = 1 + 741 * (n + 2**22) + 110 * (2**12 + 2**16)
    degree = 32 * 589_824 + n + 4 * 9216 + 2**12
    assert excluded == 3_504_136_193
    assert 1 + 6 * 2 + 9 * 8 + 16 + 20 * 32 == 741
    assert (2 + 6) * (136 + 4) == 1120 < 1816
    assert (2 + 13) * (136 + 4) == 2100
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


def test_joint_rfc_comparison_degrees_fit_the_native_ceiling() -> None:
    """Recompute multiplicity and pole budgets from public family capacities."""
    p = 2**64 - 2**32 + 1
    for disclosed in range(5):
        roles = [301 + 264 * disclosed, 12_312, 4104, 4104, 320, 325, 91, 91, 1]
        serial, equal, embedded = 5334, 3600, 3840
        source = serial + 1080 + 73 + 16_384 + equal + embedded
        consumer = serial + 432 + 73 + 8192 + equal + embedded
        assert (source, consumer) == (30_311, 21_471)
        byte, node = 32_768, 38_912
        common = serial + sum(roles) + 256 + 296 + 2 * (equal + embedded)
        lookups = [
            byte + common + 16_384 + 8192 + 1080 - 1,
            node + common - 1,
            node + 86 - 1,
            2 * node - 19 - 1,
            byte + node + 2 * (16_384 + 8192) - 1,
            node + 2 * 72 + 146 - 1,
        ]
        local = roles + [max(source, consumer), node] + lookups
        external = [sum(roles[i - 1] for i in (2, 3, 4, 7)), roles[7]]
        degrees = local + external
        assert len(local) == 17 and len(degrees) == 19 < 39
        assert max(degrees) == 120_831 < 2**19
        total = sum(degree**4 for degree in degrees)
        assert 64 * Fraction(total, (p - 1)**4) < Fraction(1, 2**181)
    assert total == 411_677_749_241_147_375_707


def test_joint_adaptive_catalog_counts_starts_and_decisions_once() -> None:
    """Bound the fixed-catalog game, including verification without a prior query."""
    # For fixed work W=A+V the charge A+26V is maximal at V=W.
    # After division by W the Bad term is affine increasing in W.
    work = 2**64
    entries = 2**30 * work
    slots = 2**97
    bad = Fraction(entries * (entries - 1) + slots * entries * (entries + 1), 2 * 2**384)
    absolute = Fraction(26 * work, 2**157) + bad
    assert absolute / work < Fraction(1, 2**128)
    assert Fraction(1, 2**128) < absolute < Fraction(1, 2**88)


def test_joint_adaptive_statement_and_crl_selection_costs() -> None:
    """Include late public digest preimages and all u64 CRL choices at moves 2 and 3."""
    field = (2**64 - 2**32 + 1) ** 4
    excluded = 3_504_136_193
    degree = 19_398_656 + 40_960
    choices = 2**64
    cancellation = Fraction(choices + 1, field)
    shared_point = Fraction(choices * degree, field - excluded)
    assert 64 * (cancellation + shared_point) < Fraction(1, 2**161)
    charges = (160, 187, 160, 199, 164, 165, 158, 161)
    assert sum(Fraction(1, 2**b) for b in charges) < Fraction(1, 2**157)
    # Work counts both requests and decisions. Bound public insertions at
    # two per unit, including five preassigned reference statement digests.
    for work in (1, 2**64):
        public = 2 * work
        conflicts = public * (public - 1) // 2 + public * (5 + work)
        assert conflicts <= 4 * work**2 + 10 * work
        entries = 2**30 * work
        dynamic = entries * (entries - 1) + 2**97 * entries * (entries + 1)
        total = Fraction(26 * work, 2**157) + Fraction(dynamic, 2 * 2**384)
        total += Fraction(conflicts, 2**256)
        assert total / work < Fraction(1, 2**128)


def test_joint_serial_hiding_ideal_attempt_budget() -> None:
    """Evaluate only the explicit ideal terms, including failures and retries."""
    p = 2**64 - 2**32 + 1
    masks = 5831 * 1816 + 823 * 2100 + 4 * ((5 + 3) * 137 + 589823 + 9215)
    assert masks == 14_717_932
    assert (32 + 8 * 16 * masks + 63) // 64 == 29_435_865
    assert masks * Fraction(2**64 - p, 2**64)**16 < Fraction(1, 2**488)
    # An illustrative budget, with no claim about actual entropy or visible failures.
    m, a, frames = 2**32, 2**64, 2**66
    assert 2 * 2**64 + 2**29 < frames
    scopes = Fraction(m * a + m * (m - 1) // 2, 2**256)
    labels = Fraction(frames * (frames - 1), 2 * 2**384)
    health = 2 * Fraction(1, 2**248) + Fraction(1, 2**256)
    hidden = 2 * Fraction(1, p**8) + 4 * Fraction(1, p**4) + Fraction(4, 2**384)
    explicit = scopes + m * (labels + health + Fraction(1, 2**488))
    # Each typed request selects at most one concealed input. Round the
    # Cauchy–Schwarz factor up rather than rounding a field probability.
    positions = 2 * m * (2**22 + 2**16)
    ceiling = 1 + isqrt(positions - 1)
    assert (ceiling - 1)**2 < positions <= ceiling**2
    selected = explicit + Fraction(a * (1 + ceiling), p**4)
    assert Fraction(1, 2**160) < selected < Fraction(1, 2**159)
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
