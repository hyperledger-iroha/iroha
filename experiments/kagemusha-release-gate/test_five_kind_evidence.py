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


def compile_log(tags, payment="1", first_equality=False):
    """The compiler prints a genuine bundle for every round it proves.

    `payment` stands for the fresh final Payment's BLAKE3: every pass proves
    with fresh entropy, so separate passes print different values.
    `first_equality` writes the log of the earlier compiler, which returned
    at the first equal pair and printed no bundle for that last round.
    """
    lines = ["running 1 test",
             f"test {TEST_PREFIX}fixed_point::compile_five_kind_wallet_"
             "program_bundle_group_four ... authentic geometry"]
    for n, tag in enumerate(tags, start=1):
        if n > 1:
            lines.append(f"round {n} receiver accumulator decisions "
                         "[false, false, true, true]")
        lines.append(f"round {n} fresh Send decisions [true, true, true, true]"
                     " actual Payment Sizes { peer: 10231, envelope: 9382, "
                     'companion: 749, pair: 8480 } Hash("'
                     + f"{payment}{n}" * 32 + '")')
        if n < len(tags) or not first_equality:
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
    lines = ["running 1 test",
             f"test {TEST_PREFIX}fixed_point::rederive_four_variable_fixed_"
             "point_public_profile ... "]
    for side in ("primary", "secondary"):
        for k, pin in enumerate(p[side]):
            lines.append(f"five-kind census: side={side} kind={k} digest={pin}"
                         " sx=21 sz=23 k=4")
    lines.append("test result: ok. 1 passed; 0 failed; 0 ignored")
    return "\n".join(lines) + "\n"


class Fixture(unittest.TestCase):
    """One repository, one exported build tree and one compiler run."""

    # One changing round, the first equality and its confirming round.
    rounds = ("r1", "fixed", "fixed", "fixed")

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
        self.seeds = self.run_dir / "archive-seeds"
        self.seeds.mkdir()
        for name in fk.SEED_FILES:
            (self.seeds / name).write_bytes(name.encode())
        self.tree_id = git(self.repo, "rev-parse", "HEAD^{tree}")
        self.compile_record = self.stage_record(fk.COMPILE_TEST, self.final)
        self.rederive_record = self.stage_record(fk.REDERIVE_TEST,
                                                 self.independent)
        self.records = [self.compile_record, self.rederive_record]
        self.input_record = self.write_input_record()
        self.run_result = self.write_run_result()
        (self.tmp / "pass").mkdir()
        self.repro = self.tmp / "pass" / "build.log"
        self.repro.write_text(compile_log(self.rounds, payment="5")
                              + rederive_log("f"))
        self.write_pass_result()
        self.code = None

    def write_run_result(self, **changes):
        """The harness's result record of the producing run."""
        rounds = [{"file": p.name, "sha256": fk.sha256(p.read_bytes())}
                  for p in sorted(self.run_dir.glob("final.round-*"))]
        bundle = (self.final / "program-bundle.norito").read_bytes()
        doc = {"tree": self.tree_id, "rounds": rounds,
               "final": str(self.final / "program-bundle.norito"),
               "size": len(bundle), "sha256": fk.sha256(bundle),
               "independentProfileSha256": fk.sha256(
                   self.independent.read_bytes()),
               "profile": json.loads(
                   (self.final / "public-program-profile.json").read_text()),
               **changes}
        path = self.run_dir / "run-result.json"
        path.write_text(json.dumps(doc))
        return path

    seal = True

    def seal_pass(self):
        """The pass's result record names its log's digest and both stages."""
        path = self.repro and self.repro.parent / "result.json"
        if not self.seal or not path or not path.is_file() or path.is_symlink():
            return
        doc = json.loads(path.read_text())
        doc.setdefault("stages", [fk.COMPILE_TEST, fk.REDERIVE_TEST])
        doc["logSha256"] = fk.sha256(self.repro.read_bytes())
        path.write_text(json.dumps(doc))

    def write_pass_result(self, **changes):
        doc = {"source": self.commit, "exit": 0,
               "program": fk.sha256(bundle_bytes(self.rounds[-1])), **changes}
        (self.repro.parent / "result.json").write_text(json.dumps(doc))

    def recommit(self):
        """Point the run's records at the repository's new HEAD."""
        self.commit = git(self.repo, "rev-parse", "HEAD")
        self.tree_id = git(self.repo, "rev-parse", "HEAD^{tree}")
        self.compile_record = self.stage_record(fk.COMPILE_TEST, self.final)
        self.rederive_record = self.stage_record(fk.REDERIVE_TEST,
                                                 self.independent)
        self.records = [self.compile_record, self.rederive_record]
        self.input_record = self.write_input_record()
        self.run_result = self.write_run_result()
        self.write_pass_result()

    def stage_record(self, stage, output, **changes):
        """A stage record beside the log of its invocation."""
        doc = {"stage": stage, "sourceTree": self.tree_id,
               "imageSha256": "c" * 64, "output": str(output), "exitCode": 0,
               "passed": True, **changes}
        log = self.log if stage == fk.COMPILE_TEST else self.rederive
        path = log.with_suffix(".json")
        path.write_text(json.dumps(doc))
        return path

    def input_doc(self):
        sealed = self.receipt_path.parent
        receipt = json.loads(self.receipt_path.read_text())["files"]
        dirs = {}
        for key, top in fk.RECEIPT_GROUPS.items():
            dirs[key] = {"directory": str(sealed / top),
                         "files": len(receipt[top]),
                         "completeFileManifest": str(self.receipt_path),
                         "originalSubtree": top}
        dirs[fk.INPUTS[3]] = {
            "directory": str(self.seeds),
            "files": {n: {"bytes": len(n), "sha256": fk.sha256(n.encode())}
                      for n in fk.SEED_FILES},
            "source": {"stage": fk.SEED_STAGE, "output": str(self.seeds),
                       "sourceTree": self.tree_id, "exitCode": 0,
                       "passed": True}}
        return {"inputs": {k: v["directory"] for k, v in dirs.items()},
                "verifiedInputDirectories": dirs,
                "registeredProgramSha256": fk.sha256(
                    bundle_bytes(self.rounds[-1])),
                "originalCompilerLane": self.tree_id,
                "originalInputManifestSha256": fk.sha256(
                    self.receipt_path.read_bytes())}

    def write_input_record(self, doc=None):
        path = self.run_dir / "five-kind-inputs.json"
        path.write_text(json.dumps(doc or self.input_doc()))
        return path

    def sealed_receipt(self):
        """A sealed fixture receipt: device artifacts, wallet and originals."""
        sealed = self.tmp / "sealed"
        originals = {}
        for k in range(fk.ORIGINAL_PAIRS):
            stem = f"{k:x}" * 64
            originals[f"{stem}.cap"] = f"capsule {k}".encode()
            originals[f"{stem}.cr"] = f"completion {k}".encode()
        for k in range(2):
            originals[f"w-{k + 10:x}".ljust(66, "e") + ".ipm1"] = \
                f"IPM1 {k}".encode()
        files = {"software-device": {name: name.encode()
                                     for name in fk.DEVICE_FILES},
                 "wallet": {"state.bin": b"wallet"},
                 "originals": originals}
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
        self.seal_pass()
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
        for record in self.records:
            argv += ["--run-record", str(record)]
        if self.input_record:
            argv += ["--input-record", str(self.input_record)]
        if self.run_result:
            argv += ["--run-result", str(self.run_result)]
        if self.repro:
            argv += ["--reproduction", f"{self.commit}={self.repro}"]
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

    def last_round(self):
        return self.final.with_suffix(
            f".round-{len(self.rounds)}.unqualified.norito")

    def write_rounds(self, tags, **log):
        """Replace the run's round files and its compile log."""
        for old in self.run_dir.glob("final.round-*"):
            old.unlink()
        for n, tag in enumerate(tags, start=1):
            self.final.with_suffix(f".round-{n}.unqualified.norito") \
                .write_bytes(bundle_bytes(tag))
        self.log.write_text(compile_log(tags, **log))
        self.run_result = self.write_run_result()

    def gate(self, ev, name):
        return next(g for g in rg.evaluate(ev)["gates"] if g.name == name)


