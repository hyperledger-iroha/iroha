#!/usr/bin/env python3
"""Tests for five_kind_evidence.py on small, self-made compiler outputs.

    python3 -B -m unittest -q test_five_kind_evidence

Each test builds a throwaway git repository holding the compiler sources the
adapter looks for, real Norito ProgramBundleV2 files with tiny programs, the
two public profiles and logs in the compiler's own line formats.  Nothing
here is a real tape.
"""
import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import five_kind_evidence as fk  # noqa: E402
import release_gate as rg  # noqa: E402
from norito import encode  # noqa: E402
from norito.crc64 import crc64  # noqa: E402
from norito.header import NoritoHeader  # noqa: E402

COMPILER_TEXT = ("fn compile_five_kind_wallet_program_bundle_group_four() {}\n"
                 "fn rederive_four_variable_fixed_point_public_profile() {}\n")
TEST_PREFIX = ("native::engine::adversarial_tests::archive_remove_successor_"
               "tests::pending_state::authenticated::recursion::compiler::")
# A hermetic git: no user or system configuration, so no signing setup.
GIT_ENV = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull,
           "GIT_CONFIG_SYSTEM": os.devnull, "GIT_AUTHOR_NAME": "fixture",
           "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
           "GIT_COMMITTER_NAME": "fixture",
           "GIT_COMMITTER_EMAIL": "fixture@example.invalid"}


def quiet_main(argv):
    """Run the adapter's command line with its console output captured."""
    with contextlib.redirect_stdout(io.StringIO()), \
            contextlib.redirect_stderr(io.StringIO()):
        return fk.main(argv)


def git(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], env=GIT_ENV,
                          check=True, capture_output=True,
                          text=True).stdout.strip()


def programs(tag):
    """Ten distinct tiny programs in bundle order."""
    return ([f"{tag}-p{k}".encode() * (k + 1) for k in range(5)],
            [f"{tag}-s{k}".encode() * (k + 2) for k in range(5)])


def bundle_bytes(tag):
    primary, secondary = programs(tag)
    return encode({"version": 2, "primary": tuple(primary),
                   "secondary": tuple(secondary)},
                  fk.BUNDLE_SCHEMA, fk.PROGRAM_BUNDLE_V2, flags=fk.V1_LAYOUT_FLAGS)


def pins(tag):
    return {"primary": [f"{k + 1:x}{tag}".ljust(64, "a")[:64] for k in range(5)],
            "secondary": [f"{k + 6:x}{tag}".ljust(64, "b")[:64]
                          for k in range(5)]}


def profile_bytes(tag):
    doc = {"schema": fk.PROFILE_SCHEMA, **pins(tag),
           "primary_dimensions": {"x": 1, "y": 2},
           "secondary_dimensions": {"x": 3, "y": 4}}
    return (json.dumps(doc, indent=2) + "\n").encode()


def compile_log(tags, payment="1"):
    """The compiler prints a genuine bundle for every round before equality.

    `payment` stands for the fresh final Payment's BLAKE3: every pass proves
    with fresh entropy, so separate passes print different values.
    """
    lines = [f"test {TEST_PREFIX}fixed_point::compile_five_kind_wallet_"
             "program_bundle_group_four ... authentic geometry"]
    for n, tag in enumerate(tags, start=1):
        lines.append(f"round {n} fresh Send decisions [true, true, true, true]"
                     " actual Payment Sizes { peer: 10231, envelope: 9382, "
                     'companion: 749, pair: 8480 } Hash("'
                     + f"{payment}{n}" * 32 + '")')
        if n < len(tags):
            data = bundle_bytes(tag)
            lines.append(f"five-kind round {n} genuine bundle {len(data)} B "
                         f'Hash("{fk.blake3_hex(data)}")')
    lines.append('final A Payment 10231 B Hash("' + payment * 64 + '"), B status '
                 'Hash("' + "2" * 64 + '"), B exact pair 9162 B Hash("'
                 + "3" * 64 + '"), Credited Hash("' + "4" * 64 + '")')
    lines.append("fixed-point program geometry [G], retail ProgramTransport"
                 "Sizes { payment_pair: 8480, payment_envelope: 9382, "
                 "payment_peer: 10231, receive_status_peer: 9765, "
                 "later_send_status_peer: 9825 }")
    lines.append("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured")
    return "\n".join(lines) + "\n"


def rederive_log(tag):
    p = pins(tag)
    lines = [f"test {TEST_PREFIX}fixed_point::rederive_four_variable_fixed_"
             "point_public_profile ... "]
    for side in ("primary", "secondary"):
        for k, pin in enumerate(p[side]):
            lines.append(f"five-kind census: side={side} kind={k} digest={pin}"
                         " sx=21 sz=23 k=4")
    lines.append("test result: ok. 1 passed; 0 failed; 0 ignored")
    return "\n".join(lines) + "\n"


