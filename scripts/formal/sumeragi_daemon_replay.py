#!/usr/bin/env python3
"""Kernel-check DA readiness from retained daemon measurements or a fresh libtest transcript."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from sumeragi_mutation_gate import TEST_COMPLETION, TEST_RUNNING, serial_test_terminals

MEASUREMENT = ROOT / "docs/validation/sumeragi_rs16_daemon/optimized_measurement.json"
LAST_ROW = "rs16_last_row::observer_recovers_on_the_last_required_signed_row"
LARGE_HOLD = "rs16_last_row::production_committee_recovers_on_the_last_required_signed_row"
COMMITTEES = range(4, 32, 3)
WORKLOAD = "rs16_repair_profile::eight_paid_blocks_meet_observer_repair_limits"
ADMIT = "sumeragi payload row admitted"
CUSTODY = "sumeragi payload custody verified"
APPLIED = "sumeragi block applied"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def number(value):
    require((type(value) is int and value >= 0) or
            (isinstance(value, str) and re.fullmatch(r"[0-9]+", value)), "invalid unsigned number")
    return int(value)


def fields(line):
    result = {}
    for token in line.split():
        key, value = token.split("=", 1)
        require(key not in result, f"duplicate field {key}")
        result[key] = value
    return result


def geometry(source, held, released, accepted):
    k, width, stripes = (number(source[key]) for key in ("k", "width", "stripes"))
    # The signed availability table caps the number of original chunk entries.
    require(0 < k < width and 0 < stripes * width <= 1024, "invalid signed geometry")
    return dict(k=k, width=width, stripes=stripes, held=[number(i) for i in held],
                released=number(released), accepted=number(accepted))


def archived(document):
    """The retained file records actual row admissions in observer-log order."""
    case = document["selective_row_hold"]
    original, hold, recovered = (case[key] for key in ("certified", "held", "recovered"))
    audit = case["observer_log_evidence"]
    require(original["height"] == hold["height"] == recovered["height"] == audit["height"]
            and original["block"] == hold["block"] == recovered["block"] == audit["block"]
            and original["k"] == hold["k"] and original["stripes"] == hold["stripes"]
            and hold["pid"] == recovered["pid"] and hold["pid"] > 0
            and hold["acquisition"] == recovered["acquisition"] == audit["acquisition"]
            and hold["acquisition"] > 0
            and hold["withheld_index"] == recovered["released_index"]
            and audit["admitted_indices"][-1] == recovered["released_index"]
            and hold["admitted"] == recovered["prefix_rows"] == len(audit["admitted_indices"]) - 1,
            "retained selective hold disagrees with its observer")
    workload = document["eight_block_observer_repair"]["blocks"]
    require([b["height"] for b in workload] == list(range(3, 11))
            and len({b["acquisition"] for b in workload}) == 8
            and len({b["block"] for b in workload}) == 8, "incomplete retained workload")
    cases = [(original, audit)] + [(b, b["observer_log_evidence"]) for b in workload]
    result = []
    for block, observed in cases:
        indices = observed["admitted_indices"]
        require(block["height"] == observed["height"] and block["block"] == observed["block"]
                and block.get("acquisition", hold["acquisition"]) == observed["acquisition"]
                and observed["custody_origin"] == "network_rows" and indices
                and 0 <= observed["final_row_to_custody_us"] <= observed["final_row_to_application_us"],
                "retained target or custody differs from its observation")
        result.append(geometry(block, indices[:-1], indices[-1], observed["accepted_rows"]))
    return result


def observed(original, held, expected, lines, recovered):
    """Resolve signed expectations and both sides of the immutable held log prefix."""
    for record in (held, expected, recovered):
        require(all(record[k] == original[k] for k in ("height", "block")), "target changed")
    require(all(expected[k] == original[k] for k in ("k", "width", "stripes"))
            and ("payload_bytes" not in original or original["payload_bytes"] == expected["bytes"])
            and all(held[k] == expected[k] for k in ("k", "stripes"))
            and all(held[k] == expected[k] == recovered[k] and number(held[k]) > 0
                    for k in ("pid", "acquisition"))
            and number(expected["run"]) > 0
            and held["withheld_index"] == expected["release"] == recovered["released_index"],
            "geometry, observer or withheld coordinate changed")
    cutoff = number(expected["held_log_bytes"])
    prefix, released = [], []
    previous_end = 0
    accepted = None
    applied = False
    for offset, raw in lines:
        require(offset >= previous_end, "overlapping or reordered daemon log lines")
        end = offset + len(raw.encode()) + 1
        previous_end = end
        require(offset >= cutoff or end <= cutoff, "hold splits an audit line")
        event = json.loads(raw)["fields"]
        require(event["process_id"] == number(expected["pid"])
                and event["height"] == number(expected["height"])
                and event["block"] == expected["block"] and event["instance"] == expected["instance"],
                "audit source differs from certificate or observer")
        message = event["message"]
        if message == APPLIED:
            require(accepted is not None and not applied and offset >= cutoff
                    and event["result"] == expected["result"], "early, repeated or wrong application")
            applied = True
            continue
        require(accepted is None and not applied and event["availability_digest"] == expected["digest"]
                and event["acquisition"] == number(expected["acquisition"]), "wrong acquisition or event order")
        if message == ADMIT:
            require(event["from"] == expected["sender"], "wrong row source")
            (prefix if end <= cutoff else released).append(number(event["index"]))
        elif message == CUSTODY:
            require(offset >= cutoff and released == [number(expected["release"])]
                    and event["origin"] == "network_rows" and event["payload_hash"] == expected["payload"]
                    and event["payload_bytes"] == number(expected["bytes"]), "early or wrong custody")
            accepted = number(event["accepted_rows"])
        else:
            raise ValueError(f"unexpected DA audit event {message!r}")
    require(applied and len(prefix) == number(held["admitted"]) == number(recovered["prefix_rows"]),
            "missing application or wrong held admission count")
    return geometry(expected, prefix, released[0], accepted)


def captured_output(text):
    """Bind the audit records to the only test that actually finished successfully."""
    terminals, valid = serial_test_terminals(text)
    runs = list(TEST_RUNNING.finditer(text))
    summaries = list(TEST_COMPLETION.finditer(text))
    sections = list(re.finditer(r"^successes:$", text, re.M))
    headers = list(re.finditer(r"^---- (\S+) stdout ----$", text, re.M))
    require(valid and len(terminals) == len(runs) == len(summaries) == len(headers) == 1
            and len(sections) == 2 and runs[0][0] == "running 1 test"
            and len(re.findall(r"^test result:", text, re.M)) == 1
            and summaries[0].groups()[:5] == ("ok", "1", "0", "0", "0")
            and not re.search(r"^failures:", text, re.M),
            "expected one successful daemon test with --show-output")
    name, status, start, end = terminals[0]
    header = headers[0]
    require(name in (LAST_ROW, LARGE_HOLD, WORKLOAD) and status == "ok" and header[1] == name
            and runs[0].end() < start < end < sections[0].start() < header.start()
            < sections[1].start() < summaries[0].start()
            and text[sections[1].end():summaries[0].start()].split() == [name],
            "daemon result and captured output disagree")
    require(all(header.end() < match.start() < sections[1].start()
                for match in re.finditer(r"^RS16_", text, re.M)), "unowned daemon observation")
    return name, text[header.end():sections[1].start()].splitlines()


def transcript(text, *, committee=None):
    """Accept one exact libtest success with the phases of each paid block in order."""
    selector, lines = captured_output(text)
    single = selector != WORKLOAD
    require(single or committee is None, "workload cannot replace a committee hold")
    heights = [3] if single else list(range(3, 11))
    originals, result = [], []
    observers, acquisitions = set(), set()
    held = expected = None
    audits = []
    for line in lines:
        if line.startswith("RS16_LAST_ROW certified " if single else "RS16_REPAIR_ORIGINAL "):
            originals.append(fields(line.split(" ", 2 if single else 1)[-1]))
        elif line.startswith("RS16_LAST_ROW held "):
            require(held is None and len(originals) == len(heights), "premature or repeated hold")
            held = fields(line.removeprefix("RS16_LAST_ROW held "))
        elif line.startswith("RS16_DA_EXPECTED "):
            require(held is not None and expected is None, "reordered signed expectation")
            expected = fields(line.removeprefix("RS16_DA_EXPECTED "))
        elif line.startswith("RS16_DA_AUDIT "):
            require(expected is not None, "audit before signed expectation")
            _, offset, raw = line.split(" ", 2)
            audits.append((number(offset), raw))
        elif line.startswith("RS16_LAST_ROW recovered "):
            require(expected is not None and len(result) < len(originals), "unmatched release")
            observers.add((number(expected["pid"]), number(expected["run"])))
            acquisitions.add(number(expected["acquisition"]))
            result.append(observed(originals[len(result)], held, expected, audits,
                                   fields(line.removeprefix("RS16_LAST_ROW recovered "))))
            held = expected = None
            audits = []
        elif line.startswith("RS16_"):
            require(line.startswith("RS16_TRANSPORT_HOLD_CLEAN_EXITS ")
                    or (not single and line.startswith("RS16_REPAIR_")),
                    "observation from another daemon case")
    require(held is None and len(result) == len(heights)
            and len(observers) == 1 and len(acquisitions) == len(heights)
            and [number(o["height"]) for o in originals] == heights
            and len({o["block"] for o in originals}) == len(heights), "missing or repeated target")
    n = number(originals[0].get("committee")) if single else 4
    if single:
        require(n in COMMITTEES and (n == 4) == (selector == LAST_ROW)
                and (committee is None or committee == n), "unexpected committee")
    records = [line for line in lines if line.startswith("RS16_")]
    exits = [line for line in records if line.startswith("RS16_TRANSPORT_HOLD_CLEAN_EXITS")]
    require(exits == [f"RS16_TRANSPORT_HOLD_CLEAN_EXITS {n + 2}"] and records[-1] == exits[0],
            "missing, premature or wrong observer boot count")
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--transcript", type=Path, nargs="+",
                      help="one exact passing run or all ten holds in increasing committee order")
    mode.add_argument("--measurement", type=Path, help="retained optimized measurement JSON")
    args = parser.parse_args()
    if not args.transcript:
        captures = archived(json.loads((args.measurement or MEASUREMENT).read_text()))
    elif len(args.transcript) == 1:
        captures = transcript(args.transcript[0].read_text())
    else:
        require(len(args.transcript) == len(COMMITTEES), "incomplete committee matrix")
        captures = []
        for n, path in zip(COMMITTEES, args.transcript, strict=True):
            captures.extend(transcript(path.read_text(), committee=n))
    lean = ROOT / "formal/lean"
    with tempfile.TemporaryDirectory(prefix="sumeragi-daemon-replay-") as tmp:
        path = Path(tmp) / "rows.json"
        path.write_text(json.dumps(captures))
        subprocess.run(["lake", "build", "Sumeragi.AvailabilityNativeFrontier"], cwd=lean, check=True)
        subprocess.run(["lake", "env", "lean", "tools/AvailabilityDaemonReplay.lean"], cwd=lean,
                       env={**os.environ, "SUMERAGI_LEAN_DAEMON_ROWS": str(path)}, check=True)
    print(f"Lean kernel verified last-row readiness in {len(captures)} daemon acquisitions.")


if __name__ == "__main__":
    main()