class Mapping(Fixture):
    def test_rounds_and_closing_run_carry_exact_tape_hashes(self):
        ev, _ = self.build()
        self.assertEqual([r["round"] for r in ev["rounds"]], [1, 2, 3, 4])
        primary, secondary = programs("fixed")
        want = {}
        for k, kind in enumerate(fk.BUNDLE_ORDER):
            want[f"{kind}/primary"] = fk.sha256(primary[k])
            want[f"{kind}/secondary"] = fk.sha256(secondary[k])
        self.assertEqual(ev["rounds"][-1]["tapes"], want)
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
        self.assertNotIn("rounds (third identical tuple)", fields)

    def test_confirmed_equality_is_a_fixed_point_for_the_gate(self):
        ev, _ = self.build(code=0)
        self.assertEqual(self.source(ev, "compiler stop rule")["outcome"],
                         "verified")
        fp = self.gate(ev, "fixed point")
        self.assertEqual(fp.status, rg.PASS, fp.failures + fp.missing)
        rep = rg.evaluate(ev)
        self.assertEqual(rep["fixed_point_round"], 2)
        # The proof ledgers and the other unpersisted evidence still block it.
        self.assertIs(rep["release_eligible"], False)

    def test_first_equality_stop_is_rejected(self):
        # The earlier compiler returned at the first equal pair and printed
        # no bundle for it.
        self.write_rounds(("r1", "fixed", "fixed"), first_equality=True)
        self.repro = None
        ev, _ = self.build(code=1)
        rule = self.source(ev, "compiler stop rule")
        self.assertEqual(rule["outcome"], "differs")
        self.assertIn("no confirming round", rule["detail"])
        logged = self.source(ev, "logged round bundles")
        self.assertEqual((logged["outcome"], logged["rounds"]),
                         ("missing", ["ok", "ok", "absent"]))
        fp = self.gate(ev, "fixed point")
        self.assertEqual(fp.status, rg.INCOMPLETE)
        self.assertIn("one more identical round is needed", fp.missing[0])
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)
        rep = rg.evaluate(ev)
        self.assertIs(rep["release_eligible"], False)
        self.assertIs(rep["fixed_point_verified"], False)

    def test_first_equality_stop_fails_even_with_every_bundle_logged(self):
        self.write_rounds(("r1", "fixed", "fixed"))
        self.repro = None
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, "logged round bundles")["outcome"],
                         "attested")
        self.assertEqual(self.source(ev, "compiler stop rule")["outcome"],
                         "differs")
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_too_few_rounds_break_the_stop_rule(self):
        for tags in (("fixed",), ("fixed", "fixed")):
            self.write_rounds(tags)
            self.repro = None
            ev, _ = self.build(code=1)
            rule = self.source(ev, "compiler stop rule")
            self.assertEqual(rule["outcome"], "differs", tags)
            self.assertIn("returns only after 3 identical rounds",
                          rule["detail"])

    def test_changing_last_rounds_break_the_stop_rule(self):
        for tags, detail in (
                (("r1", "fixed", "fixed", "later"),
                 "the last round changes the tuple after an equality"),
                (("r1", "r2", "r3", "fixed"), "the last rounds differ"),
                (("r1", "r1", "r2", "fixed", "fixed", "fixed"),
                 "rounds [2] already equal their predecessor")):
            self.write_rounds(tags)
            self.repro = None
            ev, _ = self.build(code=1)
            rule = self.source(ev, "compiler stop rule")
            self.assertEqual((rule["outcome"], rule["detail"]),
                             ("differs", detail), tags)

    def test_three_written_rounds_may_all_be_equal(self):
        # Round 1 may already equal the unwritten seed; equality with the
        # seed does not count, so rounds 1-3 are the closing stretch.
        self.write_rounds(("fixed",) * 3)
        self.repro = None
        ev, _ = self.build()
        self.assertEqual(self.source(ev, "compiler stop rule")["outcome"],
                         "verified")
        self.assertEqual(self.gate(ev, "fixed point").status, rg.PASS)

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
        for n in range(1, len(self.rounds) + 1):
            self.final.with_suffix(f".round-{n}.unqualified.norito") \
                .write_bytes(bundle_bytes("fixed"))
        self.log.write_text(compile_log(("fixed",) * len(self.rounds)))
        ev, _ = self.build(code=1)
        self.assertEqual(self.gate(ev, "fixed point").status, rg.PASS)
        close = self.gate(ev, "closing run")
        self.assertEqual(close.status, rg.INCOMPLETE)
        self.assertIn("closing chain has no proof ledger", close.missing)
        # The compiler returns once three written rounds are equal, so this
        # history is impossible: round 2 already equals round 1.
        rule = self.source(ev, "compiler stop rule")
        self.assertEqual(rule["outcome"], "differs")
        self.assertEqual(rule["detail"],
                         "rounds [2] already equal their predecessor")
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

    def test_quoted_citations_verify_and_unquoted_ones_are_attested(self):
        (self.repo / "limits.md").write_text(
            "line one\nThe complete Payment is at most\n12,000 bytes.\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "limits")
        self.recommit()
        spec = f"{self.commit}:limits.md"
        self.inputs = self.tmp / "inputs.json"
        self.inputs.write_text(json.dumps({"sizes": {"caps": {
            "payment_peer": {"bytes": 12000, "source": {
                "git": spec, "locator": "2-3",
                "quote": "at most 12,000 bytes"}},
            "payment_envelope": {"bytes": 10034, "source": {
                "git": spec, "locator": "1", "quote": "10,034"}},
            "receive_status_peer": {"bytes": 10084, "source": {
                "git": spec, "locator": "3"}},
            "later_send_status_peer": {"bytes": 10084, "source": {
                "git": f"{self.commit}:{fk.EXPERIMENT}"}}}}}))
        ev, _ = self.build(code=1)
        by = {(s["spec"], s.get("locator")): s for s in
              ev["candidate"]["sources"] if s.get("spec")}
        self.assertEqual(by[(spec, "2-3")]["outcome"], "verified")
        self.assertEqual(by[(spec, "1")]["outcome"], "differs")
        self.assertEqual(by[(spec, "3")]["outcome"], "attested")
        tree = by[(f"{self.commit}:{fk.EXPERIMENT}", None)]
        self.assertEqual(tree["outcome"], "malformed")

    def test_quote_must_state_the_value(self):
        for root in (self.repo, self.tree):
            (root / "limits.md").write_text("The limit is 12,000 bytes.\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "limits")
        self.recommit()
        self.inputs = self.tmp / "inputs.json"
        self.inputs.write_text(json.dumps({"sizes": {"caps": {
            "payment_peer": {"bytes": 50000, "source": {
                "git": f"{self.commit}:limits.md", "locator": "1",
                "quote": "The limit is 12,000 bytes."}}}}}))
        ev, _ = self.build(code=0)
        rec = next(s for s in ev["candidate"]["sources"] if s.get("spec"))
        self.assertEqual(rec["outcome"], "attested")
        self.assertIn("does not state 50000", rec["detail"])

    def test_git_citation_digest_is_checked(self):
        self.inputs = self.tmp / "inputs.json"
        self.inputs.write_text(json.dumps({"sizes": {"caps": {
            "payment_peer": {"bytes": 12000, "source": {
                "git": f"{self.commit}:{fk.RUNNER_SOURCE}",
                "sha256": "0" * 64}}}}}))
        ev, _ = self.build(code=1)
        rec = next(s for s in ev["candidate"]["sources"] if s.get("spec"))
        self.assertEqual(rec["outcome"], "differs")

    def test_slice_allocation_needs_a_source(self):
        self.inputs = self.tmp / "inputs.json"
        self.inputs.write_text(json.dumps({"budget": {"slices": [
            {"name": "algebraic", "slice_log2": -35, "value_log2": None}]}}))
        ev, _ = self.build(code=1)
        roles = {s["role"] for s in ev["candidate"]["sources"]}
        self.assertIn("uncited input: budget slice allocation", roles)

    def test_non_boolean_owner_input_is_refused(self):
        self.inputs = self.tmp / "inputs.json"
        self.inputs.write_text(json.dumps({"authority": {
            "issuer_selected": 1}}))
        argv, _ = self.args()
        self.assertEqual(quiet_main(argv), 2)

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
                         "attested")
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
    ROLE = "independent reproduction"

    def reproduce(self, tags=None, census="f", payment="5"):
        self.repro.write_text(compile_log(tuple(tags or self.rounds),
                                          payment=payment)
                              + rederive_log(census))
        return self.repro

    def test_matching_pass_is_attested(self):
        ev, _ = self.build(code=0)
        rec = self.source(ev, self.ROLE)
        self.assertEqual(rec["outcome"], "attested", rec["detail"])
        self.assertEqual(rec["revision"], self.commit)
        self.assertEqual(rec["rounds_matching_retained"], [1, 2, 3, 4])
        self.assertEqual(self.gate(ev, "candidate").status, rg.PASS)

    def test_without_a_reproduction_the_check_is_not_run(self):
        self.repro = None
        ev, _ = self.build(code=0)
        self.assertEqual(self.source(ev, self.ROLE)["outcome"], "not_run")
        self.assertEqual(self.gate(ev, "candidate").status, rg.INCOMPLETE)

    def test_pass_that_printed_another_bundle_differs(self):
        self.reproduce(tags=("r1", "elsewhere", "elsewhere", "elsewhere"))
        ev, _ = self.build(code=1)
        rec = self.source(ev, self.ROLE)
        self.assertEqual(rec["outcome"], "differs")
        self.assertIn("its last round is not the candidate bundle",
                      rec["detail"])
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_pass_matching_only_an_intermediate_round_differs(self):
        # It printed the candidate, but kept changing afterwards.
        self.reproduce(tags=("r1", "fixed", "fixed", "fixed", "later"))
        ev, _ = self.build(code=1)
        detail = self.source(ev, self.ROLE)["detail"]
        self.assertIn("it proved rounds [1, 2, 3, 4, 5], not 1-4", detail)
        self.assertIn("it printed facts for rounds [1, 2, 3, 4, 5], not 1-4",
                      detail)

    def test_reproduction_missing_last_bundle_line_differs(self):
        # The earlier compiler printed no bundle for its last round.
        self.reproduce()
        self.repro.write_text(
            compile_log(self.rounds, payment="5", first_equality=True)
            + rederive_log("f"))
        ev, _ = self.build(code=1)
        detail = self.source(ev, self.ROLE)["detail"]
        self.assertIn("its logged round bundles are not the retained rounds",
                      detail)
        self.assertIn("its last round is not the candidate bundle", detail)

    def test_pass_from_other_originals_differs(self):
        self.reproduce(tags=("r0", "fixed", "fixed", "fixed"))
        ev, _ = self.build(code=1)
        self.assertIn("its logged round bundles are not the retained rounds",
                      self.source(ev, self.ROLE)["detail"])

    def test_pass_with_other_pins_differs(self):
        self.reproduce(census="e")
        ev, _ = self.build(code=1)
        self.assertIn("census digests differ from the candidate pins",
                      self.source(ev, self.ROLE)["detail"])

    def test_logged_round_bundles_are_compared_with_the_files(self):
        ev, _ = self.build(code=0)
        rec = self.source(ev, "logged round bundles")
        self.assertEqual((rec["outcome"], rec["rounds"]),
                         ("attested", ["ok"] * 4))

    def test_shared_round_one_payment_marks_the_same_originals(self):
        log = self.reproduce()
        log.write_text(log.read_text().replace("51" * 32, "11" * 32))
        ev, _ = self.build(code=0)
        rec = self.source(ev, self.ROLE)
        self.assertEqual(rec["outcome"], "attested", rec["detail"])
        self.assertIs(rec["round1_payment_equals_producing_run"], True)

    def test_shared_later_payment_is_the_producing_run(self):
        log = self.reproduce()
        log.write_text(log.read_text().replace("52" * 32, "12" * 32))
        ev, _ = self.build(code=1)
        self.assertIn("this is the producing run, not a separate pass",
                      self.source(ev, self.ROLE)["detail"])

    def test_own_log_without_its_final_line_is_still_the_producing_run(self):
        self.repro.write_text("\n".join(
            line for line in (self.log.read_text()
                              + self.rederive.read_text()).splitlines()
            if not line.startswith("final A Payment")) + "\n")
        ev, _ = self.build(code=1)
        detail = self.source(ev, self.ROLE)["detail"]
        self.assertIn("this is the producing run, not a separate pass",
                      detail)
        self.assertIn("the log lacks its own distinct Payment for every "
                      "later round and the closing chain", detail)

    def test_the_same_pass_twice_counts_once(self):
        argv, out = self.args("--reproduction", f"{self.commit}={self.repro}")
        self.assertEqual(quiet_main(argv), 1)
        ev = json.loads(out.read_text())
        recs = [s for s in ev["candidate"]["sources"]
                if s["role"] == self.ROLE]
        self.assertEqual([r["outcome"] for r in recs], ["attested", "differs"])

    def test_producing_log_without_later_payments_cannot_compare(self):
        self.log.write_text("\n".join(
            line for line in compile_log(self.rounds).splitlines()
            if not line.startswith("round 2 fresh")) + "\n")
        ev, _ = self.build(code=1)
        self.assertIn("the producing log lacks the distinct Payments needed "
                      "to compare independence",
                      self.source(ev, self.ROLE)["detail"])

    def test_pass_off_the_branch_differs(self):
        aside = git(self.repo, "commit-tree", "HEAD^{tree}", "-p", "HEAD",
                    "-m", "aside")
        argv, out = self.args()
        argv[argv.index(f"{self.commit}={self.repro}")] = f"{aside}={self.repro}"
        self.assertEqual(quiet_main(argv), 1)
        rec = self.source(json.loads(out.read_text()), self.ROLE)
        self.assertEqual(rec["outcome"], "differs")

    def test_extra_round_line_differs(self):
        log = self.reproduce()
        log.write_text(log.read_text().replace(
            "final A Payment", "five-kind round 5 genuine bundle 9 B Hash(\""
            + "a" * 64 + "\")\nfinal A Payment", 1))
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, self.ROLE)["outcome"], "differs")

    def test_repeated_fresh_payment_is_not_independent(self):
        log = self.reproduce()
        log.write_text(log.read_text().replace("53" * 32, "52" * 32))
        ev, _ = self.build(code=1)
        self.assertIn("the log lacks its own distinct Payment for every "
                      "later round and the closing chain",
                      self.source(ev, self.ROLE)["detail"])

    def test_result_record_binds_the_revision(self):
        self.write_pass_result(source="f" * 40)
        ev, _ = self.build(code=1)
        rec = self.source(ev, self.ROLE)
        self.assertEqual(rec["outcome"], "differs")
        self.assertTrue(any("its result record names revision" in d
                            for d in rec["detail"]))
        (self.repro.parent / "result.json").unlink()
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, self.ROLE)["outcome"], "missing")

    def test_malformed_reproduction_argument_is_refused(self):
        argv, _ = self.args("--reproduction", "no-separator")
        self.assertEqual(quiet_main(argv), 2)


