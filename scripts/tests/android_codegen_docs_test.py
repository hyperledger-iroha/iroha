"""Tests for scripts/android_codegen_docs.py layout rendering."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

MODULE_PATH = (Path(__file__).resolve().parents[1] / "android_codegen_docs.py")
SPEC = importlib.util.spec_from_file_location("android_codegen_docs", MODULE_PATH)
assert SPEC and SPEC.loader  # pragma: no cover - import guard
docs_mod = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(docs_mod)  # type: ignore[misc]


def test_exporter_covers_revisioned_contract_lifecycle_surface() -> None:
    """Android descriptors include every first-release lifecycle instruction."""

    exporter = (
        MODULE_PATH.parents[1] / "tools/norito_codegen_exporter/src/main.rs"
    ).read_text(encoding="utf-8")
    lifecycle_types = {
        "ActivateContractInstance",
        "DeactivateContractInstance",
        "SetContractParliamentDelegation",
        "OfferContractOwnership",
        "AcceptContractOwnership",
        "CancelContractOwnershipOffer",
        "CommitContractDeployment",
    }

    for type_name in lifecycle_types:
        assert (
            f"iroha_data_model::isi::smart_contract_code::{type_name}" in exporter
        ), type_name

    for type_name in (
        "ProposeContractLifecycleGovernance",
        "ProposeContractEmergencyHold",
        "ProposeGlobalDataTriggerPermissionGovernance",
    ):
        assert f"iroha_data_model::isi::governance::{type_name}" in exporter

    documented_notes = {
        type_name.rsplit("::", 1)[-1]
        for type_name in docs_mod.SMART_CONTRACT_NOTES
    }
    assert lifecycle_types <= documented_notes


def test_render_instructions_renders_tables(tmp_path: Path) -> None:
    out_path = tmp_path / "instructions.md"
    instructions = [
        {
            "discriminant": "iroha.custom",
            "documentation": "Custom instruction payload.",
            "schema_hash": "abcd",
            "type_name": "iroha_data_model::isi::transparent::CustomInstruction",
            "layout": {
                "kind": "struct",
                "fields": [
                    {"name": "payload", "type": "Json"},
                    {"name": "chain_id", "type": "String"},
                ],
            },
        },
        {
            "discriminant": "iroha.set_parameter",
            "documentation": "Schema summary: tuple fields: _0: Parameter.",
            "schema_hash": "efgh",
            "type_name": "iroha_data_model::isi::transparent::SetParameter",
            "layout": {"kind": "tuple", "fields": [{"name": "_0", "type": "Parameter"}]},
        },
        {
            "discriminant": "iroha.register",
            "documentation": "",
            "schema_hash": "ijkl",
            "type_name": "iroha_data_model::isi::register::RegisterBox",
            "layout": {
                "kind": "enum",
                "variants": [
                    {"tag": "Domain", "discriminant": 0, "payload": "Register<Domain>"},
                    {"tag": "Role", "discriminant": 1, "payload": None},
                ],
            },
        },
    ]

    docs_mod.render_instructions(instructions, out_path)
    content = out_path.read_text(encoding="utf-8")
    assert "> Custom instruction payload." in content
    assert "| Field | Type |" in content
    assert "| `payload` | `Json` |" in content
    assert "| `chain_id` | `String` |" in content
    assert "> Schema summary: tuple fields: _0: Parameter." in content
    # Tuple fields should drop the underscore prefix.
    assert "| `0` | `Parameter` |" in content
    assert "| Tag | Discriminant | Payload |" in content
    assert "| `Domain` | 0 | `Register<Domain>` |" in content
    assert "| `Role` | 1 | — |" in content


def test_manifest_tables_are_inlined(tmp_path: Path) -> None:
    out_path = tmp_path / "instructions.md"
    instructions = [
        {
            "discriminant": "iroha_data_model::isi::sorafs::RegisterPinManifest",
            "documentation": "Register manifest with pin registry.",
            "schema_hash": "deadbeef",
            "type_name": "iroha_data_model::isi::sorafs::RegisterPinManifest",
            "layout": {
                "kind": "struct",
                "fields": [
                    {"name": "manifest_payload", "type": "Vec<u8>"},
                    {"name": "alias", "type": "Option<ManifestAliasBinding>"},
                    {"name": "successor_of", "type": "Option<ManifestDigest>"},
                ],
            },
        }
    ]

    docs_mod.render_instructions(instructions, out_path)
    content = out_path.read_text(encoding="utf-8")
    assert "### Manifest field details" in content
    assert "#### ManifestAliasBinding fields" in content
    assert "`[a-z0-9._-]{1,128}`" in content
    assert "canonical padded base64" in content
    assert "decoded size at most 1 MiB" in content
    assert "`digest` | `ManifestDigest`" not in content
    assert "#### PinPolicy fields" not in content


def test_manifest_tables_follow_nested_fields_once_in_declaration_order() -> None:
    layout = {
        "kind": "struct",
        "fields": [
            {"type": "Unknown<TriggerCallback>"},
            {"type": "Box<Option<ContractManifest>>"},
            {"type": "Vec<EntrypointDescriptor>"},
            {"type": "Array<PinPolicy, 3>"},
            {"type": "StorageClass"},
        ],
    }
    names = docs_mod._gather_manifest_types(layout)
    assert names == [
        "ContractManifest",
        "AccessSetHints",
        "EntrypointDescriptor",
        "TriggerDescriptor",
        "TriggerCallback",
        "PinPolicy",
        "StorageClass",
    ]
    rows = docs_mod._render_manifest_tables(names)
    assert "#### StorageClass variants" in rows
    assert "| `Hot` | Low-latency replicas for developer workflows. |" in rows
    assert docs_mod._gather_manifest_types({**layout, "kind": "tuple"}) == []


def test_manifest_tables_follow_new_field_references_and_stop_at_cycles(monkeypatch) -> None:
    for name, child in (("Parent", "Child"), ("Child", "Parent")):
        table = docs_mod.ManifestType(
            name, fields=(docs_mod.ManifestField("link", f"Option<{child}>", "Link"),)
        )
        monkeypatch.setitem(docs_mod.MANIFEST_TYPE_TABLES, name, table)
    layout = {"kind": "struct", "fields": [{"type": "Parent"}]}
    assert docs_mod._gather_manifest_types(layout) == ["Parent", "Child"]


def test_contract_feature_bitmap_is_not_documented_as_host_hardware() -> None:
    rows = docs_mod._render_manifest_tables(["ContractManifest"])
    description = next(row for row in rows if row.startswith("| `features_bitmap` |"))

    assert "Compiler-derived" in description
    assert "hash-covered" in description
    assert "ZK is the only bit" in description
    assert "never host SIMD, Metal, or CUDA" in description


def test_manifest_catalog_captures_builders(tmp_path: Path) -> None:
    out_path = tmp_path / "manifest_catalog.md"
    instructions = [
        {
            "discriminant": "iroha.burn",
            "documentation": "",
            "schema_hash": "abc",
            "type_name": "iroha::BurnBox",
            "layout": {"kind": "struct", "fields": []},
        },
        {
            "discriminant": "iroha.mint",
            "documentation": "",
            "schema_hash": "def",
            "type_name": "iroha::MintBox",
            "layout": {"kind": "struct", "fields": []},
        },
    ]
    builders = [
        {
            "discriminant": "iroha.burn",
            "builder_name": "BurnAssetBuilder",
            "package": "org.hyperledger.iroha.android.mint",
            "stability": "stable",
            "feature_gates": ["burn"],
            "notes": "handles asset + trigger variants",
        },
        {
            "discriminant": "iroha.burn",
            "builder_name": "BurnTriggerBuilder",
            "package": "org.hyperledger.iroha.android.trigger",
            "stability": "beta",
            "feature_gates": [],
            "notes": None,
        },
    ]

    docs_mod.render_manifest_catalog(instructions, builders, out_path)
    content = out_path.read_text(encoding="utf-8")

    assert "# Android Norito Manifest Catalog" in content
    assert "| `iroha.burn` | `iroha::BurnBox` | `abc`" in content
    assert "`BurnAssetBuilder` (`org.hyperledger.iroha.android.mint`; stable; features: burn; notes: handles asset + trigger variants)" in content
    # Multiple builders get combined using <br /> separators.
    assert "`BurnTriggerBuilder`" in content
    assert "<br />" in content
    # Entries without builders should render the fallback symbol.
    assert "| `iroha.mint` | `iroha::MintBox` | `def` | — |" in content


def test_codegen_metadata_is_generated_from_descriptors(tmp_path: Path) -> None:
    out_path = tmp_path / "codegen_manifest_metadata.json"
    manifest = {
        "version": 1,
        "generated_at": "2026-07-26T10:00:00Z",
        "instructions": [{"discriminant": "iroha.alpha"}],
    }
    builders = {
        "generated_at": "2026-07-26T10:00:00Z",
        "builders": [{"discriminant": "iroha.alpha"}],
    }

    docs_mod.render_codegen_metadata(manifest, builders, out_path)
    metadata = json.loads(out_path.read_text(encoding="utf-8"))

    assert metadata["instruction_manifest"]["entry_count"] == 1
    assert metadata["builder_index"]["entry_count"] == 1
    assert "generated_at" not in metadata["instruction_manifest"]
    assert "generated_at" not in metadata["builder_index"]


def test_main_generates_only_canonical_english_outputs(
    tmp_path: Path, monkeypatch
) -> None:
    manifest_path = tmp_path / "instruction_manifest.json"
    builders_path = tmp_path / "builder_index.json"
    output_dir = tmp_path / "generated"
    manifest_path.write_text(
        json.dumps({"version": 1, "instructions": []}),
        encoding="utf-8",
    )
    builders_path.write_text(
        json.dumps({"builders": []}),
        encoding="utf-8",
    )
    monkeypatch.setattr(
        sys,
        "argv",
        [
            str(MODULE_PATH),
            "--manifest",
            str(manifest_path),
            "--builders",
            str(builders_path),
            "--out",
            str(output_dir),
        ],
    )

    docs_mod.main()

    assert sorted(path.name for path in output_dir.iterdir()) == [
        "builders.md",
        "codegen_manifest_metadata.json",
        "instructions.md",
        "manifest_catalog.md",
    ]
