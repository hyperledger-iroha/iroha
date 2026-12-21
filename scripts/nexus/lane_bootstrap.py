#!/usr/bin/env python3
"""Prepare offline Nexus catalog and governance files with the Python SDK planner."""

import argparse
import json
import runpy
import sys
from pathlib import Path


# Load the checkout's pure planner without importing the SDK's native client.
PLANNER = Path(__file__).resolve().parents[2] / "python/iroha_python/src/iroha_python/dataspaces.py"


def parse_args(argv):
    """Collect the lane, its data space and local output options."""
    parser = argparse.ArgumentParser(
        description="Prepare a lane governance manifest and catalog snippet for offline review.",
        allow_abbrev=False,
    )
    parser.add_argument("--lane-alias", required=True, help="Lane registry alias (e.g. payments)")
    parser.add_argument(
        "--lane-id",
        type=int,
        required=True,
        help="Zero-based lane identifier that must match the lane catalog index",
    )
    parser.add_argument(
        "--dataspace-alias",
        required=True,
        help="Data space alias bound to this lane",
    )
    parser.add_argument(
        "--dataspace-id",
        type=int,
        help="Check the ID derived from the data space manifest",
    )
    parser.add_argument(
        "--dataspace-hash",
        help="Data space manifest hash (32 bytes in hex, required outside universal)",
    )
    parser.add_argument(
        "--dataspace-description",
        help="Optional data space description for docs and dashboards",
    )
    parser.add_argument("--description", help="Lane description for docs/dashboards")
    parser.add_argument(
        "--governance-module",
        required=True,
        help="Registered governance module name (e.g. parliament)",
    )
    parser.add_argument(
        "--settlement-handle",
        required=True,
        help="Settlement/fee policy identifier (e.g. xor_global)",
    )
    parser.add_argument(
        "--validator",
        action="append",
        default=[],
        help="JSON object with validator, peer_id and optional torii_url (repeatable)",
    )
    parser.add_argument(
        "--validators-file",
        type=Path,
        help="One validator binding JSON object per line",
    )
    parser.add_argument(
        "--quorum",
        type=int,
        help="Check the required 2f+1 quorum of the data space committee",
    )
    parser.add_argument(
        "--protected-namespace",
        action="append",
        default=[],
        help="Namespace guarded by this manifest (repeatable)",
    )
    parser.add_argument(
        "--visibility",
        default="public",
        help="Lane visibility (public or restricted)",
    )
    parser.add_argument("--lane-type", default="default_public", help="Lane profile/type identifier")
    parser.add_argument(
        "--storage-profile",
        default="full_replica",
        help="Lane storage profile (this planner supports full_replica)",
    )
    parser.add_argument(
        "--metadata",
        action="append",
        default=[],
        metavar="KEY=VALUE",
        help="Metadata key-value pair (repeatable)",
    )
    parser.add_argument(
        "--route-instruction",
        action="append",
        default=[],
        help="Instruction matcher routed to this lane (repeatable)",
    )
    parser.add_argument(
        "--route-account",
        action="append",
        default=[],
        help="Account matcher routed to this lane (repeatable)",
    )
    parser.add_argument(
        "--allow-runtime-upgrades",
        action="store_true",
        help="Enable runtime-upgrade hook in the manifest",
    )
    parser.add_argument(
        "--runtime-upgrade-metadata-key",
        help="Metadata key required when runtime-upgrade hook is enabled",
    )
    parser.add_argument(
        "--runtime-upgrade-allowed-id",
        action="append",
        default=[],
        help="Allowed runtime-upgrade identifier (repeatable)",
    )
    parser.add_argument(
        "--require-runtime-metadata",
        action="store_true",
        help="Mark runtime-upgrade hook metadata as mandatory",
    )
    parser.add_argument("--telemetry-contact", help="Contact email/handle stored in metadata.contact")
    parser.add_argument("--telemetry-channel", help="Pager/Slack handle stored in metadata.channel")
    parser.add_argument("--telemetry-runbook", help="Runbook URL stored in metadata.runbook")
    parser.add_argument("--output-dir", type=Path, default=Path.cwd(), help="Directory for all three files")
    parser.add_argument("--manifest-out", help="Manifest file name in the output directory")
    parser.add_argument("--catalog-out", help="Catalog snippet file name in the output directory")
    parser.add_argument("--summary-out", help="Summary file name in the output directory")
    parser.add_argument("--force", action="store_true", help="Replace existing output files")
    parser.add_argument("--dry-run", action="store_true", help="Preview the plan without writing files")
    args = parser.parse_args(argv)
    if args.allow_runtime_upgrades and not args.runtime_upgrade_metadata_key:
        parser.error("--runtime-upgrade-metadata-key is required when enabling runtime upgrades")
    if not args.allow_runtime_upgrades and (
        args.require_runtime_metadata or args.runtime_upgrade_metadata_key or args.runtime_upgrade_allowed_id
    ):
        parser.error("runtime upgrade options require --allow-runtime-upgrades")
    return args


