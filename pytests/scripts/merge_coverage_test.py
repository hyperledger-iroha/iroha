"""Exercise the LCOV aggregator with branch-only and partially covered Rust locations."""

from io import StringIO
from pathlib import Path
import sys

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "ci"))
from merge_coverage import merge_lcov


def record(filename, rows):
    # LLVM summaries can include regions with no distinct line or function key.
    return (
        f"SF:{filename}\n{rows}"
        "FNF:1\nFNH:0\nBRF:2\nBRH:0\nLF:2\nLH:1\nend_of_record\n"
    )


def combine(*traces):
    out = StringIO()
    merge_lcov([StringIO(trace) for trace in traces], out)
    return out.getvalue()


def test_merge_preserves_rust_branch_only_locations_and_short_circuits():
    first = record(
        "config_base.rs",
        "FN:84,parse\nFNDA:568,parse\nDA:84,665\nDA:87,568\n"
        "BRDA:86,0,0,568\nBRDA:86,0,1,0\nBRDA:87,0,0,-\nBRDA:87,0,1,-\n",
    )
    second = record(
        "config_base.rs",
        "FN:84,parse\nFNDA:2,parse\nDA:84,3\nDA:87,2\nDA:88,0\n"
        "BRDA:86,0,0,1\nBRDA:86,0,1,1\nBRDA:87,0,0,-\nBRDA:87,0,1,-\n",
    )
    assert combine(first, second.rstrip()) == (
        "SF:config_base.rs\nFN:84,parse\nFNDA:570,parse\nFNF:1\nFNH:1\n"
        "DA:84,668\nDA:87,570\nDA:88,0\n"
        "BRDA:86,0,0,569\nBRDA:86,0,1,1\nBRDA:87,0,0,-\nBRDA:87,0,1,-\n"
        "BRF:4\nBRH:2\nLF:3\nLH:2\nend_of_record\n"
    )


def test_merge_preserves_instantiations_and_disjoint_files():
    first = record("a", "DA:1,0\n") + record(
        "c", "FN:1,one\nFNDA:2,one\nDA:1,2\nBRDA:1,0,0,-\nBRDA:1,1,0,2\n"
    )
    second = record("b", "DA:1,1\n") + record(
        "c", "FN:1,two\nFNDA:0,two\nDA:1,0\nBRDA:1,0,0,0\nBRDA:1,1,0,-\n"
    )
    result = combine(first, second)
    assert [row for row in result.splitlines() if row.startswith("SF:")] == ["SF:a", "SF:b", "SF:c"]
    assert "FN:1,one\nFN:1,two\nFNDA:2,one\nFNDA:0,two\nFNF:2\nFNH:1\n" in result
    assert "BRDA:1,0,0,0\nBRDA:1,1,0,2\nBRF:2\nBRH:1\n" in result


@pytest.mark.parametrize(
    "traces",
    [
        (),
        ("",),
        ("SF:lib.rs\nDA:1,0\n",),
        ("SF:lib.rs\nend_of_record\n",),
        (record("b", "") + record("a", ""),),
        (record("a", "") + record("a", ""),),
        (record("a", "DA:1,7\nDA:1,0\n"),),
        (record("a", "BRDA:1,0,1,0\nBRDA:1,0,1,1\n"),),
        (record("a", "LF:3\n"),),
        (record("a", "unexpected:1\n"),),
        (record("a", "DA:1,-1\n"),),
        (record("a", "BRDA:1,0,1,?\n"),),
        (record("a", "FN:4,f\n"),),
        (record("a", "FN:4,f\nFNDA:1,g\n"),),
        (record("a", "FN:4,f\nFNDA:1,f\nFNDA:1,f\n"),),
        (record("a", "FN:4,f\nFNDA:1,f\n"), record("a", "FN:5,f\nFNDA:2,f\n")),
    ],
)
def test_incomplete_or_ambiguous_exports_fail(traces):
    with pytest.raises(ValueError):
        combine(*traces)