class OriginalsReceipt(Fixture):
    def test_intact_receipt_verifies(self):
        ev, _ = self.build(code=0)
        rec = self.source(ev, "authenticated originals receipt")
        self.assertEqual((rec["outcome"], rec["files"]), ("verified", 14))
        self.assertEqual(rec["software_device"]["program-bundle.norito"],
                         fk.sha256(b"program-bundle.norito"))

    def test_originals_must_be_the_exporters_inventory(self):
        doc = json.loads(self.receipt_path.read_text())
        originals = doc["files"]["originals"]
        del originals["3" * 64 + ".cap"]
        ipm1 = sorted(n for n in originals if n.endswith(".ipm1"))
        originals[ipm1[1]] = originals[ipm1[0]]
        originals["notes.txt"] = {"bytes": 1, "sha256": "0" * 64}
        self.receipt_path.write_text(json.dumps(doc))
        self.input_record = None
        ev, _ = self.build(code=1)
        problems = self.source(ev, "authenticated originals receipt")[
            "problems"]
        self.assertIn("originals/notes.txt: not an exported original",
                      problems)
        self.assertIn("originals: 3 capsules and 4 completions, not 4 "
                      "matching pairs", problems)
        self.assertIn("originals: fewer than two distinct IPM1 originals",
                      problems)

    def test_receipt_without_a_required_group_differs(self):
        doc = json.loads(self.receipt_path.read_text())
        del doc["files"]["wallet"]
        del doc["files"]["software-device"]["parameter-signature.bin"]
        self.receipt_path.write_text(json.dumps(doc))
        self.input_record = None
        ev, _ = self.build(code=1)
        rec = self.source(ev, "authenticated originals receipt")
        self.assertEqual(rec["outcome"], "differs")
        self.assertIn("wallet: not listed (KAGEMUSHA_SPARTAN_DEVICE_ROOT)",
                      rec["problems"])
        self.assertIn("software-device/parameter-signature.bin: not listed",
                      rec["problems"])

    def test_changed_original_differs(self):
        name = "0" * 64 + ".cr"
        (self.receipt_path.parent / "originals" / name).write_bytes(b"other")
        ev, _ = self.build(code=1)
        rec = self.source(ev, "authenticated originals receipt")
        self.assertEqual(rec["outcome"], "differs")
        self.assertEqual(rec["problems"], [f"originals/{name}: differs"])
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
        self.input_record = None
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
        self.recommit()
        ev, _ = self.build(code=0)
        self.assertEqual(ev["candidate"]["build_tree"]["omitted_docs_files"], 1)
        self.assertEqual(self.gate(ev, "candidate").status, rg.PASS)

    def test_executable_bit_is_compared(self):
        os.chmod(self.tree / fk.RUNNER_SOURCE, 0o755)
        ev, _ = self.build(code=1)
        self.assertEqual(ev["candidate"]["build_tree"]["differing_paths"],
                         [fk.RUNNER_SOURCE])

    def test_symlinked_artifacts_are_malformed(self):
        last = self.last_round()
        final = self.final / "program-bundle.norito"
        final.unlink()
        final.symlink_to(last)
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, "final program bundle")["outcome"],
                         "malformed")

    def test_final_hard_linked_to_the_round_file_differs(self):
        last = self.last_round()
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

    def test_bundle_line_for_an_unwritten_round_differs(self):
        text = compile_log(self.rounds)
        self.log.write_text(text.replace(
            "final A Payment", "five-kind round 5 genuine bundle 9 B Hash(\""
            + "a" * 64 + "\")\nfinal A Payment", 1))
        ev, _ = self.build(code=1)
        rec = self.source(ev, "compiler round count")
        self.assertEqual((rec["outcome"], rec["logged_rounds"]),
                         ("differs", [1, 2, 3, 4]))
        self.assertEqual(self.source(ev, "logged round bundles")["outcome"],
                         "attested")

    def test_without_logs_the_log_checks_are_not_run(self):
        self.repro = None
        self.records, self.run_result = [], None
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

    def test_revision_off_the_branch_fails_build_and_verify(self):
        detached = git(self.repo, "commit-tree", "HEAD^{tree}", "-m", "aside")
        self.commit = detached
        ev, out = self.build(code=1)
        rev = ev["candidate"]["sources"][0]
        self.assertIs(rev["branch"]["contains_revision"], False)
        self.assertEqual(rev["outcome"], "differs")
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)
        self.assertEqual(quiet_main(["verify", str(out)]), 1)

    def test_tag_is_not_a_branch(self):
        git(self.repo, "tag", "release")
        argv, _ = self.args()
        argv[argv.index("--branch") + 1] = "release"
        self.assertEqual(quiet_main(argv), 2)

    def test_unlogged_round_bundles_are_missing(self):
        self.log.write_text("\n".join(
            line for line in compile_log(self.rounds).splitlines()
            if "genuine bundle" not in line) + "\n")
        ev, _ = self.build(code=1)
        rec = self.source(ev, "logged round bundles")
        self.assertEqual((rec["outcome"], rec["rounds"]),
                         ("missing", ["absent"] * 4))
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_swapped_round_one_differs_from_its_logged_bundle(self):
        self.final.with_suffix(".round-1.unqualified.norito") \
            .write_bytes(bundle_bytes("swapped"))
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, "logged round bundles")["rounds"],
                         ["differs", "ok", "ok", "ok"])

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

    def test_ignored_lockfile_inside_the_tree_still_fails(self):
        # A lockfile the revision's own .gitignore excludes is still a build
        # input under --locked; only a tracked lockfile is part of the
        # reviewed candidate.
        runtime = self.repo / fk.EXPERIMENT / "device" / "runtime"
        runtime.mkdir(parents=True)
        (runtime / ".gitignore").write_text("/target/\n/Cargo.lock\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "device runtime")
        self.recommit()
        exported = self.tree / fk.EXPERIMENT / "device" / "runtime"
        exported.mkdir(parents=True)
        (exported / ".gitignore").write_text("/target/\n/Cargo.lock\n")
        (exported / "Cargo.lock").write_text("# resolved outside the revision\n")
        ev, _ = self.build(code=1)
        self.assertEqual(ev["candidate"]["build_tree"]["extra_paths"],
                         [fk.EXPERIMENT + "/device/runtime/Cargo.lock"])
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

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


class ProducingRun(Fixture):
    """The run is bound to the revision only through its stage records."""

    def test_records_of_the_revisions_tree_are_attested(self):
        ev, _ = self.build(code=0)
        rec = self.source(ev, "producing run")
        self.assertEqual(rec["outcome"], "attested", rec.get("detail"))
        self.assertEqual(rec["source_tree"], self.tree_id)

    def test_run_from_another_tree_fails_the_candidate(self):
        (self.repo / fk.COMPILER_SOURCE).write_text(COMPILER_TEXT + "// mask\n")
        git(self.repo, "add", "-A")
        patched = git(self.repo, "write-tree")
        git(self.repo, "checkout", "-q", "--", ".")
        git(self.repo, "reset", "-q", "--hard")
        self.compile_record = self.stage_record(fk.COMPILE_TEST, self.final,
                                                sourceTree=patched)
        self.rederive_record = self.stage_record(
            fk.REDERIVE_TEST, self.independent, sourceTree=patched)
        doc = self.input_doc()
        doc["originalCompilerLane"] = patched
        doc["verifiedInputDirectories"][fk.INPUTS[3]]["source"][
            "sourceTree"] = patched
        self.input_record = self.write_input_record(doc)
        # The exported tree still matches the revision: only the records
        # show which tree the compiler was built from.
        ev, _ = self.build(code=1)
        rec = self.source(ev, "producing run")
        self.assertEqual(rec["outcome"], "differs")
        self.assertEqual(rec["differing_paths"], [fk.COMPILER_SOURCE])
        self.assertEqual(ev["candidate"]["build_tree"]["differing_paths"], [])
        self.assertEqual(self.gate(ev, "candidate").status, rg.FAIL)

    def test_record_naming_another_output_differs(self):
        self.stage_record(fk.COMPILE_TEST, self.tmp / "elsewhere")
        ev, _ = self.build(code=1)
        self.assertTrue(any("wrote" in d for d in
                            self.source(ev, "producing run")["detail"]))

    def test_failed_stage_differs(self):
        self.stage_record(fk.REDERIVE_TEST, self.independent, exitCode=1)
        ev, _ = self.build(code=1)
        self.assertIn(f"{fk.REDERIVE_TEST} did not pass",
                      self.source(ev, "producing run")["detail"])

    def test_without_records_the_check_is_not_run(self):
        self.records = []
        ev, _ = self.build(code=0)
        self.assertEqual(self.source(ev, "producing run")["outcome"],
                         "not_run")
        self.assertEqual(self.gate(ev, "candidate").status, rg.INCOMPLETE)

    def test_hard_linked_independent_profile_differs(self):
        self.independent.unlink()
        os.link(self.final / "public-program-profile.json", self.independent)
        ev, _ = self.build(code=1)
        rec = self.source(ev, "independently reloaded profile")
        self.assertEqual(rec["outcome"], "differs")

    def test_two_compile_invocations_are_ambiguous(self):
        extra = self.tmp / "again.log"
        extra.write_text(compile_log(self.rounds, payment="9"))
        ev, _ = self.build("--compiler-log", str(extra), code=1)
        self.assertEqual(
            self.source(ev, "compiler and rederive tests passed")["outcome"],
            "differs")
        self.assertNotIn("closing_run", ev)

    def test_stage_without_a_valid_tree_differs(self):
        self.stage_record(fk.COMPILE_TEST, self.final, sourceTree=None)
        self.stage_record(fk.REDERIVE_TEST, self.independent, sourceTree=None)
        ev, _ = self.build(code=1)
        detail = self.source(ev, "producing run")["detail"]
        self.assertIn(f"{fk.COMPILE_TEST}: the source tree is not a 40-hex "
                      "git tree id", detail)

    def test_stage_record_away_from_its_log_differs(self):
        moved = self.tmp / "elsewhere.json"
        self.compile_record.rename(moved)
        self.records = [moved, self.rederive_record]
        ev, _ = self.build(code=1)
        self.assertTrue(any("its invocation is not in" in d for d in
                            self.source(ev, "producing run")["detail"]))

    def test_run_result_must_name_these_outputs(self):
        self.run_result = self.write_run_result(sha256="e" * 64,
                                                independentProfileSha256="0")
        ev, _ = self.build(code=1)
        detail = self.source(ev, "producing run")["detail"]
        self.assertIn("the run result names another final bundle", detail)
        self.assertIn("the run result names another independent profile",
                      detail)

    def test_without_a_run_result_the_run_is_not_bound(self):
        self.run_result = None
        ev, _ = self.build(code=0)
        rec = self.source(ev, "producing run")
        self.assertEqual(rec["outcome"], "not_run")
        self.assertEqual(self.gate(ev, "candidate").status, rg.INCOMPLETE)

    def test_truncated_compile_log_lends_nothing(self):
        text = compile_log(self.rounds)
        self.log.write_text(text[:text.index("test result:")])
        ev, _ = self.build(code=1)
        self.assertNotIn("closing_run", ev)
        self.assertNotIn("sizes", ev)


class HarnessLayouts(Fixture):
    """The SAMPLE pipeline's record layouts bind as strictly as the first."""

    def test_nested_image_digest_and_matching_commit_are_accepted(self):
        for stage, out in ((fk.COMPILE_TEST, self.final),
                           (fk.REDERIVE_TEST, self.independent)):
            path = self.stage_record(stage, out, sourceCommit=self.commit)
            doc = json.loads(path.read_text())
            doc["image"] = {"sha256": doc.pop("imageSha256")}
            path.write_text(json.dumps(doc))
        ev, _ = self.build(code=0)
        rec = self.source(ev, "producing run")
        self.assertEqual(rec["outcome"], "attested", rec.get("detail"))
        self.assertEqual(rec["image_sha256"], "c" * 64)

    def test_stage_naming_another_commit_differs(self):
        self.stage_record(fk.COMPILE_TEST, self.final, sourceCommit="f" * 40)
        ev, _ = self.build(code=1)
        self.assertIn(f"{fk.COMPILE_TEST}: built from commit {'f' * 40}, not "
                      "the revision",
                      self.source(ev, "producing run")["detail"])

    def test_run_result_with_full_round_paths_binds(self):
        rounds = [{"file": str(p), "sha256": fk.sha256(p.read_bytes())}
                  for p in sorted(self.run_dir.glob("final.round-*"))]
        self.run_result = self.write_run_result(rounds=rounds,
                                                commit=self.commit)
        ev, _ = self.build(code=0)
        self.assertEqual(self.source(ev, "producing run")["outcome"],
                         "attested")
        self.run_result = self.write_run_result(rounds=rounds,
                                                commit="f" * 40)
        ev, _ = self.build(code=1)
        self.assertTrue(any("names commit" in d for d in
                            self.source(ev, "producing run")["detail"]))

    def test_receipt_may_place_its_groups_elsewhere(self):
        sealed = self.receipt_path.parent
        gate = self.tmp / "gate"
        gate.mkdir()
        doc = json.loads(self.receipt_path.read_text())
        doc["directories"] = {top: str(sealed / top) for top in doc["files"]}
        doc["sourceTree"] = self.tree_id
        self.receipt_path = gate / "receipt.json"
        self.receipt_path.write_text(json.dumps(doc))
        record = self.input_doc()
        for top_key, top in fk.RECEIPT_GROUPS.items():
            entry = record["verifiedInputDirectories"][top_key]
            entry["directory"] = record["inputs"][top_key] = str(sealed / top)
        self.input_record = self.write_input_record(record)
        ev, _ = self.build(code=0)
        rec = self.source(ev, "authenticated originals receipt")
        self.assertEqual(rec["outcome"], "verified", rec["problems"])
        self.assertEqual(self.source(ev, "compiler input record")["outcome"],
                         "attested")

    def test_receipt_of_another_tree_differs(self):
        doc = json.loads(self.receipt_path.read_text())
        doc["sourceTree"] = "a" * 40
        self.receipt_path.write_text(json.dumps(doc))
        self.input_record = self.write_input_record()
        ev, _ = self.build(code=1)
        self.assertTrue(any("the receipt names tree" in d for d in
                            self.source(ev, "compiler input record")["detail"]))

    def pipeline_pass(self, commit=None, name="pipeline-pass", image="d",
                      read_from=None):
        """A second pipeline pass: one log per stage, each with its record."""
        work = self.tmp / name
        work.mkdir(exist_ok=True)
        final = work / "final"
        source = read_from or final
        n = len(self.rounds)
        logs = []
        for stage, text, output, env in (
                (fk.COMPILE_TEST, compile_log(self.rounds, payment="6"),
                 final, {}),
                (fk.REDERIVE_TEST, rederive_log("f"),
                 work / "independent-profile.json",
                 {"KAGEMUSHA_SPARTAN_ARCHIVE_FINAL":
                  str(source / "program-bundle.norito"),
                  "KAGEMUSHA_SPARTAN_ARCHIVE_PREVIOUS":
                  str(source.with_suffix(f".round-{n}.unqualified.norito"))})):
            log = work / (stage.split("_")[-1] + ".log")
            log.write_text(text)
            log.with_suffix(".json").write_text(json.dumps({
                "stage": stage, "sourceCommit": commit or self.commit,
                "sourceTree": self.tree_id,
                "image": {"sha256": (image if stage == fk.COMPILE_TEST
                                     else "d") * 64},
                "output": str(output), "env": env, "exitCode": 0,
                "passed": True}))
            logs.append(log)
        return f"{self.commit}={logs[0]},{logs[1]}"

    def test_two_log_pass_bound_by_its_stage_records(self):
        self.repro = None
        ev, out = self.build("--reproduction", self.pipeline_pass(), code=0)
        rec = self.source(ev, "independent reproduction")
        self.assertEqual(rec["outcome"], "attested", rec["detail"])
        self.assertEqual(len(rec["logs"]), 2)
        self.assertEqual(len(rec["pass_records"]), 2)
        self.assertEqual(self.gate(ev, "candidate").status, rg.PASS)
        self.assertEqual(fk.verify(out), [])

    def test_two_log_pass_of_another_commit_differs(self):
        self.repro = None
        ev, _ = self.build("--reproduction",
                           self.pipeline_pass(commit="f" * 40), code=1)
        rec = self.source(ev, "independent reproduction")
        self.assertEqual(rec["outcome"], "differs")
        self.assertTrue(any("names revision" in d for d in rec["detail"]))

    def test_compile_and_rederive_from_two_runs_differ(self):
        self.repro = None
        other = self.tmp / "other-run" / "final"
        ev, _ = self.build("--reproduction",
                           self.pipeline_pass(read_from=other), code=1)
        self.assertIn("the rederive read another run's bundle",
                      self.source(ev, "independent reproduction")["detail"])

    def test_compile_and_rederive_with_two_images_differ(self):
        self.repro = None
        ev, _ = self.build("--reproduction", self.pipeline_pass(image="e"),
                           code=1)
        self.assertIn("the compile and rederive name different compiler "
                      "images",
                      self.source(ev, "independent reproduction")["detail"])

    def test_combined_log_needs_a_record_for_each_invocation(self):
        self.repro.with_suffix(".json").write_text(json.dumps({
            "stage": fk.COMPILE_TEST, "sourceCommit": self.commit,
            "sourceTree": self.tree_id, "imageSha256": "d" * 64,
            "output": "x", "exitCode": 0, "passed": True}))
        (self.repro.parent / "result.json").unlink()
        ev, _ = self.build(code=1)
        self.assertIn("no record binds its rederive invocation to the "
                      "revision",
                      self.source(ev, "independent reproduction")["detail"])

    def test_passing_stage_record_cannot_hide_a_failed_result(self):
        self.repro.with_suffix(".json").write_text(json.dumps({
            "stage": fk.COMPILE_TEST, "sourceCommit": self.commit,
            "sourceTree": self.tree_id, "imageSha256": "d" * 64,
            "output": "x", "exitCode": 0, "passed": True}))
        self.write_pass_result(exit=1)
        ev, _ = self.build(code=1)
        rec = self.source(ev, "independent reproduction")
        self.assertEqual(rec["outcome"], "differs")
        self.assertIn("its result record does not show exit 0", rec["detail"])

    def test_hard_link_to_the_producing_log_is_the_producing_run(self):
        linked = self.tmp / "pass" / "linked.log"
        os.link(self.log, linked)
        ev, _ = self.build("--reproduction",
                           f"{self.commit}={linked},{self.rederive}", code=1)
        recs = [s for s in ev["candidate"]["sources"]
                if s["role"] == "independent reproduction"]
        self.assertTrue(any("this is the producing run, not a separate pass"
                            in r["detail"] for r in recs))

    def test_conflicting_image_encodings_differ(self):
        path = self.stage_record(fk.COMPILE_TEST, self.final,
                                 image={"sha256": "e" * 64})
        ev, _ = self.build(code=1)
        self.assertIn(f"{fk.COMPILE_TEST}: the compiler image is not a 64-hex "
                      "digest", self.source(ev, "producing run")["detail"])

    def test_producing_rederive_must_read_this_runs_bundle(self):
        self.stage_record(fk.REDERIVE_TEST, self.independent, env={
            "KAGEMUSHA_SPARTAN_ARCHIVE_FINAL": str(self.tmp / "x.norito"),
            "KAGEMUSHA_SPARTAN_ARCHIVE_PREVIOUS": str(self.tmp / "y.norito")})
        ev, _ = self.build(code=1)
        self.assertTrue(any("read another bundle" in d for d in
                            self.source(ev, "producing run")["detail"]))

    def test_receipt_identity_fields_are_checked(self):
        for changes, want in (({"sourceTree": None}, "the receipt names tree"),
                              ({"sourceCommit": "f" * 40},
                               "the receipt names commit")):
            doc = json.loads(self.receipt_path.read_text())
            doc.pop("sourceTree", None)
            doc.pop("sourceCommit", None)
            doc.update(changes)
            self.receipt_path.write_text(json.dumps(doc))
            self.input_record = self.write_input_record()
            argv, out = self.args()
            self.assertEqual(quiet_main(argv), 1)
            detail = self.source(json.loads(out.read_text()),
                                 "compiler input record")["detail"]
            self.assertTrue(any(want in d for d in detail), detail)

    def test_unlisted_and_escaping_receipt_files_differ(self):
        sealed = self.receipt_path.parent
        (sealed / "wallet" / "complete-payment.bin").write_bytes(b"unlisted")
        outside = self.tmp / "outside-originals"
        shutil.copytree(sealed / "originals", outside)
        shutil.rmtree(sealed / "originals")
        (sealed / "originals").symlink_to(outside)
        self.input_record = None
        ev, _ = self.build(code=1)
        problems = self.source(ev, "authenticated originals receipt")[
            "problems"]
        self.assertIn("wallet/complete-payment.bin: present but not listed",
                      problems)
        self.assertIn("originals: escapes the receipt directory", problems)

    def result_detail(self):
        ev, _ = self.build(code=1)
        return self.source(ev, "independent reproduction")["detail"]

    def test_result_record_must_name_the_log_and_both_stages(self):
        want = "no record binds its rederive invocation to the revision"
        self.write_pass_result(stages=[fk.COMPILE_TEST])
        self.assertIn(want, self.result_detail())
        self.seal = False
        self.write_pass_result(stages=[fk.COMPILE_TEST, fk.REDERIVE_TEST],
                               logSha256="0" * 64)
        self.assertIn(want, self.result_detail())

    def test_symlinked_result_record_fails(self):
        self.repro = None
        spec = self.pipeline_pass()
        failed = self.tmp / "failed.json"
        failed.write_text(json.dumps({"source": self.commit, "exit": 1}))
        (self.tmp / "pipeline-pass" / "result.json").symlink_to(failed)
        ev, _ = self.build("--reproduction", spec, code=1)
        self.assertIn("result.json is not a regular file",
                      self.source(ev, "independent reproduction")["detail"])

    def test_symlinked_group_directory_differs(self):
        sealed = self.receipt_path.parent
        (sealed / "wallet").rename(sealed / "real-wallet")
        (sealed / "wallet").symlink_to(sealed / "real-wallet")
        self.input_record = None
        ev, _ = self.build(code=1)
        self.assertIn("wallet: the group directory is a symlink",
                      self.source(ev, "authenticated originals receipt")[
                          "problems"])

    def test_null_image_encoding_is_not_masked(self):
        self.stage_record(fk.COMPILE_TEST, self.final, image=None)
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, "producing run")["outcome"],
                         "differs")

    def test_every_supplied_receipt_identity_is_checked(self):
        extra = self.tmp / "extra"
        shutil.copytree(self.receipt_path.parent, extra)
        doc = json.loads((extra / "receipt.json").read_text())
        doc["sourceCommit"] = "f" * 40
        (extra / "receipt.json").write_text(json.dumps(doc))
        ev, _ = self.build("--originals-receipt", str(extra / "receipt.json"),
                           code=1)
        outcomes = [x["outcome"] for x in ev["candidate"]["sources"]
                    if x["role"] == "authenticated originals receipt"]
        self.assertEqual(sorted(outcomes), ["differs", "verified"])

    def test_missing_or_misplaced_receiver_decisions_do_not_pass(self):
        line = "round 2 receiver accumulator decisions [false, false, true, true]\n"
        whole = compile_log(self.rounds)
        for text in (whole.replace(line, ""),
                     whole.replace("round 1 fresh", line.replace(
                         "round 2", "round 1") + "round 1 fresh"),
                     whole.replace("[false, false, true, true]",
                                   "[false, true]", 1),
                     whole.replace("[false, false, true, true]",
                                   "[maybe, false, true, true]", 1)):
            self.log.write_text(text)
            ev, _ = self.build(code=1)
            self.assertNotEqual(self.source(
                ev, "compiler and rederive tests passed")["outcome"],
                "attested")

    def test_stray_round_file_is_refused(self):
        stray = self.final.with_suffix(".round-13.unqualified.norito")
        stray.write_bytes(bundle_bytes("stray"))
        self.assertEqual(quiet_main(self.args()[0]), 2)

    def test_hard_linked_rounds_are_one_write(self):
        third = self.final.with_suffix(".round-3.unqualified.norito")
        fourth = self.final.with_suffix(".round-4.unqualified.norito")
        fourth.unlink()
        os.link(third, fourth)
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, "compiler stop rule")["detail"],
                         "two rounds are one file")

    def test_final_aliasing_an_earlier_round_differs(self):
        final = self.final / "program-bundle.norito"
        final.unlink()
        os.link(self.final.with_suffix(".round-2.unqualified.norito"), final)
        ev, _ = self.build(code=1)
        self.assertIn("aliases", self.source(
            ev, "final bundle equals the last compile round")["detail"])

    def test_changed_adapter_is_reported_by_verify(self):
        _, out = self.build(code=0)
        ev = json.loads(out.read_text())
        ev["adapter"]["source_sha256"]["release_gate.py"] = "0" * 64
        out.write_text(json.dumps(ev))
        self.assertTrue(any("source_sha256" in p for p in fk.verify(out)))


