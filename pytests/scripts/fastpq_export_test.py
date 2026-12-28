"""Regression tests for the FASTPQ dependency export gate."""

import json
import re
import subprocess
import sys
from pathlib import Path

import pytest

CHECK = Path(__file__).resolve().parents[2] / "formal/fastpq_ark/check_export.py"
HEADER = [
    {"meta": {}},
    {"in": 1, "str": {"pre": 0, "str": "Quot"}},
    {"in": 2, "str": {"pre": 1, "str": "sound"}},
    {"axiom": {"name": 2}},
    {"in": 3, "str": {"pre": 0, "str": "Result"}},
    {"thm": {"name": 3}},
]


def run_export(tmp_path, roots, records):
    path = tmp_path / "proofs.ndjson"
    path.write_text("".join(json.dumps(r) + "\n" for r in records), encoding="utf-8")
    return subprocess.run(
        [sys.executable, "-B", str(CHECK), str(path), *roots],
        text=True,
        capture_output=True,
        check=False,
    )


def test_all_roots_required(tmp_path):
    assert run_export(tmp_path, ["Result"], HEADER).returncode == 0
    assert run_export(tmp_path, [], HEADER).returncode != 0
    for invalid in [["Result", "Missing"], ["Quot.sound"]]:
        result = run_export(tmp_path, invalid, HEADER)
        assert result.returncode != 0
        assert "missing theorem" in result.stderr


def test_export_covers_the_lean_axiom_audit():
    """Every theorem in the Lean audit must reach the empty-kernel replay."""
    verified = CHECK.with_name("Verified.lean").read_text(encoding="utf-8")
    script = CHECK.with_name("check.sh").read_text(encoding="utf-8")
    audit = verified.split("for name in [", 1)[1].split("] do", 1)[0]
    audited = {"Fastpq.Security." + n for n in re.findall(r"``([\w.]+)", audit)}
    exported = script.split("roots=(", 1)[1].split(")", 1)[0].split()
    assert "Fastpq.Security.Curve.proved" in audited
    assert set(exported) == audited
    assert len(exported) == len(audited)


@pytest.mark.parametrize(
    "name",
    [
        {"str": {"pre": 0, "str": "Quot.sound"}},
        {"str": {"pre": 0, "str": "other"}},
        {"num": {"pre": 1, "i": 42}},
    ],
)
def test_axiom_uses_exact_name_components(tmp_path, name):
    result = run_export(
        tmp_path, ["Result"], HEADER + [{"in": 4, **name}, {"axiom": {"name": 4}}]
    )
    assert result.returncode != 0
    assert "unexpected axiom" in result.stderr


def test_supplementary_exports_cover_audit():
    """All supplementary modules must be replayed with all audited roots."""
    script = CHECK.with_name("check.sh").read_text(encoding="utf-8")
    commands = script.replace("\\\n", " ").splitlines()
    calls = [line.split() for line in commands if line.startswith("replay_roots ")]
    assert calls[0] == ["replay_roots", "Verified", '"${roots[@]}"']
    assert [call[1] for call in calls[1:-5]] == [
        "Fastpq.Security.TraceAcceptance",
        "Fastpq.Security.RawProjector",
        "Fastpq.Security.CompiledVerifier",
        "Fastpq.Security.ObserverRouting",
        "Fastpq.Security.Implementation",
        "Fastpq.Security.NoritoScopeOrder",
        "Fastpq.Security.MirChecked",
        "Fastpq.Security.ExecutionPath",
        "Fastpq.Security.AdmittedGame",
        "Fastpq.Security.ReturnedPayment",
    ]
    modules = ("CompiledBounds", "Linked", "Machine", "Authorized", "Authenticated")
    for module, call in zip(modules, calls[-5:], strict=True):
        combined = CHECK.with_name(module + ".lean").read_text(encoding="utf-8")
        bounds = re.findall(rf"^#print axioms ({module}[.][a-z_]+)$", combined, re.M)
        endpoints = ("classical", "quantum") if module in ("Machine", "Authorized") else ("classical", "quantum", "coherent")
        if module == "Authenticated":
            endpoints = ("resource_event", "classical", "quantum")
        assert bounds == [f"{module}.{name}" for name in endpoints]
        assert call == ["replay_roots", module, *["Fastpq.Security." + n for n in bounds]]
    audit = (CHECK.parents[1] / "lean/tools/FastpqSecurityAudit.lean").read_text(encoding="utf-8")
    extra = audit.split("-- Acceptance for all allowed callback orders", 1)[1]
    expected = ["Fastpq.Security." + n for n in re.findall(r"^#print axioms ([\w.]+)$", extra, re.M)]
    assert len(expected) == len(set(expected)) == 931
    assert [name for call in calls[1:-5] for name in call[2:]] == expected


