#!/usr/bin/env python3
"""Require every state read counterexample to break its intended Lean proof.

From formal/lean, build Kotodama.StateRead before running the checker with lake env.
"""

import argparse

import kotodama_flow_mutations as flow

STATE = flow.LEAN / "Kotodama/StateRead"
BUDGET = (
    (
        "DropMatch",
        "hit_iff",
        "if present && matchesPrefix then 1 else 0",
        "if present && matchesPrefix then 0 else 0",
    ),
    ("ShrinkDigest", "frame_exact", "7 + payload + 32", "7 + payload + 31"),
    (
        "IncrementCount",
        "register_exact",
        "| .heap a _ | .keys a => a",
        "| .heap a _ => a\n  | .keys a => a + 1",
    ),
    (
        "SpendMinimumFailure",
        "short_minimum",
        "else if q < sat (base + p) then pre q .floor",
        "else if q < sat (base + p) then pre 0 .floor",
    ),
    (
        "ReserveFloorOnly",
        "reserve_full",
        "else finish limit q late",
        "else finish limit (base + p) late",
    ),
    (
        "SpendRejectedOpcode",
        "opcode_first",
        "if gas < opcode then pre gas .opcode",
        "if gas < opcode then pre 0 .opcode",
    ),
    (
        "SkipFundingUnit",
        "preflight_first",
        "if q < price then .reject .short",
        "if q + 1 < price then .reject .short",
    ),
    (
        "AllowOversize",
        "oversized_first",
        "if valueCap < v then .reject .value",
        "if valueCap + 1 < v then .reject .value",
    ),
    (
        "MaskSchema",
        "funded_order",
        "else if !schema then .reject .schema",
        "else if !schema then .reject .space",
    ),
    ("PublishAbsentCount", "absent_exact", "else .ok floor .absent", "else .ok floor (.keys 0)"),
    (
        "IgnoreTombstone",
        "overlay_wins",
        "| some cell => cell",
        "| some cell => cell.orElse fun _ => live",
    ),
    (
        "SpillExactInput",
        "input_first",
        "if off + envelope ≤ 65536 then",
        "if off + envelope < 65536 then",
    ),
    (
        "HeapOffset",
        "spill_exact",
        "1048576 + m.allocated) envelope",
        "1048577 + m.allocated) envelope",
    ),
    ("DigestWidth", "output_width", "7 + payload + 32", "7 + payload + 33"),
    ("FreeVisit", "visible_step", "let next := sat (1 + k)", "let next := sat k"),
    (
        "BillOpaque",
        "count_exact",
        "| .hidden :: rest => count q w n rest",
        "| .hidden :: rest => count q (w + 1) n rest",
    ),
    (
        "IgnoreBadOrder",
        "first_invalid",
        "| .invalid :: _ => .reject .order",
        "| .invalid :: _ => .reject .short",
    ),
    ("InvertSlash", "visible_step", "sat (n + hit p m)", "sat (n + hit p (!m))"),
    (
        "LoseRefund",
        "ready_success",
        "settle limit q q a true",
        "⟨(settle limit q q a true).balance - 1, .success⟩",
    ),
    (
        "RefundFailure",
        "after_reserve_error",
        "| .reject reason => ⟨q, settle limit q q q false",
        "| .reject reason => ⟨q, settle limit q q 0 false",
    ),
    (
        "RefundAfterBudget",
        "late_rejection",
        "if late then ⟨q, settle limit q q q false",
        "if late then ⟨q, settle limit q q a false",
    ),
    ("LowerGetCap", "bounded_value", "base + pathCap + valueCap", "base + pathCap + valueCap - 1"),
)
LOG = (
    (
        "LogShort",
        "rejected_read_iff",
        "| .ok .. | .reject .space => true",
        "| .ok .. | .reject .space | .reject .short => true",
    ),
    (
        "LogBeforeDispatch",
        "before_reservation",
        "reservation = 0 ∨ entry.isSome",
        "reservation = 0 ∧ entry.isSome",
    ),
    ("SkipOomRead", "memory_failure", "| .ok .. | .reject .space => true", "| .ok .. => true"),
    ("FreePhysicalKey", "new_paths", "if freshPath then 1 else 0", "if freshPath then 0 else 0"),
    (
        "ShortKeyOverhead",
        "new_paths",
        "if freshKey then k + 64 else 0",
        "if freshKey then k + 63 else 0",
    ),
    ("SkipItemCheck", "refuse_items", "if cap.items < i then", "if cap.items + 1 < i then"),
    ("SkipByteCheck", "refuse_bytes", "if cap.bytes < b then", "if cap.bytes + 1 < b then"),
    ("IgnoreOptOut", "no_log", "enabled && readAttempt body", "enabled || readAttempt body"),
)
EFFECTS = (
    (
        "KeepChildWrites",
        "preserving_reads_drops_child_writes",
        "| .restored | .keepReads => prior",
        "| .restored => prior\n  | .keepReads => current",
    ),
    (
        "FallThrough",
        "stopped",
        "else ⟨pc, cycles, true, false, write⟩",
        "else ⟨pc + 4, cycles, true, false, write⟩",
    ),
    ("BudgetOnly", "trap_route", "let allowed := ok && gate", "let allowed := gate"),
    ("PublishTrap", "trap_route", "nested mode && ok,", "nested mode && !ok,"),
    ("DropFallback", "trap_route", "spent, !allowed, allowed⟩", "spent, allowed, allowed⟩"),
    ("ChargeTrigger", "rejected_fee", "if allowed || trigger", "if allowed && trigger"),
    (
        "LeakChildQuota",
        "quota_child",
        "if journal == .restored then false",
        "if journal == .restored then true",
    ),
    (
        "RetainResultError",
        "root_result_error",
        "if ok then .reset else .live",
        "if ok then .live else .reset",
    ),
    (
        "DiscardReads",
        "child_result_error_or_view",
        "if ok then .keepReads else .restored",
        "if ok then .restored else .keepReads",
    ),
    (
        "RetainChildSuffix",
        "no_child_suffix",
        "| .restored | .keepReads => prior",
        "| .restored | .keepReads => current",
    ),
)

MODELS = (
    (STATE / "Budget.lean", BUDGET),
    (STATE / "AccessLog.lean", LOG),
    (STATE.with_suffix(".lean"), EFFECTS),
)


if __name__ == "__main__":
    argparse.ArgumentParser(description=__doc__).parse_args()
    for model, mutations in MODELS:
        flow.check_model(model, mutations)