class InputRecord(Fixture):
    ROLE = "compiler input record"

    def test_matching_record_is_attested(self):
        ev, _ = self.build(code=0)
        rec = self.source(ev, self.ROLE)
        self.assertEqual(rec["outcome"], "attested", rec.get("detail"))

    def test_changed_seed_differs(self):
        (self.seeds / fk.SEED_FILES[0]).write_bytes(b"other seed")
        ev, _ = self.build(code=1)
        self.assertIn(f"{fk.INPUTS[3]}/{fk.SEED_FILES[0]}: differs from the "
                      "record", self.source(ev, self.ROLE)["detail"])

    def test_group_outside_the_receipt_differs(self):
        doc = self.input_doc()
        doc["verifiedInputDirectories"][fk.INPUTS[2]][
            "completeFileManifest"] = str(self.tmp / "other-receipt.json")
        self.input_record = self.write_input_record(doc)
        ev, _ = self.build(code=1)
        self.assertIn(f"{fk.INPUTS[2]}: its file manifest is not the receipt "
                      "the record names",
                      self.source(ev, self.ROLE)["detail"])

    def test_record_of_another_bundle_differs(self):
        doc = self.input_doc()
        doc["registeredProgramSha256"] = "e" * 64
        del doc["originalCompilerLane"]
        self.input_record = self.write_input_record(doc)
        ev, _ = self.build(code=1)
        detail = self.source(ev, self.ROLE)["detail"]
        self.assertTrue(any("registeredProgramSha256" in d for d in detail))
        self.assertIn("originalCompilerLane is not recorded", detail)

    def test_record_naming_another_receipt_differs(self):
        other = self.tmp / "other-sealed"
        shutil.copytree(self.receipt_path.parent, other)
        doc = self.input_doc()
        doc["originalInputManifestSha256"] = fk.sha256(
            (other / "receipt.json").read_bytes() + b" ")
        self.input_record = self.write_input_record(doc)
        argv, out = self.args("--originals-receipt",
                              str(other / "receipt.json"))
        self.assertEqual(quiet_main(argv), 1)
        rec = self.source(json.loads(out.read_text()), self.ROLE)
        self.assertIn("originalInputManifestSha256 is not exactly one "
                      "supplied receipt's digest", rec["detail"])

    def test_seed_stage_must_be_the_seed_compile(self):
        doc = self.input_doc()
        doc["verifiedInputDirectories"][fk.INPUTS[3]]["source"]["stage"] = \
            "some_other_stage"
        self.input_record = self.write_input_record(doc)
        ev, _ = self.build(code=1)
        self.assertTrue(any(fk.SEED_STAGE in d for d in
                            self.source(ev, self.ROLE)["detail"]))

    def test_three_groups_are_not_enough(self):
        doc = self.input_doc()
        del doc["inputs"][fk.INPUTS[3]]
        del doc["verifiedInputDirectories"][fk.INPUTS[3]]
        self.input_record = self.write_input_record(doc)
        ev, _ = self.build(code=1)
        self.assertEqual(self.source(ev, self.ROLE)["outcome"], "differs")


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

    def test_rewritten_branch_is_reported(self):
        _, out = self.build(code=0)
        git(self.repo, "commit", "-q", "--amend", "-m", "rewritten")
        problems = fk.verify(out)
        self.assertTrue(any("is no longer on it" in p for p in problems))

    def test_deleted_branch_head_is_reported(self):
        _, out = self.build(code=0)
        ev = json.loads(out.read_text())
        del ev["candidate"]["sources"][0]["branch"]["head"]
        out.write_text(json.dumps(ev))
        self.assertTrue(any("no recorded head" in p for p in fk.verify(out)))

    def test_head_before_the_revision_is_reported(self):
        first = self.commit
        for root in (self.repo, self.tree):
            (root / "next.txt").write_text("next\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-q", "-m", "next")
        self.recommit()
        _, out = self.build(code=0)
        ev = json.loads(out.read_text())
        ev["candidate"]["sources"][0]["branch"]["head"] = first
        out.write_text(json.dumps(ev))
        self.assertTrue(any("contains_revision" in p for p in fk.verify(out)))

    def test_later_compiler_removal_keeps_honest_evidence(self):
        _, out = self.build(code=0)
        git(self.repo, "rm", "-q", "-r", fk.EXPERIMENT)
        git(self.repo, "commit", "-q", "-m", "remove the compiler")
        self.assertEqual(fk.verify(out), [])

    def test_json_types_are_compared(self):
        self.inputs = self.tmp / "inputs.json"
        self.inputs.write_text(json.dumps({"budget": {"queries_log2": 80}}))
        _, out = self.build(code=0)
        ev = json.loads(out.read_text())
        ev["budget"]["queries_log2"] = 80.0
        ev["synthetic"] = 0
        out.write_text(json.dumps(ev))
        problems = fk.verify(out)
        self.assertTrue(any("/budget/queries_log2" in p for p in problems))
        self.assertTrue(any("/synthetic" in p for p in problems))

    def test_mismatch_exits_one_even_with_malformed_sources(self):
        _, out = self.build(code=0)
        ev = json.loads(out.read_text())
        ev["candidate"]["sources"] = "not a list"
        out.write_text(json.dumps(ev))
        self.assertEqual(quiet_main(["verify", str(out)]), 1)