def test_checked_payment_exports_every_joint_theorem():
    """Keep the signed-input game and both bounds in the empty-kernel replay."""
    source = CHECK.with_name("CheckedPayment.lean").read_text(encoding="utf-8")
    runner = CHECK.with_name("check_payment.sh").read_text(encoding="utf-8")
    names = re.findall(r"^theorem (\w+) ", source, re.M)
    assert names == ["executed", "witness", "linked", "subset", "play_le", "classical", "quantum"]
    roots = ["Fastpq.Security.CheckedPayment." + name for name in names]
    for check in ("#check", "#print axioms"):
        assert re.findall(rf"^{check} ([\w.]+)$", source, re.M) == roots
    assert f"for name in {' '.join(names)}; do" in runner
    assert 'roots+=("Fastpq.Security.CheckedPayment.$name")' in runner
    commands = [
        'leanexport CheckedPayment -- "${roots[@]}" > "$evidence"',
        'python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"',
        'leanchecker --from-export "$evidence"',
    ]
    positions = [runner.index(command) for command in commands]
    assert positions == sorted(positions)


def test_retained_payment_exports_and_import_order():
    """Build each dependency before use and replay every single-heap root."""
    runner = CHECK.with_name("check_payment.sh").read_text(encoding="utf-8")
    source = CHECK.with_name("RetainedPayment.lean").read_text(encoding="utf-8")
    modules = runner.split("modules=(", 1)[1].split(")", 1)[0].split()
    tools = CHECK.parents[1] / "lean/tools"
    seen = set()
    for name in modules:
        body = (tools / f"Fastpq{name}.lean").read_text(encoding="utf-8")
        assert set(re.findall(r"^import Fastpq(\w+)$", body, re.M)) <= seen
        assert name not in seen
        seen.add(name)
    assert set(re.findall(r"^import Fastpq(\w+)$", source, re.M)) <= seen
    names = re.findall(r"^theorem (\w+) ", source, re.M)
    assert names == ["projected", "authorized", "storage"]
    roots = ["Fastpq.Security.RetainedPayment." + name for name in names]
    for check in ("#check", "#print axioms"):
        assert re.findall(rf"^{check} ([\w.]+)$", source, re.M) == roots
    tail = runner.split('mv "$evidence" "$work/results/CheckedPayment.ndjson"', 1)[1]
    commands = [
        'leanchecker -v RetainedPayment',
        f"for name in {' '.join(names)}; do",
        'roots+=("Fastpq.Security.RetainedPayment.$name")',
        'leanexport RetainedPayment -- "${roots[@]}" > "$evidence"',
        'python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"',
        'leanchecker --from-export "$evidence"',
        'mv "$evidence" "$work/results/RetainedPayment.ndjson"',
    ]
    positions = [tail.index(command) for command in commands]
    assert positions == sorted(positions)


