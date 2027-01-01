"""Verify Torii writer goldens through the notary adapter and receipt verifier.

The Torii torii_protocols integration target supplies its native payment decoder on PATH.
"""

import base64
import contextlib
import copy
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from pytests.scripts import iso_audit_notary_adapter_test as audit
from pytests.scripts import iso_operator_receipt_verify_test as receipt
from scripts import iso_notary_payment
from scripts.norito_fixture_frame import _crc64_xz, _decode_compact_length

FIXTURES = audit.REPO_ROOT / "fixtures/iso20022/persisted_records"
NATIVE_DECODER = "iroha-verify-iso-native-payment"


def index_entry(record):
    entry = {
        key: record[key]
        for key in (
            "message_id",
            "state",
            "record_sha256",
            "updated_at_ms",
            "settled_at_ms",
            "transaction_hash",
        )
    }
    entry.update(
        {
            key: record["metadata"][key]
            for key in (
                "profile_id",
                "message_type",
                "business_message_id",
                "uetr",
                "payload_hash",
                "reference_snapshot_id",
            )
        }
    )
    sender = record["parties"]["admitting_participant_id"]
    entry["admitting_participant_id"] = sender
    entry["filename"] = audit.ADAPTER._expected_message_filename(
        sender, entry["message_id"]
    )
    entry["pacs002_code"] = record["status_history"][-1]["pacs002_code"]
    return entry


def load_record(name):
    return json.loads((FIXTURES / f"{name}.json").read_bytes())


