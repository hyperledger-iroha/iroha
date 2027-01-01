"""Check source coupling of obligation expiry, capture aggregation and scoped execution."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture(scope="module")
def gate():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("parliament_obligation_refinement")


@pytest.mark.parametrize(("name", "old", "new", "supported"), [
    ("live", "now_ms < self.expires_ms", "now_ms <= self.expires_ms", True),
    ("live", ".any(|effect|", ".all(|effect|", True),
    ("census", "captures.push((record.capture.clone(), 1))", "captures.clear()", False),
    ("counted", "registry::live_captures(world, now_ms)", "registry::live_captures(world, 0)", False),
    ("empty", "&& self.registered.is_empty()", "", False),
    ("empty", "!self.economics", "true", False),
    ("stranded", "if live.economics", "if false", False),
    ("stranded", "successor, published, &live.registered", "predecessor, published, &live.registered", False),
    ("gap", "capture.broken_by(predecessor, &context, published)", "capture.broken_by(predecessor, successor, published)", False),
    ("context_entry", "&mut OrdinaryStorage", "&mut OtherStorage", False),
    ("ordinary_storage", "Ok(Vec::with_capacity(len))", "Err(ObligationError::TooWide)", False),
    ("native_start", "arrays.checked_add(wires)", "arrays.checked_sub(wires)", False),
    ("native_storage", "NativeAmxAdmissionError::from(error).into()", "super::refused(error)", False),
    ("native_storage", "self.start(4, bindings)", "self.start(3, bindings)", False),
    ("native_storage", "values.try_reserve_exact(len)", "values.try_reserve_exact(0)", False),
    ("native_storage", "requested_bytes: layout.size()", "requested_bytes: 0", False),
    ("native_context", "definitions, &mut storage", "definitions, &mut OtherStorage", False),
    ("native_buffer_error", "Self::Admission(error)", "Self::Invalid(error.to_string())", False),
    ("native_instruction", "tx.arm_local_storage_refusal", "tx.ignore_refusal", False),
    ("native_finalizer", "Self::Graph(original)", "Self::Record(original)", False),
    ("context", "self.selection_closure(lookup, storage)?", "self.closure(lookup)?", False),
    ("context", "storage.begin(binding_count)?", "storage.begin(0)?", False),
    ("context", "bytes.extend_from_slice(interface.wire_id.as_bytes())", "bytes.clear()", False),
    ("context", "current.installed_storage.binary_search(id).is_err()", "current.installed_storage.binary_search(id).is_ok()", True),
    ("broken", "bound.implementation != captured", "bound.implementation == captured", True),
    ("implementation", "binding(&self.nested, wire_id)", "binding(&self.terminal, wire_id)", False),
    ("binding", "binding.wire_id.as_str().cmp(wire_id)", "wire_id.cmp(binding.wire_id.as_str())", False),
    ("executes", "retained && !disabled", "retained || !disabled", False),
    ("selection_ids", "ids.as_slice().binary_search(id).is_ok()", "true", False),
    ("push_dependency", "replacement.push_reserved(existing);", "", False),
    ("discover_dependency", "seen.as_slice()[start..end]", "seen.as_slice()[..end]", False),
    ("discover_dependency", "seen.as_mut_slice()[start..].sort_unstable();", "", False),
    ("walk_dependencies", ".chain(self.default_implementation)", "", False),
    ("walk_dependencies", "descriptor.typed_dependencies()", "descriptor.untyped_dependencies()", False),
    ("selection_closure", "self.extend_closure(lookup, &mut seen, (budget, refused))?;", "", False),
    ("extend_closure", "ids.as_mut_slice().sort_unstable();", "", False),
    ("extend_closure", "push_dependency(pending, id, budget).map_err(refused)?;", "", False),
    ("closure", "if closure.insert(id)", "if !closure.insert(id)", False),
])
def test_observed_rule_mutation(gate, name, old, new, supported):
    items = gate.sources()
    assert items[name].count(old) == 1
    items[name] = items[name].replace(old, new)
    if supported:
        assert gate.generate(items) != gate.OUTPUT.read_text()
    else:
        with pytest.raises(subprocess.CalledProcessError):
            gate.generate(items)