class Fixture(unittest.TestCase):
    """One repository, one exported build tree and one compiler run."""

    rounds = ("r1", "fixed", "fixed")

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="five-kind-evidence-"))
        self.addCleanup(shutil.rmtree, self.tmp)
        self.repo = self.tmp / "repo"
        exp = self.repo / fk.EXPERIMENT
        (exp / "src").mkdir(parents=True)
        (exp / "fixtures").mkdir()
        (self.repo / fk.COMPILER_SOURCE).write_text(COMPILER_TEXT)
        (self.repo / fk.RUNNER_SOURCE).write_text("# runner\n")
        (self.repo / "Cargo.toml").write_text("[workspace]\n")
        git(self.tmp, "init", "-q", "-b", "optimizations", str(self.repo))
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "compiler")
        self.commit = git(self.repo, "rev-parse", "HEAD")
        self.tree = self.tmp / "tree"
        shutil.copytree(self.repo, self.tree,
                        ignore=shutil.ignore_patterns(".git"))
        (self.tree / fk.EXPERIMENT / "target").mkdir()  # build output, ignored
        self.run_dir = self.tmp / "run"
        self.final = self.run_dir / "final"
        self.final.mkdir(parents=True)
        for n, tag in enumerate(self.rounds, start=1):
            self.final.with_suffix(f".round-{n}.unqualified.norito") \
                .write_bytes(bundle_bytes(tag))
        (self.final / "program-bundle.norito").write_bytes(
            bundle_bytes(self.rounds[-1]))
        (self.final / "public-program-profile.json").write_bytes(
            profile_bytes("f"))
        self.independent = self.run_dir / "independent-profile.json"
        self.independent.write_bytes(profile_bytes("f"))
        self.log = self.run_dir / "five.log"
        self.log.write_text(compile_log(self.rounds))
        self.rederive = self.run_dir / "rederive.log"
        self.rederive.write_text(rederive_log("f"))
        self.inputs = None
        self.receipt_path = self.sealed_receipt()
        self.code = None

    def sealed_receipt(self):
        """A sealed fixture receipt: device artifacts and exported originals."""
        sealed = self.tmp / "sealed"
        files = {"software-device": {"program-bundle.norito": b"bundle"},
                 "originals": {"a.cap": b"capsule", "a.cr": b"completion"}}
        listing = {}
        for top, entries in files.items():
            (sealed / top).mkdir(parents=True)
            for name, data in entries.items():
                (sealed / top / name).write_bytes(data)
                listing.setdefault(top, {})[name] = {
                    "bytes": len(data), "sha256": fk.sha256(data)}
        path = sealed / "receipt.json"
        path.write_text(json.dumps({"files": listing}))
        return path

    def args(self, *extra, output=None):
        out = output or self.tmp / f"evidence-{len(os.listdir(self.tmp))}.json"
        argv = ["build", "--repo", str(self.repo), "--revision", self.commit,
                "--branch", "optimizations", "--build-tree", str(self.tree),
                "--final", str(self.final),
                "--independent-profile", str(self.independent),
                "--compiler-log", str(self.log),
                "--compiler-log", str(self.rederive),
                "--output", str(out), *extra]
        if self.receipt_path:
            argv += ["--originals-receipt", str(self.receipt_path)]
        if self.inputs:
            argv += ["--inputs", str(self.inputs)]
        return argv, out

    def build(self, *extra, code=None):
        argv, out = self.args(*extra)
        self.code = quiet_main(argv)
        if code is not None:
            self.assertEqual(self.code, code)
        self.assertIn(self.code, (0, 1))
        return json.loads(out.read_text()), out

    def source(self, ev, role):
        return next(s for s in ev["candidate"]["sources"] if s["role"] == role)

    def gate(self, ev, name):
        return next(g for g in rg.evaluate(ev)["gates"] if g.name == name)


