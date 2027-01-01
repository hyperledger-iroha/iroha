"""Tests for the atomic private-settlement leakage evidence scanner."""

from __future__ import annotations

import base64
import copy
import hashlib
import importlib.util
import json
import re
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any, Callable

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "private_settlement_leakage_audit.py"
SPEC = importlib.util.spec_from_file_location(
    "private_settlement_leakage_audit", SCRIPT
)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def write_restricted_archive(path: Path, rows: list[tuple[str, str, bytes]]) -> Path:
    """Write one canonical APSRAW2 restricted source archive."""

    rows.sort(key=lambda row: (row[0], row[1]))
    body = bytearray(MODULE.RESTRICTED_SOURCE_DOMAIN_V2)
    body.extend(struct.pack("<I", len(rows)))
    for ordinal, (surface, relative, source) in enumerate(rows):
        encoded_surface = surface.encode("ascii")
        encoded_relative = relative.encode("utf-8")
        body.extend(struct.pack("<IH", ordinal, len(encoded_surface)))
        body.extend(encoded_surface)
        body.extend(struct.pack("<I", len(encoded_relative)))
        body.extend(encoded_relative)
        body.extend(struct.pack("<Q", len(source)))
        body.extend(source)
    path.write_bytes(bytes(body))
    return path


class PrivateSettlementLeakageAuditTests(unittest.TestCase):
    """Exercise canary expansion, chunk boundaries, and differential checks."""

    def write_manifest(self, root: Path) -> Path:
        path = root / "canaries.json"
        path.write_text(
            json.dumps(
                {
                    "version": 1,
                    "canaries": [
                        {
                            "name": "account",
                            "kind": "text",
                            "value": "APS-ACCOUNT-CANARY",
                        },
                        {"name": "amount", "kind": "integer", "value": 987654321},
                        {
                            "name": "memo",
                            "kind": "binary_base64",
                            "value": base64.b64encode(b"APS-MEMO-CANARY").decode(
                                "ascii"
                            ),
                        },
                    ],
                }
            ),
            encoding="utf-8",
        )
        return path

    def write_traffic_counts(self, path: Path, *, delta: int = 0) -> Path:
        path.write_text(
            json.dumps(
                {
                    "version": 1,
                    "channels": {
                        channel: index + delta
                        for index, channel in enumerate(
                            MODULE.REQUIRED_COUNT_CHANNELS, 1
                        )
                    },
                }
            ),
            encoding="utf-8",
        )
        return path

    def write_restricted_archive(
        self, path: Path, rows: list[tuple[str, str, bytes]]
    ) -> Path:
        return write_restricted_archive(path, rows)

    def test_finds_canaries_across_chunk_boundaries_without_disclosing_values(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = self.write_manifest(root)
            artifact = root / "capture.bin"
            artifact.write_bytes(b"x" * 13 + b"APS-ACCOUNT-CANARY" + b"y" * 17)
            report = MODULE.run_audit(manifest, [artifact])
            self.assertFalse(report["passed"])
            self.assertEqual(report["findings"][0]["hits"][0]["offset"], 13)
            self.assertNotIn("APS-ACCOUNT-CANARY", json.dumps(report))
            canaries = MODULE.load_canaries(manifest)
            hits = MODULE.scan_file(artifact, canaries, chunk_bytes=16)
            self.assertTrue(any(hit["canary"] == "account" for hit in hits))

    def test_clean_fixed_shape_differential_passes(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = self.write_manifest(root)
            left = root / "left"
            right = root / "right"
            left.mkdir()
            right.mkdir()
            (left / "public.json").write_text(
                json.dumps({"roots": ["a" * 64], "status": "finalized"}),
                encoding="utf-8",
            )
            (right / "public.json").write_text(
                json.dumps({"roots": ["b" * 64], "status": "finalized"}),
                encoding="utf-8",
            )
            left_counts = self.write_traffic_counts(root / "left-counts.json")
            right_counts = self.write_traffic_counts(root / "right-counts.json")
            report = MODULE.run_audit(
                manifest,
                [left, right, left_counts, right_counts],
                differential_left=left,
                differential_right=right,
                traffic_counts_left=left_counts,
                traffic_counts_right=right_counts,
            )
            self.assertTrue(report["passed"])
            self.assertEqual(report["scanned_files"], 4)
            self.assertEqual(len(report["scanned_artifacts"]), 4)
            self.assertEqual(len(report["traffic_count_manifests"]), 2)

    def test_differential_rejects_shape_or_size_drift(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = self.write_manifest(root)
            left = root / "left"
            right = root / "right"
            left.mkdir()
            right.mkdir()
            (left / "public.json").write_text(
                json.dumps({"roots": ["a" * 64]}), encoding="utf-8"
            )
            (right / "public.json").write_text(
                json.dumps({"roots": ["b" * 64, "c" * 64]}), encoding="utf-8"
            )
            left_counts = self.write_traffic_counts(root / "left-counts.json")
            right_counts = self.write_traffic_counts(root / "right-counts.json")
            report = MODULE.run_audit(
                manifest,
                [left, right, left_counts, right_counts],
                differential_left=left,
                differential_right=right,
                traffic_counts_left=left_counts,
                traffic_counts_right=right_counts,
            )
            self.assertFalse(report["passed"])
            self.assertEqual(
                report["differential"]["json_shape_mismatches"], ["public.json"]
            )

    def test_differential_rejects_traffic_count_drift(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = self.write_manifest(root)
            left = root / "left"
            right = root / "right"
            left.mkdir()
            right.mkdir()
            (left / "capture.bin").write_bytes(b"a" * 32)
            (right / "capture.bin").write_bytes(b"b" * 32)
            left_counts = self.write_traffic_counts(root / "left-counts.json")
            right_counts = self.write_traffic_counts(
                root / "right-counts.json", delta=1
            )
            report = MODULE.run_audit(
                manifest,
                [left, right, left_counts, right_counts],
                differential_left=left,
                differential_right=right,
                traffic_counts_left=left_counts,
                traffic_counts_right=right_counts,
            )
            self.assertFalse(report["passed"])
            self.assertEqual(
                len(report["traffic_count_mismatches"]),
                len(MODULE.REQUIRED_COUNT_CHANNELS),
            )

    def test_differential_rejects_malformed_pcap_and_restricted_shape_drift(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            left = root / "left"
            right = root / "right"
            left.mkdir()
            right.mkdir()
            (left / "capture.pcapng").write_bytes(b"")
            (right / "capture.pcapng").write_bytes(b"")
            with self.assertRaisesRegex(MODULE.AuditInputError, "packet capture"):
                MODULE.compare_capture_roots(left, right, MODULE.DEFAULT_MAX_FILE_BYTES)

            (left / "capture.pcapng").unlink()
            (right / "capture.pcapng").unlink()
            left_archive = left / "restricted-audit-sources.bin"
            right_archive = right / "restricted-audit-sources.bin"
            self.write_restricted_archive(
                left_archive, [("query_capture", "peer-000.norito", b"a")]
            )
            self.write_restricted_archive(
                right_archive, [("query_capture", "peer-001.norito", b"a")]
            )
            inventory_drift = MODULE.compare_capture_roots(
                left, right, MODULE.DEFAULT_MAX_FILE_BYTES
            )
            self.assertTrue(inventory_drift["json_shape_mismatches"])

            self.write_restricted_archive(
                right_archive, [("query_capture", "peer-000.norito", b"bb")]
            )
            size_drift = MODULE.compare_capture_roots(
                left, right, MODULE.DEFAULT_MAX_FILE_BYTES
            )
            self.assertTrue(size_drift["json_shape_mismatches"])

    def test_differential_requires_count_manifests(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = self.write_manifest(root)
            left = root / "left"
            right = root / "right"
            left.mkdir()
            right.mkdir()
            with self.assertRaises(MODULE.AuditInputError):
                MODULE.run_audit(
                    manifest,
                    [left, right],
                    differential_left=left,
                    differential_right=right,
                )

    def test_count_manifests_must_be_part_of_scanned_artifacts(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = self.write_manifest(root)
            left = root / "left"
            right = root / "right"
            left.mkdir()
            right.mkdir()
            (left / "capture.bin").write_bytes(b"a" * 32)
            (right / "capture.bin").write_bytes(b"b" * 32)
            with self.assertRaisesRegex(
                MODULE.AuditInputError, "traffic-count manifests"
            ):
                MODULE.run_audit(
                    manifest,
                    [left, right],
                    differential_left=left,
                    differential_right=right,
                    traffic_counts_left=self.write_traffic_counts(
                        root / "left-counts.json"
                    ),
                    traffic_counts_right=self.write_traffic_counts(
                        root / "right-counts.json"
                    ),
                )

    def test_rejects_symlinked_artifacts(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = self.write_manifest(root)
            target = root / "target.bin"
            target.write_bytes(b"clean")
            link = root / "capture.bin"
            link.symlink_to(target)
            with self.assertRaises(MODULE.AuditInputError):
                MODULE.run_audit(manifest, [link])

    def test_protocol_identifiers_expand_to_norito_binary_encodings(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            account = (
                "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"
            )
            asset = "7ZepsJTHCVLKsrFFNZGSRGZgvBhv"
            manifest = root / "canaries.json"
            manifest.write_text(
                json.dumps(
                    {
                        "version": 1,
                        "canaries": [
                            {"name": "account_id", "kind": "text", "value": account},
                            {"name": "asset_id", "kind": "text", "value": asset},
                        ],
                    }
                ),
                encoding="utf-8",
            )
            canaries = MODULE.load_canaries(manifest)
            by_encoding = {(item.name, item.encoding): item.value for item in canaries}
            self.assertIn(("account_id", "canonical_account_bytes"), by_encoding)
            self.assertIn(("asset_id", "asset_address_payload"), by_encoding)
            self.assertIn(("asset_id", "asset_uuid_bytes"), by_encoding)
            artifact = root / "state.bin"
            artifact.write_bytes(
                b"prefix"
                + by_encoding[("account_id", "canonical_account_bytes")]
                + by_encoding[("asset_id", "asset_uuid_bytes")]
                + b"suffix"
            )
            hits = MODULE.scan_file(artifact, canaries, chunk_bytes=11)
            self.assertTrue(
                any(
                    hit["canary"] == "account_id"
                    and hit["encoding"] == "canonical_account_bytes"
                    for hit in hits
                )
            )
            self.assertTrue(
                any(
                    hit["canary"] == "asset_id"
                    and hit["encoding"] == "asset_uuid_bytes"
                    for hit in hits
                )
            )

    def test_printable_canonical_account_hex_is_a_canary(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            account = (
                "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"
            )
            manifest = root / "canaries.json"
            manifest.write_text(
                json.dumps(
                    {
                        "version": 1,
                        "canaries": [
                            {"name": "account_id", "kind": "text", "value": account}
                        ],
                    }
                ),
                encoding="utf-8",
            )
            # The left canary is the 50-byte commitment of the first RFC 8032
            # Ed25519 test vector's public key.
            canonical = bytes.fromhex(
                "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad79"
                "7c796e0104e177536156d6a62d923013882c2307bc486e10"
            )
            canaries = MODULE.load_canaries(manifest)
            by_encoding = {(item.name, item.encoding): item.value for item in canaries}
            self.assertEqual(
                by_encoding[("account_id", "canonical_account_bytes")], canonical
            )
            printable = by_encoding[("account_id", "canonical_account_hex")]
            self.assertEqual(printable, b"0x" + canonical.hex().encode("ascii"))
            # The printable hex string is the buffer's only account representation.
            artifact = root / "receipt.json"
            artifact.write_bytes(b'{"account":"' + printable + b'"}')
            hits = MODULE.scan_file(artifact, canaries, chunk_bytes=7)
            self.assertEqual(
                {(hit["canary"], hit["encoding"]) for hit in hits},
                {("account_id", "canonical_account_hex")},
            )

    def test_protocol_identifier_canaries_fail_closed_when_not_typed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name, value, message in (
                ("account_id", "alice@canary.invalid", "canonical I105"),
                ("asset_id", "usd#canary.invalid", "canonical Base58"),
                (
                    "asset_id_variant_b",
                    "111111111111111111111",
                    "canonical V1 UUIDv4 address",
                ),
            ):
                manifest = root / f"{name}.json"
                manifest.write_text(
                    json.dumps(
                        {
                            "version": 1,
                            "canaries": [
                                {"name": name, "kind": "text", "value": value}
                            ],
                        }
                    ),
                    encoding="utf-8",
                )
                with self.subTest(name=name, value=value):
                    with self.assertRaisesRegex(MODULE.AuditInputError, message):
                        MODULE.load_canaries(manifest)

    def test_release_canary_identifiers_have_protocol_native_encodings(self) -> None:
        values = (
            (
                "account_id",
                "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1",
                "canonical_account_bytes",
            ),
            (
                "account_id_variant_b",
                "soraQｺGSﾜjﾐﾆｷQｼsLﾘKmﾚeUdｿｴﾉﾋﾁﾑﾆﾉﾂﾎR5EU9yﾁC6ｶNKdﾅUﾚﾘﾂunヱKwfxhﾌ8nJBLCRB",
                "canonical_account_bytes",
            ),
            ("asset_id", "4Zust3cNxfvUrJRuFjSMmNXho9rF", "asset_uuid_bytes"),
            (
                "asset_id_variant_b",
                "7fnqfbvxnCke21nA2Zy1C3KktDdi",
                "asset_uuid_bytes",
            ),
        )
        with tempfile.TemporaryDirectory() as temporary:
            manifest = Path(temporary) / "release-canaries.json"
            manifest.write_text(
                json.dumps(
                    {
                        "version": 1,
                        "canaries": [
                            {"name": name, "kind": "text", "value": value}
                            for name, value, _encoding in values
                        ],
                    }
                ),
                encoding="utf-8",
            )
            encodings = {
                (canary.name, canary.encoding)
                for canary in MODULE.load_canaries(manifest)
            }
            for name, _value, encoding in values:
                self.assertIn((name, encoding), encodings)

    def test_strict_json_and_nested_symlinks_fail_closed(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            duplicate = root / "duplicate.json"
            duplicate.write_text(
                '{"version":1,"version":1,"canaries":[]}', encoding="utf-8"
            )
            with self.assertRaisesRegex(MODULE.AuditInputError, "duplicate key"):
                MODULE.load_canaries(duplicate)

            count_path = root / "counts.json"
            count_path.write_text(
                '{"version":1,"channels":{"torii_request_packets":NaN}}',
                encoding="utf-8",
            )
            with self.assertRaisesRegex(MODULE.AuditInputError, "non-JSON constant"):
                MODULE.load_traffic_counts(count_path)

            manifest = self.write_manifest(root)
            artifacts = root / "artifacts"
            artifacts.mkdir()
            outside = root / "outside"
            outside.mkdir()
            (outside / "capture.bin").write_bytes(b"opaque")
            (artifacts / "linked").symlink_to(outside, target_is_directory=True)
            with self.assertRaisesRegex(MODULE.AuditInputError, "symlink"):
                MODULE.run_audit(manifest, [artifacts])



def _inventory_file(
    root: str, path: str, peer_path: str, component: str, content: bytes, klass: str = "content"
) -> dict[str, object]:
    exported = bool(content) and klass != "secret"
    return {
        "root": root,
        "path": path,
        "peer_path": peer_path,
        "component": component,
        "group": "kura_artifact",
        "class": klass,
        "disposition": "exported" if exported else ("empty" if not content else "withheld_secret"),
        "bytes": len(content),
        "sha256": hashlib.sha256(content).hexdigest() if exported else None,
        "archive_path": f"{component}/peer-000/000000" if exported else None,
    }


def _inventory_document(
    lane: str, extra: list[dict[str, object]] | None = None, kura_root: str = "storage"
) -> bytes:
    files = [
        _inventory_file(
            "kura", f"lanes/{lane}/00000000000000000003.frame",
            f"{kura_root}/lanes/{lane}/00000000000000000003.frame", "lane_frame", b"frame",
        ),
        _inventory_file(
            "kura", f"lanes/{lane}/.custody.lock", f"{kura_root}/lanes/{lane}/.custody.lock",
            "lane_frame_custody_lock", b"",
        ),
        _inventory_file(
            "sccp_keeper_key", "keeper.key", f"{kura_root}/sccp/keeper-key/keeper.key",
            "sccp_keeper_key", b"key", "secret",
        ),
    ] + (extra or [])
    return json.dumps(
        {
            "version": 2,
            "peer_index": 0,
            "participant_committee_member": False,
            "roots": [
                {"id": "kura", "config_key": "kura.store_dir", "kind": "directory",
                 "path": kura_root, "present": True},
                {"id": "sumeragi_records", "config_key": "sumeragi.records_dir",
                 "kind": "directory", "path": "storage-sumeragi-records", "present": True},
                {"id": "sccp_keeper_key", "config_key": "sccp.keeper.key_dir",
                 "kind": "directory", "path": f"{kura_root}/sccp/keeper-key", "present": True},
            ],
            "files": files,
            "components": [
                {"id": "lane_frame", "group": "kura_artifact", "class": "content",
                 "requirement": "exported", "files": 1, "exported": 1},
            ],
        }
    ).encode()


def _runner_test_fixtures() -> Any:
    """The release-runner test module, whose storage fixtures build one valid side."""

    name = "private_settlement_release_runner_test"
    if name not in sys.modules:
        spec = importlib.util.spec_from_file_location(name, Path(__file__).with_name(f"{name}.py"))
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        sys.modules[name] = module
        spec.loader.exec_module(module)
    return sys.modules[name]


def _structure_side(
    root: Path,
    record: bytes,
    transaction: list[bytes],
    *,
    retained: Callable[[bytes], bytes | None] = lambda wire: wire,
    public_transaction: list[bytes] | None = None,
    extra_files: dict[int, list[tuple[str, str, str, bytes]]] | None = None,
) -> Path:
    """One side the release runner's single-side validation accepts: sixteen replayable
    storage inventories whose snapshots hold the sample settlement state, one carrier
    record, and the public carrier block retained as its one canonical archive row.

    `retained` maps the public block bytes to the retained row (None omits the row);
    `public_transaction` afterwards replaces the public copy with another block;
    `extra_files` adds storage files to the named validators' inventories."""

    fixtures = _runner_test_fixtures()
    snapshot = json.dumps({"block_hashes": ["h"] * 9, "world": _sample_world()}).encode()
    rows: list[tuple[str, str, bytes]] = []
    for peer in range(16):
        member = peer >= 4
        files = [
            (owner, path, component, snapshot if path.endswith("/snapshot.data") else content)
            for owner, path, component, content in fixtures._storage_peer_files(peer, member, b"M")
        ] + (extra_files or {}).get(peer, [])
        peer_rows, document = fixtures._storage_inventory_document(peer, member, files)
        rows.extend(peer_rows)
        rows.append(
            (
                "storage_inventory",
                f"peer-{peer:03}.json",
                json.dumps(document, sort_keys=True, separators=(",", ":")).encode(),
            )
        )
    rows.append(("carrier_shape", "carrier-shape.json", record))
    root.mkdir()
    retained_wire = retained(_block_wire(root / "block-wire.bin", [transaction]).read_bytes())
    if retained_wire is not None:
        rows.append(("block_wire_capture", "carrier-block-wire.bin", retained_wire))
    fixtures._write_restricted_archive(root / "restricted-audit-sources.bin", rows)
    if public_transaction is not None:
        _block_wire(root / "block-wire.bin", [public_transaction])
    return root


class PairedStructureTests(unittest.TestCase):
    """Decision 2(ii): paired inventory structure beyond the raw size rule."""

    def write_pair(self, root: Path, left: bytes, right: bytes) -> tuple[Path, Path]:
        sides = []
        for name, document in (("left", left), ("right", right)):
            side = root / name
            side.mkdir()
            write_restricted_archive(
                side / "restricted-audit-sources.bin",
                [
                    ("storage_inventory", "peer-000.json", document),
                    ("kura_artifact", "lane_frame/peer-000/000000", b"frame"),
                    ("carrier_shape", "carrier-shape.json", _carrier_record()),
                ],
            )
            _block_wire(side / "block-wire.bin", [_transaction()])
            sides.append(side)
        return sides[0], sides[1]

    @staticmethod
    def inventories(left: bytes, right: bytes) -> dict[str, object]:
        return MODULE.compare_inventory_structure(
            {"peer-000.json": left}, {"peer-000.json": right}
        )

    def test_fixed_width_cryptographic_names_compare_equal(self) -> None:
        report = self.inventories(_inventory_document("ab" * 32), _inventory_document("cd" * 32))
        self.assertEqual(report, {"passed": True, "mismatches": []})

    def test_shape_changing_rename_fails_structure(self) -> None:
        lane = "ab" * 32
        renamed = _inventory_document(lane).replace(
            b"00000000000000000003.frame", b"00000000000000000004.frame"
        )
        with tempfile.TemporaryDirectory() as temporary:
            left, right = self.write_pair(Path(temporary), _inventory_document(lane), renamed)
            # The raw rule pairs archive rows by ordinal and sees equal sizes.
            raw = MODULE.compare_capture_roots(left, right, MODULE.DEFAULT_MAX_FILE_BYTES)
            self.assertFalse(any(raw[key] for key in raw if key != "size_mismatches"))
        report = self.inventories(_inventory_document(lane), renamed)
        self.assertFalse(report["passed"])
        self.assertEqual([item["part"] for item in report["mismatches"]], ["files"])
        # A name outside its component's declared grammar is refused, not compared.
        outside = _inventory_document(lane).replace(
            b"00000000000000000003.frame", b"0000000000000000003.frame"
        )
        with self.assertRaisesRegex(MODULE.AuditInputError, "declared grammar"):
            self.inventories(_inventory_document(lane), outside)

    def test_extra_empty_file_fails_structure_but_not_the_raw_rule(self) -> None:
        lane = "ab" * 32
        extra = _inventory_file(
            "kura", "da-shard-cursors.norito", "storage/da-shard-cursors.norito",
            "da_shard_cursor_journal", b"",
        )
        with tempfile.TemporaryDirectory() as temporary:
            left, right = self.write_pair(
                Path(temporary), _inventory_document(lane), _inventory_document(lane, [extra])
            )
            raw = MODULE.compare_capture_roots(left, right, MODULE.DEFAULT_MAX_FILE_BYTES)
            self.assertFalse(raw["json_shape_mismatches"])
        report = self.inventories(_inventory_document(lane), _inventory_document(lane, [extra]))
        self.assertFalse(report["passed"])
        parts = {item["part"] for item in report["mismatches"]}
        self.assertEqual(parts, {"files", "disposition_counts"})

    def test_equally_incomplete_sides_are_refused(self) -> None:
        # Each side holds one validator's inventory of the sixteen a run must retain; equal
        # incompleteness must not compare as a structural pass.
        lane = "ab" * 32
        with tempfile.TemporaryDirectory() as temporary:
            left, right = self.write_pair(
                Path(temporary), _inventory_document(lane), _inventory_document(lane)
            )
            with self.assertRaisesRegex(MODULE.AuditInputError, "single-side validation"):
                MODULE.compare_paired_structure(left, right)

    def test_validated_sides_report_each_structural_check(self) -> None:
        carrier = _transaction(8, 40)
        record = _carrier_record(transaction_encoded_bytes=_transaction_bytes(carrier))
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            left = _structure_side(root / "left", record, carrier)
            right = _structure_side(root / "right", record, _transaction(8, 40, b"y"))
            report = MODULE.compare_paired_structure(left, right)
            self.assertTrue(report["passed"], report)
            self.assertEqual(report["settlement_state_structure"]["generations_compared"], 16)
            # Equally malformed carrier records on two otherwise valid sides are refused.
            malformed = json.dumps({"version": True, "unexpected": 1}).encode()
            left = _structure_side(root / "left-malformed", malformed, carrier)
            right = _structure_side(root / "right-malformed", malformed, carrier)
            with self.assertRaisesRegex(MODULE.AuditInputError, "left evidence.*carrier shape"):
                MODULE.compare_paired_structure(left, right)

    def test_one_permissible_empty_file_fails_inventory_and_the_combined_verdict(self) -> None:
        # CX1v: two sides that each pass single-side validation and differ by one empty
        # optional marker file in one validator's inventory.
        carrier = _transaction(8, 40)
        record = _carrier_record(transaction_encoded_bytes=_transaction_bytes(carrier))
        lock = ("kura", ".kura.lock", "kura_store_lock", b"")
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            left = _structure_side(root / "left", record, carrier)
            right = _structure_side(root / "right", record, carrier, extra_files={5: [lock]})
            runner = MODULE._release_runner()
            for side in (left, right):
                self.assertEqual(
                    runner.validate_leakage_structure_side(side),
                    json.loads(record),
                )
            report = MODULE.compare_paired_structure(left, right)
        inventory = report["inventory_structure"]
        self.assertFalse(inventory["passed"], inventory)
        parts = {item["part"]: item for item in inventory["mismatches"]}
        self.assertEqual(
            {(item["peer"], item["part"]) for item in inventory["mismatches"]},
            {
                ("peer-005.json", "components"),
                ("peer-005.json", "disposition_counts"),
                ("peer-005.json", "files"),
            },
        )
        self.assertEqual(parts["disposition_counts"]["right_only"], [["kura_store_lock", "empty"]])
        self.assertEqual(
            (parts["files"]["left_only_count"], parts["files"]["right_only_count"]), (0, 1)
        )
        self.assertIn(".kura.lock", parts["files"]["right_only"][0])
        self.assertTrue(report["carrier_shape"]["passed"], report["carrier_shape"])
        self.assertTrue(
            report["settlement_state_structure"]["passed"], report["settlement_state_structure"]
        )
        self.assertFalse(report["passed"], report)

    def test_the_public_block_must_be_the_retained_carrier_block(self) -> None:
        # CX1v: the carrier check reads the public `block-wire.bin`, so each side must bind
        # it to its one canonical retained carrier row by length and SHA-256.
        carrier = _transaction(8, 40)
        record = _carrier_record(transaction_encoded_bytes=_transaction_bytes(carrier))

        def flipped(wire: bytes) -> bytes:
            return wire[:-1] + bytes([wire[-1] ^ 1])

        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            right = _structure_side(root / "right", record, carrier)
            cases = {
                "absent": (
                    {"retained": lambda _wire: None},
                    "lacks a structure source: block_wire_capture",
                ),
                "same-length retained row": (
                    {"retained": flipped},
                    "public block-wire artifact differs from its retained raw source",
                ),
                "stale public copy": (
                    {"public_transaction": _transaction(8, 40, b"z")},
                    "public block-wire artifact differs from its retained raw source",
                ),
            }
            for name, (options, message) in cases.items():
                with self.subTest(case=name):
                    left = _structure_side(root / name, record, carrier, **options)
                    public = (left / "block-wire.bin").read_bytes()
                    if name != "absent":
                        _rows, contents = MODULE.read_restricted_source_archive(
                            left / "restricted-audit-sources.bin",
                            lambda surface, _path: surface == "block_wire_capture",
                        )
                        kept = root / f"{name}.retained.bin"
                        kept.write_bytes(
                            contents[("block_wire_capture", "carrier-block-wire.bin")]
                        )
                        # Equal length and equal carrier shape: only the binding can tell.
                        self.assertEqual(len(public), kept.stat().st_size)
                        self.assertNotEqual(public, kept.read_bytes())
                        self.assertEqual(
                            MODULE.carrier_block_wire_shape(left / "block-wire.bin"),
                            MODULE.carrier_block_wire_shape(kept),
                        )
                    with self.assertRaisesRegex(
                        MODULE.AuditInputError, f"left evidence fails its single-side.*{message}"
                    ):
                        MODULE.compare_paired_structure(left, right)

    def test_unknown_inventory_field_fails_closed(self) -> None:
        lane = "ab" * 32
        document = json.loads(_inventory_document(lane))
        document["files"][0]["mtime"] = 1
        with self.assertRaisesRegex(MODULE.AuditInputError, "declared fields"):
            self.inventories(_inventory_document(lane), json.dumps(document).encode())


def _safety_record(directory: str, basename: str) -> dict[str, object]:
    return _inventory_file(
        "sumeragi_records", f"{directory}/{basename}.record",
        f"storage-sumeragi-records/{directory}/{basename}.record", "sumeragi_safety_record",
        b"record",
    )


class InventoryNameGroupingTests(unittest.TestCase):
    """CX1u: equal digest names and their grouping compare up to one consistent renaming."""

    directories = [f"{index:02x}" * 32 for index in (1, 2, 3, 4)]
    shared = "ee" * 32

    def document(self, basenames: list[str], kura_root: str = "storage") -> bytes:
        records = [
            _safety_record(directory, basename)
            for directory, basename in zip(self.directories, basenames)
        ]
        return _inventory_document("ab" * 32, records, kura_root)

    @staticmethod
    def compare(left: bytes, right: bytes) -> dict[str, object]:
        return MODULE.compare_inventory_structure(
            {"peer-000.json": left}, {"peer-000.json": right}
        )

    def test_one_more_distinct_basename_fails(self) -> None:
        # The real inventories hold four safety records sharing one basename; changing one
        # basename to another valid digest keeps every count and width but adds a name.
        left = self.document([self.shared] * 4)
        right = self.document([self.shared] * 3 + ["ef" * 32])
        report = self.compare(left, right)
        self.assertFalse(report["passed"], report)

    def test_consistent_relabeling_passes(self) -> None:
        left = self.document([self.shared] * 4)
        right = re.sub(
            r"[0-9a-f]{64}",
            lambda match: hashlib.sha256(match.group(0).encode()).hexdigest(),
            left.decode(),
        ).encode()
        self.assertNotEqual(left, right)
        report = self.compare(left, right)
        self.assertEqual(report, {"passed": True, "mismatches": []})

    def test_configured_root_paths_compare_literally(self) -> None:
        # A configured root string is not a writer-defined digest slot.
        left = self.document([self.shared] * 4, "storage-" + "aa" * 32)
        right = self.document([self.shared] * 4, "storage-" + "bb" * 32)
        report = self.compare(left, right)
        self.assertFalse(report["passed"], report)
        self.assertIn("roots", [item["part"] for item in report["mismatches"]])

    def test_grouping_mismatch_reports_role_multiplicities(self) -> None:
        report = self.compare(
            self.document([self.shared] * 4), self.document([self.shared] * 3 + ["ef" * 32])
        )
        [mismatch] = report["mismatches"]
        self.assertEqual((mismatch["part"], mismatch["decided"]), ("name_grouping", True))
        self.assertEqual(
            mismatch["roles"],
            [
                {
                    "role": [
                        "sumeragi_records", "sumeragi_safety_record", "{hex64}/{hex64}.record", 1
                    ],
                    "left_multiplicities": [4],
                    "right_multiplicities": [1, 3],
                }
            ],
        )


class DigestNameGroupingSearchTests(unittest.TestCase):
    """The renaming search: symmetric groups, cross-role equality and its bound."""

    @staticmethod
    def names(count: int, seed: str) -> list[str]:
        return [hashlib.sha256(f"{seed}{index}".encode()).hexdigest() for index in range(count)]

    def test_symmetric_directories_match_after_individualization(self) -> None:
        left_lanes, right_lanes = self.names(2, "left"), self.names(2, "right")

        def files(lanes: list[str]) -> list[tuple[tuple[str, ...], tuple[str, ...]]]:
            return [((part,), (lane,)) for lane in lanes for part in ("data", "index")]

        self.assertIs(MODULE.digest_name_grouping_matches(files(left_lanes), files(right_lanes)), True)
        # One refinement cannot separate the two lanes; the bound leaves it undecided.
        self.assertIsNone(
            MODULE.digest_name_grouping_matches(files(left_lanes), files(right_lanes), budget=1)
        )

    def test_equal_names_across_roles_are_compared(self) -> None:
        shared, other = self.names(2, "x")
        left = [(("lane_frame",), (shared,)), (("lane_block",), (shared,))]
        right = [(("lane_frame",), (shared,)), (("lane_block",), (other,))]
        self.assertIs(MODULE.digest_name_grouping_matches(left, right), False)

    def test_refinement_equivalent_but_distinct_groupings_fail(self) -> None:
        # A six-cycle and two triangles of two-slot files: every name fills one first and one
        # second slot on both sides, so only individualization tells them apart.
        left_names, right_names = self.names(6, "cycle"), self.names(6, "triangles")
        left = [(("pair",), (left_names[i], left_names[(i + 1) % 6])) for i in range(6)]
        right = [
            (("pair",), (right_names[base + i], right_names[base + (i + 1) % 3]))
            for base in (0, 3)
            for i in range(3)
        ]
        self.assertIs(MODULE.digest_name_grouping_matches(left, right), False)
        self.assertIsNone(MODULE.digest_name_grouping_matches(left, right, budget=1))
        # The same cycle under other names and file order is the same grouping.
        other = self.names(6, "other")
        rotated = [(("pair",), (other[(i + 2) % 6], other[(i + 3) % 6])) for i in (5, 1, 3, 0, 4, 2)]
        self.assertIs(MODULE.digest_name_grouping_matches(left, rotated), True)



_SAMPLE_CANONICAL = {
    "hash_literal": "hash:" + "AB" * 32 + "#CDEF",
    "tree_hex": "0F" * 32,
    "bls_public_key": "ea0130" + "A1" * 48,
}


def _sample_state(schema: object) -> object:
    """One value of a settlement-state schema node, with canonical or fixed sample widths."""

    if schema == MODULE._STR:
        return "s" * 74
    if schema == MODULE._INT:
        return 7
    if schema == MODULE._NULL:
        return None
    if schema == MODULE._BYTES:
        return [1] * 32
    if isinstance(schema, tuple):
        if schema[0] == "fixed_bytes":
            return [1] * schema[1]
        if schema[0] == "canonical":
            return _SAMPLE_CANONICAL[schema[1]]
        if schema[0] == "exactly":
            return [_sample_state(schema[2]) for _ in range(schema[1])]
        return [_sample_state(schema[1])] if schema[0] == "list" else None
    assert isinstance(schema, dict)
    return {field: _sample_state(node) for field, node in schema.items()}


def _sample_world() -> dict[str, object]:
    receipt = _sample_state(MODULE._SETTLEMENT_ROW_SCHEMAS["private_settlement_receipts"])
    delta = receipt["legs"][0]["delta"]  # type: ignore[index]
    output = _sample_state(MODULE._SETTLEMENT_ROW_SCHEMAS["private_settlement_outputs"])
    output["reference"]["bundle_id"] = delta["bundle_id"]  # type: ignore[index]
    output["reference"]["leg_ordinal"] = delta["leg_ordinal"]  # type: ignore[index]
    output["encrypted_output"] = delta["encrypted_outputs"][0]  # type: ignore[index]
    bundle_key = "00" * 40 + "00000000" + "AB" * 33
    # Discriminant 1 is a nullifier reservation; no variant names a pool head.
    resource_key = "00" * 40 + "01000000" + "CD" * 120
    bundle = {"kind": "Bundle", "record": _sample_state(MODULE._STAGED_LOCK_RECORDS["Bundle"])}
    bundle["record"]["pinned_locks"] = []  # type: ignore[index]
    resource = {
        "kind": "Resource",
        "record": _sample_state(MODULE._STAGED_LOCK_RECORDS["Resource"]),
    }
    return {
        "private_settlement_pools": {
            "blocks": {
                "EF" * 124: _sample_state(MODULE._SETTLEMENT_ROW_SCHEMAS["private_settlement_pools"])
            },
            "revert": {},
        },
        "private_settlement_outputs": {"blocks": {"12" * 159: output}, "revert": {"12" * 159: None}},
        "private_settlement_staged_locks": {
            "blocks": {bundle_key: bundle, resource_key: resource},
            "revert": {bundle_key: None, resource_key: None},
        },
        "private_settlement_receipts": {
            "blocks": {"hash:" + "A" * 64 + "#ABCD": receipt},
            "revert": {},
        },
        # The four raw-only settlement tables are outside the decoded comparison.
        "private_settlement_governance": {"blocks": {}, "revert": {}},
        "private_settlement_roots": {"blocks": {"FF": "outside the compared subtrees"}},
        "private_settlement_nullifiers": {"blocks": {}, "revert": {}},
        "private_settlement_aborts": {"blocks": {}, "revert": {}},
        "settlement_receipts": {"blocks": {}, "revert": {}},
    }


# Written by the node's own storage encoder and pinned there by
# `snapshot_rows_match_the_leakage_comparison_fixture` in
# `crates/iroha_core/src/state/private_settlement_padding.rs`.
_PADDING_FIXTURE = (
    Path(__file__).resolve().parents[2]
    / "fixtures/privacy/private_settlement_padding_snapshot_v1.json"
)


def _padding_keys(rows: dict[str, object]) -> list[str]:
    """The fixture's row keys in revision order."""

    return sorted(rows, key=lambda key: rows[key]["governance"]["lifecycle"]["governance_revision"])  # type: ignore[index]


def _padded_world() -> dict[str, object]:
    """The sample World with the padding successor installed and its pool rotated once."""

    fixture = json.loads(_PADDING_FIXTURE.read_text(encoding="utf-8"))
    world = _sample_world()
    [pool_key] = fixture["private_settlement_pool_keys"]["blocks"]
    [pool] = world["private_settlement_pools"]["blocks"].values()  # type: ignore[index]
    world["private_settlement_pools"] = {"blocks": {pool_key: pool}, "revert": {}}
    world["private_settlement_padding"] = fixture["private_settlement_padding"]
    return world


class SettlementStateStructureTests(unittest.TestCase):
    """Decision 2(iii): decoded, role-aligned settlement-state structure."""

    @staticmethod
    def snapshot(world: dict[str, object]) -> dict[str, list[bytes]]:
        document = {"block_hashes": ["h"] * 9, "world": world}
        return {"peer-000.json": [json.dumps(document).encode()]}

    def compare(
        self, left: dict[str, object], right: dict[str, object], schema: str | None = None
    ) -> dict[str, object]:
        sides = (self.snapshot(left), self.snapshot(right))
        if schema is None:
            return MODULE.compare_settlement_state_structure(*sides)
        return MODULE.compare_settlement_state_structure(*sides, schema)

    def test_equal_structure_with_different_values_passes(self) -> None:
        left = _sample_world()
        right = _sample_world()
        pool = next(iter(right["private_settlement_pools"]["blocks"].values()))  # type: ignore[union-attr]
        pool["root"] = [[255] * 32]
        pool["leaf"] = "F0" * 32
        receipt = next(iter(right["private_settlement_receipts"]["blocks"].values()))  # type: ignore[union-attr]
        receipt["manifest"]["bundle_id"] = "hash:" + "12" * 32 + "#3456"
        report = self.compare(left, right)
        self.assertTrue(report["passed"], report)
        self.assertEqual(report["generations_compared"], 1)
        self.assertEqual(report["rows_compared"], 8)

    def test_single_key_private_note_fields_are_explicit_in_receipt_and_barrier(self) -> None:
        world = _sample_world()
        receipt = next(iter(world["private_settlement_receipts"]["blocks"].values()))  # type: ignore[index]
        locks = world["private_settlement_staged_locks"]["blocks"]  # type: ignore[index]
        bundle = next(row for row in locks.values() if row["kind"] == "Bundle")
        barrier = bundle["record"]["barrier"]
        policies = (False, {}, {"version": 1, "threshold": 1, "members": []})
        digests = (False, "invalid")
        for name, row, field, expected, substitutions in (
            ("receipt", receipt["manifest"], "sponsor_policy", None, policies),
            ("barrier", barrier["manifest"], "sponsor_policy", None, policies),
            ("receipt", receipt["legs"][0]["delta"], "account_batch_digest", None, digests),
            ("barrier", barrier["deltas"][0], "account_batch_digest", None, digests),
            ("bundle", bundle["record"], "pinned_locks", [], (None, ["escrow"])),
        ):
            with self.subTest(record=name, field=field):
                row[field] = expected
                self.assertTrue(self.compare(world, world)["passed"])
                del row[field]
                with self.assertRaisesRegex(MODULE.AuditInputError, "does not hold exactly its fields"):
                    self.compare(world, world)
                for substitute in substitutions:
                    row[field] = substitute
                    with self.assertRaisesRegex(MODULE.AuditInputError, field):
                        self.compare(world, world)
                row[field] = expected

    def test_no_compared_generation_fails(self) -> None:
        report = MODULE.compare_settlement_state_structure(
            {"peer-000.json": []}, {"peer-000.json": []}
        )
        self.assertFalse(report["passed"])

    def test_account_batch_and_pinned_lock_shape(self) -> None:
        world = _sample_world()
        locks = world["private_settlement_staged_locks"]["blocks"]  # type: ignore[index]
        bundle = next(row["record"] for row in locks.values() if row["kind"] == "Bundle")
        digest = _SAMPLE_CANONICAL["hash_literal"]
        bundle["barrier"]["deltas"][0]["account_batch_digest"] = digest
        bundle["pinned_locks"] = [digest]
        receipt = next(iter(world["private_settlement_receipts"]["blocks"].values()))  # type: ignore[union-attr]
        receipt["legs"][0]["delta"]["account_batch_digest"] = digest
        pin_key = "00" * 40 + "04000000" + "AB" * 33
        locks[pin_key] = {
            "kind": "Resource",
            "record": _sample_state(MODULE._STAGED_LOCK_RECORDS["Resource"]),
        }
        self.assertEqual(MODULE._staged_lock_variant(pin_key), "AccountLock")
        # Account records have a defined shape, independently of their exclusion
        # from the registered private-note workload.
        subtree = "private_settlement_staged_locks"
        role, _ = MODULE._settlement_row(subtree, pin_key, locks[pin_key], "pin")
        self.assertEqual(role[:2], ("resource", "AccountLock"))
        for table in (subtree, "private_settlement_receipts"):
            key, entry = next(iter(world[table]["blocks"].items()))
            account = MODULE._settlement_row(table, key, entry, table)
            self.assertEqual(account, MODULE._settlement_row(table, key, copy.deepcopy(entry), table))
            note = _sample_world()[table]["blocks"][key]
            self.assertNotEqual(account, MODULE._settlement_row(table, key, note, table))
        with self.assertRaisesRegex(MODULE.AuditInputError, "private-note"):
            self.compare(world, world)
        with self.assertRaisesRegex(MODULE.AuditInputError, "private-note"):
            self.compare(_sample_world(), world)
        # A nested wrapper would change the scalar EscrowId JSON layout.
        bundle["pinned_locks"] = [[digest]]
        with self.assertRaisesRegex(MODULE.AuditInputError, "pinned_locks.*canonical"):
            self.compare(world, world)
        bundle["pinned_locks"] = [digest]
        receipt["legs"][0]["delta"]["account_batch_digest"] = "invalid"
        with self.assertRaisesRegex(MODULE.AuditInputError, "account_batch_digest.*canonical"):
            MODULE._settlement_row("private_settlement_receipts", "", receipt, "receipt")

    def test_registered_note_profile_rejects_account_material_on_both_sides(self) -> None:
        digest = _SAMPLE_CANONICAL["hash_literal"]
        for section in ("blocks", "revert"):
            for field in ("receipt", "barrier", "pin", "resource"):
                with self.subTest(section=section, field=field):
                    world = _sample_world()
                    locks = world["private_settlement_staged_locks"]
                    receipts = world["private_settlement_receipts"]
                    table = receipts if field == "receipt" else locks
                    key, row = next(iter(table["blocks"].items()))
                    if section == "revert":
                        row = copy.deepcopy(row)
                    if field == "receipt":
                        row["legs"][0]["delta"]["account_batch_digest"] = digest
                    elif field == "barrier":
                        row["record"]["barrier"]["deltas"][0]["account_batch_digest"] = digest
                    elif field == "pin":
                        row["record"]["pinned_locks"] = [digest]
                    else:
                        key = "00" * 40 + "04000000" + "AB" * 33
                        row = next(entry for entry in locks["blocks"].values() if entry["kind"] == "Resource")
                    table[section][key] = row if section == "blocks" else {"value": row}
                    with self.assertRaisesRegex(MODULE.AuditInputError, "private-note"):
                        self.compare(world, world)

    def test_note_only_records_still_require_account_fields(self) -> None:
        world = _sample_world()
        locks = world["private_settlement_staged_locks"]["blocks"]  # type: ignore[index]
        bundle = next(row["record"] for row in locks.values() if row["kind"] == "Bundle")
        del bundle["pinned_locks"]
        with self.assertRaisesRegex(MODULE.AuditInputError, "exactly its fields"):
            self.compare(world, world)
        bundle["pinned_locks"] = []
        del bundle["barrier"]["deltas"][0]["account_batch_digest"]
        with self.assertRaisesRegex(MODULE.AuditInputError, "exactly its fields"):
            self.compare(world, world)

    def test_every_validator_needs_a_compared_generation(self) -> None:
        document = json.dumps({"block_hashes": ["h"] * 9, "world": _sample_world()}).encode()
        sides = {"peer-000.json": [document], "peer-001.json": []}
        report = MODULE.compare_settlement_state_structure(sides, dict(sides))
        self.assertFalse(report["passed"], report)

    def test_equally_malformed_fixed_fields_fail(self) -> None:
        # Each change is applied to both sides alike, so only an absolute width, wrapper
        # cardinality or canonical form can catch it.
        def pool(world: dict[str, object]) -> dict[str, object]:
            return next(iter(world["private_settlement_pools"]["blocks"].values()))  # type: ignore[union-attr]

        def receipt(world: dict[str, object]) -> dict[str, object]:
            return next(iter(world["private_settlement_receipts"]["blocks"].values()))  # type: ignore[union-attr]

        def roster(world: dict[str, object]) -> dict[str, object]:
            return receipt(world)["authority_catalog"]["rosters"][0]  # type: ignore[index]

        cases = {
            "31-byte pool id": lambda world: pool(world).update(pool_id=[[1] * 31]),
            "two wrapped pool ids": lambda world: pool(world).update(
                pool_id=[[1] * 32, [1] * 32]
            ),
            "95-byte aggregate signature": lambda world: receipt(world)["legs"][0][  # type: ignore[index]
                "commit"
            ].update(aggregate_signature=[1] * 95),
            "95-byte proof of possession": lambda world: roster(world).update(
                validator_pops=[[1] * 95]
            ),
            "non-literal bundle id": lambda world: receipt(world)["manifest"].update(  # type: ignore[union-attr]
                bundle_id="s" * 74
            ),
            "non-hex pool leaf": lambda world: pool(world).update(leaf="t" * 64),
            "non-key validator": lambda world: roster(world).update(validators=["x" * 102]),
        }
        for name, change in cases.items():
            with self.subTest(case=name):
                left, right = _sample_world(), _sample_world()
                change(left)
                change(right)
                with self.assertRaises(MODULE.AuditInputError):
                    self.compare(left, right)

    def test_settlement_tables_are_exactly_the_eight_known(self) -> None:
        unknown = _sample_world()
        unknown["private_settlement_ledger"] = {"blocks": {}, "revert": {}}
        padded = _sample_world()
        padded["private_settlement_padding"] = {"blocks": {}, "revert": {}}
        missing = _sample_world()
        del missing["private_settlement_aborts"]
        for name, world in (
            ("unknown table", unknown),
            ("unqualified padding selection", padded),
            ("missing raw-only table", missing),
        ):
            with self.subTest(case=name):
                with self.assertRaisesRegex(MODULE.AuditInputError, "settlement tables"):
                    self.compare(world, world)

    def test_padding_schema_needs_its_ninth_table(self) -> None:
        # Neither predeclared schema accepts the other's snapshot, on one side or on both.
        baseline, padded = _sample_world(), _padded_world()
        for left, right, schema in (
            (baseline, baseline, MODULE.SETTLEMENT_STATE_PADDING),
            (padded, padded, MODULE.SETTLEMENT_STATE_BASELINE),
            (padded, baseline, MODULE.SETTLEMENT_STATE_PADDING),
            (padded, baseline, MODULE.SETTLEMENT_STATE_BASELINE),
        ):
            with self.subTest(schema=schema), self.assertRaisesRegex(
                MODULE.AuditInputError, "settlement tables of"
            ):
                self.compare(left, right, schema)
        with self.assertRaisesRegex(MODULE.AuditInputError, "unknown settlement state schema"):
            self.compare(padded, padded, "padding-v2")
        self.assertEqual(
            MODULE.SETTLEMENT_STATE_SCHEMAS[MODULE.SETTLEMENT_STATE_PADDING]
            - MODULE.SETTLEMENT_STATE_SCHEMAS[MODULE.SETTLEMENT_STATE_BASELINE],
            {"private_settlement_padding"},
        )

    def test_padding_rows_compare_public_class_and_structure(self) -> None:
        left, right = _padded_world(), _padded_world()
        baseline = self.compare(_sample_world(), _sample_world())
        # Secret-dependent digests differ between paired runs; the public class does not.
        for row in right["private_settlement_padding"]["blocks"].values():  # type: ignore[index]
            row["governance"]["audit_policy_digest"] = "hash:" + "12" * 32 + "#3456"
        report = self.compare(left, right, MODULE.SETTLEMENT_STATE_PADDING)
        self.assertTrue(report["passed"], report)
        self.assertEqual(report["schema"], "padding-v1")
        self.assertEqual(baseline["schema"], "baseline-v1")
        # Two current revisions and one absent undo row join the baseline's eight.
        self.assertEqual(report["rows_compared"], baseline["rows_compared"] + 3)
        for position, padding in ((0, "ki_b64"), (1, "ki_b4")):
            with self.subTest(position=position, padding=padding):
                changed = _padded_world()
                rows = changed["private_settlement_padding"]["blocks"]  # type: ignore[index]
                rows[_padding_keys(rows)[position]]["capsule_padding"]["padding"] = padding
                report = self.compare(left, changed, MODULE.SETTLEMENT_STATE_PADDING)
                self.assertFalse(report["passed"])
                self.assertEqual(
                    {item[0] for item in report["mismatches"][0]["classes"]},
                    {"private_settlement_padding"},
                )

    def test_padding_undo_difference_fails(self) -> None:
        # Same current rows. Only the undo cut says when the last revision was written.
        right = _padded_world()
        right["private_settlement_padding"]["revert"] = {}  # type: ignore[index]
        report = self.compare(_padded_world(), right, MODULE.SETTLEMENT_STATE_PADDING)
        self.assertFalse(report["passed"])
        self.assertIn("revert", {item[1] for item in report["mismatches"][0]["classes"]})

    def test_malformed_padding_fails_even_on_both_sides(self) -> None:
        def rows(world: dict[str, object]) -> dict[str, object]:
            return world["private_settlement_padding"]["blocks"]  # type: ignore[index,return-value]

        def undo(world: dict[str, object]) -> dict[str, object]:
            return world["private_settlement_padding"]["revert"]  # type: ignore[index,return-value]

        def first(world: dict[str, object]) -> str:
            return _padding_keys(rows(world))[0]

        def last(world: dict[str, object]) -> str:
            return _padding_keys(rows(world))[1]

        def value(world: dict[str, object], key: str) -> dict[str, object]:
            return rows(world)[key]  # type: ignore[return-value]

        def rekey(world: dict[str, object], change) -> None:
            key = last(world)
            entry = rows(world).pop(key)
            undo(world).clear()
            rows(world)[change(key)] = entry

        def rewrite(world: dict[str, object]) -> None:
            prior = json.loads(json.dumps(value(world, first(world))))
            prior["capsule_padding"]["padding"] = "ki_b256"
            undo(world)[first(world)] = {"value": prior}

        def remove_pool_from_undo(world: dict[str, object]) -> None:
            pools = world["private_settlement_pools"]
            pools["revert"] = {key: None for key in pools["blocks"]}  # type: ignore[index]

        cases = {
            "missing section": lambda world: world["private_settlement_padding"].pop("revert"),
            "unknown field": lambda world: value(world, first(world)).update(extra=1),
            "unknown class": lambda world: value(world, first(world))["capsule_padding"].update(  # type: ignore[attr-defined]
                padding="ki_b8"
            ),
            "class content": lambda world: value(world, first(world))["capsule_padding"].update(  # type: ignore[attr-defined]
                value=4096
            ),
            "digest form": lambda world: value(world, first(world))["governance"].update(  # type: ignore[attr-defined]
                governance_digest="s" * 74
            ),
            "revision mismatch": lambda world: value(world, last(world))["governance"][  # type: ignore[index]
                "lifecycle"
            ].update(governance_revision=1),
            "no current revision": lambda world: (rows(world).clear(), undo(world).clear()),
            "missing first revision": lambda world: rows(world).pop(first(world)),
            "other pool": lambda world: rekey(world, lambda key: key.replace("42" * 32, "43" * 32)),
            "truncated key": lambda world: rekey(world, lambda key: key[:-2]),
            "other layout flags": lambda world: rekey(world, lambda key: key[:78] + "00" + key[80:]),
            "undo of an unknown row": lambda world: undo(world).update({"AB" * 60: None}),
            "rewritten revision": rewrite,
            "bare undo value": lambda world: undo(world).update(
                {first(world): value(world, first(world))}
            ),
            "undo row without its pool": remove_pool_from_undo,
            "undo cut without a revision": lambda world: undo(world).update({first(world): None}),
        }
        for name, change in cases.items():
            with self.subTest(case=name):
                left, right = _padded_world(), _padded_world()
                change(left)
                change(right)
                with self.assertRaises(MODULE.AuditInputError):
                    self.compare(left, right, MODULE.SETTLEMENT_STATE_PADDING)

    def test_padding_undo_accepts_an_identical_retained_row(self) -> None:
        worlds = []
        for _ in range(2):
            world = _padded_world()
            table = world["private_settlement_padding"]
            key = _padding_keys(table["blocks"])[0]  # type: ignore[index]
            table["revert"][key] = {"value": table["blocks"][key]}  # type: ignore[index]
            worlds.append(world)
        report = self.compare(*worlds, MODULE.SETTLEMENT_STATE_PADDING)
        self.assertTrue(report["passed"], report)

    def test_extra_row_fails(self) -> None:
        right = _sample_world()
        pools = right["private_settlement_pools"]["blocks"]  # type: ignore[index]
        extra = json.loads(json.dumps(next(iter(pools.values()))))
        extra["route"]["dataspace_id"] = 8
        pools["DE" * 124] = extra
        report = self.compare(_sample_world(), right)
        self.assertFalse(report["passed"])
        self.assertEqual(report["mismatches"][0]["right_only_count"], 1)

    def test_string_leaf_of_different_length_fails(self) -> None:
        right = _sample_world()
        receipt = next(iter(right["private_settlement_receipts"]["blocks"].values()))  # type: ignore[union-attr]
        receipt["manifest"]["sponsor"] = "s" * 75
        report = self.compare(_sample_world(), right)
        self.assertFalse(report["passed"])
        self.assertIn(
            "private_settlement_receipts.blocks.manifest.sponsor",
            report["mismatches"][0]["fields"],
        )

    def test_byte_array_of_different_width_fails(self) -> None:
        right = _sample_world()
        receipt = next(iter(right["private_settlement_receipts"]["blocks"].values()))  # type: ignore[union-attr]
        receipt["authority_catalog"]["leg_roster_indices"] = [0, 1]
        report = self.compare(_sample_world(), right)
        self.assertFalse(report["passed"])
        self.assertIn(
            "private_settlement_receipts.blocks.authority_catalog.leg_roster_indices",
            report["mismatches"][0]["fields"],
        )
        # A fixed-width digest of another width is refused on either side.
        pool = next(iter(right["private_settlement_pools"]["blocks"].values()))  # type: ignore[union-attr]
        pool["pool_id"] = [[1] * 31]
        with self.assertRaisesRegex(MODULE.AuditInputError, "pool_id\\[0\\] is not 32 bytes"):
            self.compare(_sample_world(), right)

    def test_unknown_field_fails_closed(self) -> None:
        right = _sample_world()
        output = next(iter(right["private_settlement_outputs"]["blocks"].values()))  # type: ignore[union-attr]
        output["reference"]["extra"] = 1
        with self.assertRaisesRegex(MODULE.AuditInputError, "exactly its fields"):
            self.compare(_sample_world(), right)
        locks = _sample_world()
        locks["private_settlement_staged_locks"]["blocks"][  # type: ignore[index]
            "00" * 40 + "07000000"
        ] = {"kind": "Resource", "record": {}}
        with self.assertRaisesRegex(MODULE.AuditInputError, "discriminant"):
            self.compare(_sample_world(), locks)
        # Discriminant 4 names a funding lock. There is no sixth variant.
        past_last = _sample_world()
        past_last["private_settlement_staged_locks"]["blocks"][  # type: ignore[index]
            "00" * 40 + "05000000"
        ] = {"kind": "Resource", "record": {}}
        with self.assertRaisesRegex(MODULE.AuditInputError, "discriminant"):
            self.compare(_sample_world(), past_last)



def _leb(value: int) -> bytes:
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        out.append(byte | (0x80 if value else 0))
        if not value:
            return bytes(out)


def _field(body: bytes) -> bytes:
    return _leb(len(body)) + body


def _transaction(signature: int = 4, instructions: int = 20, fill: bytes = b"x") -> list[bytes]:
    """Synthetic framing of an external transaction with an opaque Ed25519 witness."""

    payload = [
        fill * 5,  # domain
        fill * 6,  # authority
        struct.pack("<Q", 1_700_000_000_000),  # creation_time_ms
        fill * instructions,  # instructions
        b"\x01" + _field(struct.pack("<Q", 60_000)),  # time_to_live_ms: Some
        b"\x00",  # nonce: None
        fill * 7,  # fee_payment
        bytes(8),  # metadata
        b"\x00",  # attachments: None
    ]
    return [_field(fill * signature), b"".join(_field(body) for body in payload), b"\x00", fill * 50]


def _transaction_bytes(fields: list[bytes]) -> int:
    return len(b"".join(_field(field) for field in fields))


def _block_wire(path: Path, transactions: list[list[bytes]], flags: int = 0x02) -> Path:
    """A framed carrier block wire whose external entrypoints are `transactions`."""

    entrypoints = struct.pack("<Q", len(transactions)) + b"".join(
        _field(b"\0\0\0\0" + _field(b"".join(_field(field) for field in fields)))
        for fields in transactions
    )
    body = _field(b"header") + _field(entrypoints)
    payload = (
        _field(struct.pack("<Q", 0)) + _field(body) + _field(b"result") + _field(b"certificate")
    )
    header = bytearray(40)
    header[:4] = b"NRT0"
    header[23:31] = struct.pack("<Q", len(payload))
    header[39] = flags
    wire = b"\x01" + bytes(header) + payload
    path.write_bytes(b"APSBLK1\0" + struct.pack("<IQ", 1, len(wire)) + wire)
    return path


def _carrier_record(**changes: object) -> bytes:
    """A version 2 carrier-shape record for the three participant legs."""

    record: dict[str, object] = {
        "version": 2,
        "block_transaction_count": 1,
        "carrier_transaction_ordinal": 0,
        "transaction_encoded_bytes": _transaction_bytes(_transaction()),
        "instruction_encoded_bytes": [90],
        "bundle": {
            "encoded_bytes": 80,
            "manifest_encoded_bytes": 20,
            "authority_catalog_encoded_bytes": 20,
            "legs": [
                {
                    "delta_encoded_bytes": 30,
                    "nullifier_slots": 2,
                    "output_commitment_slots": 1,
                    "encrypted_output_encoded_bytes": [9],
                    "prepare_encoded_bytes": 5,
                    "commit_encoded_bytes": 5,
                    "prepare_signers": 3,
                    "commit_signers": 3,
                }
                for _ in range(3)
            ],
        },
    }
    record.update(changes)
    return json.dumps(record).encode()


class CarrierShapeTests(unittest.TestCase):
    """Decision 2(i): carrier encodings, slots, signer counts and block transaction count."""

    @staticmethod
    def wires(root: Path, left: list[list[bytes]], right: list[list[bytes]]):
        return (
            MODULE.carrier_block_wire_shape(_block_wire(root / "left.bin", left)),
            MODULE.carrier_block_wire_shape(_block_wire(root / "right.bin", right)),
        )

    def test_equal_carrier_shapes_pass(self) -> None:
        left, right = _transaction(8, 40, b"s"), _transaction(8, 40, b"t")
        # The record's transaction size is the framed length of its wire entry.
        record = _carrier_record(transaction_encoded_bytes=_transaction_bytes(left))
        with tempfile.TemporaryDirectory() as temporary:
            left_wire, right_wire = self.wires(Path(temporary), [left], [right])
        self.assertEqual(
            left_wire["transactions"][0]["transaction_bytes"], _transaction_bytes(left)
        )
        report = MODULE.compare_carrier_shape(record, record, left_wire, right_wire)
        self.assertTrue(report["passed"], report)
        self.assertEqual(left_wire["transactions"][0]["field_bytes"], [9, 95, 1, 50])
        self.assertEqual(
            left_wire["transactions"][0]["nested_field_bytes"],
            [[8], [5, 6, 8, 40, 10, 1, 7, 8, 1], [0], []],
        )

    def test_signed_pool_frames_include_the_authority_witness(self) -> None:
        fixtures = ROOT / "crates/iroha_data_model/tests/fixtures"
        for operation in ("activate_pool", "rotate_pool_policy"):
            with self.subTest(operation=operation):
                wire = (fixtures / f"private_settlement_{operation}_v1_signed_transaction.bin").read_bytes()
                self.assertEqual(wire[0], 1)
                # The external entrypoint carries the transaction body without
                # the standalone signed transaction's version byte.
                lengths = MODULE._carrier_layout_shape(
                    wire, 1, len(wire), MODULE.CARRIER_TRANSACTION_LAYOUT, "transaction"
                )
                self.assertEqual(len(lengths), 4)
                self.assertEqual(lengths[2:], [1, 50])

    def test_equally_malformed_records_are_refused(self) -> None:
        # The reviewer's case: JSON `true` as the version, no bundle and an unexpected field,
        # identical on both sides and agreeing with the wire's transaction count.
        malformed = json.dumps(
            {"version": True, "block_transaction_count": 1, "unexpected": 1}
        ).encode()
        previous = json.loads(_carrier_record())
        del previous["carrier_transaction_ordinal"]
        previous["version"] = 1
        with tempfile.TemporaryDirectory() as temporary:
            left_wire, right_wire = self.wires(Path(temporary), [_transaction()], [_transaction()])
        for record in (malformed, json.dumps(previous).encode()):
            with self.subTest(record=record[:40]):
                with self.assertRaisesRegex(MODULE.AuditInputError, "carrier shape record"):
                    MODULE.compare_carrier_shape(record, record, left_wire, right_wire)

    def test_unparseable_transaction_field_body_is_refused(self) -> None:
        # A signature field whose body is not one length-prefixed field must fail the wire
        # decode instead of becoming an unknown nested shape that equals its counterpart.
        valid = _transaction()
        payload_fields = MODULE._norito_fields(valid[1], 0, len(valid[1]))
        bodies = [valid[1][at : at + size] for at, size in payload_fields]

        def payload(index: int, body: bytes) -> bytes:
            changed = bodies[:index] + [body] + bodies[index + 1 :]
            return b"".join(_field(item) for item in changed)

        cases = {
            "signature body": [b"\xff", *valid[1:]],
            "eight payload fields": [
                valid[0], b"".join(_field(item) for item in bodies[:8]), *valid[2:]
            ],
            "seven-byte creation time": [valid[0], payload(2, bytes(7)), *valid[2:]],
            "option tag": [valid[0], payload(5, b"\x02"), *valid[2:]],
            "None with a body": [*valid[:2], b"\x00\x00", valid[3]],
            "short time to live": [valid[0], payload(4, b"\x01" + _field(bytes(7))), *valid[2:]],
            "missing multisig field": [*valid[:2], valid[3]],
            "missing authority witness": valid[:3],
            "extra authority witness": [*valid, valid[3]],
        }
        with tempfile.TemporaryDirectory() as temporary:
            for name, fields in cases.items():
                with self.subTest(case=name):
                    wire = _block_wire(Path(temporary) / "wire.bin", [fields])
                    with self.assertRaises(MODULE.AuditInputError):
                        MODULE.carrier_block_wire_shape(wire)
            for flags in (0x00, 0x06):
                with self.subTest(flags=flags):
                    wire = _block_wire(Path(temporary) / "wire.bin", [valid], flags)
                    with self.assertRaisesRegex(MODULE.AuditInputError, "Norito header"):
                        MODULE.carrier_block_wire_shape(wire)

    def test_recorded_size_disagreeing_with_the_wire_fails(self) -> None:
        # Both records claim 120 bytes while the wires hold a different length.
        record = _carrier_record(transaction_encoded_bytes=120)
        with tempfile.TemporaryDirectory() as temporary:
            left_wire, right_wire = self.wires(Path(temporary), [_transaction()], [_transaction()])
        self.assertNotEqual(left_wire["transactions"][0]["transaction_bytes"], 120)
        report = MODULE.compare_carrier_shape(record, record, left_wire, right_wire)
        self.assertFalse(report["passed"], report)
        self.assertEqual(
            [(item["part"], item["side"], item["fields"]) for item in report["mismatches"]],
            [
                ("consistency", "left", ["transaction_encoded_bytes"]),
                ("consistency", "right", ["transaction_encoded_bytes"]),
            ],
        )

    def test_carrier_ordinal_locates_its_transaction(self) -> None:
        other, carrier = _transaction(4, 10), _transaction(8, 40)
        located = _carrier_record(
            block_transaction_count=2,
            carrier_transaction_ordinal=1,
            transaction_encoded_bytes=_transaction_bytes(carrier),
        )
        misplaced = _carrier_record(
            block_transaction_count=2,
            carrier_transaction_ordinal=0,
            transaction_encoded_bytes=_transaction_bytes(carrier),
        )
        with tempfile.TemporaryDirectory() as temporary:
            left_wire, right_wire = self.wires(
                Path(temporary), [other, carrier], [other, carrier]
            )
        report = MODULE.compare_carrier_shape(located, located, left_wire, right_wire)
        self.assertTrue(report["passed"], report)
        report = MODULE.compare_carrier_shape(misplaced, misplaced, left_wire, right_wire)
        self.assertEqual(
            [(item["part"], item["fields"]) for item in report["mismatches"]],
            [("consistency", ["transaction_encoded_bytes"])] * 2,
        )

    def test_recorded_signer_count_difference_fails(self) -> None:
        bundle = json.loads(_carrier_record())["bundle"]
        bundle["legs"][0]["commit_signers"] = 4
        with tempfile.TemporaryDirectory() as temporary:
            left_wire, right_wire = self.wires(Path(temporary), [_transaction()], [_transaction()])
        report = MODULE.compare_carrier_shape(
            _carrier_record(), _carrier_record(bundle=bundle), left_wire, right_wire
        )
        self.assertFalse(report["passed"])
        self.assertEqual(
            report["mismatches"],
            [{"part": "recorded", "fields": ["$.bundle.legs[0].commit_signers"]}],
        )

    def test_wire_field_length_and_transaction_count_differences_fail(self) -> None:
        # Equal transaction sizes, one byte moved from the instructions to the signature.
        left, right = _transaction(8, 40), _transaction(9, 39)
        self.assertEqual(_transaction_bytes(left), _transaction_bytes(right))
        record = _carrier_record(transaction_encoded_bytes=_transaction_bytes(left))
        with tempfile.TemporaryDirectory() as temporary:
            left_wire, right_wire = self.wires(Path(temporary), [left], [right])
            report = MODULE.compare_carrier_shape(record, record, left_wire, right_wire)
            self.assertEqual([item["part"] for item in report["mismatches"]], ["block_wire"])
            left_wire, right_wire = self.wires(Path(temporary), [left], [left, left])
            report = MODULE.compare_carrier_shape(record, record, left_wire, right_wire)
            self.assertEqual(
                [item["part"] for item in report["mismatches"]], ["block_wire", "consistency"]
            )

    def test_missing_record_and_malformed_wire_are_refused(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            left_wire, right_wire = self.wires(root, [_transaction()], [_transaction()])
            with self.assertRaisesRegex(MODULE.AuditInputError, "no carrier shape record"):
                MODULE.compare_carrier_shape(None, _carrier_record(), left_wire, right_wire)
            truncated = root / "truncated.bin"
            truncated.write_bytes(
                _block_wire(root / "whole.bin", [_transaction()]).read_bytes()[:-3]
            )
            with self.assertRaises(MODULE.AuditInputError):
                MODULE.carrier_block_wire_shape(truncated)


if __name__ == "__main__":
    unittest.main()
