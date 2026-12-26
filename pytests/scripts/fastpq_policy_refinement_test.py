"""Source and policy mutations for the q77 verifier admission theorem."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def policy(monkeypatch):
    """Load the policy checker and its rustc token comparison."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_policy_refinement")


def test_projection(policy, monkeypatch, capsys):
    """Read the checked-out Rust constants and produce the exact q77 charges."""
    monkeypatch.setattr(sys, "argv", ["fastpq_policy_refinement.py", "--check"])
    policy.main()
    assert "Matched the q77" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_policy_refinement.py", "--print"])
    policy.main()
    text = capsys.readouterr().out
    assert "923 + 2*342 + 2*301 + 2 + 77*(301 + 3 + [16,16,8,8,4].sum) + 128" in text
    assert "(6,l.layers)" in text and "(23,l.path)" in text and "(16,l.arity)" in text


@pytest.mark.parametrize(("path", "before", "after", "term"), [
    ("PROOF", "500_084", "500_083", "min l.proof 500083"),
    ("PROOF", "8 * 1024 * 1024", "7 * 1024 * 1024", "min l.allocation 7340032"),
    ("QUERY", "QUERY_COUNT: usize = 77;", "QUERY_COUNT: usize = 76;", "76*(301 + 3"),
    ("GEOMETRY", "TRACE_ROWS: usize = 65_536;", "TRACE_ROWS: usize = 32_768;", "⟨32768,342,923⟩"),
    ("GEOMETRY", "CONSTRAINTS: usize = 923;", "CONSTRAINTS: usize = 922;", "⟨65536,342,922⟩"),
    ("ENGINE", "QUERY_CHUNK_VALUES: usize = 2;", "QUERY_CHUNK_VALUES: usize = 3;", "77*(301 + 4"),
    ("PUBLIC", "PUBLIC_COLUMN_COUNT: usize = 41;", "PUBLIC_COLUMN_COUNT: usize = 42;", "77*(300 + 3"),
    ("BINDING", "240 * 1024", "241 * 1024", "r.statement.length ≤ 241*1024"),
    ("BINDING", "MAX_RELATION_IDENTITY_BYTES: usize = 256;",
     "MAX_RELATION_IDENTITY_BYTES: usize = 255;", "r.identity.length ≤ 255"),
])
def test_specialization(policy, path, before, after, term):
    """The Lean definitions must track changes to each source dimension."""
    files = policy.sources()
    key = getattr(policy, path)
    assert before in files[key]
    files[key] = files[key].replace(before, after)
    assert term in policy.translate(files)
    with pytest.raises(ValueError, match="projection differs"):
        policy.check(files, policy.LEAN.read_text())


@pytest.mark.parametrize(("path", "before", "after"), [
    ("ENGINE", "actual > maximum", "actual >= maximum"),
    ("ENGINE", "QUERY_CHUNK_VALUES + 1", "QUERY_CHUNK_VALUES + 2"),
    ("ENGINE", "FRI_LENGTHS.len(), limits.max_fri_layers", "FRI_ARITIES.len(), limits.max_fri_layers"),
    ("ENGINE", "sum += FRI_ARITIES[round]", "sum += FRI_ARITIES[round] - 1"),
    ("ENGINE", "2 * COMMITTED_COLUMN_COUNT", "COMMITTED_COLUMN_COUNT"),
    ("ENGINE", "QUERY_PATH_LEN: usize = LDE_ROWS.ilog2()", "QUERY_PATH_LEN: usize = LDE_ROWS.ilog2() + 1"),
    ("ENGINE", "limits.max_proof_bytes.min(deep_proof::MAX_FRAME_BYTES)", "limits.max_proof_bytes"),
    ("ENGINE", "proof_bytes.saturating_add(admitted)", "proof_bytes.wrapping_add(admitted)"),
    ("ENGINE", "preflight(relation, bytes.len(), limits)?;", ""),
    ("ENGINE", "Context::preflight_relation(relation).map_err(binding_error)?;", ""),
    ("AIR", "self.trace_rows.saturating_mul(self.width)", "self.trace_rows * self.width"),
    ("Q77", "self.0.statement_bytes()", "&[]"),
    ("Q77", "width: declared.width", "width: COLUMN_COUNT"),
    ("Q77", "max_queries: segment.max_queries", "max_queries: 77"),
    ("BINDING", "schema.width != 342", "schema.width != 301"),
    ("BINDING", "reference.constraints != schema.constraints", "false"),
    ("BINDING", "view.statement_bytes() != inner.statement_bytes()",
     "view.statement_bytes().len() != inner.statement_bytes().len()"),
    ("BINDING", "identity.is_empty()", "false"),
    ("BINDING", "statement.len() > MAX_STATEMENT_BYTES", "statement.len() >= MAX_STATEMENT_BYTES"),
    ("BINDING", "statement: statement.to_vec()", "statement: Vec::new()"),
    ("BINDING", "relation: identity.to_owned()", "relation: LAYOUT_ID.to_owned()"),
    ("GEOMETRY", "[16, 16, 8, 8, 4]", "[16, 16, 8, 4, 4]"),
])
def test_rust_control(policy, path, before, after):
    """Reject changes to limit selection, saturation, relation identity, or check order."""
    files = policy.sources()
    key = getattr(policy, path)
    assert before in files[key]
    files[key] = files[key].replace(before, after)
    with pytest.raises(ValueError):
        policy.translate(files)


@pytest.mark.parametrize(("before", "after"), [
    ("+ 128", "+ 127"),
    ("r.inner = r.outer", "r.inner = r.inner"),
    ("r.statement = r.reference", "r.statement.length = r.reference.length"),
    ("0 < r.statement.length", "0 ≤ r.statement.length"),
    ("actual > limit", "actual ≥ limit"),
    ("23,l.path", "22,l.path"),
    ("min l.proof 500084", "max l.proof 500084"),
    ("min (2^bits-1)", "min (2^bits)"),
    ("min l.allocation 8388608", "l.allocation"),
    ("&& envelope r &&", "&&"),
])
def test_lean_control(policy, before, after):
    """Check every Lean definition used by the portable admission theorem."""
    lean = policy.LEAN.read_text()
    assert before in lean
    with pytest.raises(ValueError, match="projection differs"):
        policy.check(policy.sources(), lean.replace(before, after))
