#!/usr/bin/env python3
"""Render the Android Norito instruction, builder and manifest references.

Run with Python 3.11+ and the JSON descriptors emitted by norito_codegen_exporter.
No environment variables are required. The command writes the four reference
files in the directory selected by --out, replacing any previous versions.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Iterable, NamedTuple

SCRIPT_DIR = Path(__file__).resolve().parent

if str(SCRIPT_DIR) not in sys.path:
    sys.path.append(str(SCRIPT_DIR))

try:
    import check_android_codegen_parity
except ModuleNotFoundError:  # pragma: no cover - tooling script should exist
    check_android_codegen_parity = None


def load_json(path: Path) -> dict:
    with path.open("r", encoding="utf-8") as handle:
        return json.load(handle)


def _blockquote(text: str) -> list[str]:
    stripped = text.strip()
    if not stripped:
        return []
    return [f"> {line}" if line else ">" for line in stripped.splitlines()]


def _render_struct_fields(fields: list[dict], is_tuple: bool) -> list[str]:
    lines = ["| Field | Type |", "|-------|------|"]
    for field in fields:
        name = field["name"]
        if is_tuple and name.startswith("_"):
            name = name[1:]
        lines.append(f"| `{name}` | `{field['type']}` |")
    return lines


def _render_enum_variants(variants: list[dict]) -> list[str]:
    lines = ["| Tag | Discriminant | Payload |", "|-----|--------------|---------|"]
    for variant in variants:
        payload = variant.get("payload")
        payload_cell = f"`{payload}`" if payload else "—"
        lines.append(
            f"| `{variant['tag']}` | {variant['discriminant']} | {payload_cell} |"
        )
    return lines


def _render_layout(layout: dict) -> Iterable[str]:
    kind = layout.get("kind")
    yield f"**Layout:** `{kind}`"
    yield ""
    if kind in {"struct", "tuple"}:
        fields = layout.get("fields", [])
        if fields:
            yield from _render_struct_fields(fields, kind == "tuple")
            yield ""
            return
    if kind == "enum":
        variants = layout.get("variants", [])
        if variants:
            yield from _render_enum_variants(variants)
            yield ""
            return
    # Fallback to JSON for unhandled shapes.
    yield "```json"
    yield json.dumps(layout, indent=2)
    yield "```"
    yield ""


def render_instructions(instructions: list[dict], out_path: Path) -> None:
    lines: list[str] = []
    lines.append("<!-- Auto-generated via scripts/android_codegen_docs.py -->")
    lines.append("# Android Instruction Reference")
    lines.append("")
    lines.append(
        "This file is generated from `instruction_manifest.json`. "
        "Do not edit manually."
    )
    lines.append("")

    for entry in sorted(instructions, key=lambda item: item["discriminant"]):
        disc = entry["discriminant"]
        type_name = entry["type_name"]
        lines.append(f"## `{disc}`")
        lines.append("")
        documentation = entry.get("documentation", "").strip()
        if documentation:
            lines.extend(_blockquote(documentation))
            lines.append("")
        lines.append(f"- Rust type: `{type_name}`")
        lines.append(f"- Schema hash: `{entry['schema_hash']}`")
        lines.append("")
        lines.extend(_render_layout(entry["layout"]))
        lines.extend(_render_manifest_tables(_gather_manifest_types(entry["layout"])))
        notes = SMART_CONTRACT_NOTES.get(type_name)
        if notes:
            lines.append("**Smart-contract notes:**")
            lines.append("")
            for note in notes:
                lines.append(f"- {note}")
            lines.append("")

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text("\n".join(lines).rstrip() + "\n", encoding="utf-8")


def render_builders(builders: list[dict], out_path: Path) -> None:
    rows = []
    header = (
        "| Discriminant | Builder | Package | Stability | Features | Notes |\n"
        "|--------------|---------|---------|-----------|----------|-------|"
    )
    rows.append("<!-- Auto-generated via scripts/android_codegen_docs.py -->")
    rows.append("# Android Builder Reference")
    rows.append("")
    rows.append(
        "Information in this file is derived from `builder_index.json`. "
        "Do not edit manually."
    )
    rows.append("")
    rows.append(header)

    for entry in sorted(builders, key=lambda item: item["discriminant"]):
        features = ", ".join(entry.get("feature_gates", [])) or "—"
        notes = entry.get("notes", "—")
        rows.append(
            f"| `{entry['discriminant']}` "
            f"| `{entry['builder_name']}` "
            f"| `{entry['package']}` "
            f"| `{entry['stability']}` "
            f"| {features} "
            f"| {notes} |"
        )

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text("\n".join(rows).rstrip() + "\n", encoding="utf-8")


def _builder_map(builders: list[dict]) -> dict[str, list[dict]]:
    mapping: dict[str, list[dict]] = {}
    for entry in builders:
        disc = entry.get("discriminant")
        if not disc:
            continue
        bucket = mapping.setdefault(disc, [])
        bucket.append(entry)
    for bucket in mapping.values():
        bucket.sort(key=lambda item: item.get("builder_name", ""))
    return mapping


def _format_builder_cell(entries: list[dict]) -> str:
    if not entries:
        return "—"
    formatted: list[str] = []
    for entry in entries:
        name = entry.get("builder_name", "—")
        package = entry.get("package", "—")
        stability = entry.get("stability", "—")
        features = ", ".join(entry.get("feature_gates", [])) or "—"
        notes = entry.get("notes")
        note_suffix = "" if not notes or notes == "—" else f"; notes: {notes}"
        formatted.append(
            f"`{name}` (`{package}`; {stability}; features: {features}{note_suffix})"
        )
    return "<br />".join(formatted)


def render_manifest_catalog(
    instructions: list[dict], builders: list[dict], out_path: Path
) -> None:
    lines: list[str] = []
    lines.append("<!-- Auto-generated via scripts/android_codegen_docs.py -->")
    lines.append("# Android Norito Manifest Catalog")
    lines.append("")
    lines.append(
        "This catalog cross-references `instruction_manifest.json` and "
        "`builder_index.json`. Do not edit manually."
    )
    lines.append("")
    lines.append(
        "| Discriminant | Rust type | Schema hash | Builders |\n"
        "|--------------|-----------|-------------|----------|"
    )

    by_discriminant = _builder_map(builders)

    for entry in sorted(instructions, key=lambda item: item.get("discriminant", "")):
        discriminant = entry.get("discriminant", "—")
        type_name = entry.get("type_name", "—")
        schema_hash = entry.get("schema_hash", "—")
        builder_cell = _format_builder_cell(by_discriminant.get(discriminant, []))
        lines.append(
            f"| `{discriminant}` | `{type_name}` | `{schema_hash}` | {builder_cell} |"
        )

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text("\n".join(lines).rstrip() + "\n", encoding="utf-8")


def render_codegen_metadata(
    manifest: dict,
    builder_index: dict,
    out_path: Path,
) -> None:
    """Write deterministic descriptor hashes consumed by the parity check."""

    if check_android_codegen_parity is None:
        raise RuntimeError(
            "check_android_codegen_parity.py is unavailable; "
            "cannot generate descriptor metadata"
        )
    metadata = check_android_codegen_parity.build_codegen_metadata(
        manifest,
        builder_index,
    )
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(
        json.dumps(metadata, indent=2) + "\n",
        encoding="utf-8",
    )


class ManifestField(NamedTuple):
    name: str
    type_name: str
    description: str


class ManifestType(NamedTuple):
    description: str
    fields: tuple[ManifestField, ...] = ()
    variants: tuple[tuple[str, str], ...] = ()


MANIFEST_TYPE_TABLES = {
    "PinPolicy": ManifestType(
        "Storage replication policy negotiated with the pin registry.",
        fields=(
            ManifestField("min_replicas", "u16", "Minimum replica count required by governance."),
            ManifestField("storage_class", "StorageClass", "Requested storage tier (`Hot`, `Warm`, `Cold`)."),
            ManifestField(
                "retention_epoch", "u64",
                "Inclusive epoch through which the manifest must remain pinned.",
            ),
        ),
    ),
    "ContractManifest": ManifestType(
        "Optional metadata attached to smart-contract deployments; hash fields must match the canonical host-computed values before admission.",
        fields=(
            ManifestField(
                "code_hash", "Option<Hash>",
                "Domain-separated canonical hash of the complete deployable `.to` artifact, including its execution header, `CNTR`, literals, and code.",
            ),
            ManifestField(
                "abi_hash", "Option<Hash>",
                "Hash of the syscall/pointer ABI surface for the supplied `abi_version` (see `specs/ivm_header.md`).",
            ),
            ManifestField(
                "compiler_fingerprint", "Option<String>",
                "Compiler + toolchain note recorded for provenance.",
            ),
            ManifestField(
                "features_bitmap", "Option<u64>",
                "Compiler-derived, hash-covered V1 execution capability bit (ZK is the only bit); never host SIMD, Metal, or CUDA availability.",
            ),
            ManifestField(
                "access_set_hints", "Option<AccessSetHints>",
                "Advisory read/write key hints for the scheduler.",
            ),
            ManifestField(
                "entrypoints", "Option<Vec<EntrypointDescriptor>>",
                "Optional entrypoint descriptors advertised by the compiler.",
            ),
        ),
    ),
    "AccessSetHints": ManifestType(
        "Declarative read/write key hints stored inside smart-contract manifests.",
        fields=(
            ManifestField(
                "read_keys", "Vec<String>",
                "Canonical keys (e.g., `account:soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8`) the contract expects to read.",
            ),
            ManifestField(
                "write_keys", "Vec<String>",
                "Keys that the contract expects to write during execution.",
            ),
        ),
    ),
    "EntrypointDescriptor": ManifestType(
        "Metadata emitted per Kotodama entrypoint.",
        fields=(
            ManifestField("name", "String", "Symbol name declared in Kotodama source."),
            ManifestField(
                "kind", "EntryPointKind",
                "Role of the entrypoint (`Kotoage`, `View`, `Hajimari`, or `Kaizen`).",
            ),
            ManifestField(
                "permission", "Option<String>",
                "Optional dispatcher permission required before invocation.",
            ),
            ManifestField("read_keys", "Vec<String>", "Advisory read set scoped to the entrypoint."),
            ManifestField("write_keys", "Vec<String>", "Advisory write set scoped to the entrypoint."),
            ManifestField(
                "access_hints_complete", "Option<bool>",
                "Whether access-set hints are complete or explicitly provided.",
            ),
            ManifestField(
                "access_hints_skipped", "Vec<String>",
                "Reasons access hints were skipped for this entrypoint.",
            ),
            ManifestField(
                "triggers", "Vec<TriggerDescriptor>",
                "Trigger declarations that call this entrypoint.",
            ),
        ),
    ),
    "TriggerCallback": ManifestType(
        "Entrypoint callback target referenced by a trigger declaration.",
        fields=(
            ManifestField(
                "namespace", "Option<String>",
                "Optional contract namespace for cross-contract callbacks.",
            ),
            ManifestField("entrypoint", "String", "Entrypoint name to invoke."),
        ),
    ),
    "TriggerDescriptor": ManifestType(
        "Declarative trigger metadata attached to an entrypoint.",
        fields=(
            ManifestField("id", "TriggerId", "Trigger identifier."),
            ManifestField("repeats", "Repeats", "Repeat policy for the trigger action."),
            ManifestField("filter", "EventFilterBox", "Event filter that drives execution."),
            ManifestField("authority", "Option<AccountId>", "Optional explicit authority override."),
            ManifestField("metadata", "Metadata", "Trigger metadata payload (JSON map)."),
            ManifestField("callback", "TriggerCallback", "Callback target for this trigger."),
        ),
    ),
    "ChunkerProfileHandle": ManifestType(
        "Registry descriptor describing the chunking profile used to build the CAR.",
        fields=(
            ManifestField("profile_id", "u32", "Numeric profile identifier (`ProfileId`)."),
            ManifestField("namespace", "String", "Registry namespace (typically `sorafs`)."),
            ManifestField("name", "String", "Human-readable profile name (for example `sf1`)."),
            ManifestField("semver", "String", "Semantic version string of the parameter set."),
            ManifestField("multihash_code", "u64", "Multihash code used when deriving chunk digests."),
        ),
    ),
    "ManifestAliasBinding": ManifestType(
        "Alias binding payload approved alongside a manifest.",
        fields=(
            ManifestField("name", "String", "Canonical ASCII alias label matching `[a-z0-9._-]{1,128}`."),
            ManifestField(
                "namespace", "String",
                "Canonical ASCII alias namespace matching `[a-z0-9._-]{1,128}`.",
            ),
            ManifestField(
                "proof", "Vec<u8>",
                "Non-empty canonical Norito alias proof bytes (canonical padded base64 in JSON; decoded size at most 1 MiB).",
            ),
        ),
    ),
    "StorageClass": ManifestType(
        "Storage tier classification for `SoraFS` replicas.",
        variants=(
            ("Hot", "Low-latency replicas for developer workflows."),
            ("Warm", "Cost-optimised replicas with relaxed latency."),
            ("Cold", "Archival replicas retained for compliance."),
        ),
    ),
}

SMART_CONTRACT_FIXTURE = (
    "specs/sdk/android/generated/fixtures/"
    "smart_contract_code_executor_hashes.json"
)

SMART_CONTRACT_NOTES: dict[str, list[str]] = {
    "iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode": [
        "Nodes recompute `manifest.code_hash` from the `.to` artifact and reject mismatches; `manifest.abi_hash` must equal the canonical ABI digest for the declared version.",
        f"Sample hash pair derived from `defaults/executor.to` lives in `{SMART_CONTRACT_FIXTURE}` for deterministic builder tests.",
    ],
    "iroha_data_model::isi::smart_contract_code::RegisterSmartContractBytes": [
        "`code_hash` must equal the domain-separated canonical hash of the complete deployable `.to` artifact; duplicate uploads re-use the stored bytes.",
        f"Use the hashes in `{SMART_CONTRACT_FIXTURE}` to verify `.to` parsing logic in automation.",
    ],
    "iroha_data_model::isi::smart_contract_code::ActivateContractInstance": [
        "Requires a retained lifecycle record, its exact non-zero `expected_revision`, and registered manifest plus bytecode for `code_hash`; raw activation cannot create an address.",
        "Only the current account owner may submit this raw instruction; Parliament activation uses the certified governance lifecycle corridor.",
    ],
    "iroha_data_model::isi::smart_contract_code::DeactivateContractInstance": [
        "Requires an active retained lifecycle record and its exact non-zero `expected_revision`; successful deactivation advances the revision but preserves origin and ownership.",
        "Only the current account owner may submit this raw instruction; Parliament deactivation uses the certified governance lifecycle corridor.",
    ],
    "iroha_data_model::isi::smart_contract_code::SetContractParliamentDelegation": [
        "Only the current account owner may change delegation, guarded by the exact lifecycle `expected_revision`.",
        "Delegated Parliament may activate or deactivate through certified governance, but cannot transfer ownership or change delegation.",
    ],
    "iroha_data_model::isi::smart_contract_code::OfferContractOwnership": [
        "The current account owner records a revision-guarded pending owner; ownership does not move until a separate acceptance.",
    ],
    "iroha_data_model::isi::smart_contract_code::AcceptContractOwnership": [
        "Only the pending account owner may accept; successful acceptance clears the offer and Parliament delegation and advances the lifecycle revision.",
    ],
    "iroha_data_model::isi::smart_contract_code::CancelContractOwnershipOffer": [
        "Only the current account owner may cancel an outstanding offer, guarded by the exact lifecycle `expected_revision`.",
    ],
    "iroha_data_model::isi::smart_contract_code::CommitContractDeployment": [
        "Atomically creates a fresh account-owned lifecycle and rotates the stable alias under compare-and-swap deployment guards.",
        "Raw deployment is rejected for protected namespaces; those addresses are created only by the certified Parliament deployment corridor.",
    ],
    "iroha_data_model::isi::smart_contract_code::RemoveSmartContractBytes": [
        "Removal succeeds only when no manifest or active instance references the target `code_hash`; provide an audit reason when automating removals.",
    ],
}


def _canonical_type_name(type_name: str) -> str:
    """Extract the base type from generic wrappers like Option<Vec<_>>."""

    name = type_name.strip()
    while name.endswith(">"):
        wrapper, opening, inner = name[:-1].partition("<")
        if not opening:
            break
        if wrapper == "Array" and "," in inner:
            inner = inner.split(",", 1)[0]
        elif wrapper not in {"Option", "Vec", "Box"}:
            break
        name = inner.strip()
    return name


def _gather_manifest_types(layout: dict) -> list[str]:
    """Follow field types in declaration order, emitting each table once."""
    if layout.get("kind") != "struct":
        return []

    discovered: dict[str, ManifestType] = {}

    def add_type(type_name: str) -> None:
        name = _canonical_type_name(type_name)
        if name in discovered or name not in MANIFEST_TYPE_TABLES:
            return
        discovered[name] = MANIFEST_TYPE_TABLES[name]
        for field in discovered[name].fields:
            add_type(field.type_name)

    for field in layout.get("fields", []):
        add_type(field["type"])
    return list(discovered)


def _render_manifest_tables(type_names: list[str]) -> list[str]:
    if not type_names:
        return []

    lines = ["### Manifest field details", ""]
    for name in type_names:
        table = MANIFEST_TYPE_TABLES[name]
        suffix = "variants" if table.variants else "fields"
        lines.extend([f"#### {name} {suffix}", "", table.description, ""])
        if table.variants:
            lines.extend(["| Variant | Description |", "|---------|-------------|"])
            lines.extend(
                f"| `{variant}` | {description} |" for variant, description in table.variants
            )
        else:
            lines.extend(["| Field | Type | Description |", "|-------|------|-------------|"])
            lines.extend(
                f"| `{field.name}` | `{field.type_name}` | {field.description} |"
                for field in table.fields
            )
        lines.append("")
    return lines


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Render Markdown docs from Android codegen manifests"
    )
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--builders", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()

    manifest = load_json(args.manifest)
    builder_index = load_json(args.builders)

    output_dir = args.out.resolve()
    instructions_path = output_dir / "instructions.md"
    builders_path = output_dir / "builders.md"
    catalog_path = output_dir / "manifest_catalog.md"
    metadata_path = output_dir / "codegen_manifest_metadata.json"

    render_instructions(manifest.get("instructions", []), instructions_path)
    render_builders(builder_index.get("builders", []), builders_path)
    render_manifest_catalog(
        manifest.get("instructions", []),
        builder_index.get("builders", []),
        catalog_path,
    )
    render_codegen_metadata(manifest, builder_index, metadata_path)


if __name__ == "__main__":
    main()
