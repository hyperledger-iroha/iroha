<!--
  SPDX-License-Identifier: Apache-2.0
-->

# SoraNet BGP Policy Templates (SNNet-15A2)

Roadmap item **SNNet-15A2 – BGP policy & monitoring suite** requires repeatable
FRR templates, BFD thresholds, RPKI enforcement hooks, and dashboards that
surface prefix churn and downgrade risks. This guide introduces the JSON schema
used by the new `cargo xtask soranet-pop-template` helper and documents the
expectations for PoP operators ahead of the SNNet-15A roll-out.

## Descriptor Schema

Each PoP describes its desired FRR configuration as Norito JSON. Descriptors
live alongside operator evidence (e.g., `fixtures/soranet_pop/`) and contain:

| Field | Required | Description |
|-------|----------|-------------|
| `pop_name` | ✅ | Human-friendly POP/region label (used for hostname tags). |
| `asn` | ✅ | Public AS number assigned to the edge router. |
| `router_id` | ✅ | IPv4 router-id supplied to `bgp router-id`. |
| `loopback_ipv4` | ✅ | IPv4 loopback used for `network` announcements. |
| `loopback_ipv6` | optional | IPv6 loopback for dual-stack PoPs. |
| `bfd_profiles[]` | optional | Named BFD profiles (`name`, `transmit_ms`, `receive_ms`, `detect_multiplier`). |
| `rpki_caches[]` | optional | RTR cache endpoints (`address`, `port`, optional `preference`/`description`). |
| `prefixes.ipv4`/`prefixes.ipv6` | optional | Networks to advertise in the respective address families. |
| `neighbors[]` | ✅ | One entry per adjacency. Fields include `name`, `address`, `peer_asn`, optional `bfd_profile`, `local_pref`, `med`, `import_rpki_deny_invalid`, `max_prefix`, `send_community_both`, `password`, timer overrides, and `multihop_ttl`. |

See `fixtures/soranet_pop/sjc01.json` for a fully populated example that
exercises dual-stack networks, BFD, and RPKI enforcement.

## Rendering an FRR Template

Use the xtask helper to turn the JSON descriptor into an FRR configuration:

```bash
cargo xtask soranet-pop-template \
  --input fixtures/soranet_pop/sjc01.json \
  --output artifacts/soranet_pop/sjc01.frr.conf
```

When `--output` is omitted the command writes to
`artifacts/soranet_pop/frr.conf`. The generator performs the following steps:

1. Validates that each neighbor references a known BFD profile (if present) and
   that IPv4/IPv6 addresses are syntactically correct.
2. Emits deterministic header boilerplate (`frr defaults datacenter`,
   hostname/log directives, etc.).
3. Defines every BFD profile and RPKI cache before generating the `router bgp`
   block.
4. Produces route-maps for import/export policy overrides. Local preference
   adjustments attach to `RM_<NEIGH>_IMPORT`, MED adjustments use
   `RM_<NEIGH>_EXPORT`, and `import_rpki_deny_invalid = true` injects a
   `match rpki invalid` deny stanza ahead of the permit rules so invalid routes
   never enter the RIB.
5. Activates address-family sections for IPv4/IPv6 only when prefixes are
   provided, keeping router configs minimal and deterministic.

All rendered configs end with a `! metadata:` line that records the PoP name and
neighbor count so audit tooling can fingerprint artefacts without scraping
comments.

## BFD & RPKI Guardrails

* **BFD:** The Stage A template uses a single `fast-default` profile (300 ms
  transmit/receive, multiplier 3); heavier PoPs can add per-neighbor profiles in
  the descriptor. The CLI enforces that neighbor references point at a defined
  profile, preventing typos from silently disabling liveness checks.
* **RPKI:** The RPKI block lists every RTR cache to be polled. Set
  `import_rpki_deny_invalid: true` on neighbors that require hard enforcement.
  The generator emits a deny clause (`match rpki invalid`) before the permit
  entry, matching the policy mandated by SNNet-15A.
* **Local preference & MED:** Use `local_pref` and `med` fields per neighbor to
  express uplink ordering. The helper attaches well-named route-maps and uses
  deterministic sequence numbers (`deny 5`, `permit 10`) so policy diffs stay
  easy to audit.

## Monitoring & Dashboards

No program in this repository exports BGP metrics. Boards and alerts stay empty
until the PoP operator maps the output of an FRR exporter to the names below, for
example with Prometheus recording rules. An alert on a metric that does not exist
never fires, so check each expression against the PoP's Prometheus first.

The PoP policy harness generates a board and alert rules for one descriptor. They
use `frr_bgp_neighbor_state`, `frr_bgp_prefixes_received_total`,
`frr_bgp_prefix_bestpath_localpref`, `frr_bgp_prefix_bestpath_med`,
`frr_bfd_sessions_up` and `frr_rpki_cache_state`.

The shared board `dashboards/grafana/soranet_bgp_policy.json` compares PoPs. It
uses these metrics, each with the labels `pop` and `neighbor`:

- `soranet_bgp_announcements_total`: prefixes announced or withdrawn.
- `soranet_bgp_rpki_invalid_total`: prefixes refused by the generated
  `match rpki invalid` rule.
- `soranet_bgp_local_pref_observed` and `soranet_bgp_med_observed`: values in
  effect on the router, for comparison with the descriptor.

The `BgpSessionFlap` alert of the generated gateway rules uses
`soranet_bgp_session_up`, which is 1 while a session is established.

## Additional Resources

- `deploy/soranet/frr/README.md` – summarized operator workflow and file layout.
- `fixtures/soranet_pop/sjc01.json` – canonical descriptor for CI/demos.
- `cargo xtask soranet-pop-template --help` – latest CLI synopsis.