def test_constructed_payment_uses_checked_imports_and_exports_every_root():
    """Check the producer and Fiat dependencies and the final root list."""
    runner = CHECK.with_name("check_payment.sh").read_text(encoding="utf-8")
    source = CHECK.with_name("ConstructedPayment.lean").read_text(encoding="utf-8")
    modules = runner.split("modules=(", 1)[1].split(")", 1)[0].split()
    assert set(re.findall(r"^import Fastpq(\w+)$", source, re.M)) <= set(modules)
    assert 'fastpq_fiat_source.py" --check' in runner
    assert 'fastpq_local_records.py" --compare' in runner
    names = re.findall(r"^theorem (\w+) ", source, re.M)
    assert names == ["exact_result", "returned", "authorized", "storage"]
    roots = ["Fastpq.Security.ConstructedPayment." + name for name in names]
    for check in ("#check", "#print axioms"):
        assert re.findall(rf"^{check} ([\w.]+)$", source, re.M) == roots
    tail = runner.split('mv "$evidence" "$work/results/RetainedPayment.ndjson"', 1)[1]
    commands = [
        'leanchecker -v ConstructedPayment',
        f"for name in {' '.join(names)}; do",
        'roots+=("Fastpq.Security.ConstructedPayment.$name")',
        'leanexport ConstructedPayment -- "${roots[@]}" > "$evidence"',
        'python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"',
        'leanchecker --from-export "$evidence"',
        'mv "$evidence" "$work/results/ConstructedPayment.ndjson"',
    ]
    positions = [tail.index(command) for command in commands]
    assert positions == sorted(positions)