class Mapping(Fixture):
    def test_rounds_and_closing_run_carry_exact_tape_hashes(self):
        ev, _ = self.build()
        self.assertEqual([r["round"] for r in ev["rounds"]], [1, 2, 3])
        primary, secondary = programs("fixed")
        want = {}
        for k, kind in enumerate(fk.BUNDLE_ORDER):
            want[f"{kind}/primary"] = fk.sha256(primary[k])
            want[f"{kind}/secondary"] = fk.sha256(secondary[k])
        self.assertEqual(ev["rounds"][2]["tapes"], want)
        self.assertEqual(ev["closing_run"]["installed_tapes"], want)
        self.assertEqual(ev["closing_run"]["recompiled_tapes"], want)
        self.assertEqual(ev["candidate"]["tuple_digest"],
                         rg.tuple_digest(want, fk.KEYS))
        self.assertEqual(ev["candidate"]["source_revision"], self.commit)

    def test_bundle_order_maps_to_gate_kinds(self):
        ev, _ = self.build()
        primary, _ = programs("fixed")
        # program_bundle.rs orders Receive, Send, Bootstrap, Control, ArchiveSent.
        self.assertEqual(ev["rounds"][2]["tapes"]["Receive/primary"],
                         fk.sha256(primary[0]))
        self.assertEqual(ev["rounds"][2]["tapes"]["LoadControl/primary"],
                         fk.sha256(primary[3]))
        self.assertEqual(ev["rounds"][2]["tapes"]["ArchiveSent/primary"],
                         fk.sha256(primary[4]))

    def test_unpersisted_evidence_stays_absent(self):
        ev, _ = self.build()
        for key in ("determinism", "controls", "budget", "authority"):
            self.assertNotIn(key, ev)
        self.assertTrue(all("proofs" not in r for r in ev["rounds"]))
        self.assertNotIn("proofs", ev["closing_run"])
        self.assertNotIn("verifier", ev["closing_run"])
        fields = [m["field"] for m in ev["adapter"]["not_persisted"]]
        self.assertIn("rounds[].proofs", fields)

    def test_one_equality_is_not_a_fixed_point_for_the_gate(self):
        ev, _ = self.build()
        rep = rg.evaluate(ev)
        fp = self.gate(ev, "fixed point")
        self.assertEqual(fp.status, rg.INCOMPLETE)
        self.assertIn("one more identical round is needed", fp.missing[0])
        self.assertEqual(rep["exit_code"], 2)
        self.assertIs(rep["release_eligible"], False)
        self.assertIs(rep["fixed_point_verified"], False)

    def test_bound_unpatched_candidate_passes_its_gate(self):
        ev, _ = self.build(code=0)
        g = self.gate(ev, "candidate")
        self.assertEqual(g.status, rg.PASS, g.failures + g.missing)
        tree = ev["candidate"]["build_tree"]
        self.assertEqual(tree["differing_paths"], [])
        self.assertEqual(tree["compared_files"], 3)
        self.assertEqual(tree["extra_paths"], [])

    def test_branch_ancestry_and_compiler_presence_are_reported(self):
        ev, _ = self.build()
        branch = ev["candidate"]["sources"][0]["branch"]
        self.assertTrue(branch["contains_revision"])
        self.assertTrue(branch["head_has_compiler"])
        git(self.repo, "rm", "-q", "-r", fk.EXPERIMENT)
        git(self.repo, "commit", "-q", "-m", "remove the compiler")
        ev, _ = self.build()
        branch = ev["candidate"]["sources"][0]["branch"]
        self.assertTrue(branch["contains_revision"])
        self.assertFalse(branch["head_has_compiler"])

    def test_sizes_come_from_the_closing_chain_log(self):
        ev, _ = self.build()
        objects = {o["label"]: o for o in ev["sizes"]["objects"]}
        payment = objects["closing-chain Send Payment (complete IPM1)"]
        self.assertEqual(payment["bytes"], 10231)
        self.assertEqual(payment["measured_on"], "closing_run")
        self.assertEqual(payment["candidate_bundle_sha256"],
                         ev["candidate"]["program_bundle_sha256"])
        self.assertEqual(objects["max-depth Receive CreditStatus"]["bytes"],
                         9765)
        self.assertEqual(objects["max-depth later-Send CreditStatus"]["bytes"],
                         9825)

    def test_copied_round_file_breaks_the_stop_rule(self):
        for n, tag in enumerate(("fixed",) * 3, start=1):
            self.final.with_suffix(f".round-{n}.unqualified.norito") \
                .write_bytes(bundle_bytes(tag))
        self.log.write_text(compile_log(("fixed",) * 3))
        ev, _ = self.build(code=1)
        self.assertEqual(self.gate(ev, "fixed point").status, rg.PASS)
        close = self.gate(ev, "closing run")
        self.assertEqual(close.status, rg.INCOMPLETE)
        self.assertIn("closing chain has no proof ledger", close.missing)
        # The compiler returns at the first equality, so this history is
        # impossible: round 2 already equals round 1.
        rule = self.source(ev, "compiler stop rule")
        self.assertEqual(rule["outcome"], "differs")
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)
        self.assertIs(rg.evaluate(ev)["fixed_point_verified"], False)


