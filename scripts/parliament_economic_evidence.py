#!/usr/bin/env python3
"""Check a local SORA Parliament economic evidence bundle against a checkout.

This compares recorded hashes and test relationships. It cannot authenticate the
index, certify blocks, reproduce private runs, or authorize a release. Run the
Rust replay with independently obtained pins for chain verification.
"""

import argparse
import hashlib
import json
import re
from pathlib import Path

SPEC = "specs/sora_parliament_economics.md"
STUDY = "e65d90707d576080e9b92c082980c2f6f24d146b448c615aac90b2df27d83397"
INPUTS = {
    SPEC, "Cargo.lock", "Cargo.toml", "integration_tests/Cargo.toml",
    "integration_tests/examples/parliament_economic_replay.rs",
    "integration_tests/tests/sora_parliament_lifecycle_smoke.rs",
    "integration_tests/tests/sora_parliament_replay.rs",
    "integration_tests/tests/sora_parliament_enactment.rs",
    "integration_tests/tests/sora_parliament_funded.rs",
    "crates/iroha_core/src/smartcontracts/isi/producer_finance.rs",
    "scripts/parliament_funded_ledger.py", "scripts/parliament_pilot.py",
    "scripts/parliament_stress.py",
}
LABELS = {f"I{i:02}" for i in range(1, 19)} | {f"C{i}" for i in range(1, 7)} | {
    f"G{i:02}" for i in range(1, 7)
}
LIFECYCLE = """
committee_rotation::four_validator_certified_rotation_moves_mandatory_pulse_to_successor_session
failure_paths::four_validator_hidden_capacity_retains_then_releases_citizenship_bond
four_validator_economic_release_requires_a_grant_after_restart
four_validator_mandatory_npos_beacon_fails_closed_below_threshold
four_validator_mandatory_npos_epoch_boundary_threshold_beacon_release_gate
four_validator_pending_parliament_request_never_blocks_unrelated_work_or_restart
four_validator_public_finding_no_result_retries_take_later_native_slots
funded::four_validator_i18_funded_samples_and_replayed_draw
parliament_network_corridor_has_no_legacy_or_consensus_bypass_surface
support::enactment::evidence::tests::admission_requires_fresh_requests_from_the_control_signer
support::enactment::evidence::tests::fee_funding_binds_amount_denomination_and_unique_roles
support::enactment::evidence::tests::i18_replay_reconciles_locks_and_beneficiaries_even_if_supply_is_unchanged
support::status_retry_accepts_only_typed_busy_or_deadline_inside_the_window
support::submission::tests::only_exact_query_capacity_backpressure_is_retried
support::submission::tests::parliament_artifacts_bind_identity_and_current_abi_before_submission
""".split()
CONTROLS = set("""
absent-payee acceptance acceptance-height acceptance-time activation-height
advance-must-arrive assembly-left assent-no-confirmation bad-correction campaign-slot
citizen-only claim-own-credit close-90-days disjoint-assemblies draw-order excluded-hold
first-window four-jurors hearing-deadline holds-shrink jury-target kept-slot
late-hearing-funds late-request missed-deadline no-is-final nominee-exists nominee-hold
one-group one-group-restore one-per-proposer one-slot one-third order-identity owed-only
payee-kept people-cap producer-index producer-total receipt-height receiving-limit
repeat-keeps-roll representative request-lapse reserve-income reserve-stays-live
restore-assent restore-credit restore-hold restore-lapse restore-legs restore-one-open
restore-roll retry-90-days review-cutoff roll-fixed round-90-days round-last-vote
seat-window seated-count smallest-roll stage-90-days term-blocks two-thirds-left
unanswered-objection whole-roll
""".split())
FIXTURES = {"economic_reads_v1.json"} | {"parliament_" + name for name in """
administration_v1.nrt civic_examples_v1.json civic_pulse.tsv close_v1.nrt
decision_examples_v1.json economics_v1.json funded_v1.nrt path_v1.nrt
purchase_study_v1.tsv receipt_v1.nrt reserve_examples_v1.json
""".split()}
HISTORIES = {"admission": 4, "funded": 21}
REPORTS = {"ledger.json", "pilot.json", "stress.json"} | {
    f"network/{name}/index.json" for name in HISTORIES
}
SHA = re.compile("[0-9a-f]{64}")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "duplicate JSON key")
    return obj