def test_file_backed_callers_and_manifest_payment_are_exported():
    """The ledger and probability claims must pass the same kernel gate."""
    runner = CHECK.with_name("check_payment.sh").read_text(encoding="utf-8")
    modules = runner.split("modules=(", 1)[1].split(")", 1)[0].split()
    assert {"BundleAdmission", "BundleCapture", "StrictSource", "PlanResidual", "ManifestIdentity"} <= set(modules)
    assert {"IteratorBatch", "IteratorSource", "IteratorOrigin", "IteratorLayout",
            "IteratorLoop", "LedgerReveal", "LedgerSource", "IteratorRoute"} <= set(modules)
    assert {"IteratorExports", "IteratorOwner", "SealedRecord", "SealedView",
            "IteratorExecution", "IteratorFlat", "IteratorRefinement", "IteratorSelected",
            "FieldDebit", "TransactionFields", "TransactionSpans", "ResolvedAuthority"} <= set(modules)
    assert {"IteratorMapping", "MappedSelection", "TransactionBodies", "PayloadValues",
            "SignatureCursor", "SignedFields", "SignatureCharge", "ChargedPayment",
            "ChargedSelection", "SignatureCursorReplay", "TransactionFieldsReplay"} <= set(modules)
    assert {"AccountSlice", "PaymentScalars", "WitnessCharge", "PaymentChildren", "PaymentWalk",
            "IteratorStop", "IteratorContinuity", "IteratorProcess", "ProcessContinuity",
            "PaymentEvidence", "PaymentExecution", "AuthorityReplay", "CompoundDebit",
            "RecordDebit", "PaymentBill", "IteratorFixups", "ProcessPlacement",
            "LocatedPayment", "PaymentAccounting", "PaymentRefinement",
            "InstructionShape", "InstructionDebit", "InstructionLimits", "FeeDebit",
            "MetadataDebit", "ComputedPayment", "PaymentSchedule",
            "PaymentAuthorization", "RouteHint", "GrantLookup", "GrantRendering",
            "GrantCapacity", "RoutedDebit", "RoutedPayment", "IteratorPlacement",
            "IteratorCached", "BoundPayment"} <= set(modules)
    bound = runner.split('mv "$evidence" "$work/results/BudgetPayment.ndjson"', 1)[1]
    assert "BoundPayment.submitted RoutedPayment.submitted RoutedPayment.gate" in bound
    assert "RoutedDebit.user_iff RoutedDebit.refused IteratorPlacement.pair IteratorCached.cached" in bound
    commands = [
        'leanexport FastpqBoundPayment -- "${roots[@]}" > "$evidence"',
        'python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"',
        'leanchecker --from-export "$evidence"',
        'mv "$evidence" "$work/results/FastpqBoundPayment.ndjson"',
    ]
    positions = [bound.index(command) for command in commands]
    assert positions == sorted(positions)
    assert 'fastpq_routed_authority.py"' in runner
    assert 'for name in TransferAuthority TransferBridge LedgerPayment PlanPayment; do' in runner
    assert 'lake build Iroha.Isi.Asset.NumericTransfer' in runner
    assert 'lean "$src/tools/FastpqRoutedReplay.lean" > "$build/routed.txt"' in runner
    assert 'cmp "$build/routed.txt" "$(dirname "$FASTPQ_ROUTED_ROWS")/routed-rust.txt"' in runner
    assert 'fastpq_child_costs.py" --deps "$FASTPQ_REVEAL_DEPS"' in runner
    assert 'lean "$src/tools/FastpqChildCostsReplay.lean" > "$build/child.tsv"' in runner
    assert 'cmp "$build/child-returns.tsv" "$FASTPQ_CHILD_COSTS/child-whole.txt"' in runner
    assert 'fastpq_authority_replay.py" --deps "$FASTPQ_REVEAL_DEPS"' in runner
    assert 'fastpq_payment_budget.py" --deps "$FASTPQ_REVEAL_DEPS"' in runner
    assert 'lean "$src/tools/FastpqPaymentBudget.lean" > "$build/budget.tsv"' in runner
    assert 'cmp "$build/budget.tsv" "$FASTPQ_PAYMENT_BUDGET/whole.txt"' in runner
    assert 'fastpq_signature_cursor.py" --deps "$FASTPQ_REVEAL_DEPS"' in runner
    assert 'fastpq_transaction_fields.py"' in runner
    assert 'lean "$src/tools/FastpqIteratorFixupsReplay.lean"' in runner
    assert 'lean "$src/tools/FastpqChargedExample.lean"' in runner
    assert 'lean "$src/tools/FastpqIteratorOwnerReplay.lean"' in runner
    assert 'fastpq_sealed_record.py" --deps "$FASTPQ_REVEAL_DEPS"' in runner
    assert 'lean "$src/tools/FastpqLedgerRevealReplay.lean"' in runner
    assert 'lean "$src/tools/FastpqIteratorWireReplay.lean"' in runner
    assert 'fastpq_iterator_preflight.py"' in runner
    assert 'fastpq_strict_source.py" --check' in runner
    assert 'fastpq_manifest_replay.py" --compare' in runner
    assert 'lean "$src/tools/FastpqResidualReplay.lean"' in runner
    previous = "ConstructedPayment"
    for module, expected in (
        ("ManifestPayment", [
            "exact_result", "checked", "authorized", "manifest", "witness",
            "returned", "subset", "play_le", "classical", "quantum",
        ]),
        ("BundlePayment", ["projected", "witness", "subset", "play_le", "classical", "quantum"]),
        ("IteratorPayment", [
            "projected", "authorized", "witness", "batch_admitted", "batch_witness",
            "subset", "play_le", "classical", "quantum",
        ]),
        ("ProviderPayment", [
            "projected", "authorized", "witness", "subset", "play_le", "classical", "quantum",
        ]),
        ("BudgetPayment", [
            "projected", "authorized", "witness", "subset", "play_le", "classical", "quantum",
        ]),
    ):
        source = CHECK.with_name(f"{module}.lean").read_text(encoding="utf-8")
        assert f"import {previous}\n" in source
        assert set(re.findall(r"^import Fastpq(\w+)$", source, re.M)) <= set(modules)
        names = re.findall(r"^theorem (\w+) ", source, re.M)
        assert names == expected
        roots = [f"Fastpq.Security.{module}.{name}" for name in names]
        for check in ("#check", "#print axioms"):
            assert re.findall(rf"^{check} ([\w.]+)$", source, re.M) == roots
        tail = runner.split(f'mv "$evidence" "$work/results/{previous}.ndjson"', 1)[1]
        commands = [
            f'leanchecker -v {module}',
            f"for name in {' '.join(names)}; do",
            f'roots+=("Fastpq.Security.{module}.$name")',
            f'leanexport {module} -- "${{roots[@]}}" > "$evidence"',
            'python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"',
            'leanchecker --from-export "$evidence"',
            f'mv "$evidence" "$work/results/{module}.ndjson"',
        ]
        positions = [tail.index(command) for command in commands]
        assert positions == sorted(positions)
        previous = module