class Independence(Fixture):
    def test_patched_build_tree_fails_the_candidate(self):
        (self.tree / fk.COMPILER_SOURCE).write_text(COMPILER_TEXT + "// mask\n")
        ev, _ = self.build()
        self.assertEqual(ev["candidate"]["build_tree"]["differing_paths"],
                         [fk.COMPILER_SOURCE])
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_extra_source_file_is_reported(self):
        (self.tree / fk.EXPERIMENT / "src" / "added.rs").write_text("x\n")
        ev, _ = self.build(code=1)
        self.assertEqual(ev["candidate"]["build_tree"]["extra_paths"],
                         [fk.EXPERIMENT + "/src/added.rs"])
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_without_a_build_tree_the_candidate_is_incomplete(self):
        argv, out = self.args()
        i = argv.index("--build-tree")
        del argv[i:i + 2]
        self.assertEqual(quiet_main(argv), 0)
        ev = json.loads(out.read_text())
        g = self.gate(ev, "candidate")
        self.assertEqual(g.status, rg.INCOMPLETE)

    def test_revision_without_the_compiler_fails(self):
        (self.repo / fk.COMPILER_SOURCE).write_text("fn other() {}\n")
        git(self.repo, "commit", "-q", "-am", "drop tests")
        self.commit = git(self.repo, "rev-parse", "HEAD")
        ev, _ = self.build()
        self.assertEqual(ev["candidate"]["sources"][0]["outcome"], "missing")
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_final_bundle_differing_from_the_last_round_fails(self):
        (self.final / "program-bundle.norito").write_bytes(bundle_bytes("x"))
        ev, _ = self.build()
        rec = self.source(ev, "final bundle equals the last compile round")
        self.assertEqual(rec["outcome"], "differs")
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_independent_profile_mismatch_fails(self):
        self.independent.write_bytes(profile_bytes("e"))
        ev, _ = self.build()
        rec = self.source(ev, "independently reloaded profile")
        self.assertEqual(rec["outcome"], "differs")
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_census_must_equal_the_independent_profile(self):
        self.rederive.write_text(rederive_log("e"))
        ev, _ = self.build()
        rec = self.source(ev, "rederive census against the independent profile")
        self.assertEqual(rec["outcome"], "differs")

    def test_logs_without_both_passing_tests_fail(self):
        self.rederive.write_text("nothing here\n")
        ev, _ = self.build()
        rec = self.source(ev, "compiler and rederive tests passed")
        self.assertEqual(rec["outcome"], "missing")
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_compact_flag_encoding_is_malformed(self):
        # The same ten tapes under COMPACT_LEN: another valid Norito encoding,
        # but not the one the compiler writes.
        primary, secondary = programs("fixed")
        compact = encode({"version": 2, "primary": tuple(primary),
                          "secondary": tuple(secondary)},
                         fk.BUNDLE_SCHEMA, fk.PROGRAM_BUNDLE_V2, flags=0x02)
        self.assertNotEqual(compact, bundle_bytes("fixed"))
        (self.final / "program-bundle.norito").write_bytes(compact)
        ev, _ = self.build(code=1)
        rec = self.source(ev, "final program bundle")
        self.assertEqual(rec["outcome"], "malformed")
        self.assertIn("header flags", rec["detail"])
        self.assertNotIn("closing_run", ev)
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_corrupted_checksum_is_malformed(self):
        good = bundle_bytes("fixed")
        hdr, payload = NoritoHeader.decode(good)
        bad = NoritoHeader(schema_hash=hdr.schema_hash,
                           payload_length=len(payload),
                           checksum=crc64(payload) ^ 1,
                           flags=hdr.flags).encode() + payload
        (self.final / "program-bundle.norito").write_bytes(bad)
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, "final program bundle")["outcome"],
                         "malformed")

    def test_other_schema_is_malformed(self):
        data = encode({"version": 2, "primary": tuple(programs("f")[0]),
                       "secondary": tuple(programs("f")[1])},
                      fk.SchemaDescriptor.type_name("other.Bundle"),
                      fk.PROGRAM_BUNDLE_V2, flags=fk.V1_LAYOUT_FLAGS)
        (self.final / "program-bundle.norito").write_bytes(data)
        ev, _ = self.build()
        self.assertEqual(self.source(ev, "final program bundle")["outcome"],
                         "malformed")

    def test_cited_input_sources_are_checked(self):
        cited = self.tmp / "decision.md"
        cited.write_text("issuer not selected\n")
        self.inputs = self.tmp / "inputs.json"
        self.inputs.write_text(json.dumps({
            "sizes": {"caps": {"payment_envelope": {
                "bytes": 10034,
                "source": {"path": str(cited), "sha256": "0" * 64}}}},
            "authority": {"issuer_selected": False, "evidence": {
                "issuer_selected": {"source": {"path": str(self.tmp / "gone")}}}},
        }))
        doc = json.loads(self.inputs.read_text())
        doc["budget"] = {"target_log2": -32, "source": {
            "git": f"{self.commit}:{fk.COMPILER_SOURCE}", "locator": "1"}}
        doc["authority"]["evidence"]["absent"] = {
            "source": {"git": f"{self.commit}:no/such/file"}}
        self.inputs.write_text(json.dumps(doc))
        ev, out = self.build()
        blobs = {s["spec"]: s["outcome"] for s in ev["candidate"]["sources"]
                 if s.get("spec")}
        self.assertEqual(blobs[f"{self.commit}:{fk.COMPILER_SOURCE}"],
                         "verified")
        self.assertEqual(blobs[f"{self.commit}:no/such/file"], "missing")
        self.assertEqual(ev["budget"]["target_log2"], -32)
        cites = {s["path"]: s["outcome"] for s in ev["candidate"]["sources"]
                 if s["role"] == "cited source" and not s.get("spec")}
        self.assertEqual(cites[str(cited)], "differs")
        self.assertEqual(cites[str(self.tmp / "gone")], "missing")
        self.assertEqual(ev["sizes"]["caps"]["payment_envelope"], 10034)
        self.assertIs(ev["authority"]["issuer_selected"], False)
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)