class IsoNotaryWriterTest(unittest.TestCase):
    def verify_file(self, path, record, error=None):
        entry = index_entry(record)
        for module, failure in (
            (audit.ADAPTER, audit.ADAPTER.AdapterError),
            (receipt.VERIFIER, receipt.VERIFIER.ReceiptError),
        ):
            with self.subTest(verifier=module.__name__):
                if error is None:
                    module._verify_persisted_record_source(entry, path, "record")
                else:
                    with self.assertRaisesRegex(failure, error):
                        module._verify_persisted_record_source(entry, path, "record")

    def verify_modified(self, record, error=None):
        # Rebind both digests so an expected rejection reaches the field validator.
        record = audit.with_digest(record, "record_sha256")
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "record.json"
            path.write_text(json.dumps(record), encoding="utf-8")
            self.verify_file(path, record, error)

    def verify_sources(self, records, *, missing=(), optional=False, error=None):
        with tempfile.TemporaryDirectory() as directory:
            store = Path(directory)
            messages = store / "messages"
            messages.mkdir()
            entries = []
            for record in records:
                record = audit.with_digest(record, "record_sha256")
                entry = index_entry(record)
                entries.append(entry)
                if record["message_id"] not in missing:
                    (messages / entry["filename"]).write_text(json.dumps(record), encoding="utf-8")
            index = {"records": entries}
            for module, failure, options in (
                (
                    audit.ADAPTER,
                    audit.ADAPTER.AdapterError,
                    {"allow_missing_record_sources": optional},
                ),
                (
                    receipt.VERIFIER,
                    receipt.VERIFIER.ReceiptError,
                    {"require_source_files": not optional},
                ),
            ):
                with self.subTest(verifier=module.__name__):
                    if error is None:
                        result = module._verify_persisted_record_sources(
                            index, store, "index", **options
                        )
                        if module is audit.ADAPTER:
                            self.assertEqual(result, bool(missing))
                    else:
                        with self.assertRaisesRegex(failure, error):
                            module._verify_persisted_record_sources(
                                index, store, "index", **options
                            )

    def test_direct_clis_load_their_sibling_payment_module(self):
        with tempfile.TemporaryDirectory() as directory:
            unrelated = Path(directory) / "scripts"
            unrelated.mkdir()
            (unrelated / "__init__.py").write_text("", encoding="utf-8")
            for name in ("iso_audit_notary_adapter.py", "iso_operator_receipt_verify.py"):
                with self.subTest(script=name):
                    result = subprocess.run(
                        [sys.executable, str(audit.REPO_ROOT / "scripts" / name), "--help"],
                        cwd=directory,
                        env={**os.environ, "PYTHONPATH": directory},
                        capture_output=True,
                        timeout=30,
                        check=False,
                    )
                    self.assertEqual(result.returncode, 0, result.stderr)

    def test_nullable_fields_are_required_in_writer_records(self):
        for name in ("null_context", "reported_return"):
            self.verify_file(FIXTURES / f"{name}.json", load_record(name))
        for key in ("reported_return", "native_payment"):
            with self.subTest(key=key):
                record = load_record("null_context")
                del record["context"][key]
                self.verify_modified(record, "missing required keys")
                record["context"][key] = []
                self.verify_modified(record, key)

    def test_return_dispositions_and_original_bindings(self):
        for disposition, state, code in (
            ("pending_original", "Pending", "ACTC"),
            ("external_report", "Accepted", "ACSP"),
            ("original_rejected", "Rejected", "RJCT"),
            ("original_not_submitted", "Rejected", "RJCT"),
            ("invalid_terms", "Rejected", "RJCT"),
        ):
            with self.subTest(disposition=disposition):
                record = load_record("reported_return")
                report = record["context"]["reported_return"]
                report["disposition"] = disposition
                record["state"] = state
                record["status_history"][-1].update(status=state, pacs002_code=code)
                if disposition == "original_not_submitted":
                    report["original_transaction_hash"] = None
                self.verify_modified(record)
                if disposition in ("pending_original", "invalid_terms"):
                    report["original_transaction_hash"] = None
                    self.verify_modified(record)
                if disposition in ("external_report", "original_rejected"):
                    report["original_payload_hash"] = None
                    self.verify_modified(record)
                if disposition == "original_not_submitted":
                    report["original_transaction_hash"] = "f" * 64
                else:
                    report["original_payload_hash"] = None
                    report["original_transaction_hash"] = None
                self.verify_modified(record, "original binding")

    def test_return_rejects_digest_correct_invalid_fields(self):
        for key, value in (
            ("disposition", "unknown"),
            ("original_message_id", ""),
            ("original_transaction_hash", "2" * 64),
            ("original_transaction_hash", None),
            ("original_payload_hash", "A" * 64),
            ("original_payload_hash", "0" * 64),
            ("amount", 5),
            ("amount", "0"),
            ("amount", "05"),
            ("amount", "5.00"),
            ("amount", "1e2"),
            ("amount", "0." + "0" * 28 + "1"),
            ("amount", str(1 << 511)),
            ("amount", "١"),
            ("currency", "ZZZ"),
            ("currency", "usd"),
            ("reason_code", "bearer hidden"),
            ("reason_code", "AC\u008001"),
            ("original_message_id", "payment\u009fid"),
            ("extra", True),
        ):
            with self.subTest(key=key, value=value):
                record = load_record("reported_return")
                record["context"]["reported_return"][key] = value
                self.verify_modified(record, "reported_return")
        record = load_record("reported_return")
        record["context"]["native_payment"] = load_record("native_payment")["context"][
            "native_payment"
        ]
        self.verify_modified(record, "enclosing return")
        record = load_record("reported_return")
        del record["context"]["reported_return"]["reason_code"]
        self.verify_modified(record, "reported_return")
        for key, value in (
            ("state", "Pending"),
            ("transaction_hash", "f" * 64),
            ("ledger_tx_queued", True),
            ("settled_at_ms", 42),
        ):
            with self.subTest(key=key):
                record = load_record("reported_return")
                record[key] = value
                self.verify_modified(record, "enclosing return")
        record = load_record("reported_return")
        record["metadata"]["message_type"] = "pacs.008"
        self.verify_modified(record, "enclosing return")

    def test_return_may_carry_the_message_id_of_its_original(self):
        # Ids are unique per sender: the counterparty numbers its return independently.
        pending = load_record("pending_return")
        original = load_record("pending_native")
        original["context"]["native_payment"] = None
        pending["message_id"] = original["message_id"]
        self.verify_sources([pending, original])

    def test_record_sender_must_match_the_index(self):
        record = load_record("null_context")
        entry = index_entry(record)
        entry["admitting_participant_id"] = "other-bank"
        for module, failure in (
            (audit.ADAPTER, audit.ADAPTER.AdapterError),
            (receipt.VERIFIER, receipt.VERIFIER.ReceiptError),
        ):
            with (
                self.subTest(verifier=module.__name__),
                self.assertRaisesRegex(failure, "admitting_participant_id does not match"),
            ):
                module._verify_persisted_record_source(
                    entry, FIXTURES / "null_context.json", "record"
                )

    def test_return_accepts_quantity_boundaries(self):
        record = load_record("reported_return")
        for amount in ("0." + "0" * 27 + "1", str((1 << 511) - 1)):
            with self.subTest(amount=amount):
                record["context"]["reported_return"]["amount"] = amount
                self.verify_modified(record)

    def test_pending_return_checks_original_identity_and_parties(self):
        pending = load_record("pending_return")
        original = load_record("pending_native")
        original["context"]["native_payment"] = None
        self.verify_sources([pending, original])
        self.verify_sources([original, pending])
        self.verify_sources([load_record("reported_return")])  # A terminal original can be pruned.
        self.verify_sources([pending], optional=True, error="pending return")
        unavailable = [original["message_id"]]
        self.verify_sources([pending, original], missing=unavailable, optional=True)
        self.verify_sources(
            [pending, original], missing=unavailable, error="missing|does not exist"
        )

        for family in ("pacs.008.001.08", "pacs.009", "pacs.009.001.08"):
            with self.subTest(family=family):
                original["metadata"]["message_type"] = family
                self.verify_sources([original, pending])
        original["metadata"]["message_type"] = "pacs.008extra"
        self.verify_sources(
            [pending, original], missing=unavailable, optional=True, error="pending return"
        )
        original["metadata"]["message_type"] = "pacs.008"
        for key, value in (
            ("originator_participant_id", "different-bank"),
            ("counterparty_participant_id", "different-bank"),
            ("admitting_participant_id", original["parties"]["originator_participant_id"]),
            ("originator_financial_id", "CHASUS33"),
            ("counterparty_financial_id", "CHASUS33"),
            ("pinned_signature_policy", "require_verified"),
            ("pinned_profile_policy_sha256", "b" * 64),
            ("pinned_profile_id", "different-profile"),
        ):
            with self.subTest(key=key):
                changed = copy.deepcopy(pending)
                changed["parties"][key] = value
                if key == "pinned_profile_id":
                    changed["metadata"]["profile_id"] = value
                self.verify_sources([original, changed], error="pending return")
        report = pending["context"]["reported_return"]
        report["original_payload_hash"] = "a" * 64
        self.verify_sources(
            [pending, original], missing=unavailable, optional=True, error="pending return"
        )
        report["original_payload_hash"] = None
        report["original_transaction_hash"] = "f" * 64
        original["transaction_hash"] = report["original_transaction_hash"]
        self.verify_sources([pending, original])
        original["transaction_hash"] = "d" * 64
        self.verify_sources([pending, original], error="pending return")

    def test_pending_returns_can_share_an_original(self):
        first = load_record("pending_return")
        second = copy.deepcopy(first)
        second["message_id"] = "another-return"
        second["metadata"]["business_message_id"] = "another-return-biz"
        original = load_record("pending_native")
        original["context"]["native_payment"] = None
        original["transaction_hash"] = "f" * 64
        other_binding = second["context"]["reported_return"]
        other_binding.update(
            original_payload_hash=None, original_transaction_hash=original["transaction_hash"]
        )
        records = [first, original, second]
        self.verify_sources(records)
        missing = [original["message_id"]]
        self.verify_sources(records, optional=True, missing=missing)
        other_binding["original_payload_hash"] = "b" * 64
        self.verify_sources(records, optional=True, missing=missing, error="pending return")
        other_binding["original_payload_hash"] = None
        first_binding = first["context"]["reported_return"]
        first_binding["original_transaction_hash"] = "d" * 64
        self.verify_sources(records, optional=True, missing=missing, error="pending return")
        first_binding["original_transaction_hash"] = None
        second["parties"]["originator_financial_id"] = "CHASUS33"
        self.verify_sources(records, optional=True, missing=missing, error="pending return")
        other_binding["original_message_id"] = first["message_id"]
        self.verify_sources(records, error="pending return")

    @unittest.skipUnless(
        shutil.which(NATIVE_DECODER), "covered by the torii_protocols integration target"
    )
    def test_pending_return_binds_native_business_settlement(self):
        original = load_record("native_payment")
        pending = load_record("pending_return")
        report = pending["context"]["reported_return"]
        report.update(
            original_message_id=original["message_id"],
            original_payload_hash=original["metadata"]["payload_hash"],
            original_transaction_hash=original["context"]["native_payment"]["business_settlement"][
                "transaction_hash"
            ],
        )
        # The attempted retry and the settled business payment can have different hashes.
        original["transaction_hash"] = "f" * 64
        original["context"]["native_payment"]["carrier"] = {
            "height": 3,
            "applied": False,
            "rejection": "Already settled",
        }
        self.verify_sources([pending, original])
        self.verify_sources([pending, original], missing=[original["message_id"]], optional=True)
        report["original_transaction_hash"] = original["transaction_hash"]
        self.verify_sources([original, pending], error="pending return")
        original["context"]["native_payment"].update(carrier=None, business_settlement=None)
        self.verify_sources([original, pending], error="pending return")

    def test_report_currency_catalog_matches_rust(self):
        source = (audit.REPO_ROOT / "crates/ivm/src/iso20022.rs").read_text()
        catalog = source.split("const VALID_CURRENCY_CODES:", 1)[1].split("];", 1)[0]
        self.assertEqual(set(re.findall(r'"([A-Z]{3})"', catalog)), iso_notary_payment._CURRENCIES)

    def test_native_decoder_is_required_only_for_populated_payments(self):
        with patch.dict(os.environ, {"PATH": ""}):
            self.verify_file(
                FIXTURES / "native_payment.json", load_record("native_payment"), NATIVE_DECODER
            )
            self.verify_file(FIXTURES / "reported_return.json", load_record("reported_return"))
            self.verify_file(FIXTURES / "null_context.json", load_record("null_context"))

    def test_raw_cli_paths_are_checked_before_native_path_conversion(self):
        for validate, flag, failure in (
            (
                audit.ADAPTER._preflight_output_cli_paths,
                "--export-dir",
                audit.ADAPTER.AdapterError,
            ),
            (
                receipt.VERIFIER._preflight_cli_paths,
                "--receipt-dir",
                receipt.VERIFIER.ReceiptError,
            ),
        ):
            validate([flag, "local/export"], {flag})
            for raw in (r"local\export", "C:/local/export", "local/../export", "local//export"):
                with self.subTest(flag=flag, raw=raw), self.assertRaises(failure):
                    validate([flag, raw], {flag})

    @unittest.skipUnless(os.name == "nt", "retained Windows receipt publication")
    def test_windows_receipt_replacement_rejects_shared_targets_and_sync_failure(self):
        from scripts import release_artifact_windows as windows

        with tempfile.TemporaryDirectory() as directory, contextlib.chdir(directory):
            path = Path("receipts") / "writer.receipt.json"
            write = audit.ADAPTER._write_text_output
            write(path, "first\n")
            original = path.stat()
            write(path, "second\n")
            self.assertFalse(os.path.samestat(original, path.stat()))
            self.assertEqual(path.read_bytes(), b"second\n")
            with windows._metadata(path.absolute(), 0) as handle:
                windows._check_access(
                    windows.native._snapshot(handle), windows._current_user(), private=True
                )
            with patch.object(os, "fsync", side_effect=OSError("refused")):
                with self.assertRaisesRegex(audit.ADAPTER.AdapterError, "cannot publish"):
                    write(path, "refused")
            self.assertEqual(path.read_bytes(), b"second\n")
            self.assertEqual(list(path.parent.iterdir()), [path])
            other = Path("other")
            other.hardlink_to(path)
            with self.assertRaisesRegex(audit.ADAPTER.AdapterError, "hard-linked"):
                write(path, "refused")
            self.assertTrue(other.samefile(path))
            self.assertEqual(other.read_bytes(), b"second\n")
            other.unlink()
            with patch.object(windows, "_sync_parent", side_effect=OSError("refused")):
                with self.assertRaisesRegex(audit.ADAPTER.AdapterError, "cannot publish"):
                    write(path, "unconfirmed\n")
            self.assertEqual(path.read_bytes(), b"unconfirmed\n")
            self.assertEqual(list(path.parent.iterdir()), [path])

    @unittest.skipUnless(
        shutil.which(NATIVE_DECODER), "covered by the torii_protocols integration target"
    )
    def test_native_writer_records_reach_both_cli_entry_points(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            messages = root / "store" / "messages"
            messages.mkdir(parents=True)
            index_path = FIXTURES / "messages.index.json"
            index = json.loads(index_path.read_bytes())
            sources = {
                entry["message_id"]: messages / entry["filename"] for entry in index["records"]
            }
            self.assertEqual(
                set(sources),
                {
                    "native_payment",
                    "pending_native",
                    "reported_return",
                    "pending_return",
                    "null_context",
                },
            )
            for name, path in sources.items():
                shutil.copyfile(FIXTURES / f"{name}.json", path)
            export = root / "export"
            anchors = export / "anchors"
            anchors.mkdir(parents=True)
            shutil.copyfile(index_path, export / index_path.name)
            anchor = FIXTURES / "latest.notary.json"
            shutil.copyfile(anchor, export / "latest.notary.json")
            shutil.copyfile(anchor, anchors / f"{index['index_sha256']}.notary.json")

            def run_cli(script, *args):
                return subprocess.run(
                    [sys.executable, str(audit.REPO_ROOT / "scripts" / script), *args],
                    cwd=root,
                    capture_output=True,
                    text=True,
                    timeout=30,
                    check=False,
                )

            with audit.capture_server() as (endpoint, requests):
                # Both CLIs resolve from root and reject drive prefixes and backslashes.
                publish = (
                    "iso_audit_notary_adapter.py",
                    "--export-dir",
                    export.relative_to(root).as_posix(),
                    "--endpoint",
                    endpoint,
                    "--allow-insecure-http",
                )
                verify = (
                    "iso_operator_receipt_verify.py",
                    "--receipt-dir",
                    (export / "receipts").relative_to(root).as_posix(),
                    "--allow-insecure-http",
                    "--require-source-files",
                )
                result = run_cli(*publish)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual([request["body"] for request in requests], [anchor.read_bytes()])
                [published] = (export / "receipts").glob("*.receipt.json")
                self.assertEqual(
                    json.loads(published.read_bytes())["anchor_path"], "export/latest.notary.json"
                )
                [receipt_arg] = json.loads(result.stdout)["receipts"]
                self.assertEqual((root / receipt_arg).resolve(), published.resolve())
                direct = run_cli(verify[0], "--receipt", receipt_arg, *verify[3:])
                self.assertEqual(direct.returncode, 0, direct.stderr)
                self.assertEqual(json.loads(direct.stdout)["verified_receipts"], 1)
                result = run_cli(*verify)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout)["verified_receipts"], 1)

                changed = load_record("reported_return")
                changed["context"]["reported_return"]["amount"] = "6"
                sources["reported_return"].write_text(
                    json.dumps(audit.with_digest(changed, "record_sha256")), encoding="utf-8"
                )
                for command in (publish, verify):
                    with self.subTest(script=command[0]):
                        result = run_cli(*command)
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn(
                            "record_sha256 does not match audit index record", result.stderr
                        )
                self.assertEqual(len(requests), 1)

    @unittest.skipUnless(
        shutil.which(NATIVE_DECODER), "covered by the torii_protocols integration target"
    )
    def test_native_decoder_stdin_bound(self):
        payment = load_record("native_payment")["context"]["native_payment"]
        data = json.dumps(payment, separators=(",", ":")).encode()
        limit = audit.ADAPTER.MAX_PERSISTED_RECORD_JSON_BYTES
        for size in (limit, limit + 1):
            with self.subTest(size=size):
                result = subprocess.run(
                    [NATIVE_DECODER], input=data.ljust(size, b" "), timeout=30, check=False
                )
                self.assertEqual(result.returncode == 0, size == limit)

    @unittest.skipUnless(
        shutil.which(NATIVE_DECODER), "covered by the torii_protocols integration target"
    )
    def test_native_projections_and_typed_frame_binding(self):
        record = load_record("native_payment")
        payment = record["context"]["native_payment"]
        settlement = payment["business_settlement"]
        for path, wrong in (
            (("carrier", "height"), True),
            (("carrier", "height"), 1),
            (("carrier", "height"), 1 << 64),
            (("carrier", "unknown"), False),
            (("carrier", "applied"), False),
            (("carrier", "rejection"), "unexpected"),
            (("conflicting_intent",), True),
            (("conflicting_intent",), 1),
            (("verified_this_process",), True),
            (("intent_frame",), ""),
            (("intent_frame",), payment["intent_frame"] + "\n"),
            (("business_settlement", "receipt_frame"), payment["intent_frame"]),
            (("business_settlement", "nexus_fee_frame"), settlement["receipt_frame"]),
            (("business_settlement", "transaction_hash"), "2" * 64),
        ):
            with self.subTest(path=path):
                changed = copy.deepcopy(record)
                target = changed["context"]["native_payment"]
                for key in path[:-1]:
                    target = target[key]
                target[path[-1]] = wrong
                self.verify_modified(changed, "native_payment")

        changed = copy.deepcopy(record)
        changed["transaction_hash"] = None
        self.verify_modified(changed, "native_payment")
        changed = copy.deepcopy(record)
        changed["context"]["native_payment"]["business_settlement"] = None
        self.verify_modified(changed, "native_payment")
        changed = copy.deepcopy(record)
        changed["context"]["native_payment"]["business_settlement"]["nexus_fee_frame"] = None
        self.verify_modified(changed)
        for key in ("intent_frame", "carrier", "business_settlement", "conflicting_intent"):
            with self.subTest(missing=key):
                changed = copy.deepcopy(record)
                del changed["context"]["native_payment"][key]
                self.verify_modified(changed, "native_payment")

        pending = load_record("pending_native")
        self.assertLess(pending["status_history"][-1]["updated_at_ms"], pending["updated_at_ms"])
        self.verify_file(FIXTURES / "pending_native.json", pending)
        invalid = copy.deepcopy(pending)
        invalid["transaction_hash"] = "2" * 64
        self.verify_modified(invalid, "native_payment")
        for field in ("reason_code", "detail"):
            changed = copy.deepcopy(pending)
            changed["status_history"][-1][field] = "unexpected"
            self.verify_modified(changed, "current detail and reason")

        # Change only the typed fee height and its CRC. The settlement stays at height 2.
        fee = bytearray(base64.b64decode(settlement["nexus_fee_frame"]))
        start = len(fee) - int.from_bytes(fee[23:31], "little")
        offset = start
        for _ in range(4):  # version, source_id, dataspace_id, lane_id
            size, offset = _decode_compact_length(fee, offset)
            offset += size
        size, offset = _decode_compact_length(fee, offset)
        self.assertEqual(fee[offset : offset + size], (2).to_bytes(8, "little"))
        fee[offset] = 3
        fee[31:39] = _crc64_xz(fee[start:]).to_bytes(8, "little")
        changed = copy.deepcopy(record)
        changed["context"]["native_payment"]["business_settlement"]["nexus_fee_frame"] = (
            base64.b64encode(fee).decode("ascii")
        )
        self.verify_modified(changed, "native_payment")

        # A rejected retry can still have an independently settled original payment.
        changed = copy.deepcopy(record)
        changed["context"]["native_payment"]["carrier"] = {
            "height": 3,
            "applied": False,
            "rejection": "Already settled",
        }
        changed["transaction_hash"] = "f" * 64
        self.verify_modified(changed)

        # A different well-formed intent with a fresh CRC is valid in isolation.
        # Its retained receipt still commits to the original intent.
        frame = bytearray(base64.b64decode(payment["intent_frame"]))
        start = len(frame) - int.from_bytes(frame[23:31], "little")
        uetr = re.search(rb"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", frame[start:])
        self.assertIsNotNone(uetr)
        offset = start + uetr.start()
        frame[offset] = ord("1") if frame[offset] != ord("1") else ord("2")
        frame[31:39] = _crc64_xz(frame[start:]).to_bytes(8, "little")
        payment["intent_frame"] = base64.b64encode(frame).decode("ascii")
        self.verify_modified(record, "native_payment")
        payment.update(business_settlement=None, carrier=None)
        record.update(state="Pending", settled_at_ms=None)
        record["status_history"][-1].update(status="Pending", pacs002_code="ACTC")
        self.verify_modified(record)
        payment.update(
            conflicting_intent=True,
            carrier={"height": 2, "applied": False, "rejection": "Rejected"},
        )
        record["state"] = "Rejected"
        record["status_history"][-1].update(status="Rejected", pacs002_code="RJCT")
        self.verify_modified(record)