def read(path):
    require(path.stat().st_size <= 16 << 20, f"oversize JSON file {path}")
    obj = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique,
                     parse_constant=lambda value: require(False, f"invalid number {value}"))
    require(isinstance(obj, dict), f"expected object in {path}")
    return obj


def relative(name):
    """Accept canonical repository-relative paths only, including in private metadata."""
    require(re.fullmatch(r"[a-zA-Z0-9_./-]+", name)
            and not {"", ".", ".."}.intersection(name.split("/")), f"invalid path {name}")
    return name


def verify_hashes(root, hashes):
    for name, expected in hashes.items():
        path = root
        for part in relative(name).split("/"):
            path /= part
            require(not path.is_symlink(), f"symlink {path}")
        require(path.is_file() and path.stat().st_size, f"missing or empty {path}")
        with path.open("rb") as stream:
            actual = hashlib.file_digest(stream, "sha256").hexdigest()
        require(actual == expected, f"digest mismatch for {name}")


def history_files(name, tip):
    files = {"manifest.json", "genesis.wire", "genesis.hash", "signer.pub"}
    for height in range(1, tip + 1):
        prefix = f"{height:04}"
        files.update((prefix + ".context", prefix + ".executed"))
        if height < tip:
            files.add(prefix + ".published")
        files.update(f"validator-{i}/{prefix}.nrt" for i in range(4))
        if name == "admission" and height > 1:
            files.add(f"admission-{height}/signed-request.wire")
            files.update(f"admission-{height}/refusal-{i}.nrt" for i in range(4))
    return files


def verify_histories(root, checks):
    expected = {"README.md", "acceptance.md", "checks.json"} | REPORTS
    verdicts = []
    pins = {}
    for name, tip in HISTORIES.items():
        base = root / "network" / name
        index = read(base / "index.json")
        require(index["test"] == name and index["validators"] == 4 and index["tip"] == tip
                and index["individual_queue_rejections"] == (12 if name == "admission" else 0)
                and index["reviewer"] is None and index["approval"] is False, f"{name} metadata")
        files = history_files(name, tip)
        require(set(index["sha256"]) == files, f"incomplete {name} history")
        verify_hashes(base, index["sha256"])
        expected.update(f"network/{name}/{f}" for f in files)
        read(base / "manifest.json")
        for field, filename in (("genesis_hash", "genesis.hash"), ("last_context", f"{tip:04}.context")):
            require(SHA.fullmatch(index[field]) and (base / filename).read_bytes() == index[field].encode(),
                    f"{name} {field} mismatch")
        pins[name] = index
        verdicts.append(f"{name.title()} verified on 4 validators through height {tip}. "
                        f"Last authenticated publication at {tip-1}. Queue replies are uncertified.")
        reasons = ["wrong external context", "wrong external genesis", "damaged validator proof",
                   "changed publication root", "changed execution root"]
        if name == "admission":
            reasons += ["damaged signed operation", "damaged queue record"]
        verdicts.extend(f"{name} correctly refused {reason}" for reason in reasons)
    for field in ("genesis_hash", "last_context"):
        require(pins["admission"][field] != pins["funded"][field], f"shared {field}")
    require(pins["admission"]["sha256"]["genesis.wire"] != pins["funded"]["sha256"]["genesis.wire"],
            "same genesis wire")
    require(checks["offline_validator_replay"] == verdicts, "incomplete replay verdicts")
    require(checks["ledger_checkpoints"] == 20, "checkpoint count")
    ledger = read(root / "ledger.json")
    require(all(ledger[k] == pins["funded"][k] for k in ("genesis_hash", "last_context", "tip"))
            and ledger["last_authenticated_publication"] == 20, "ledger pins")
    require([r["height"] for r in ledger["rows"]] == list(range(2, 22)), "ledger heights")
    previous = None
    for row in ledger["rows"]:
        balances = row["balances"]
        require(len(balances) == 13 and all(re.fullmatch(r"0|[1-9][0-9]*", b) for b in balances.values())
                and sum(map(int, balances.values())) == 3600, "sample supply mismatch")
        if row["refusal"] is not None:
            require(balances == previous, "refusal moved funds")
        previous = balances
    require([r["height"] for r in ledger["rows"] if r["refusal"] is not None] == [10, 13, 20],
            "ledger refusals")
    return expected


