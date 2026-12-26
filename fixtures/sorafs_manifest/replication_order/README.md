Reference replication order fixture set used by SDKs, Torii smoke tests, and the conformance harness.

- `order_v1.json` – human-readable breakdown of the sample order (hex identifiers, decoded chunk plan, governance tickets).
- `order_v1.to` – canonical Norito encoding of the sample order.

The JSON summary omits the `chunking_profile` required by the builder. To check
the binary from the repository root, add the profile encoded in this fixture
to a temporary copy. Compare the output before updating any tracked files.

```bash
fixture=fixtures/sorafs_manifest/replication_order
out=$(mktemp -d ./replication-order.XXXXXXXX)
jq '.chunking_profile = "sorafs.sf1@1.0.0"' "$fixture/order_v1.json" > "$out/order.json"
cargo run --locked -p sorafs_car --features cli --bin sorafs_manifest_builder -- \
  capacity replication-order --spec="$out/order.json" \
  --norito-out="$out/order.to" --quiet
cmp "$out/order.to" "$fixture/order_v1.to"
```

Companion assets produced from the same fixture run live alongside this directory and keep the replication order, PDP fixture set, PoR proof set, and governance audit log in sync:

- `../por/` — contains `challenge_v1.*`, `proof_v1.*`, and `verdict_v1.*` (generated with `cargo run -p sorafs_manifest --features dev-tools --bin generate_por_fixtures -- --write`) so harnesses can exercise the full request→proof→verdict flow.
- `../pdp/` — contains PDP commitment, challenge, proof, and negative fixtures generated with `cargo run -p sorafs_manifest --features dev-tools --bin generate_pdp_fixtures`.
- `../governance/` — wraps the proof verdict in a `GovernanceLogNode` (`node_v1.*`) for pipeline and dashboard ingestion.

Every artifact round-trips through the Norito codec in `sorafs_manifest::{capacity,pdp,por,governance}` and shares the same manifest digest referenced in `order_v1.json`. The JSON records the content root as `manifest_cid_hex`, the exact 36-byte CIDv1/dag-cbor/BLAKE3-256 binary value in lowercase hex; textual placeholder CIDs are not valid first-release fixtures. The fixture round-trip tests under `crates/sorafs_manifest/tests` guard this bundle; run `cargo test -p sorafs_manifest` after regenerating to confirm the order/PDP/PoR/governance samples remain in sync. Regenerate the full bundle whenever the schemas change to keep the order, PDP/PoR, and governance fixtures aligned.
