"""Synthetic regressions for check.py. Python 3.11+, no archive or environment required.

Uses only disposable temporary files and synthetic inputs. Run from any folder
with python3 -IB path/to/test_check.py. No wallet, network or native build.
"""
import json
from pathlib import Path
import runpy
import tempfile
import unittest


CHECK = runpy.run_path(str(Path(__file__).with_name("check.py")))
RULES = runpy.run_path(str(Path(__file__).with_name("rules.py")))
INVENTORY = runpy.run_path(str(Path(__file__).with_name("inventory.py")))
EPOCHS = runpy.run_path(str(Path(__file__).with_name("epoch_rows.py")))
field, fields, u64 = (CHECK[name] for name in ("field", "fields", "U64"))


def frame(body):
    return b"NRT0" + bytes(19) + u64.pack(len(body)) + bytes(8) + b"\x02" + body


class SuffixTests(unittest.TestCase):
    def test_epoch_row_requests_refuse_an_unpinned_or_truncated_selection(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            with self.assertRaises(ValueError):
                EPOCHS["requests"](root, [{"table": "world.sccp_light_clients", "key_hex": "45000000"}])
            self.assertEqual(list(root.iterdir()), [])
            with self.assertRaises(ValueError):
                EPOCHS["stream"]([], [root / "22417.norito"])
            for bad in ((), (-1,), (15,), (1, 0), (0, 0)):
                with self.assertRaises(ValueError):
                    EPOCHS["proof_inputs"](root, bad)

    def test_epoch_groups_preserve_order_and_partial_scope(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            inputs = EPOCHS["proof_inputs"]
            for i in EPOCHS["ALL"]:
                (root / f"selection-{i:02}.norito").write_bytes(bytes([i]))
            mode, raw, _ = inputs(root, (1, 4, 5, 14))
            self.assertEqual(mode, ["--subset"])
            self.assertEqual(int.from_bytes(raw[:2], "little"), 0x4032)
            self.assertEqual(raw[6::5], bytes([1, 4, 5, 14]))
            mode, raw, _ = inputs(root, EPOCHS["ALL"])
            self.assertEqual(mode, ["--coverage"])
            self.assertEqual(raw[4::5], bytes(range(15)))
            first = root / "selection-00.norito"
            first.write_bytes(bytes(524289))
            with self.assertRaises(ValueError):
                inputs(root, (0,))
            first.unlink()
            first.symlink_to(root / "selection-01.norito")
            with self.assertRaises(ValueError):
                inputs(root, (0,))
            first.unlink()
            with self.assertRaises(ValueError):
                inputs(root, EPOCHS["ALL"])

    def test_inventory_refuses_partial_rows_or_unrelated_tip(self):
        rows = dict(client_sha256="client", count=446, sets_sha256="sets", entries_sha256="entries")
        audit = dict(witnessed_rows=4, witness_sha256=RULES["WITNESS"], prepared_set_frames=446,
                     set_inventory_sha256="sets", snapshot_entry_inventory_sha256="entries")
        replay = dict(height=22416, last_header=RULES["HEADERS"][-1], live_authority=False,
                      v2_validator_rules_verified=False, native_audit=audit,
                      computed_client_sha256="client", distinct_epochs=446)
        cut = dict(height=22416, tip=RULES["HEADERS"][-1], payload_sha256="sample")
        inventory = dict(state="retained_donors_compared", ton_testnet=rows, cuts=[cut])
        self.assertEqual(INVENTORY["compare"](inventory, replay)["matched"], rows)
        for key in rows:
            with self.assertRaises(ValueError):
                INVENTORY["compare"]({**inventory, "ton_testnet": {**rows, key: None}}, replay)
        with self.assertRaises(ValueError):
            INVENTORY["compare"]({**inventory, "cuts": [{**cut, "tip": RULES["HEADERS"][-2]}]}, replay)

    def test_three_network_genesis_and_four_active_profiles_are_distinct(self):
        old = "89c965379c9d2e94b0d60310d1eafd1a982b0c5d2974d8664f88783d52426115"
        active = "139a76166242f2683783ad36315e13b2055ccb4d26ee83b9e3ed5edb4b71aeb5"
        current = "f76de87dc6c9384d9846b26bd1809ab77295e693aae0de858a340c3050d71493"
        self.assertEqual(RULES["core_policy"](old), RULES["SNAPSHOT_POLICY"])
        self.assertEqual(RULES["core_policy"](active),
                         "6ee6921160b285d0afdf5c1f99cdd41dadd3bb46e308b70cbd0e9c4e3eedd283")
        self.assertEqual(RULES["core_policy"](current),
                         "7bdd1a8c9b979419685fcf3eacb58224d8311dfac377ab4bfec0c01f40be82f5")
        with self.assertRaises(ValueError):
            RULES["core_policy"](old[:-2])

    def test_unpinned_successor_and_observations_refused(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            proof = root / "22413.norito"
            proof.write_bytes(frame(b"unrelated"))
            with self.assertRaises(ValueError):
                RULES["extend"](b"", proof)
            (root / "ton-testnet.json").write_text("{}")
            with self.assertRaises(ValueError):
                RULES["compare_public"](root, {"height": 22413})
            (root / "ton-testnet-22414.json").write_text("{}")
            with self.assertRaises(ValueError):
                RULES["compare_public"](root, {"height": 22414})
            (root / "ton-testnet-22415.json").write_text("{}")
            with self.assertRaises(ValueError):
                RULES["compare_public"](root, {"height": 22415})
            with self.assertRaises(ValueError):
                RULES["extend"](b"", proof, 2)
            with self.assertRaises(ValueError):
                RULES["extend"](b"", proof, 3)
            with self.assertRaises(ValueError):
                RULES["extend"](b"", proof, 4)
            with self.assertRaises(ValueError):
                RULES["extend"](b"", proof, 5)
            with self.assertRaises(ValueError):
                RULES["pinned"](proof, RULES["WITNESS"])
            with self.assertRaises(ValueError):
                RULES["snapshot_observation"](proof, {})

    def test_only_original_guard_refusals_permitted(self):
        rejected = CHECK["execution_rejected"]
        self.assertFalse(rejected(22416, 0, b"\x00\x08" + bytes(8)))
        for h, kind in ((22416, 0), (21674, 1), (21764, 0)):
            with self.assertRaises(ValueError):
                rejected(h, kind, b"\x01" + bytes(36) + b"the light client moved since the advance was built")
        with self.assertRaises(ValueError):
            RULES["checked_audit"]({"witness_sha256": RULES["WITNESS"], "witnessed_rows": 4}, True)
        with self.assertRaises(ValueError):
            RULES["receipt"]({}, 3, keyed=True)

    def test_observations_require_every_cut_and_strictly_positive_margin(self):
        compare = RULES["timing_comparison"]
        for heights in ((22413, 22415), (22413, 22413, 22415), (22413, 22415, 22414)):
            with self.assertRaises(ValueError):
                compare(None, {"timing_cuts": [{"height": h} for h in heights]})
        group = RULES["timing_group"]
        self.assertEqual(group(2, 9, 10)["minimum_ms_before_derived_deadline"], 1)
        for value in (-1, 10, 11, 1.0, True):
            with self.assertRaises(ValueError):
                group(2, value, 10)

    def test_no_downgrade_of_staleness_or_signature_counts(self):
        # Only the first few public fields are needed. A mismatched value
        # must fail before any following fields or observations can be read.
        report = dict(height=22413, computed_client_sha256=RULES["TIP_CLIENT"],
                      v1_bootstrap_stale_from_ms=1796957955000, bootstrap_ms_after_lock=2986177,
                      v1_stale_advance_inputs=0)
        with self.assertRaises(ValueError):
            RULES["receipt"](report, 1)
        report.update(v1_stale_advance_inputs=278, accepted_advances=276,
                      rejected_stale_guard_duplicates=2, accepted_hops=441,
                      rejected_repeated_hops=12, accepted_hop_signatures=4481)
        with self.assertRaises(ValueError):
            RULES["receipt"](report, 1)
        with self.assertRaises(ValueError):
            RULES["receipt"](report, 2)

    def test_compact_fields(self):
        for size in (0, 1, 127, 128, 300, 16383):
            self.assertEqual(list(fields(field(bytes(size)))), [bytes(size)])
        for malformed in (b"\x01", b"\x80", b"\x80\x00", b"\x80\x80\x80"):
            with self.assertRaises(ValueError):
                list(fields(malformed))
        with self.assertRaises(ValueError):
            CHECK["vector"](u64.pack(1))
        with self.assertRaises(ValueError):
            CHECK["payload"](frame(b"x")[:-1])

    def test_parent_link_and_height(self):
        header_id = CHECK["header_id"]
        number, parent = 21_670, bytes([5]) * 32
        header = field(u64.pack(number)) + field(b"\x01" + field(parent)) + field(b"") * 10
        source = frame(field(header))
        self.assertEqual(len(header_id(source, number, parent)), 32)
        with self.assertRaises(ValueError):
            header_id(source, number, bytes(32))
        with self.assertRaises(ValueError):
            header_id(source, number + 1, parent)

    def test_missing_conflicting_and_converted_archives(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            other = root / "second"
            other.mkdir()
            original = CHECK["original"]
            name = "21669.norito"
            with self.assertRaises(ValueError):
                original([root], 21669)
            (root / name).write_bytes(frame(b"abc"))
            (other / name).write_bytes(frame(b"abc"))
            self.assertEqual(original([root, other], 21669), frame(b"abc"))
            with self.assertRaises(ValueError):
                CHECK["read_window"]([root])
            (other / name).write_bytes(frame(b"def"))
            with self.assertRaises(ValueError):
                original([root, other], 21669)
            (root / "21670.norito").symlink_to(root / name)
            with self.assertRaises(ValueError):
                original([root], 21670)

    def test_only_bounded_public_aggregate_may_be_reported(self):
        expected, aggregate = CHECK["EXPECTED"], CHECK["aggregate"]
        self.assertEqual(aggregate(json.dumps(expected))["blocks"], 743)
        for key, val in (("liability_zero", 1), ("private_field", []), ("outbound_count", 2),
                         ("ton_consensus_verified", True), ("computed_client_sha256_at_22412", "")):
            with self.assertRaises(ValueError):
                aggregate(json.dumps({**expected, key: val}))


if __name__ == "__main__":
    unittest.main()
