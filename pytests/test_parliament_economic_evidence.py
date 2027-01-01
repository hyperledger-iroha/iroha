"""Exercise the public P12 integrity contract using small synthetic file trees."""

import hashlib
import json
import re
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from scripts import parliament_economic_evidence as evidence


def write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    data = value if isinstance(value, str) else json.dumps(value)
    path.write_text(data, encoding="utf-8")
    return hashlib.sha256(path.read_bytes()).hexdigest()


class EconomicEvidence(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repo = Path(directory.name)
        self.report = self.repo / "dist" / "parliament-economics"
        self.checks = self.report / "checks.json"
        sources = {}
        # Synthetic Rust-shaped examples keep each named test and each rule
        # distinct, including files that contain both guards and unit tests.
        tests = {(evidence.test_file(test), test.rsplit("::", 1)[1]) for test in evidence.SELECTED_TESTS}
        expressions = {key: [] for key in tests}
        for sites in evidence.FAILURE_SITES.values():
            for site in sites:
                key = site.helper or (evidence.test_file(site.test), site.test.rsplit("::", 1)[1])
                expression = site.expression.replace("@", "")
                locations = expressions.setdefault(key, [])
                if expression not in locations:
                    locations.append(expression)
        bodies = {path: [] for path in evidence.TEST_SOURCES}
        for (path, leaf), statements in sorted(expressions.items()):
            attribute = "#[test]\n" if (path, leaf) in tests else ""
            body = "".join(f"    {statement}\n" for statement in statements or ["assert!(true);"])
            bodies[path].append(f"{attribute}fn {leaf}() {{\n{body}}}\n")
        projected, edits, mutated = {}, {}, {}
        for name in evidence.INPUTS - {evidence.SPEC}:
            examples = "".join(bodies.get(name, []))
            fragments = evidence.REVIEWED_CHANGES.get(name, ())
            original = "".join(before + "\n" for before, _ in fragments) + examples
            sources[name] = write(self.repo / name, original or name)
            projected[name] = original
            if fragments:
                lines = "".join(after + "\n" for _, after in fragments)
                lines = re.sub(r"@([a-z0-9-]+)@", r'off("\1")', lines)
                # Preserve the actual line shifts of the reviewed instrumenter.
                edits[name] = [[0, len(original.splitlines()) - len(examples.splitlines()), lines]]
                projected[name] = lines + examples
                mutated[name] = dict(before=sources[name],
                                     after=hashlib.sha256(projected[name].encode()).hexdigest())
        labels = sorted(evidence.LABELS)
        titles = "".join(f"| {label} · Example {label} |\n" for label in labels)
        sources[evidence.SPEC] = write(self.repo / evidence.SPEC, titles)
        fixtures = {}
        for name in evidence.FIXTURES:
            path = "fixtures/governance/" + name
            sources[path] = fixtures[name] = write(self.repo / path, name)
        reports = {}
        for name in ("README.md", "acceptance.md"):
            write(self.report / name, "Synthetic evidence")
        reports["pilot.json"] = write(self.report / "pilot.json", {
            "schema": "parliament_pilot_v1", "source_sha256": sources["scripts/parliament_pilot.py"],
            "fixture_sha256": fixtures["parliament_economics_v1.json"],
        })
        reports["stress.json"] = write(self.report / "stress.json", {
            "schema": "parliament_stress_v1", "archived_G04": {"study_sha256": evidence.STUDY},
            "synthetic": {"source_sha256": sources["scripts/parliament_stress.py"]},
        })
        verdicts = []
        for name, tip in (("admission", 4), ("funded", 21)):
            base = self.report / "network" / name
            hashes = {}
            pins = {"genesis.hash": f"{tip:064x}", f"{tip:04}.context": f"{tip + 1:064x}"}
            for file in evidence.history_files(name, tip):
                hashes[file] = write(base / file, pins.get(file, {} if file == "manifest.json" else name + file))
            index = dict(test=name, tip=tip, approval=False, reviewer=None, validators=4,
                         individual_queue_rejections=12 if tip == 4 else 0, sha256=hashes,
                         genesis_hash=pins["genesis.hash"], last_context=pins[f"{tip:04}.context"])
            reports[f"network/{name}/index.json"] = write(base / "index.json", index)
            verdicts.append(f"{name.title()} verified on 4 validators through height {tip}. "
                            f"Last authenticated publication at {tip-1}. Queue replies are uncertified.")
            reasons = ["wrong external context", "wrong external genesis", "damaged validator proof",
                       "changed publication root", "changed execution root"]
            if tip == 4:
                reasons += ["damaged signed operation", "damaged queue record"]
            verdicts.extend(f"{name} correctly refused {r}" for r in reasons)
        balances = {"a": "3600", **{str(i): "0" for i in range(12)}}
        rows = [dict(height=h, balances=balances, refusal="denied" if h in (10, 13, 20) else None)
                for h in range(2, 22)]
        reports["ledger.json"] = write(self.report / "ledger.json", dict(
            tip=21, last_authenticated_publication=20, rows=rows, genesis_hash=index["genesis_hash"],
            last_context=index["last_context"]))
        sha = "1" * 64
        baseline = {"core": [k.lower() + "_example" for k in labels], "dm": []}
        selected = evidence.SELECTED_TESTS
        for name in sorted(selected):
            baseline[evidence.control_suite(name)].append(name)
        forward = {kind: set(names) for kind, names in baseline.items()}
        for tests in evidence.CASE_TESTS.values():
            for name in tests:
                forward[evidence.control_suite(name)].add(name)
        cases = {}
        for label in labels:
            row = dict(owner=evidence.owner(label), remaining="Unreviewed", evidence_kind="Synthetic",
                       shared_fixture=evidence.fixture(label), scenario="Example " + label,
                       policy_version=None, independent_reviewer=None)
            for kind, key in (("dm", "model_tests"), ("core", "core_tests")):
                row[key] = sorted(test for test in forward[kind]
                                  if label.lower() in test.split("::")[-1].split("_"))
            cases[label] = row
        controls = {}
        for rule, spec in evidence.CONTROL_RULES.items():
            logs = {kind: hashlib.sha256((rule + kind).encode()).hexdigest()
                    for kind in {evidence.control_suite(name) for name in spec.tests}}
            site = evidence.FAILURE_SITES[rule][0]
            failed = site.test
            suite = evidence.control_suite(failed)
            location, leaf = site.helper or (evidence.test_file(failed), failed.rsplit("::", 1)[1])
            source = projected[location]
            start, end = evidence.function_bounds(source, leaf, is_test=site.helper is None)
            prefix, suffix = site.expression.split("@")
            pos = source.index(prefix + suffix, start, end) + len(prefix)
            line = source.count("\n", 0, pos) + 1
            column = pos - source.rfind("\n", 0, pos)
            mutations = {}
            for path in spec.sources:
                sites = [f"{i}:{m.start() + 1}"
                         for i, text in enumerate(projected[path].splitlines(), 1)
                         for m in re.finditer(re.escape(f'off("{rule}")'), text)]
                mutations[path] = dict(**mutated[path], sites=sites)
            controls[rule] = dict(
                criterion=rule, switch=rule, expected=sorted(spec.tests), mutation_sources=mutations,
                failed_with_rule_disabled=[failed], matched_selected_test=True, log_sha256=logs,
                assertions={failed: dict(at=f"{location}:{line}:{column}", message_sha256=sha, log_sha256=logs[suite])})
            controls[rule]["witness_sha256"] = evidence.witness_digest(rule, controls[rule])
        overlay = {name: sources[name] for name in evidence.REVIEWED_OVERLAY}
        logs = ("updated-core updated-cli updated-model updated-torii updated-replay updated-shared updated-sdk "
                "ledger-review offline-verdict verified-final lower-joined reference-log lifecycle1-hashes "
                "lifecycle1-hashes-after lifecycle1-tests").split()
        sdk = fixtures["economic_reads_v1.json"]
        self.data = dict(
            run="lifecycle1", log_digests=dict.fromkeys(logs, sha), lifecycle_log_sha256=sha,
            overlay=overlay, sdk=sorted(evidence.SDK_COMMISSIONING),
            final_binaries=dict.fromkeys(("iroha3d", "parliament_economic_replay",
                                        "sora_parliament_lifecycle_smoke-abcdef"), sha),
            base_commit="a" * 40, network_base_commit="a" * 40, after_network_revision="a" * 40,
            changed_since_named_capture=[], independent_reviewer=None, fixtures=fixtures,
            cases=cases, core=sorted(forward["core"]), model=sorted(forward["dm"]),
            lifecycle=dict.fromkeys(evidence.LIFECYCLE, "passed"), network_inputs=sources,
            other_sdk_sources={"fixtures/governance/economic_reads_v1.json": sdk},
            other_sdk_checks_reported={"fixture_sha256": sdk}, report_digests=reports,
            other_checks=dict(offline_validator_replay=verdicts, ledger_checkpoints=20),
            evidence_sources=sources.copy(), reverse_controls=dict(
                base="a" * 40, failures=controls, record_sha256=sha,
                baseline_tests=sum(map(len, baseline.values())), baseline_passed=baseline,
                baseline_logs={"dm": sha, "core": sha},
                test_sources={name: sources[name] for name in evidence.TEST_SOURCES},
                test_overlay=overlay.copy(), source_edits=edits,
                binaries={"dm": sha, "core": sha}, mutated_sources=mutated))
        write(self.checks, self.data)

    def verify(self):
        evidence.verify(self.report, self.repo)

    def test_complete_archive(self):
        self.assertEqual((len(evidence.LABELS), len(evidence.LIFECYCLE), len(evidence.CONTROLS)), (30, 15, 106))
        self.assertEqual([len(evidence.history_files(k, v)) for k, v in evidence.HISTORIES.items()], [46, 150])
        self.verify()

    def test_scenario_cannot_drop_a_required_branch_and_reindex_the_rest(self):
        # Leave the label present in the same suite, even for the shared last-unit test.
        for missing in (evidence.NUMBERS + "i14_proportional_rationing",
                        evidence.SETTLEMENTS + "i14_rationed_sellers_keep_all_unsold_units",
                        evidence.LAST_UNIT, evidence.CASE_TESTS["C3"][0], evidence.CASE_TESTS["G04"][0]):
            with self.subTest(missing=missing):
                data = json.loads(json.dumps(self.data))
                suite = "model" if evidence.control_suite(missing) == "dm" else "core"
                data[suite].remove(missing)
                data[suite].append("unrelated::" + missing.split("::")[-1])
                for label, row in data["cases"].items():
                    row[suite + "_tests"] = sorted(name for name in data[suite]
                                                   if label.lower() in name.split("::")[-1].split("_"))
                write(self.checks, data)
                with self.assertRaisesRegex(ValueError, "missing passing test for"):
                    self.verify()

    def test_exchanging_same_file_controls_is_refused(self):
        rows = self.data["reverse_controls"]["failures"]
        a, b = rows["plant-inspector"], rows["plant-evidence"]
        self.assertEqual(a["expected"], b["expected"])
        for key in ("mutation_sources", "assertions", "log_sha256"):
            a[key], b[key] = b[key], a[key]
        a["witness_sha256"] = evidence.witness_digest("plant-inspector", a)
        b["witness_sha256"] = evidence.witness_digest("plant-evidence", b)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "switch|mutation"):
            self.verify()

    def test_exchanging_only_assertions_and_logs_is_refused(self):
        rows = self.data["reverse_controls"]["failures"]
        for left, right in [("plant-inspector", "plant-evidence"), ("review-fresh", "review-fresh-paid")]:
            with self.subTest(left=left, right=right):
                a, b = rows[left].copy(), rows[right].copy()
                self.assertEqual(a["expected"], b["expected"])
                for key in ("assertions", "log_sha256"):
                    a[key], b[key] = b[key], a[key]
                for row in (a, b):
                    row["witness_sha256"] = evidence.witness_digest(row["switch"], row)
                altered = {**self.data["reverse_controls"], "failures": {**rows, left: a, right: b}}
                write(self.checks, {**self.data, "reverse_controls": altered})
                with self.assertRaisesRegex(ValueError, "assertion"):
                    self.verify()

    def test_assignment_inside_selected_test_is_not_an_assertion(self):
        records = self.data["reverse_controls"]
        row = records["failures"]["plant-inspector"]
        assertion = row["assertions"][evidence.COMMISSIONING]
        path, line, _ = assertion["at"].rsplit(":", 2)
        source = self.repo / path
        lines = source.read_text().splitlines(keepends=True)
        lines[int(line) - 1] = "    let id = c.order;\n"
        changed = write(source, "".join(lines))
        for collection in (self.data["evidence_sources"], self.data["network_inputs"],
                           self.data["overlay"], records["test_sources"], records["test_overlay"]):
            if path in collection:
                collection[path] = changed
        assertion["at"] = f"{path}:{line}:5"
        row["witness_sha256"] = evidence.witness_digest("plant-inspector", row)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "assertion"):
            self.verify()

    def test_line_comments_cannot_absorb_executable_rust(self):
        path = evidence.READS_FILE
        suffix = "// positive case\n    row.amount = 1;\n    assert!(row.valid());\n    next();\n"
        original = (self.repo / path).read_text() + suffix
        records = self.data["reverse_controls"]
        projection = evidence.replay_source(path, (self.repo / path).read_text(),
                                            records["source_edits"][path], records["mutated_sources"][path]["after"])
        changed = projection + suffix.replace("\n", " ", 2)
        with self.assertRaisesRegex(ValueError, "mutation"):
            evidence.replay_source(path, original, [[0, len(original.splitlines()), changed]],
                                   hashlib.sha256(changed.encode()).hexdigest())

    def test_selector_spacing_is_permitted_only_in_reviewed_code(self):
        path = evidence.LOAN_FILE
        original = (self.repo / path).read_text()
        records = self.data["reverse_controls"]
        projection = evidence.replay_source(path, original, records["source_edits"][path],
                                            records["mutated_sources"][path]["after"])
        literal = 'off("plant-inspector")'
        suffix = f'// {literal}\nconst SAMPLE: &str = r#"{literal}"#;\n'
        for selector in ('off( "plant-inspector" )', 'off\n  (\n    "plant-inspector"\n  )'):
            with self.subTest(selector=selector):
                changed = projection.replace(literal, selector) + suffix
                sites = {rule: {} for rule in evidence.CONTROLS}
                result = evidence.replay_source(
                    path, original + suffix, [[0, len((original + suffix).splitlines()), changed]],
                    hashlib.sha256(changed.encode()).hexdigest(), sites=sites)
                self.assertEqual(result, changed)
                pos = changed.index(selector)
                line = changed.count("\n", 0, pos) + 1
                col = pos - changed.rfind("\n", 0, pos)
                self.assertEqual(sites["plant-inspector"], {path: [f"{line}:{col}"]})
                # Identical spelling in comments or strings is never an editable selector.
                for offset in (suffix.index(literal), suffix.rindex(literal)):
                    changed_suffix = suffix[:offset] + selector + suffix[offset + len(literal):]
                    with self.assertRaisesRegex(ValueError, "mutation"):
                        evidence.reviewed_sites(path, original + suffix, projection + changed_suffix)

    def test_switch_and_assertion_must_resolve_to_the_reviewed_source(self):
        path = "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/vectors/guidance_vectors/commissioning.rs"
        for site, at in (("999999:1", None), (None, evidence.LOAN_FILE + ":1:1"),
                         (None, path + ":999999:1"), (None, path + ":1:999999")):
            with self.subTest(site=site, at=at):
                changed = json.loads(json.dumps(self.data))
                row = changed["reverse_controls"]["failures"]["plant-inspector"]
                if site:
                    row["mutation_sources"][evidence.LOAN_FILE]["sites"] = [site]
                if at:
                    row["assertions"][evidence.COMMISSIONING]["at"] = at
                write(self.checks, changed)
                with self.assertRaisesRegex(ValueError, "switch|assertion"):
                    self.verify()

    def test_measured_test_files_and_overlay_cannot_be_omitted(self):
        for field in ("test_sources", "test_overlay"):
            with self.subTest(field=field):
                changed = json.loads(json.dumps(self.data))
                changed["reverse_controls"][field] = {}
                write(self.checks, changed)
                with self.assertRaisesRegex(ValueError, "test sources|overlay"):
                    self.verify()

    def test_second_review_implementation_and_regression_inputs_are_mandatory(self):
        tests = "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/"
        for path in (evidence.SETTLEMENT_FILE, evidence.READS_FILE,
                     "formal/lean/Iroha/Isi/Governance/Economics.lean",
                     tests + "reimbursement/availability.rs", tests + "state_execution/reserved/plant.rs"):
            with self.subTest(path=path):
                changed = json.loads(json.dumps(self.data))
                for key in ("evidence_sources", "network_inputs"):
                    changed[key].pop(path, None)
                write(self.checks, changed)
                with self.assertRaisesRegex(ValueError, "missing inputs"):
                    self.verify()

    def test_swapped_switch_labels_still_fail_with_new_site_and_file_hashes(self):
        records = self.data["reverse_controls"]
        path = evidence.LOAN_FILE
        changes = records["source_edits"][path]
        start, stop, inserted = changes[0]
        swapped = inserted.replace('"plant-inspector"', '"other"').replace(
            '"plant-evidence"', '"plant-inspector"').replace('"other"', '"plant-evidence"')
        self.assertNotEqual(inserted, swapped)
        changes[0] = [start, stop, swapped]
        after = hashlib.sha256(swapped.encode()).hexdigest()
        records["mutated_sources"][path]["after"] = after
        for rule, row in records["failures"].items():
            if path in row["mutation_sources"]:
                row["mutation_sources"][path].update(
                    after=after, sites=[f"{i}:{m.start() + 1}"
                                       for i, line in enumerate(swapped.splitlines(), 1)
                                       for m in re.finditer(re.escape(f'off("{rule}")'), line)])
                row["witness_sha256"] = evidence.witness_digest(rule, row)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "unreviewed mutation"):
            self.verify()

    def test_only_the_recorded_test_or_its_approved_helper_can_assert(self):
        records = self.data["reverse_controls"]
        row = records["failures"]["plant-inspector"]
        assertion = row["assertions"][evidence.COMMISSIONING]

        other = records["failures"]["smallest-roll"]["assertions"][evidence.ROLL_TOO_SMALL]
        wrong_test = records["failures"]["plant-early-repay"]["assertions"][evidence.COMMISSIONING]
        for wrong in (other, wrong_test):
            with self.subTest(location=wrong["at"]):
                assertion["at"] = wrong["at"]
                row["witness_sha256"] = evidence.witness_digest("plant-inspector", row)
                write(self.checks, self.data)
                with self.assertRaisesRegex(ValueError, "assertion provenance"):
                    self.verify()

    def test_each_reviewed_failure_is_an_unambiguous_executable_expression(self):
        self.assertEqual(evidence.FAILURE_SITES.keys(), evidence.CONTROL_RULES.keys())
        records = self.data["reverse_controls"]
        sources = {p: (self.repo / p).read_text() for p in evidence.TEST_SOURCES}
        sources.update(evidence.replay_sites(self.repo, records)[1])
        for rule, sites in evidence.FAILURE_SITES.items():
            self.assertTrue(sites)
            for site in sites:
                with self.subTest(rule=rule, test=site.test):
                    self.assertIn(site.test, evidence.CONTROL_RULES[rule].tests)
                    path, name = site.helper or (evidence.test_file(site.test), site.test.split("::")[-1])
                    source = sources[path]
                    start, end = evidence.function_bounds(source, name, is_test=site.helper is None)
                    before, after = site.expression.split("@")
                    pos = source.index(before + after, start, end) + len(before)
                    line = source.count("\n", 0, pos) + 1
                    col = pos - source.rfind("\n", 0, pos)
                    evidence.assertion_inside(rule, site.test, {"at": f"{path}:{line}:{col}"}, sources)
                    with self.assertRaisesRegex(ValueError, "assertion"):
                        evidence.assertion_inside(rule, site.test, {"at": f"{path}:{line}:{col + 1}"}, sources)

    def test_literal_or_commented_failure_site_cannot_supply_an_assertion(self):
        rule = "plant-inspector"
        site, = evidence.FAILURE_SITES[rule]
        expression = site.expression.removeprefix("@")
        name = site.test.rsplit("::", 1)[1]
        for before, after in (("/* ", " */"), ('let text = r#"', '"#;'), ("// ", "")):
            with self.subTest(before=before):
                source = f"#[test]\nfn {name}() {{\n    {before}{expression}{after}\n}}\n"
                at = f"{evidence.PLANT_TESTS}:3:{5 + len(before)}"
                with self.assertRaisesRegex(ValueError, "assertion"):
                    evidence.assertion_inside(rule, site.test, {"at": at}, {evidence.PLANT_TESTS: source})

    def test_rehashing_a_removed_regression_is_refused(self):
        name = evidence.AVAILABILITY + "g03_availability_cursor_cannot_advance_on_rollback_or_overflow"
        path = evidence.test_file(name)
        source = self.repo / path
        changed = write(source, source.read_text().replace(name.rsplit("::", 1)[-1], "removed"))
        for key in ("evidence_sources", "network_inputs", "overlay"):
            self.data[key][path] = changed
        for key in ("test_sources", "test_overlay"):
            self.data["reverse_controls"][key][path] = changed
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "Rust function"):
            self.verify()

    def test_new_controls_and_forward_only_regressions_are_required(self):
        controls = self.data["reverse_controls"]
        for rule in ("workout-evidence", "loss-evidence", "fee-lapse", "plant-window", "consents-lapse",
                     "pledge-stays", "policy-once", "order-once", "order-height", "grant-identity",
                     "shared-title", "plant-read", "plant-award-term", "lapse-marker"):
            with self.subTest(rule=rule):
                original = controls["failures"].pop(rule)
                write(self.checks, self.data)
                with self.assertRaisesRegex(ValueError, "reverse controls"):
                    self.verify()
                controls["failures"][rule] = original
        self.assertIn(evidence.FEE_LAPSE, controls["failures"]["fee-lapse"]["expected"])
        for test in evidence.REGRESSIONS:
            with self.subTest(test=test):
                kind = evidence.control_suite(test)
                controls["baseline_passed"][kind].remove(test)
                controls["baseline_tests"] -= 1
                write(self.checks, self.data)
                with self.assertRaisesRegex(ValueError, "missing passing test"):
                    self.verify()
                controls["baseline_passed"][kind].append(test)
                controls["baseline_tests"] += 1

    def test_plant_service_and_sealed_counts_need_their_own_controls(self):
        for name in ("plant-class", "plant-arrears", "plant-fee", "excluded-counted",
                     "unfiled-after-expiry", "filed-within-awards"):
            with self.subTest(name=name):
                changed = json.loads(json.dumps(self.data))
                del changed["reverse_controls"]["failures"][name]
                write(self.checks, changed)
                with self.assertRaisesRegex(ValueError, "reverse controls"):
                    self.verify()

    def test_unrelated_passing_test_cannot_witness_commissioning(self):
        # Even a test in both passing suites with its own reported assertion
        # and a true matched flag is insufficient for this inspector check.
        failures = self.data["reverse_controls"]["failures"]
        row = failures["plant-inspector"]
        self.assertEqual(row["expected"], [
            "smartcontracts::isi::producer_finance::tests::vectors::guidance_vectors::"
            "commissioning::g03_commissioning_survives_restore_and_suspension_without_moving_cash"
        ])
        for name in ("i18_example", evidence.PARTIAL_PLANT):
            for rename_expected in (False, True):
                with self.subTest(test=name, rename_expected=rename_expected):
                    changed = json.loads(json.dumps(self.data))
                    control = changed["reverse_controls"]["failures"]["plant-inspector"]
                    if rename_expected:
                        control["expected"] = [name]
                    control["failed_with_rule_disabled"] = [name]
                    control["assertions"] = {name: next(iter(row["assertions"].values()))}
                    write(self.checks, changed)
                    with self.assertRaisesRegex(ValueError, "wrong regression for plant-inspector"):
                        self.verify()

    def test_relabelled_source_and_unrelated_aggregate_are_refused(self):
        records = self.data["reverse_controls"]
        rows = records["failures"]
        paths = records["mutated_sources"]
        mutations = (
            ("plant-class", {evidence.BOOK_FILE: dict(**paths[evidence.BOOK_FILE], sites=["900:1"])}),
            ("plant-late", {evidence.LOAN_FILE: dict(**paths[evidence.LOAN_FILE], sites=[])}),
            ("plant-fee", rows["plant-stage"]["mutation_sources"]),
            ("restore-hold", {evidence.OFFICE_FILE: dict(**paths[evidence.OFFICE_FILE], sites=["901:1"])}),
            ("seal-window", {evidence.ORIGIN_FILE: dict(
                before=paths[evidence.ORIGIN_FILE]["before"], after="f" * 64, sites=["902:1"])}),
        )
        for rule, value in mutations:
            with self.subTest(rule=rule):
                changed = json.loads(json.dumps(self.data))
                changed["reverse_controls"]["failures"][rule]["mutation_sources"] = value
                write(self.checks, changed)
                with self.assertRaisesRegex(ValueError, "switch|mutation"):
                    self.verify()
        records["mutated_sources"] = {
            "Cargo.toml": dict(before=self.data["evidence_sources"]["Cargo.toml"], after="e" * 64)}
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "instrumented sources"):
            self.verify()

    def test_model_assertion_must_match_its_log_and_passing_suites(self):
        control = self.data["reverse_controls"]["failures"]["seal-height"]
        self.assertEqual(control["expected"], [
            "governance::economics::reads::mandate::tests::"
            "g03_sealed_intake_counts_only_committed_filings_at_exclusive_expiry"
        ])
        for field, value in (("at", evidence.LOAN_FILE + ":4:2"), ("log_sha256", "e" * 64),
                             ("message_sha256", "invalid")):
            with self.subTest(field=field):
                changed = json.loads(json.dumps(self.data))
                row = changed["reverse_controls"]["failures"]["seal-height"]
                row["assertions"][evidence.REPORTED_COUNTS][field] = value
                write(self.checks, changed)
                with self.assertRaisesRegex(ValueError, "assertion provenance"):
                    self.verify()
        controls = self.data["reverse_controls"]
        controls["baseline_passed"]["dm"].remove(evidence.REPORTED_COUNTS)
        controls["baseline_passed"]["core"].append(evidence.REPORTED_COUNTS)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "missing passing test"):
            self.verify()

    def test_wrong_owner_missing_witness_and_changed_test_identity(self):
        for path, value in [
            ("cases.I18.owner", "Nobody"), ("cases.G04.core_tests", ["i18_example"]),
            ("core", ["i01_example", "i01_example"]), ("independent_reviewer", "approved"),
            ("lifecycle.unrelated", "passed"), ("changed_since_named_capture", ["Cargo.lock"]),
            ("network_inputs.Cargo.toml", "3" * 64),
            ("reverse_controls.base", "b" * 40),
            ("reverse_controls.baseline_tests", 1),
            ("reverse_controls.failures.plant-late.switch", "plant-class"),
            ("reverse_controls.failures.one-group.expected", ["i18_example"]),
            ("reverse_controls.failures.smallest-roll.assertions", {}),
            ("reverse_controls.failures.smallest-roll.log_sha256", {"core": "1" * 64}),
            ("reverse_controls.test_sources", {"unmeasured.rs": "0" * 64}),
            ("reverse_controls.test_overlay", {"Cargo.toml": "1" * 64}),
            ("log_digests.lifecycle1-hashes-after", "2" * 64),
            ("reverse_controls.failures.one-group.failed_with_rule_disabled", ["missing"]),
            ("reverse_controls.failures.one-group.failed_with_rule_disabled", []),
            ("reverse_controls.failures.one-group.log_sha256", []),
            ("reverse_controls.failures.plant-late.matched_selected_test", False),
            ("reverse_controls.failures.seal-window.matched_selected_test", 1),
            ("other_checks.offline_validator_replay", []),
        ]:
            with self.subTest(path=path):
                changed = json.loads(json.dumps(self.data))
                parts = path.split(".")
                if path.startswith("network_inputs."):
                    parts = ["network_inputs", "Cargo.toml"]
                obj = changed
                for part in parts[:-1]:
                    obj = obj[part]
                obj[parts[-1]] = value
                write(self.checks, changed)
                with self.assertRaises(ValueError):
                    self.verify()

    def test_equal_named_source_hashes_do_not_excuse_a_revision_change(self):
        for field in ("base_commit", "network_base_commit", "after_network_revision"):
            with self.subTest(field=field):
                write(self.checks, {**self.data, field: "b" * 40})
                with self.assertRaisesRegex(ValueError, "different revisions"):
                    self.verify()

    def test_matching_truncated_overlay_is_rejected(self):
        path = "crates/iroha_core/src/smartcontracts/isi/producer_finance/tests/vectors/guidance_vectors/commissioning.rs"
        self.data["overlay"] = {path: self.data["evidence_sources"][path]}
        self.data["reverse_controls"]["test_overlay"] = self.data["overlay"].copy()
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "overlay"):
            self.verify()

    def test_new_translation_and_read_generator_must_be_measured(self):
        for path in ("crates/iroha_data_model/examples/economic_read_vectors.rs",
                     "formal/lean/ParliamentUpgrade/Economics.lean",
                     "scripts/formal/parliament_g3_refinement.py"):
            with self.subTest(path=path):
                changed = json.loads(json.dumps(self.data))
                for key in ("evidence_sources", "network_inputs"):
                    changed[key].pop(path, None)
                write(self.checks, changed)
                with self.assertRaisesRegex(ValueError, "missing inputs"):
                    self.verify()

    def test_schedule_checks_must_pass_under_their_own_names(self):
        for suffix in ("requires_whole_draws_within_the_original_schedule",
                       "binds_each_external_disposition_to_its_draw",
                       "fits_the_same_draws_to_principal_and_revision",
                       "distinguishes_empty_and_consent_only_imports_at_expiry"):
            with self.subTest(suffix=suffix):
                changed = json.loads(json.dumps(self.data))
                changed["sdk"] = [name for name in changed.get("sdk", []) if not name.endswith(suffix)]
                write(self.checks, changed)
                with self.assertRaisesRegex(ValueError, "SDK"):
                    self.verify()

    def test_external_index_digest_matches_the_bytes_actually_checked(self):
        pin = hashlib.sha256(self.checks.read_bytes()).hexdigest()
        evidence.verify(self.report, self.repo, checks_sha256=pin)
        # A syntactically valid reserialization keeps all internal links.
        self.checks.write_bytes(self.checks.read_bytes() + b"\n")
        with self.assertRaisesRegex(ValueError, "index digest"):
            evidence.verify(self.report, self.repo, checks_sha256=pin)

    def test_changed_source_fixture_history_and_report(self):
        for path in (self.repo / "Cargo.lock", self.repo / "fixtures/governance/economic_reads_v1.json",
                     self.report / "network/admission/admission-2/refusal-0.nrt",
                     self.report / "network/funded/validator-3/0021.nrt", self.report / "ledger.json"):
            with self.subTest(path=path):
                original = path.read_bytes()
                path.write_bytes(b"altered")
                with self.assertRaisesRegex(ValueError, "digest mismatch"):
                    self.verify()
                path.write_bytes(original)

    def test_substituted_history_entry_even_if_all_hashes_match(self):
        path = self.report / "network/admission/index.json"
        index = json.loads(path.read_bytes())
        files = index["sha256"]
        files["extra"] = files.pop("validator-1/0004.nrt")
        (path.parent / "validator-1/0004.nrt").rename(path.parent / "extra")
        self.data["report_digests"]["network/admission/index.json"] = write(path, index)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "incomplete admission history"):
            self.verify()

    def test_rehashed_duplicate_history(self):
        base = self.report / "network"
        index = json.loads((base / "funded/index.json").read_bytes())
        index["genesis_hash"] = (base / "admission/genesis.hash").read_text()
        index["sha256"]["genesis.hash"] = write(base / "funded/genesis.hash", index["genesis_hash"])
        self.data["report_digests"]["network/funded/index.json"] = write(base / "funded/index.json", index)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "shared genesis"):
            self.verify()

    def test_rehashed_ledger_change_on_refusal(self):
        path = self.report / "ledger.json"
        ledger = json.loads(path.read_bytes())
        ledger["rows"][8]["balances"].update({"a": "3599", "0": "1"})
        self.data["report_digests"]["ledger.json"] = write(path, ledger)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "refusal moved funds"):
            self.verify()

    def test_duplicate_key(self):
        self.checks.write_text('{"core":[],"core":[]}', encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.verify()

    def test_unsafe_paths_and_symlinks(self):
        for name in ("/absolute", "foo/../Cargo.lock", "./Cargo.lock", "scripts//file", "a\\b"):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "invalid path"):
                evidence.relative(name)
        scripts = self.repo / "scripts"
        scripts.rename(self.repo / "moved")
        scripts.symlink_to("moved", target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "symlink"):
            self.verify()
        (self.report / "unexpected").symlink_to("checks.json")
        with self.assertRaisesRegex(ValueError, "symlink"):
            self.verify()


if __name__ == "__main__":
    unittest.main()