def owner(label):
    if label in {"I01", "I12", "C1", "C2", "C3"}:
        return "Governance and institutional reviewers"
    if label.startswith("C"):
        return "Governance and ballot qualification reviewers"
    if label in {"G04", "G06"}:
        return "Independent economic reviewers"
    if label.startswith("G") or label in {"I04", "I08", "I09", "I10", "I11", "I14"}:
        return "Economics, oracle and Core reviewers"
    if label in {"I16", "I17", "I18"}:
        return "Core and settlement reviewers"
    return "Institutional and Core reviewers"


def fixture(label):
    if label.startswith("C"):
        kind = "civic" if label in {"C1", "C2", "C3"} else "decision"
        return f"parliament_{kind}_examples_v1.json"
    if label == "G04":
        return "parliament_purchase_study_v1.tsv"
    if label in {"G05", "G06"}:
        return "parliament_reserve_examples_v1.json"
    return "parliament_economics_v1.json"


def test_names(names):
    require(isinstance(names, list) and names and all(re.fullmatch(r"\S+", t) for t in names)
            and len(set(names)) == len(names), "missing or repeated test")
    return set(names)


def verify_cases(repo, bundle):
    titles = unique(re.findall(r"^\| ([ICG][0-9]{1,2}) · ([^|]+?) \|",
                               (repo / SPEC).read_text(encoding="utf-8"), re.M))
    require(set(bundle["cases"]) == set(titles) == LABELS, "scenario list")
    suites = {s: test_names(bundle[s]) for s in ("core", "model")}
    for label, row in bundle["cases"].items():
        require(row["scenario"] == titles[label] and row["owner"] == owner(label)
                and row["shared_fixture"] == fixture(label) and row["remaining"].strip()
                and row["evidence_kind"].strip() and row["independent_reviewer"] is None
                and row["policy_version"] is None, f"scope of {label}")
        for suite, names in suites.items():
            matches = sorted(t for t in names if label.lower() in t.split("::")[-1].split("_"))
            require(row[suite + "_tests"] == matches, f"test list for {label}")
        require(row["model_tests"] or row["core_tests"], f"no evidence for {label}")
    controls = bundle["reverse_controls"]
    require(set(controls["failures"]) == CONTROLS and SHA.fullmatch(controls["record_sha256"])
            and controls["baseline_tests"] > 0, "reverse controls")
    require(set(controls["binaries"]) == {"dm", "core"} and controls["mutated_sources"]
            and all(SHA.fullmatch(h) for h in controls["binaries"].values()), "control provenance")
    for rule, row in controls["failures"].items():
        require(test_names(row["failed_with_rule_disabled"]) <= suites["core"] | suites["model"]
                and row["criterion"].strip() and type(row["matched_selected_test"]) is bool
                and row["log_sha256"] and all(SHA.fullmatch(h) for h in row["log_sha256"]),
                f"missing witness for {rule}")
    for name, change in controls["mutated_sources"].items():
        require(change["before"] == bundle["evidence_sources"][relative(name)]
                and change["after"] != change["before"] and SHA.fullmatch(change["after"]),
                f"control source mismatch for {name}")
    for field in ("test_sources", "test_overlay"):
        for name, digest in controls[field].items():
            require(bundle["evidence_sources"].get(relative(name)) == digest and SHA.fullmatch(digest),
                    f"control input differs from the measured checkout for {name}")


