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
    assert runner.count(
        "for name in TransferAuthority TransferBridge DirectTransfer LedgerPayment PlanPayment DispatchMir TransferDispatch InitialPermission InitialGate; do"
    ) == 3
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
                 ("TransferAuthority", "TransferBridge", "DirectTransfer", "LedgerPayment", "PlanPayment",
                  "DispatchMir", "TransferDispatch", "InitialPermission", "InitialGate"))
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
                     "materialized", "materialized_witness", "materialized_event",
                     "captured", "captured_witness", "captured_event"]
    assert "PlanPayment.principal" in plan and "FundedRuntime.prepared" in plan
    assert "import FastpqTransferDispatch" in plan
    assert len(re.findall(r"^ *check_dispatch_mir$", runner, re.M)) == 2
    assert 'FastpqDispatchMirReplay.lean" > "$build/dispatch.txt"' in runner
    assert 'cmp "$build/dispatch.txt" "$here/../lean/tools/FastpqDispatchMir.txt"' in runner
    assert 'fastpq_transfer_dispatch_mir.py"' in runner
    assert 'FastpqInitialGateReplay.lean" > "$build/gate.txt"' in runner
    assert 'cmp "$build/gate.txt" "$here/../lean/tools/FastpqInitialGate.txt"' in runner
    replay = 'FastpqDispatchScopeReplay.lean" > "$build/scope.txt"'
    compare = '--mir "$mir" --lean "$build/dispatch.txt" --gate "$build/gate.txt" --scope "$build/scope.txt"'
    assert runner.index("for name in DispatchBorrow ") < runner.index(replay) < runner.index(compare)
    assert "InitialGate.Verified" in plan and "InitialGate.verified bound" in plan
    assert 'leanchecker FastpqDispatchNative' in runner
    assert 'leanchecker FastpqDispatchLink' in runner
    assert 'fastpq_dispatch_native.py" "${native[@]}"' in runner
    assert 'native+=(--rlib "$FASTPQ_DISPATCH_RLIB")' in runner
    assert 'fastpq_dispatch_caller.py" "${native[@]}"' in runner
    assert 'local native=(--check)' in runner
    assert 'fastpq_dispatch_unwind.py" "${native[@]}"' in runner
    assert 'fastpq_dispatch_iterator.py" "${iterator[@]}"' in runner
    assert 'fastpq_dispatch_provider.py" "${provider[@]}"' in runner
    assert 'provider+=(--deps "$FASTPQ_DISPATCH_PROVIDER_DEPS")' in runner
    assert 'iterator+=(--rlib "$FASTPQ_DISPATCH_ITERATOR_RLIB" --core-rlib' in runner
    assert 'leanchecker -v "$mod"' in runner
    tools = ("DispatchBorrow", "DispatchCopy", "DispatchCaller", "DispatchCapture", "DispatchPages",
             "DispatchUnwind", "DispatchTransit", "DispatchPacket", "DispatchResult", "DispatchPanic",
             "DispatchOutcome", "DispatchScope",
             "DispatchHandoff", "DispatchResume", "DispatchLifecycle", "DispatchIterator",
             "DispatchFee", "DispatchConstructor", "DispatchFootprint", "DispatchFeeMir", "DispatchMeter", "DispatchOrigin",
             "DispatchOriginWords", "DispatchOriginLayout", "DispatchSelect", "DispatchJournal",
             "DispatchDecision", "DispatchProvenance", "DispatchGuardWords", "DispatchProviderWords",
             "DispatchOptions", "DispatchSlice", "DispatchFlags", "DispatchSlot",
             "DispatchGuardFrame", "DispatchDigestWords", "DispatchIdentity",
             "DispatchCompare", "DispatchDigest", "DispatchGuards", "DispatchMemoWords",
             "DispatchMemo", "DispatchExpectWords", "DispatchWarm", "DispatchAtomicWords",
             "DispatchWriterWords", "DispatchAtomic", "DispatchWriter", "DispatchPublishLink",
             "DispatchPublication", "DispatchAcquire", "DispatchCache", "DispatchLookup",
             "DispatchLanes", "DispatchMemcmpWords", "DispatchMemcmpCore", "DispatchMemcmpLink",
             "DispatchMemcmpBranches", "DispatchMemcmpCPU", "DispatchMemcmp", "DispatchMemcmpLayout",
             "DispatchMemcmpProcess", "DispatchMemcmpStub", "DispatchMemcmpCall", "DispatchMemcmpOption",
             "DispatchMemcmpImage", "DispatchMemcmpFrame", "DispatchMemcmpSelection", "DispatchNetwork",
             "DispatchOrder", "DispatchFreeze", "DispatchReceipt", "DispatchValidation", "DispatchAdmission",
             "DispatchRetention", "DispatchQuarantine")
    loop = runner.split("for name in DispatchBorrow ", 1)[1].split("; do", 1)[0]
    assert tuple(loop.replace(chr(92), " ").split()) == tools[1:]
    assert '  check_dispatch_sites' in runner
    assert 'leanchecker -v FastpqDispatchSites' in runner
    assert runner.index("leanchecker -v FastpqDispatchSites") < runner.index("FastpqDispatchImage.lean") \
        < runner.index("leanchecker -v FastpqDispatchImage")
    assert 'FastpqDispatchSitesReplay.lean" > "$build/dispatch-sites.txt"' in runner
    assert 'fastpq_dispatch_sites.py"' in runner and '--lean "$build/dispatch-sites.txt"' in runner
    assert "import FastpqDispatchMeter" in plan and "DispatchMeter.Verified" in plan
    assert "DispatchMeter.verified seen.signed seen.call native" in plan
    assert "DispatchOrigin.Verified i.request.signedBytes d" in plan
    assert "DispatchOrigin.verified seen.signed seen.call" in plan
    assert "import FastpqDispatchProvenance" in plan
    assert "DispatchProvenance.Verified i.request.signedBytes d i.initial r.finalWorld" in plan
    assert "DispatchProvenance.verified seen.signed seen.call native" in plan
    assert "import FastpqDispatchGuards" in plan
    assert "DispatchGuards.Verified i.request.signedBytes d i.initial r.finalWorld" in plan
    assert "DispatchGuards.verified seen.call provenance" in plan
    assert "DispatchIdentity.identity profile p h raw f calls" in plan
    assert 'fastpq_dispatch_digest.py" "${digest[@]}"' in runner
    assert 'fastpq_dispatch_memo.py" "${digest[@]}"' in runner
    assert 'fastpq_dispatch_expect.py" "${digest[@]}"' in runner
    assert 'fastpq_dispatch_writer.py" "${provider[@]}"' in runner
    assert 'fastpq_dispatch_atomic.py" "${atomic[@]}"' in runner
    assert 'fastpq_dispatch_memcmp.py" "${memcmp[@]}"' in runner
    assert 'local memcmp=(--check)' in runner and 'memcmp+=(--live --llvm)' in runner
    assert 'atomic+=(--stdlib "$FASTPQ_DISPATCH_STDLIB")' in runner
    assert len(re.findall(r"leanchecker FastpqExecutorMemo\n *check_dispatch_mir\n", runner)) == 2
    storage = CHECK.with_name("PlanStorage.lean").read_text(encoding="utf-8")
    assert "import FastpqDispatchGuardFrame" in storage
    frame = (CHECK.parent.parent / "lean/tools/FastpqDispatchGuardFrame.lean").read_text(encoding="utf-8")
    assert "import FastpqDispatchFootprint" in frame
    assert "PlanBounds.captured_witness" in storage
    assert runner.index("leanchecker -v PlanBounds") < runner.index(
        'lean -o "$build/PlanStorage.olean" PlanStorage.lean'
    ) < runner.index("leanchecker -v PlanStorage")
    publication = CHECK.with_name("PlanPublication.lean").read_text(encoding="utf-8")
    assert "import FastpqDispatchLookup" in publication
    assert "DispatchLookup.available d.tx.payloadBytes" in publication
    assert "PlanBounds.captured_witness" in publication
    assert "DispatchCache.selected trace source" in publication
    assert runner.index("leanchecker -v PlanBounds") < runner.index(
        'lean -o "$build/PlanPublication.olean" PlanPublication.lean'
    ) < runner.index("leanchecker -v PlanPublication") < runner.index("lean CheckPublication.lean")
    audit = CHECK.with_name("CheckPublication.lean").read_text(encoding="utf-8")
    assert "collectAxioms root" in audit and "value.getUsedConstants" in audit
    assert "info.value? (allowOpaque := true)" in audit
    for name in ("PlanBounds.captured_witness", "DispatchLookup.available", "DispatchCache.selected",
                 "DispatchAcquire.order_iff", "DispatchWriter.submitted", "DispatchWriter.taken"):
        assert f"``{name}" in audit
    assert runner.index("lean CheckPublication.lean") < runner.index(
        'lean -o "$build/PlanComparison.olean" PlanComparison.lean'
    ) < runner.index("leanchecker -v PlanComparison") < runner.index("lean CheckComparison.lean")
    comparison = CHECK.with_name("CheckComparison.lean").read_text(encoding="utf-8")
    assert "collectAxioms root" in comparison and "value.getUsedConstants" in comparison
    for name in ("PlanComparison.captured_witness", "PlanPublication.captured_witness",
                 "DispatchQuarantine.decision", "DispatchQuarantine.exactOrder", "DispatchRetention.retained",
                 "DispatchValidation.payloadDenied", "DispatchRetention.receipt",
                 "DispatchAdmission.selected", "DispatchAdmission.gate", "DispatchValidation.approved",
                 "DispatchReceipt.lookup_eq", "DispatchOrder.external", "DispatchFreeze.accepted",
                 "DispatchNetwork.located", "DispatchNetwork.writer", "DispatchMemcmpSelection.mounted",
                 "DispatchMemcmpOption.tested", "DispatchMemcmpCall.enters", "DispatchMemcmpStub.first",
                 "DispatchMemcmpFrame.agreement", "DispatchMemcmpBranches.called",
                 "DispatchMemcmpProcess.receipt", "DispatchMemcmp.executed"):
        assert f"``{name}" in comparison
    assert 'FastpqDispatchOriginReplay.lean" > "$build/origin.txt"' in runner
    assert 'fastpq_dispatch_origin.py"' in runner
    assert '--mir "$origin_mir" --lean "$build/origin.txt"' in runner
    assert 'fee_mir="${FASTPQ_DISPATCH_FEE_MIR:-}"' in runner
    assert 'if [[ -z "$fee_mir" && -n "${FASTPQ_FUNDED_FIXTURES:-}" && -f "$FASTPQ_FUNDED_FIXTURES/dispatch-fee.mir" ]]' in runner
    assert 'fee_mir="$FASTPQ_FUNDED_FIXTURES/dispatch-fee.mir"' in runner
    fee_replay = 'FastpqDispatchFeeMirReplay.lean" > "$build/fee.txt"'
    fee_cli = '--mir "$fee_mir" --lean "$build/fee.txt"'
    assert runner.index(fee_replay) < runner.index('fastpq_dispatch_fee_mir.py"') < runner.index(fee_cli)
    assert "DispatchSites.Verified" in plan and "DispatchSites.verified" in plan
    assert "DispatchNative.Verified" in plan
    assert "DispatchNative.verified bound seen.signed seen.call" in plan
    dispatch = (CHECK.parent.parent / "lean/tools/FastpqTransferDispatch.lean").read_text()
    assert "import FastpqDispatchMir" in dispatch
    assert "DispatchMir.invoke" in dispatch and "DispatchMir.ordinary" in dispatch
    assert "TransferDispatch.Bound" in plan and "TransferDispatch.bound" in plan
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
            "TransitionReceipt", "TransitionCapacity", "TransitionRefund", "TransitionAcquire",
            "BundlePC", "TransitionCaller", "WritePermits", "PermitMir", "WriteOrder", "WriteProjection",
            "CaptureLedger", "RemovalOrder", "CaptureEffects", "CaptureTrace", "CaptureGroup",
            "CaptureScope", "CaptureStamp", "CaptureBatch", "CaptureArchive",
            "CaptureProducer", "CapturePermit", "CaptureRuntime", "CaptureLoading"} <= set(modules)
    bundle_modules = {"BundleWindows", "BundleTrace", "BundleLimits", "BundleHandoff",
                      "BundleProcess", "BundleRootBytes", "BundleRootStore", "BundleRootVector",
                      "BundleRootCall", "BundleRootImage", "BundleProcessLoop"}
    assert bundle_modules <= set(modules)
    assert "BundleProcessLoop.Joint" in plan and "BundleProcessLoop.joined" in plan
    assert "IteratorRetention.loaded" in plan and "PlanPayment.submitted" in plan
    assert "FundedAuthority.selected signed" in plan
    assert "FundedBinding.signed" in plan and "FundedBinding.checked" in plan
    assert 'cmp "$build/tape-$case.tsv" "$FASTPQ_FUNDED_FIXTURES/tape-$case-rows.tsv"' in runner
    assert 'scripts/formal/fastpq_tape_replay.py"' in runner
    assert 'scripts/formal/fastpq_journal_replay.py"' in runner
    assert 'cmp "$build/journal-$case.tsv" "$FASTPQ_FUNDED_FIXTURES/journal-$case-rows.tsv"' in runner
    assert 'scripts/formal/fastpq_transition_replay.py"' in runner
    assert 'cmp "$build/transition-$case.tsv" "$FASTPQ_FUNDED_FIXTURES/transition-$case-rows.tsv"' in runner
    fixtures = runner.split('if [[ -n "${FASTPQ_FUNDED_FIXTURES:-}" ]]; then', 1)[1].split("\nfi", 1)[0]
    capture = [
        'FASTPQ_CORE_PORTS="$FASTPQ_FUNDED_FIXTURES/ports.tsv"',
        'FASTPQ_TAPE_INPUT="$FASTPQ_FUNDED_FIXTURES/tape-core-input.tsv"',
        'FASTPQ_JOURNAL_CONTEXT="$FASTPQ_FUNDED_FIXTURES/journal-core-context.tsv"',
        'FASTPQ_CORE_JOURNAL="$FASTPQ_FUNDED_FIXTURES/journal-core-rows.tsv"',
        'lean "$src/tools/FastpqCaptureReplay.lean" > "$build/ports.tsv"',
        'cmp "$build/ports.tsv" "$FASTPQ_FUNDED_FIXTURES/ports-normalized.tsv"',
    ]
    positions = [fixtures.index(command) for command in capture]
    assert positions == sorted(positions)
    replay = (CHECK.parents[1] / "lean/tools/FastpqCaptureReplay.lean").read_text(encoding="utf-8")
    assert set(re.findall(r"^import Fastpq(\w+)$", replay, re.M)) <= set(modules)
    assert 'cmp "$src/tools/FastpqPermitMir.lean" "$here/../lean/tools/FastpqPermitMir.lean"' in runner
    assert 'fastpq_permit_mir.py" "${permit_mir[@]}"' in runner
    assert 'fastpq_permit_native.py" "${permit_native[@]}"' in runner
    assert 'permit_mir+=(--mir "$FASTPQ_PERMIT_MIR")' in runner
    assert 'permit_native+=(--target-dir "$FASTPQ_PERMIT_TARGET")' in runner
    assert 'permit_mir=(--check)' in runner and 'permit_native=(--check)' in runner
    assert {"PermitRows", "PermitRowsGrant", "PermitQuantity", "PermitKey", "PermitNativeLink",
            "PermitNative", "PermitNativeLoad", "PermitExecution", "PermitBatch", "PermitDomain"} <= set(modules)
    for tool in ("ExecutorEntry", "ExecutorMemo"):
        assert runner.count(f"leanchecker Fastpq{tool}\n") == 2
    assert "ExecutorEntry.enter i.selected.initial.world i.request.signedBytes" in plan
    assert {"ShaArm", "ShaSoft", "ShaBlock", "ShaEngine", "ShaContext", "ShaGraviola",
            "ScalarWords", "ScalarLink", "ScalarMachine", "SignatureRoute"} <= set(modules)
    assert {"WideStack", "WideLink", "WideLimbs", "WideEstimate", "WideCode",
            "WideTrace", "WideMachine"} <= set(modules)
    route = (CHECK.parents[1] / "lean/tools/FastpqSignatureRoute.lean").read_text()
    assert {"AffineArgs", "AffineFrame", "AffineLink", "AffineNeg", "AffineMachine"} <= set(modules)
    assert {"ChallengeLink", "ContextStubs", "ContextFrame", "ContextUpdate", "ContextPad",
            "CompressCode", "CompressRound", "CompressLoop", "CompressMachine",
            "ChallengeProgram", "ContextLink", "ChallengeMachine", "ChallengeStack",
            "ChallengeInputs", "CompressTable", "ImportLink"} <= set(modules)
    exits = [
        "GroupText", "GroupReloc", "GroupLink", "ReturnSave", "ReturnFrame", "ReturnPoint",
        "GroupDecode", "GroupFlow", "GroupBase", "GroupScan", "GroupLookup", "GroupRecode",
        "KeyText", "BorrowedLink", "BorrowedKey", "ReturnMachine", "BorrowedCall",
        "GroupWords", "GroupProduct", "GroupSquare", "GroupLinear", "GroupFold", "GroupReduce",
        "GroupOps", "GroupBlocks", "GroupSites", "GroupPointBase", "GroupPoint", "GroupDouble",
        "GroupCurve", "GroupVariable", "GroupBuild", "GroupSchedule", "GroupArithmetic",
        "GroupPrime", "GroupFermat", "GroupCertificate", "GroupInverse", "GroupCalls",
        "GroupDecoded", "GroupAffine", "GroupWindows",
        "InvSteps", "InvMatrix", "InvPrecision", "InvPacked", "InvBlock", "InvRegisters", "InvBatch", "InvCombine",
        "InvSetup", "InvSplit", "InvCone", "InvTermination", "InvCode", "InvFold", "InvOperands",
        "InvLinear", "InvExtract", "InvSign", "InvResidue", "InvFinal", "InvLoop", "InvColumns", "InvMachine",
        "GroupPath",
        "GroupDigits", "GroupScalar", "GroupLaw", "GroupSummand", "GroupEquation",
        "KeyInput", "KeyProduct", "KeySchedule", "KeyRoot", "KeySquareBody", "KeySquare",
        "KeySignOps", "KeySign", "KeyStoreOps", "KeyStore", "KeyChain", "KeyMachine",
        "SignatureExit",
        "GuardText", "GuardLink", "GuardControl", "GuardImage", "GuardPoint", "GuardZero", "GuardCopy",
        "GuardMask", "GuardRows", "GuardScalar", "GuardCanonical", "GuardLoad", "GuardRead", "GuardConstants",
        "GuardRound", "GuardOps", "GuardSquare", "GuardMulOps", "GuardProduct", "GuardPower",
        "GuardPackOps", "GuardPack", "GuardCompare", "GuardCarry", "GuardInlineOps", "GuardInline", "GuardWiring", "GuardStack", "GuardField", "GuardDecision",
        "GuardSave", "GuardBorrow", "GuardBranch", "GuardDalekText", "GuardDalekLink", "GuardDalekStore", "GuardDalek",
        "GuardBuffer", "GuardMove", "GuardOrigins", "GuardSchedule", "GuardLive", "GuardRootOps", "GuardRoot",
        "GuardPreCode", "GuardPreMemory", "GuardPre", "GuardStrict",
        "GuardHandoff", "GuardOpeningCode", "GuardOpening", "GuardFactor",
        "GuardRootPlan", "GuardParent", "GuardPreReturn", "GuardKeyFrame", "GuardChildFrame",
        "GuardRootCall", "GuardLeafFrame", "GuardRootBytes", "GuardRootExecute", "GuardRootFrame",
        "GuardPair", "GuardProbeExit", "GuardSequence", "GuardDispatch", "GuardChild",
        "GuardLeafSite", "GuardLeafLink", "GuardRootNative", "GuardLeafBridge",
        "GuardDenial", "GuardAttempt", "GuardKeys",
        "GuardTrace", "GuardStatus", "GuardInvoke", "GuardEntry",
        "ImportResolve", "ImportBinder", "ImportMemory", "ImportCalls",
        "ImportArchive", "ImportBind", "ImportGot", "ImportRebase",
        "ImportProviderData", "ImportProvider", "ImportStack", "ImportRequest",
        "ImportLoader", "ImportDispatch", "ImportHistory", "ImportFrames", "ImportSchedule",
        "PlatformMemory", "PlatformCPU", "PlatformBus", "PlatformProcess",
        "PlatformLink", "PlatformKeep", "PlatformResident",
        "PlatformCopy", "PlatformClear", "PlatformSequence", "PlatformBorrow",
        "PlatformArguments", "PlatformExec", "PlatformTrace", "PlatformGate",
        "PlatformSlices", "PlatformLocal", "PlatformAccess", "PlatformCoherence",
        "PlatformUnified", "PlatformMapped", "PlatformFaults",
        "CallerInput", "CallerWrites", "CallerMemory", "CallerEntry", "CallerCopy",
        "CallerMapped", "CallerDecision", "CallerVerify",
        "SignatureRoute",
    ]
    assert modules[modules.index("ImportLink") + 1:] == exits
    assert "GuardDalekLink.load rest prior slide" in route
    assert "GuardDecision.checked m.validator.1 m.valid" in route
    assert "GuardEntry.checked m.validator m.valid" in route
    tools = CHECK.parents[1] / "lean/tools"
    frame = (tools / "FastpqGuardEntry.lean").read_text(encoding="utf-8")
    assert "GuardDecision.point key" in frame
    assert "GuardInvoke.call m slide e a s" in frame
    assert "SignatureExit.entry m slide (forward a r.cpu.reg) depth r.cpu.mem" in frame
    assert "SignatureExit.fromInput h.1.1 v ok (GuardInvoke.retained e slide b)" in frame
    assert "GuardStatus.proceeds" in frame
    assert "strictCode : GuardStrict.Checked" in frame
    assert "GuardStrict.checked" in frame
    assert "handoff : GuardHandoff.Checked" in frame and "GuardHandoff.checked" in frame
    handoff = (tools / "FastpqGuardHandoff.lean").read_text(encoding="utf-8")
    assert "GuardPre.invoke (view s stack)" in handoff and "GuardPre.fromBytes" in handoff
    assert "GuardLive.joined" in handoff and "GuardStrict.after GuardStrict.actual" in handoff
    assert "GuardPre.read (frame s stack e) zSlot" in handoff
    invoke = (tools / "FastpqGuardInvoke.lean").read_text(encoding="utf-8")
    assert "GuardBorrow.call a s slide" in invoke
    assert "GuardSave.enter s sp slide r" in invoke
    assert "GuardTrace.run e GuardDalek.small" in invoke
    assert "GuardSave.leave t.1 h.sp slide" in invoke
    assert "GuardImage.check m slide && GuardDalek.check m slide" in invoke
    trace = (tools / "FastpqGuardTrace.lean").read_text(encoding="utf-8")
    assert "GuardBranch.decode validate 68 0" in trace
    assert "GuardMove.move s sp" in trace and "GuardMove.exact_move" in trace
    first_call = trace.split("| .bl 5 _ =>", 1)[1].split("| .tst =>", 1)[0]
    assert "GuardKeys.process s sp bank (get s ptr 32)" in first_call
    assert "go g.1 {blank with pass := g.2}" in first_call
    assert "GuardKeys.memory s sp bank (get s ptr 32)" in trace
    assert "GuardDecision.strict" not in first_call
    assert "GuardBranch.run (GuardDecision.strict (get s ptr 32))" in trace
    assert "keys : GuardKeys.Checked" in frame and "GuardKeys.checked" in frame
    assert "GuardKeys.agrees" in trace.split("theorem trace ", 1)[1]
    keys = (tools / "FastpqGuardKeys.lean").read_text(encoding="utf-8")
    assert "GuardAttempt.run t (sp-896) (slideOf r) key h" in keys and "GuardKeyFrame.resumed" in keys
    assert "GuardAttempt.executed" in keys and "GuardKeyFrame.returned" in keys
    assert "writeBack s sp t.1" in keys and "GuardKeyFrame.live_pc" in keys
    attempt = (tools / "FastpqGuardAttempt.lean").read_text(encoding="utf-8")
    for name in ("GuardDenial.run", "GuardProbeExit.run", "GuardChild.run", "GuardSequence.executed"):
        assert name in attempt
    child = (tools / "FastpqGuardChild.lean").read_text(encoding="utf-8")
    assert "GuardDispatch.evaluate" in child and "GuardPreReturn.save" in child
    assert "GuardChildFrame" in child and "incoming origin slide out" in child
    dispatch = (tools / "FastpqGuardDispatch.lean").read_text(encoding="utf-8")
    assert "run s packA" in dispatch and "run (middle s c) packB" in dispatch
    assert "finish a (GuardProduct.run k z)" in dispatch
    seq = (tools / "FastpqGuardSequence.lean").read_text(encoding="utf-8")
    assert "enter s key h" in seq and "GuardPair.arrive origin slide t reg" in seq
    assert "GuardPreReturn.run (state current reg)" in seq
    assert "theorem exact_snapshot" in seq and "finish,exact_snapshot" in seq
    assert "GuardOpening.executed" in seq and "GuardPair.reached" in seq
    pair = (tools / "FastpqGuardPair.lean").read_text(encoding="utf-8")
    calls = pair.split("def probe ", 1)[1]
    assert "GuardRootFrame.execute ⟨origin,slide,retain reg a⟩ id b (reg 29 - 216)" in calls
    assert "GuardRootFrame.execute ⟨origin,slide,reg⟩ id s (reg 29 - 136)" in calls
    assert "GuardRootNative.checked" in attempt and "GuardLeafBridge.checked" in attempt
    roots = (tools / "FastpqGuardRootNative.lean").read_text(encoding="utf-8")
    assert "GuardProbeExit.saved" in roots and "GuardRootCall.save_local" in roots
    leaves = (tools / "FastpqGuardLeafBridge.lean").read_text(encoding="utf-8")
    assert "GuardLeafFrame.save" in leaves and "GuardRootFrame.applyOp" in leaves
    assert "GuardLeafFrame.from_local" in leaves and "GuardLeafLink.checked" in leaves
    assert "GuardFactor.invoke" in pair and "GuardParent.spill_eq" in pair
    assert "GuardStrict.agrees" in trace.split("theorem trace ", 1)[1]
    assert "GuardBuffer" in trace
    strict = (tools / "FastpqGuardStrict.lean").read_text(encoding="utf-8")
    program, proof = strict.split("theorem fromBytes ", 1)
    actual = program.split("def actual ", 1)[1].split("def expected ", 1)[0]
    assert "GuardRoot.run" in actual and "GuardPre.run" in actual
    evaluate, execute = program.split("def eval ", 1)[1].split("def execute ", 1)
    assert "GuardRead.run key width" in evaluate and "match ops.root (f x)" in evaluate
    assert "ops.finish (f up) (f wp) (f e)" in evaluate
    assert "GuardSchedule.decode GuardText.strict" in execute
    assert "eval actual key width ops (literals f)" in execute
    assert "GuardField.member" not in program and "GuardDecision.strict" not in program
    assert "if width : key.length = 32 then run key width else false" in proof
    assert "test key = GuardDecision.strict key" in proof.split("theorem agrees ", 1)[1]
    assert "GuardInvoke.memory e slide a s key" in frame
    guard = (CHECK.parents[1] / "lean/tools/FastpqGuardDecision.lean").read_text(encoding="utf-8")
    assert "GuardImage.check m slide" in guard
    assert "GuardField.member (GuardRead.run key width)" in guard
    assert "GuardPoint.exists_point" in guard
    assert "GuardZero.correct" in guard and "GuardCopy.checked" in guard
    assert "GuardPower.linked" in guard and "GuardProduct.checked" in guard
    assert "GuardSquare.checked" in guard
    assert "GuardLink.code h v" in (
        CHECK.parents[1] / "lean/tools/FastpqGuardImage.lean"
    ).read_text(encoding="utf-8")
    assert "ImportLink.slots rest m.full m.valid room targets" in route
    assert "ImportCalls.checked m.full m.valid room" in route
    assert "ImportFrames.checked" in route and "ImportSchedule.checked" in route
    for step in ("PlatformArguments.checked", "PlatformGate.signed", "executed_gate",
                 "PlatformGate.Receipt", "admit_eq m .graviola"):
        assert step in route
    for step in ("PlatformMapped.reached", "PlatformProcess.covered", "process_gate",
                 "PlatformMapped.Receipt", "PlatformMapped.initial"):
        assert step in route
    for step in ("CallerVerify.completed", "CallerVerify.exact_call", "CallerVerify.admit_eq",
                 "CallerVerify.denied"):
        assert step in route
    for module, steps in {
        "CallerEntry": ["GuardInvoke.call", "CallerWrites.execute", "CallerWrites.prepared_eq"],
        "CallerMapped": ["CallerCopy.executed", "PlatformMapped.complete", "ChallengeInputs.load",
                         "ScalarMachine.decision", "CallerEntry.completed"],
        "CallerDecision": ["PlatformMapped.readBlock", "CompressMachine.execute",
                           "ChallengeStack.reload", "SignatureExit.agreement"],
        "CallerVerify": ["CallerMapped.run", "CallerDecision.decision", "CallerMapped.reached"],
        "BundleWindows": ["BundleCall.load", "instruction m", "theorem fetched"],
        "BundleTrace": ["line x", "branch s", "theorem dispatch_eq"],
        "BundleLimits": ["BundleVerify.receive", "writable", "theorem arguments", "theorem copied"],
        "BundleHandoff": ["input s.reg z.reg z.mem", "word m 0x12000", "theorem recovered"],
        "BundleProcess": ["CaptureLoading.execute", "BundleLimits.receive", "BundlePC.execute_eq",
                          "BundleWindows.fetched", "BundleTrace.dispatch", "BundleLimits.arguments"],
        "BundleRootBytes": ["ByteVerifier.characterization", "(bs.drop 41).take 32"],
        "BundleRootStore": ["header m slot", "h.length < h.capacity", "theorem pushed"],
        "BundleRootVector": ["BundleRootBytes.accepted", "pushed (merged ok m)", "frames.flatMap digest"],
        "BundleRootCall": ["decode caller getter", "theorem loaded", "theorem issued"],
        "BundleRootImage": ["BundleRootCall.execute", "BundleRootStore.push", "BundleRootCall.issued"],
        "BundleProcessLoop": ["BundleProcess.invoke", "BundleProcess.mounted", "IteratorCached.cached",
                              "BundleHandoff.borrowed", "BundleHandoff.exhausted", "BundleProcess.stopped",
                              "BundleProcess.arguments", "CaptureLoading.reserve (BundleRootImage.overlay rest)",
                              "BundleRootImage.append", "BundleRootVector.appended", "BundleRootVector.finished"],
    }.items():
        module_text = (tools / f"Fastpq{module}.lean").read_text(encoding="utf-8")
        for step in steps:
            assert step in module_text
        assert "PlatformMapped.initial" not in module_text
    assert "PlatformFaults.invoke" in route and "PlatformFaults.reason" in route
    mapped = (tools / "FastpqPlatformMapped.lean").read_text(encoding="utf-8")
    for step in ("PlatformUnified.followed", "PlatformSlices.placed", "PlatformProcess.bytes_at",
                 "PlatformTrace.emitted", "ImportLoader.loaded", "PlatformBorrow.entered"):
        assert step in mapped
    shared = (tools / "FastpqPlatformUnified.lean").read_text(encoding="utf-8")
    for step in ("ImportDispatch.step", "PlatformAccess.invoke", "PlatformAccess.called",
                 "PlatformCoherence.dispatched", "PlatformCoherence.commute"):
        assert step in shared
    gate = (tools / "FastpqPlatformGate.lean").read_text(encoding="utf-8")
    for step in ("PlatformTrace.emitted", "PlatformExec.followed", "PlatformBorrow.entered",
                 "KeyMachine.supplies", "BorrowedKey.handed"):
        assert step in gate
    execution = (tools / "FastpqPlatformExec.lean").read_text(encoding="utf-8")
    for step in ("PlatformCopy.copied", "PlatformClear.short", "IteratorMapping.fetch",
                 "ImportDispatch.executed", "PlatformKeep.after"):
        assert step in execution
    for step in ("ImportSchedule.reached", "ImportFrames.reached", "ImportHistory.start",
                 "ImportFrames.isolated", "loaded_gate", "admit_eq m .graviola"):
        assert step in route
    frames = (tools / "FastpqImportFrames.lean").read_text(encoding="utf-8")
    assert "ImportHistory.completed" in frames and "ImportHistory.checked" in frames
    history = (tools / "FastpqImportHistory.lean").read_text(encoding="utf-8")
    assert "ImportDispatch.executed" in history and "ImportLoader.loaded" in history
    imports = (tools / "FastpqImportCalls.lean").read_text(encoding="utf-8")
    for name in ("ImportMemory.checked", "ImportBinder.checked", "ImportResolve.checked",
                 "ImportResolve.repeated", "ImportBinder.memcpy", "ImportBinder.bzero"):
        assert name in imports
    assert "ChallengeInputs.borrowed m.nativeImage m.valid" in route
    assert "CompressTable.constant m.nativeImage m.valid" in route
    assert "ContextLink.loaded m.nativeImage m.valid" in route
    assert "ChallengeMachine.digest m.nativeImage m.valid" in route
    assert "ChallengeMachine.execute m.process m.slide m.stack r key msg.toList" in route
    assert "ContextStubs.imports v room" in route
    assert "ChallengeInputs.hash m.process m.slide m.caller m.stack sig key msg.toList" in route
    assert "ChallengeStack.recover m.caller m.stack sig block t" in route
    assert "AffineMachine.arguments m.image m.valid" in route
    verify, exact_call = route.split("def verify ", 1)[1].split("theorem exact_call ", 1)
    native = verify.split("| .graviola =>", 1)[1].split("| .rustCrypto", 1)[0]
    assert "StrictSource.decodePoint" not in verify.split("| .rustCrypto", 1)[0]
    assert "GuardEntry.native m.process m.slide m.effects m.stack key msg sig" in native
    assert "fromFrame m args" in route and "guardedEntry m a args.depth" in route
    assert "SignatureExit.native " not in native and "GuardDecision.run " not in native
    assert "SignatureExit.run " not in native and "operands " not in native
    assert "GuardEntry.native_eq m.validator m.valid" in exact_call.split("def envelope ", 1)[0]
    assert "SignatureExit.checked" in route
    assert "KeyMachine.checked m.loaded m.valid" in route
    assert "SignatureExit.layout stack " in route
    assert "GuardEntry.entry m.process m.slide m.effects a depth s" in route
    assert "GuardEntry.fromInput m.validator m.valid m.effects args" in route
    assert "GroupPath.checked" in route and "GroupPath.submitted" in route
    exit_code = (CHECK.parents[1] / "lean/tools/FastpqSignatureExit.lean").read_text()
    entry = exit_code.split("def entry ", 1)[1].split("theorem lowered ", 1)[0]
    assert entry.index("gate code (if (a.reg 3).toNat = 64") < entry.index(
        "(KeyMachine.execute m slide a s).bind fun t =>"
    ) < entry.index("handoff code a depth s t other")
    call, agreement = exit_code.split("def native ", 1)[1].split("theorem native_eq ", 1)
    assert "entry m slide (forLength sig.length.toUInt64)" in call
    assert "(ChallengeInputs.place s sig key msg.toList)" in call
    assert "sig.length < 2^64" in call and "rejectedLength h v" in agreement
    assert "fromInput h v ok before" in agreement
    assert "KeyMachine.supplies h v ok b" in exit_code and "fromBorrowed h v ok args" in exit_code
    assert "malformed h v" in exit_code
    machine = (CHECK.parents[1] / "lean/tools/FastpqKeyMachine.lean").read_text(encoding="utf-8")
    constructor = machine.split("def construct ", 1)[1].split("theorem wrongLength ", 1)[0]
    assert "KeyChain.decode KeyChain.ops " in constructor and "KeyStore.run " in constructor
    assert "decodePoint " not in constructor
    fetch = machine.split("def execute ", 1)[1].split("theorem supplies ", 1)[0]
    assert "ContextLink.words m (slide+KeyText.entry) 551" in fetch
    assert "code == KeyText.text" in fetch and "construct (marked a s)" in fetch
    assert "KeyStore.success " in machine and "KeyChain.decoded " in machine
    assert "GroupPath.projected m slide (fun _ => 0) scratch u.2.1 u.1 u.2.2" in exit_code
    assert "GroupEquation.decision h.1 v ok" in exit_code
    assert "decision h v a s t lr depth sig len" in exit_code
    assert "rejected h v a s t lr sig len valid" in exit_code
    assert "agreement h v c mem scratch lr handed.depth ok len" in exit_code
    assert "SignatureInput.scale " not in exit_code
    group = (CHECK.parents[1] / "lean/tools/FastpqGroupPath.lean").read_text()
    assert ".bind (InvMachine.complete m slide regs)" in group
    assert "InvMachine.output h v regs" in group
    assert 'lean "$src/tools/FastpqInvTests.lean"' in runner
    assert 'lean "$src/tools/FastpqKeyTests.lean"' in runner
    key_tests = (CHECK.parents[1] / "lean/tools/FastpqKeyTests.lean").read_text(encoding="utf-8")
    assert set(re.findall(r"^import Fastpq(\w+)$", key_tests, re.M)) <= set(modules)
    assert "KeyChain.decode KeyChain.ops" in key_tests and "KeyStore.run " in key_tests
    assert re.search(r"^#eval check$", key_tests, re.M)
    assert 'lean --run "$src/tools/FastpqGroupFieldTests.lean"' in runner
    assert "operands m (.rustCrypto hw) key msg sig p" in route
    assert "(nativeHash m r key msg).bind (WideMachine.execute m.process m.slide m.caller m.stack)" in route
    assert "WideMachine.decision (AffineLink.wide m.image) m.valid" in route
    assert 'pytests/scripts/fastpq_wide_replay_test.py"' in runner
    assert 'fastpq_scalar_native.py" "${scalar_native[@]}"' in runner
    assert 'scalar_native+=(--target-dir "$FASTPQ_SCALAR_TARGET")' in runner
    assert 'fastpq_sha512.py" --check' in runner
    assert "SignatureRoute.Bound i.request.signedBytes d" in plan
    assert "SignatureRoute.bound auth" in plan
    comparisons = runner.replace("\\\n", " ").split("for name in PermitKey ", 1)[1].split("; do", 1)[0].split()
    assert bundle_modules <= set(comparisons)
    assert 'lean "$src/tools/FastpqBundleWindowTests.lean"' in runner
    assert 'lean "$src/tools/FastpqPlatformProcessTests.lean"' in runner
    assert 'lean "$src/tools/FastpqBundleRootTests.lean"' in runner
    replays = ["SignatureRouteTests", "GroupReplay"]
    assert comparisons[comparisons.index("ShaBlock"):] == modules[modules.index("ShaBlock"):] + replays + [
        "GroupFieldTests", "InvTests", "KeyTests", "PlatformProcessTests", "BundleWindowTests", "BundleRootTests",
    ]
    assert 'cmp "$src/tools/Fastpq$name.lean" "$here/../lean/tools/Fastpq$name.lean"' in runner
    for name in replays:
        assert f'FASTPQ_SIGNED_TRANSFER="$build/signed.bin" lean "$src/tools/Fastpq{name}.lean"' in runner
        replay = (CHECK.parents[1] / f"lean/tools/Fastpq{name}.lean").read_text(encoding="utf-8")
        assert set(re.findall(r"^import Fastpq(\w+)$", replay, re.M)) <= set(modules)
        assert 'IO.getEnv "FASTPQ_SIGNED_TRANSFER"' in replay
    assert "ExecutorEntry.bound" in plan and "ExecutorMemo.bound entry" in plan
    assert "PermitBatch.every original.batches" in plan and "PermitDomain.snapshot i.selected" in plan
    assert "CapturePermit.snapshot i.selected" in plan
    assert modules.index("WritePermits") < modules.index("PermitMir")
    assert "TransitionCaller.called" in plan
    assert "TransitionReceipt.exact_segment" in plan and "TransitionReceipt.updates" in plan
    assert "ArchiveBinding.accepted" in plan and "UserPurpose.selected" in plan
    assert "SignedAmount.bound" in plan and runner.count("leanchecker FastpqSignedAmount") == 2
    assert "FundedBatch.allocated made hold" in plan and "Indexed i.census" in plan
    assert 'cmp "$build/indexed.txt" "$FASTPQ_FUNDED_FIXTURES/funded-tree-rust.txt"' in runner
    for n, module in enumerate(modules):
        if module in exits or module.startswith(("Funded", "Scale", "Transition", "Write", "Removal",
                                                "Capture", "Permit")):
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
        'LEAN_NUM_THREADS=1 lake env leanchecker --fresh -v Iroha.Isi.Asset.NumericTransfer',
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