class Reproduction(Fixture):
    def reproduce(self, tags=("other", "fixed"), census="f"):
        log = self.tmp / "canonical-pass.log"
        log.write_text(compile_log(tuple(tags) + ("fixed",), payment="5")
                       + rederive_log(census))
        return log

    def test_matching_pass_is_attested(self):
        log = self.reproduce()
        ev, _ = self.build("--reproduction", f"{self.commit}={log}")
        rec = self.source(ev, f"reproduction at {self.commit[:10]}")
        self.assertEqual(rec["outcome"], "attested", rec["detail"])
        self.assertEqual(rec["revision"], self.commit)
        self.assertEqual(rec["rounds_matching_retained"], [2])
        self.assertEqual(self.gate(ev, "candidate").status, rg.PASS)

    def test_pass_that_printed_another_bundle_differs(self):
        log = self.reproduce(tags=("other", "elsewhere"))
        ev, _ = self.build("--reproduction", f"{self.commit}={log}")
        rec = self.source(ev, f"reproduction at {self.commit[:10]}")
        self.assertEqual(rec["outcome"], "differs")
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_pass_with_other_pins_differs(self):
        log = self.reproduce(census="e")
        ev, _ = self.build("--reproduction", f"{self.commit}={log}")
        rec = self.source(ev, f"reproduction at {self.commit[:10]}")
        self.assertIn("census digests differ from the candidate pins",
                      rec["detail"])

    def test_logged_round_bundles_are_compared_with_the_files(self):
        ev, _ = self.build(code=0)
        rec = self.source(ev, "logged round bundles")
        self.assertEqual((rec["outcome"], rec["rounds"]),
                         ("attested", ["ok", "ok", "ok"]))

    def test_shared_round_one_payment_marks_the_same_originals(self):
        log = self.reproduce()
        text = log.read_text().replace("51" * 32, "11" * 32)
        log.write_text(text)
        ev, _ = self.build("--reproduction", f"{self.commit}={log}", code=0)
        rec = self.source(ev, f"reproduction at {self.commit[:10]}")
        self.assertEqual(rec["outcome"], "attested", rec["detail"])
        self.assertIs(rec["round1_payment_equals_producing_run"], True)

    def test_shared_later_payment_is_the_producing_run(self):
        log = self.reproduce()
        log.write_text(log.read_text().replace("52" * 32, "12" * 32))
        ev, _ = self.build("--reproduction", f"{self.commit}={log}", code=1)
        rec = self.source(ev, f"reproduction at {self.commit[:10]}")
        self.assertIn("this is the producing run, not a separate pass",
                      rec["detail"])

    def test_own_log_without_its_final_line_is_still_the_producing_run(self):
        stripped = self.tmp / "stripped.log"
        stripped.write_text("\n".join(
            line for line in (self.log.read_text()
                              + self.rederive.read_text()).splitlines()
            if not line.startswith("final A Payment")) + "\n")
        ev, _ = self.build("--reproduction", f"{self.commit}={stripped}",
                           code=1)
        rec = self.source(ev, f"reproduction at {self.commit[:10]}")
        self.assertIn("this is the producing run, not a separate pass",
                      rec["detail"])
        self.assertIn("the log has no final Payment of its own", rec["detail"])

    def test_malformed_reproduction_argument_is_refused(self):
        argv, _ = self.args("--reproduction", "no-separator")
        self.assertEqual(quiet_main(argv), 2)


class OriginalsReceipt(Fixture):
    def test_intact_receipt_verifies(self):
        ev, _ = self.build(code=0)
        rec = self.source(ev, "authenticated originals receipt")
        self.assertEqual((rec["outcome"], rec["files"]), ("verified", 3))
        self.assertEqual(rec["software_device"]["program-bundle.norito"],
                         fk.sha256(b"bundle"))

    def test_changed_original_differs(self):
        (self.receipt_path.parent / "originals" / "a.cr").write_bytes(b"other")
        ev, _ = self.build(code=1)
        rec = self.source(ev, "authenticated originals receipt")
        self.assertEqual(rec["outcome"], "differs")
        self.assertEqual(rec["problems"], ["originals/a.cr: differs"])
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_paths_outside_the_receipt_directory_are_refused(self):
        outside = self.tmp / "elsewhere.bin"
        outside.write_bytes(b"x")
        doc = json.loads(self.receipt_path.read_text())
        doc["files"]["originals"]["../../elsewhere.bin"] = {
            "bytes": 1, "sha256": fk.sha256(b"x")}
        doc["files"]["originals"][str(outside)] = {
            "bytes": 1, "sha256": fk.sha256(b"x")}
        self.receipt_path.write_text(json.dumps(doc))
        ev, _ = self.build(code=1)
        rec = self.source(ev, "authenticated originals receipt")
        self.assertEqual(rec["outcome"], "differs")
        self.assertEqual(len([p for p in rec["problems"]
                              if "escapes" in p]), 2)

    def test_without_a_receipt_the_check_is_not_run(self):
        self.receipt_path = None
        ev, _ = self.build(code=0)
        rec = self.source(ev, "authenticated originals receipt")
        self.assertEqual(rec["outcome"], "not_run")
        self.assertEqual(self.gate(ev, "candidate").status, rg.INCOMPLETE)