def unique_fields(pairs):
    """Keep repeated JSON binding fields from silently replacing an identity."""
    fields = {}
    for key, value in pairs:
        if key in fields:
            raise ValueError(f"duplicate validator field {key!r}")
        fields[key] = value
    return fields


def validator_bindings(inline, source):
    """Read each native validator binding once, in the supplied order."""
    rows = [(f"--validator {number}", row) for number, row in enumerate(inline, 1)]
    if source is not None:
        with source.open(encoding="utf-8") as stream:
            rows.extend((f"{source}:{number}", row) for number, row in enumerate(stream, 1)
                        if row.strip() and not row.lstrip().startswith("#"))
    bindings = []
    for location, row in rows:
        try:
            binding = json.loads(row, object_pairs_hook=unique_fields)
        except ValueError as error:
            raise ValueError(f"{location}: invalid validator binding ({error})") from error
        if not isinstance(binding, dict):
            raise ValueError(f"{location}: expected a validator binding object")
        bindings.append(binding)
    return bindings


def plan_inputs(args, planner):
    """Translate command-line inputs into the SDK's validated plan."""
    metadata = {}
    for pair in args.metadata:
        name, sep, value = pair.partition("=")
        name = name.strip()
        if not sep or not name or name in metadata:
            raise ValueError("metadata requires distinct, nonblank KEY=VALUE entries")
        metadata[name] = value.strip()
    for name in ("contact", "channel", "runbook"):
        value = getattr(args, "telemetry_" + name)
        if value:
            metadata.setdefault(name, value)
    hook = None
    if args.allow_runtime_upgrades:
        hook = planner["RuntimeUpgradeHook"](
            metadata_key=args.runtime_upgrade_metadata_key,
            require_metadata=args.require_runtime_metadata,
            allowed_ids=args.runtime_upgrade_allowed_id,
        )
    return planner["DataspaceSpec"](
        lane_alias=args.lane_alias,
        lane_id=args.lane_id,
        dataspace_alias=args.dataspace_alias,
        dataspace_id=args.dataspace_id,
        dataspace_hash=args.dataspace_hash,
        governance_module=args.governance_module,
        settlement_handle=args.settlement_handle,
        lane_description=args.description,
        dataspace_description=args.dataspace_description,
        visibility=args.visibility,
        lane_type=args.lane_type,
        storage_profile=args.storage_profile,
        validators=validator_bindings(args.validator, args.validators_file),
        quorum=args.quorum,
        protected_namespaces=args.protected_namespace,
        metadata=metadata,
        route_instructions=args.route_instruction,
        route_accounts=args.route_account,
        runtime_upgrade=hook,
        manifest_name=args.manifest_out,
        catalog_name=args.catalog_out,
        summary_name=args.summary_out,
    )


def main(argv=None):
    """Render a preview or write the three offline inputs."""
    args = parse_args(argv)
    planner = runpy.run_path(str(PLANNER))
    plan = planner["plan_dataspace"](plan_inputs(args, planner))
    if args.dry_run:
        print(json.dumps(plan.summary, indent=2, sort_keys=True))
        print("\n# Catalog snippet\n")
        print(plan.catalog_snippet)
        return
    if args.validators_file is not None:
        source = args.validators_file.resolve()
        for name in (plan.manifest_name, plan.catalog_name, plan.summary_name):
            destination = args.output_dir.expanduser() / name
            if destination.exists() and destination.samefile(source):
                raise ValueError("output would replace the validator input file")
    outputs = planner["write_dataspace_plan"](plan, args.output_dir, force=args.force)
    for kind, path in outputs.items():
        print(f"[nexus] {kind} written to {path}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as exc:
        sys.exit(f"error: {exc}")