@pytest.mark.parametrize("mode", ["--standalone", "ark"])
def test_payment_runner_requires_ledger_before_build(tmp_path, monkeypatch, mode):
    """Resolve a relative ledger location before switching projects and require every tool."""
    for directory in ("source", "ark/combined", "ledger/tools", "ledger/Iroha/Isi/Asset"):
        (tmp_path / directory).mkdir(parents=True)
    monkeypatch.setenv("FASTPQ_LEDGER_PROJECT", "ledger")
    files = ["Iroha/Isi/Asset/NumericTransfer.lean"]
    files.extend(f"tools/Fastpq{name}.lean" for name in
                 ("TransferAuthority", "TransferBridge", "LedgerPayment", "PlanPayment"))
    for file in files:
        proc = subprocess.run(
            ["bash", str(CHECK.with_name("check_payment.sh")), mode, "source"],
            cwd=tmp_path, capture_output=True, text=True, check=False,
        )
        assert proc.returncode == 2 and f"/ledger/{file}" in proc.stderr
        (tmp_path / "ledger" / file).touch()


def test_plan_bounds_check_registered_handler_and_generated_paths():
    """Replay the registered ISI and export the ledger-specific events."""
    runner = CHECK.with_name("check_payment.sh").read_text(encoding="utf-8")
    modules = runner.split("modules=(", 1)[1].split(")", 1)[0].split()
    assert {"PortKey", "FundedLeaf", "FundedPair", "FundedUnits", "FundedIntervals",
            "FundedDictionary", "FundedStart", "FundedOrder", "FundedSelection",
            "FundedStatement", "FundedCharge"} <= set(modules)
    assert 'fastpq_funded_paths.py"' in runner
    assert 'fastpq_port_replay.py" --deps "$FASTPQ_PORT_DEPS"' in runner
    assert 'cmp "$build/port.txt" "$FASTPQ_FUNDED_FIXTURES/port-rust.txt"' in runner
    plan = CHECK.with_name("PlanBounds.lean").read_text(encoding="utf-8")
    names = re.findall(r"^theorem (\w+) ", plan, re.M)
    assert names == ["executed", "witness", "subset", "play_le", "classical", "quantum",
                     "produced", "authenticated", "tape_witness", "tape_event", "retained",
                     "archived", "archive_witness", "archive_event",
                     "materialized", "materialized_witness", "materialized_event"]
    assert "PlanPayment.principal" in plan and "FundedRuntime.prepared" in plan
    assert "FundedRuntime.Allocated" in plan
    assert {"FundedTree", "FundedWalk", "FundedRuntime", "FundedRebalance",
            "FundedStorage", "FundedWindow", "FundedIndex", "FundedInsert", "FundedRemove",
            "FundedIndexed", "FundedExecution", "FundedBatch", "FundedMemory",
            "FundedCell", "FundedPointers", "FundedBytes", "FundedSort", "FundedRuns",
            "FundedRanks", "FundedRows", "FundedKey", "FundedScales", "ScaleCursor",
            "ScaleSearch", "FundedHistory", "FundedTape", "FundedSlice", "FundedPositions",
            "ScaleAssets", "FundedDecimal", "FundedTrace", "FundedOrigin", "FundedBinding",
            "FundedAuthority", "IteratorRetention", "TapeInput", "EffectQuantity",
            "EffectContext", "EffectJournal", "EffectWire", "EffectTape", "UserPurpose",
            "ArchiveJournal", "ArchiveBinding", "ExactWriter", "EffectPublic",
            "TransitionWire", "TransitionRows", "TransitionStatement", "TransitionLimits",
            "TransitionStorage", "TransitionTree", "TransitionSerial", "TransitionMaterial",
            "TransitionReceipt"} <= set(modules)
    assert "IteratorRetention.loaded" in plan and "PlanPayment.submitted" in plan
    assert "FundedAuthority.selected signed" in plan
    assert "FundedBinding.signed" in plan and "FundedBinding.checked" in plan
    assert 'cmp "$build/tape-$case.tsv" "$FASTPQ_FUNDED_FIXTURES/tape-$case-rows.tsv"' in runner
    assert 'scripts/formal/fastpq_tape_replay.py"' in runner
    assert 'scripts/formal/fastpq_journal_replay.py"' in runner
    assert 'cmp "$build/journal-$case.tsv" "$FASTPQ_FUNDED_FIXTURES/journal-$case-rows.tsv"' in runner
    assert 'scripts/formal/fastpq_transition_replay.py"' in runner
    assert 'cmp "$build/transition-$case.tsv" "$FASTPQ_FUNDED_FIXTURES/transition-$case-rows.tsv"' in runner
    assert "TransitionReceipt.exact_segment" in plan and "TransitionReceipt.updates" in plan
    assert "ArchiveBinding.accepted" in plan and "UserPurpose.selected" in plan
    assert "SignedAmount.bound" in plan and runner.count("leanchecker FastpqSignedAmount") == 2
    assert "FundedBatch.allocated made hold" in plan and "Indexed i.census" in plan
    assert 'cmp "$build/indexed.txt" "$FASTPQ_FUNDED_FIXTURES/funded-tree-rust.txt"' in runner
    for n, module in enumerate(modules):
        if module.startswith(("Funded", "Scale", "Transition")):
            src = CHECK.parent.parent / "lean" / "tools" / f"Fastpq{module}.lean"
            imports = re.findall(r"^import Fastpq(\w+)$", src.read_text(encoding="utf-8"), re.M)
            assert set(imports) <= set(modules[:n])
    for key in ("tree", "slots"):
        assert f'cmp "$build/{key}.txt" "$FASTPQ_FUNDED_FIXTURES/funded-{key}-rust.txt"' in runner
    for check in ("#check", "#print axioms"):
        assert re.findall(rf"^{check} ([\w.]+)$", plan, re.M) == [
            "Fastpq.Security.PlanBounds." + name for name in names
        ]
    tail = runner.split('mv "$evidence" "$work/results/FastpqBoundPayment.ndjson"', 1)[1]
    commands = [
        'patch -s -F 0 -p1 < "$here/ledger436.patch"',
        'lake build Iroha.Isi.Asset.NumericTransfer',
        'lean --root="$stage/tools" -o "$build/$m.olean" "$stage/tools/$m.lean"',
        'leanchecker "$m"',
        'leanchecker -v PlanBounds',
        f"for name in {' '.join(names)}; do",
        'roots+=("Fastpq.Security.PlanBounds.$name")',
        'leanexport PlanBounds -- "${roots[@]}" > "$evidence"',
        'python3 -B "$here/check_export.py" "$evidence" "${roots[@]}"',
        'leanchecker --from-export "$evidence"',
        'mv "$evidence" "$work/results/PlanBounds.ndjson"',
    ]
    positions = [tail.index(command) for command in commands]
    assert positions == sorted(positions)