class Logs(unittest.TestCase):
    def test_compiler_line_formats(self):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp)
        log = tmp / "five.log"
        text = compile_log(("r1", "fixed"))
        log.write_text(text)
        _, facts = fk.parse_log(log)
        [inv] = facts["invocations"]
        self.assertTrue(fk.succeeded(inv))
        self.assertEqual(inv["final_payment"]["payment_bytes"], 10231)
        self.assertEqual(inv["final_payment"]["receive_pair_bytes"], 9162)
        self.assertEqual(inv["retail"]["later_send_status_peer"], 9825)
        self.assertEqual(inv["rounds"]["1"]["payment"]["envelope"], 9382)
        self.assertEqual(inv["rounds"]["2"]["receiver_decisions"],
                         [False, False, True, True])

    def parse(self, text):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp)
        (tmp / "x.log").write_text(text)
        return fk.parse_log(tmp / "x.log")[1]

    def test_unterminated_invocation_does_not_pass(self):
        text = compile_log(("r1", "fixed"))
        [inv] = self.parse(text[:text.index("test result:")])["invocations"]
        self.assertFalse(fk.succeeded(inv))

    def test_repeated_or_out_of_order_facts_conflict(self):
        text = compile_log(("r1", "fixed"))
        final = next(l for l in text.splitlines()
                     if l.startswith("final A Payment"))
        [inv] = self.parse(text.replace(final, final + "\n" + final))[
            "invocations"]
        self.assertIn("final A Payment is printed more than once",
                      inv["conflicts"])
        swapped = text.replace("round 1 fresh", "round 9 fresh", 1)
        [inv] = self.parse(swapped)["invocations"]
        self.assertIn("round 9 appears out of order", inv["conflicts"])
        self.assertFalse(fk.succeeded(inv))

    def test_moved_bundle_line_breaks_the_emission_order(self):
        text = compile_log(("r1", "r2", "fixed"))
        line = next(l for l in text.splitlines()
                    if l.startswith("five-kind round 2 genuine"))
        text = text.replace(line + "\n", "").replace(
            "fixed-point program", line + "\nfixed-point program")
        [inv] = self.parse(text)["invocations"]
        self.assertIn("round 2 bundle line after the closing Payment",
                      inv["conflicts"])
        self.assertFalse(fk.succeeded(inv))

    def test_only_single_test_invocations_and_exact_names_count(self):
        text = compile_log(("r1", "fixed")).replace("running 1 test",
                                                    "running 2 tests")
        [inv] = self.parse(text)["invocations"]
        self.assertIn("the invocation declares 2 tests", inv["conflicts"])
        other = compile_log(("r1", "fixed")).replace(
            TEST_PREFIX, "elsewhere::" + TEST_PREFIX)
        log = {"facts": self.parse(other)}
        self.assertEqual(fk.find([log], fk.COMPILE_TEST)[2], "missing")

    def test_facts_outside_an_invocation_are_ignored(self):
        doc = self.parse('final A Payment 5 B Hash("' + "7" * 64
                         + '"), B status Hash("' + "8" * 64
                         + '"), B exact pair 5 B Hash("' + "9" * 64 + '")\n')
        self.assertEqual((doc["invocations"], doc["facts_outside_invocations"]),
                         ([], 1))


if __name__ == "__main__":
    unittest.main()