class Strictness(Fixture):
    """Holes an independent review found, each closed."""

    def test_symlinked_tracked_file_differs(self):
        target = self.tmp / "patched.rs"
        target.write_text(COMPILER_TEXT)
        local = self.tree / fk.COMPILER_SOURCE
        local.unlink()
        local.symlink_to(target)
        ev, _ = self.build(code=1)
        self.assertEqual(ev["candidate"]["build_tree"]["differing_paths"],
                         [fk.COMPILER_SOURCE])

    def test_empty_build_tree_is_not_a_comparison(self):
        empty = self.tmp / "empty"
        empty.mkdir()
        argv, out = self.args()
        argv[argv.index("--build-tree") + 1] = str(empty)
        self.assertEqual(quiet_main(argv), 1)
        ev = json.loads(out.read_text())
        self.assertEqual(ev["candidate"]["build_tree"]["compared_files"], 0)
        self.assertEqual(len(ev["candidate"]["build_tree"]["missing_paths"]), 3)
        # Nothing compared, and every tracked build input absent: a mismatch.
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_nonexistent_build_tree_is_refused(self):
        argv, _ = self.args()
        argv[argv.index("--build-tree") + 1] = str(self.tmp / "nowhere")
        self.assertEqual(quiet_main(argv), 2)

    def test_deleted_manifest_and_added_build_control_fail(self):
        (self.tree / "Cargo.toml").unlink()
        (self.tree / ".cargo").mkdir()
        (self.tree / ".cargo" / "config.toml").write_text("[build]\n")
        (self.tree / fk.EXPERIMENT / "build.rs").write_text("fn main() {}\n")
        ev, _ = self.build(code=1)
        tree = ev["candidate"]["build_tree"]
        self.assertEqual(tree["missing_paths"], ["Cargo.toml"])
        self.assertEqual(sorted(tree["extra_paths"]),
                         [".cargo/", fk.EXPERIMENT + "/build.rs"])
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_unexported_docs_are_allowed(self):
        (self.repo / "docs").mkdir()
        (self.repo / "docs" / "guide.md").write_text("guide\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "docs")
        self.commit = git(self.repo, "rev-parse", "HEAD")
        ev, _ = self.build(code=0)
        self.assertEqual(ev["candidate"]["build_tree"]["omitted_docs_files"], 1)
        self.assertEqual(self.gate(ev, "candidate").status, rg.PASS)

    def test_executable_bit_is_compared(self):
        os.chmod(self.tree / fk.RUNNER_SOURCE, 0o755)
        ev, _ = self.build(code=1)
        self.assertEqual(ev["candidate"]["build_tree"]["differing_paths"],
                         [fk.RUNNER_SOURCE])

    def test_symlinked_artifacts_are_malformed(self):
        last = self.final.with_suffix(".round-3.unqualified.norito")
        final = self.final / "program-bundle.norito"
        final.unlink()
        final.symlink_to(last)
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, "final program bundle")["outcome"],
                         "malformed")

    def test_final_hard_linked_to_the_round_file_differs(self):
        last = self.final.with_suffix(".round-3.unqualified.norito")
        final = self.final / "program-bundle.norito"
        final.unlink()
        os.link(last, final)
        ev, _ = self.build(code=1)
        rec = self.source(ev, "final bundle equals the last compile round")
        self.assertEqual(rec["outcome"], "differs")
        self.assertIn("aliases", rec["detail"])

    def test_round_count_must_match_the_log(self):
        self.log.write_text(compile_log(("r1", "fixed")))
        ev, _ = self.build(code=1)
        rec = self.source(ev, "compiler round count")
        self.assertEqual((rec["outcome"], rec["logged_rounds"]),
                         ("differs", [1, 2]))

    def test_without_logs_the_log_checks_are_not_run(self):
        argv, out = self.args()
        while "--compiler-log" in argv:
            i = argv.index("--compiler-log")
            del argv[i:i + 2]
        self.assertEqual(quiet_main(argv), 0)
        ev = json.loads(out.read_text())
        for role in ("compiler and rederive tests passed",
                     "compiler round count",
                     "rederive census against the independent profile"):
            self.assertEqual(self.source(ev, role)["outcome"], "not_run")
        self.assertNotIn("closing_run", ev)
        self.assertEqual(self.gate(ev, "candidate").status, rg.INCOMPLETE)

    def test_a_failed_rederive_is_not_hidden_by_another_pass(self):
        self.rederive.write_text(
            f"test {TEST_PREFIX}fixed_point::rederive_four_variable_fixed_"
            "point_public_profile ... \nthread panicked at src/x.rs\n"
            "test result: FAILED. 0 passed; 1 failed;\n")
        extra = self.tmp / "other.log"
        extra.write_text("test other ... \ntest result: ok. 1 passed; 0 failed;\n")
        ev, _ = self.build("--compiler-log", str(extra), code=1)
        rec = self.source(ev, "compiler and rederive tests passed")
        self.assertEqual(rec["outcome"], "missing")

    def test_uncited_owner_inputs_fail(self):
        self.inputs = self.tmp / "inputs.json"
        self.inputs.write_text(json.dumps({
            "sizes": {"caps": {"payment_peer": 12000}},
            "authority": {"issuer_selected": True,
                          "evidence": {"issuer_selected": {"source": "verbal"}}},
        }))
        ev, _ = self.build(code=1)
        roles = {s["role"] for s in ev["candidate"]["sources"]
                 if s["outcome"] == "missing"}
        self.assertIn("uncited input: owner input issuer_selected", roles)
        self.assertIn("uncited input: cap payment_peer", roles)
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_revision_off_the_branch_fails(self):
        detached = git(self.repo, "commit-tree", "HEAD^{tree}", "-m", "aside")
        self.commit = detached
        ev, _ = self.build(code=0)
        self.assertIs(ev["candidate"]["sources"][0]["branch"]
                      ["contains_revision"], False)
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_unlogged_round_bundles_are_missing(self):
        self.log.write_text("\n".join(
            line for line in compile_log(self.rounds).splitlines()
            if "genuine bundle" not in line) + "\n")
        ev, _ = self.build(code=1)
        rec = self.source(ev, "logged round bundles")
        self.assertEqual((rec["outcome"], rec["rounds"]),
                         ("missing", ["absent", "absent", "ok"]))
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_swapped_round_one_differs_from_its_logged_bundle(self):
        self.final.with_suffix(".round-1.unqualified.norito") \
            .write_bytes(bundle_bytes("swapped"))
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, "logged round bundles")["rounds"],
                         ["differs", "ok", "ok"])

    def test_closing_payment_comes_only_from_the_compile_log(self):
        note = self.tmp / "note.log"
        note.write_text('final A Payment 5 B Hash("' + "7" * 64 + '"), B status '
                        'Hash("' + "8" * 64 + '"), B exact pair 5 B Hash("'
                        + "9" * 64 + '")\n')
        self.log.write_text("\n".join(
            line for line in compile_log(self.rounds).splitlines()
            if not line.startswith("final A Payment")
            and "retail" not in line) + "\n")
        ev, _ = self.build("--compiler-log", str(note))
        self.assertNotIn("closing_run", ev)
        self.assertNotIn("sizes", ev)

    def test_nested_output_named_directories_are_not_hidden(self):
        for rel in (fk.EXPERIMENT + "/src/output", "crates/target"):
            (self.tree / rel).mkdir(parents=True)
            (self.tree / rel / "mod.rs").write_text("// added\n")
        ev, _ = self.build(code=1)
        self.assertEqual(sorted(ev["candidate"]["build_tree"]["extra_paths"]),
                         ["crates/", fk.EXPERIMENT + "/src/output/"])

    def test_ancestor_cargo_config_is_recorded(self):
        (self.tmp / ".cargo").mkdir()
        (self.tmp / ".cargo" / "config.toml").write_text("[build]\n")
        ev, _ = self.build(code=0)
        found = [c["path"] for c in
                 ev["candidate"]["build_tree"]["ancestor_build_config"]]
        self.assertIn(str((self.tmp / ".cargo" / "config.toml").resolve()),
                      found)
        g = self.gate(ev, "candidate")
        self.assertTrue(any("above the tree" in n for n in g.notes))

    def test_budget_parameters_and_moving_refs_need_fixed_sources(self):
        self.inputs = self.tmp / "inputs.json"
        self.inputs.write_text(json.dumps({"budget": {
            "params": {"capacity_bits": 254},
            "target_log2": -32,
            "target_source": {"source": {"git": "optimizations:Cargo.toml"}}}}))
        ev, _ = self.build(code=1)
        roles = {s["role"]: s["outcome"] for s in ev["candidate"]["sources"]}
        self.assertEqual(roles["uncited input: budget parameter capacity_bits"],
                         "missing")
        moving = next(s for s in ev["candidate"]["sources"]
                      if s.get("spec") == "optimizations:Cargo.toml")
        self.assertEqual(moving["outcome"], "differs")

    def test_malformed_profile_is_refused_cleanly(self):
        (self.final / "public-program-profile.json").write_text("[]")
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, "public program profile")["outcome"],
                         "malformed")

    def test_malformed_receipt_exits_two(self):
        self.receipt_path.write_text("[]")
        argv, _ = self.args()
        self.assertEqual(quiet_main(argv), 2)

    def test_census_kind_outside_the_bundle_is_ignored(self):
        with self.rederive.open("a") as fh:
            fh.write("five-kind census: side=primary kind=7 digest="
                     + "9" * 64 + "\n")
        ev, _ = self.build(code=0)
        self.assertEqual(self.gate(ev, "candidate").status, rg.PASS)