def verify_run(bundle):
    run = bundle["run"]
    require(re.fullmatch("lifecycle[0-9]+", run), "invalid run identifier")
    for key in ("base_commit", "network_base_commit", "after_network_revision"):
        require(re.fullmatch("[0-9a-f]{40}", bundle[key]), f"invalid {key}")
    logs = bundle["log_digests"]
    expected = {f"updated-{s}" for s in ("core", "model", "torii", "shared", "replay", "cli", "sdk")}
    expected.update(("ledger-review", "offline-verdict", "verified-final", "lower-joined",
                     "reference-log", run + "-hashes", run + "-hashes-after", run + "-tests"))
    require(set(logs) == expected and all(SHA.fullmatch(h) for h in logs.values())
            and logs[run + "-hashes"] == logs[run + "-hashes-after"]
            and SHA.fullmatch(bundle["lifecycle_log_sha256"]), "run logs or binary drift")
    binaries = bundle["final_binaries"]
    other = set(binaries) - {"iroha3d", "parliament_economic_replay"}
    require(len(binaries) == 3 and len(other) == 1
            and re.fullmatch(r"sora_parliament_lifecycle_smoke-[0-9a-f]+", next(iter(other)))
            and all(SHA.fullmatch(h) for h in binaries.values()), "invalid binary list")


def verify(report: Path, repo: Path) -> None:
    """Require the published P12 evidence and all named inputs to agree."""
    for root in (report, repo):
        require(".." not in root.parts and root.is_dir() and not root.is_symlink(),
                f"invalid directory {root}")
    files = set()
    for path in report.rglob("*"):
        require(not path.is_symlink(), f"symlink {path}")
        if not path.is_dir():
            require(path.is_file(), f"unexpected entry {path}")
            files.add(path.relative_to(report).as_posix())
    bundle = read(report / "checks.json")
    sources = bundle["evidence_sources"]
    require(sources == bundle["network_inputs"] and bundle["changed_since_named_capture"] == []
            and bundle["independent_reviewer"] is None, "drift or unsupported approval")
    require(INPUTS <= sources.keys(), "missing inputs")
    verify_hashes(repo, sources)
    require(set(bundle["fixtures"]) == FIXTURES, "fixture list")
    for name, digest in bundle["fixtures"].items():
        require(sources["fixtures/governance/" + name] == digest, f"fixture mismatch {name}")
    sdk = bundle["other_sdk_sources"]
    require(sdk.items() <= sources.items()
            and sdk["fixtures/governance/economic_reads_v1.json"]
            == bundle["other_sdk_checks_reported"]["fixture_sha256"], "SDK source mismatch")
    require(bundle["lifecycle"] == dict.fromkeys(LIFECYCLE, "passed"), "lifecycle results")
    require(set(bundle["report_digests"]) == REPORTS, "report list")
    verify_hashes(report, bundle["report_digests"])
    pilot, stress = (read(report / name) for name in ("pilot.json", "stress.json"))
    require(pilot["schema"] == "parliament_pilot_v1" and stress["schema"] == "parliament_stress_v1"
            and pilot["fixture_sha256"] == bundle["fixtures"]["parliament_economics_v1.json"]
            and pilot["source_sha256"] == sources["scripts/parliament_pilot.py"]
            and stress["archived_G04"]["study_sha256"] == STUDY
            and stress["synthetic"]["source_sha256"] == sources["scripts/parliament_stress.py"],
            "pilot or stress provenance")
    verify_run(bundle)
    verify_cases(repo, bundle)
    require(files == verify_histories(report, bundle["other_checks"]), "unexpected or missing files")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path, help="dist/parliament-economics directory")
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parents[1])
    args = parser.parse_args()
    try:
        verify(args.report, args.repo_root)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, RecursionError) as error:
        parser.error(f"invalid economic evidence ({error})")
    print("Verified local file integrity and test links for 30 cases, 15 lifecycle tests and 66 controls. "
          "Trust, independent replay and release qualification remain unverified.")


if __name__ == "__main__":
    main()
