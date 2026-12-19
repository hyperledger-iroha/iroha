"""Check the timeout source gate against production rules and isolated changes."""

import importlib
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(ROOT / "scripts/formal"))
        yield importlib.import_module("sumeragi_timeout_refinement")


@pytest.fixture(scope="module")
def correspondence(gate):
    return gate.sources(), gate.lean_rules()


def replace_once(text, before, after):
    assert text.count(before) == 1, f"expected one copy of {before!r}"
    return text.replace(before, after)


def test_live_timeout_rules_match(gate, correspondence):
    methods, rules = correspondence
    gate.match_rust_tokens(methods, rules, gate.ROOT)


@pytest.mark.parametrize(("key", "before", "after"), [
    ("maxTimeout", "1 << 40", "1 << 39"),
    ("initialize", "t_max_eff.min(MAX_VIEW_TIMEOUT)", "t_max_eff.max(MAX_VIEW_TIMEOUT)"),
    ("initialize", "level_cap(local.t_base, t_max_eff)", "level_cap(t_max_eff, local.t_base)"),
    ("update", "self.level_cap = level_cap(self.t_base, t_max_eff);", ""),
    ("uncapped", "1_u128", "2_u128"),
    ("uncapped", "num.checked_mul(3)?", "num.saturating_mul(3)"),
    ("uncapped", "den.checked_mul(2)?", "den.checked_mul(3)?"),
    ("uncapped", "num / den", "den / num"),
    ("uncapped", "*value < u128::from(cap)", "*value <= u128::from(cap)"),
    ("uncapped", "Millis::try_from(value)", "Millis::try_from(cap)"),
    ("levelCap", "if t_base == 0", "if t_base == 1"),
    ("levelCap", ".count()", ".skip(1).count()"),
    ("viewTimeout", "try_from(level)", "try_from(level.saturating_add(1))"),
    ("viewTimeout", ".unwrap_or(t_max_eff)", ".unwrap_or(t_base)"),
    ("timeoutAt", "self.t_base, self.t_max_eff", "self.t_max_eff, self.t_base"),
    ("instanceTimeout", "self.level(view)", "self.level(0)"),
    ("allowance", "saturating_add(build_timeout)", "wrapping_add(build_timeout)"),
    ("anchorFormula", "entered.min(", "entered.max("),
    ("anchor", "self.t_enter,", "self.now,"),
    ("deadline", "anchor.saturating_add(", "anchor.wrapping_add("),
    ("eligible", "t >= self.view", "t > self.view"),
    ("tick", "self.view_deadline().is_some_and(|t| self.now >= t)",
     "self.view_deadline().is_some_and(|t| self.now > t)"),
    ("tick", "self.sign_timeout(self.view);", "self.sign_timeout(self.view + 1);"),
])
def test_changed_timeout_decisions_are_rejected(gate, correspondence, key, before, after):
    methods, rules = correspondence
    changed = replace_once(methods[key], before, after)
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.match_rust_tokens({key: changed}, {key: rules[key]}, gate.ROOT)


def test_earlier_view_timeout_branch_is_rejected(gate, correspondence):
    methods, rules = correspondence
    tick = methods["tick"]
    start = tick.index("if self.view_deadline()")
    end = tick.index("}", start) + 1
    branch = tick[start:end]
    moved = replace_once(tick, branch, "")
    moved = replace_once(moved, "self.build_tick();", branch + "\nself.build_tick();")
    with pytest.raises(ValueError, match="Rust items differ"):
        gate.match_rust_tokens({"tick": moved}, {"tick": rules["tick"]}, gate.ROOT)


@pytest.mark.parametrize(("path", "before", "after"), [
    ("lib.rs", "pub mod pacemaker;", '#[path = "other.rs"] pub mod pacemaker;'),
    ("types.rs", "pub type Millis = u64;", "pub type Millis = u32;"),
    ("machine/mod.rs", "mod timers;", "#[cfg(test)] mod timers;"),
    ("pacemaker.rs", "fn uncapped_timeouts(", "#[cfg(test)] fn uncapped_timeouts("),
    ("pacemaker.rs", "impl Pacemaker {", "impl DifferentPacemaker {"),
    ("pacemaker.rs", "pub fn new(local:", "#[cfg(test)] pub fn new(local:"),
    ("machine/timers.rs", "impl Core {", "impl DifferentCore {"),
])
def test_unconditional_owners_and_millis_type(gate, tmp_path, path, before, after):
    for file in ["lib.rs", "types.rs", "pacemaker.rs", "machine/mod.rs", "machine/timers.rs"]:
        text = (gate.CRATE / file).read_text()
        destination = tmp_path / file
        destination.parent.mkdir(parents=True, exist_ok=True)
        destination.write_text(replace_once(text, before, after) if file == path else text)
    with pytest.raises(ValueError):
        gate.sources(tmp_path)