class Blake3(unittest.TestCase):
    """Official BLAKE3 test vectors: input byte i is i % 251."""

    VECTORS = {
        0: "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
        1: "2d3adedff11b61f14c886e35afa036736dcd87a74d27b5c1510225d0f592e213",
        1024: "42214739f095a406f3fc83deb889744ac00df831c10daa55189b5d121c855af7",
        1025: "d00278ae47eb27b34faecf67b4fe263f82d5412916c1ffd97c8cb7fb814b8444",
    }

    def test_vectors(self):
        for n, want in self.VECTORS.items():
            self.assertEqual(fk.blake3_hex(bytes(i % 251 for i in range(n))),
                             want, n)


class Arguments(Fixture):
    def test_round_gap_is_refused(self):
        self.final.with_suffix(".round-2.unqualified.norito").unlink()
        argv, _ = self.args()
        self.assertEqual(quiet_main(argv), 2)

    def test_existing_output_is_not_overwritten(self):
        argv, out = self.args()
        out.write_text("keep\n")
        self.assertEqual(quiet_main(argv), 2)
        self.assertEqual(out.read_text(), "keep\n")


class Verify(Fixture):
    def test_unchanged_sources_verify(self):
        _, out = self.build(code=0)
        self.assertEqual(quiet_main(["verify", str(out)]), 0)
        self.assertEqual(fk.verify(out), [])

    def test_changed_round_file_is_reported(self):
        _, out = self.build(code=0)
        self.final.with_suffix(".round-1.unqualified.norito") \
            .write_bytes(bundle_bytes("changed"))
        problems = fk.verify(out)
        self.assertTrue(any("/rounds[0]/tapes" in p for p in problems))
        self.assertEqual(quiet_main(["verify", str(out)]), 1)

    def test_changed_build_tree_is_reported(self):
        _, out = self.build(code=0)
        (self.tree / "Cargo.toml").write_text("[workspace]\nmembers = []\n")
        self.assertTrue(any("build_tree" in p for p in fk.verify(out)))

    def test_edited_outcome_is_reported(self):
        (self.final / "program-bundle.norito").write_bytes(bundle_bytes("x"))
        _, out = self.build(code=1)
        ev = json.loads(out.read_text())
        for src in ev["candidate"]["sources"]:
            if src["role"] == "final bundle equals the last compile round":
                src["outcome"] = "verified"
        out.write_text(json.dumps(ev))
        self.assertTrue(any("outcome" in p for p in fk.verify(out)))
        self.assertEqual(quiet_main(["verify", str(out)]), 1)

    def test_edited_candidate_digest_fails_the_gate_and_verify(self):
        _, out = self.build(code=0)
        ev = json.loads(out.read_text())
        ev["candidate"]["program_bundle_sha256"] = "e" * 64
        ev["closing_run"]["candidate_bundle_sha256"] = "e" * 64
        for o in ev["sizes"]["objects"]:
            o["candidate_bundle_sha256"] = "e" * 64
        out.write_text(json.dumps(ev))
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)
        self.assertTrue(any("program_bundle_sha256" in p
                            for p in fk.verify(out)))

    def test_moved_revision_is_reported(self):
        _, out = self.build(code=0)
        ev = json.loads(out.read_text())
        ev["adapter"]["arguments"]["revision"] = "f" * 40
        out.write_text(json.dumps(ev))
        self.assertEqual(quiet_main(["verify", str(out)]), 2)

    def test_a_new_commit_on_the_branch_does_not_break_verify(self):
        _, out = self.build(code=0)
        (self.repo / "later.txt").write_text("later\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "later")
        self.assertEqual(fk.verify(out), [])


class Logs(unittest.TestCase):
    def test_compiler_line_formats(self):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp)
        log = tmp / "five.log"
        log.write_text(compile_log(("r1", "fixed"))
                       + "round 2 receiver accumulator decisions "
                         "[false, false, true, true]\n")
        _, facts = fk.parse_log(log)
        self.assertEqual(facts["final_payment"]["payment_bytes"], 10231)
        self.assertEqual(facts["final_payment"]["receive_pair_bytes"], 9162)
        self.assertEqual(facts["retail"]["later_send_status_peer"], 9825)
        self.assertEqual(facts["rounds"]["1"]["payment"]["envelope"], 9382)
        self.assertEqual(facts["rounds"]["2"]["receiver_decisions"],
                         [False, False, True, True])
        self.assertEqual(facts["passed"], 1)


if __name__ == "__main__":
    unittest.main()
