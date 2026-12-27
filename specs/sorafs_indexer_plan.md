---
title: Sora Network Indexer & Delegated Routing Plan
summary: SFM-1 local HTTP Routing V1 service, authority model, security bounds, and deployment work.
---

# Sora Network Indexer Plan

> The canonical SFM-1 authority join and cache are
> implemented in `sorafs_orchestrator`; Torii supplies one immutable finalized
> state view and serves the delegated-routing API. `GET /routing/v1/providers/{cid}` and
> `GET /routing/v1/peers/{peer_id}` expose the vendor-neutral HTTP Routing V1
> content and peer lookup shapes. The earlier provider-discovery endpoints
> remain available for advert ingestion and operator readback. Regional
> deployment, live traffic/SLA evidence, and generated-client publication are
> release operations still to be completed; they are not inferred from local
> tests.

## Authority model

The service does not maintain a second content-ownership database. Every
lookup derives a bounded snapshot from three existing authorities:

1. The committed pin registry must contain the requested content root in an
   `Approved` `PinManifestRecord`, effective at the current committed epoch.
2. A canonical capacity `ReplicationOrderV1` bound to that manifest must have
   a `Completed` ledger lifecycle. `Pending`, `Expired`, future-dated,
   record/payload-mismatched, retired-manifest, and non-canonical orders do not
   publish routes.
3. Each assigned provider must have a current `ProviderAdvertV1` in Torii's
   admission-bound advert cache. Normal ingestion already verifies the advert
   signature and council admission envelope and persists replay high-water
   marks. The routing handler rechecks the matching candidates under one
   certified admission view. It omits expired, absent or revoked admissions.
   It also omits verified grants that name a superseded council policy or a
   former owner after a governed transfer or removal.
   Failure to authenticate the evidence or exhaustion of the shared read
   budget returns an uncached error without a partial peer list.

Each completion anchor must match the certified chain at its precise height.
A ticket-bound supplemental order removes the failed original for that manifest,
even after the order expires. The spare becomes eligible only on completion.
A finally failed repair does not remove the provider by itself: the loss counts
once an authorized replacement order records it. Until then a client can still
be sent to that provider. It verifies every chunk and moves on to another copy.
Independent pins for the same CID retain their own grants. An answer carries
the latest exclusive retention deadline for each CID and provider pair. A peer
lookup uses the provider's latest live grant across content.

Torii authenticates the current block from Kura on cache hits and after
encoding. It checks the tip and the matching advert fingerprints again
after the worker returns. If a block or an advert arrived in between, the
handler computes the answer again, at most three times within the request
deadline. After that it returns `503` with a reason that names the state change.
Exhausted query capacity has its own `503` reason. The earliest of pin
retention, advert expiry and admission expiry bounds a response, even on an idle
chain.

This join prevents a valid advert from claiming content it was never assigned
and prevents a historical assignment from reviving a retired pin. The routing
view is reconstructed from committed state after restart, so it needs no
independent checkpoint. Durable anti-replay state remains in the existing
provider-advert cache, whose loader rejects corrupt, oversized, non-canonical,
unadmitted, and symlink-backed checkpoints.

A lookup needs two steps against one immutable certified view. The first lookup
after a block scans the registry without decoding any order and keeps an index:
the live pins of each CID that have a completed order, the orders of each live
pin, and the pins that each provider completed. Pending, retired and expired
pins take no room in it. The join itself then decodes and checks every order of
only the pins that this CID or provider names.

An inconsistent record refuses its own pin. Other pins of the same CID still
grant their routes, and other content is unaffected. When no pin of the
requested CID grants a route and at least one is inconsistent, the answer is
`503`, not an empty list.

The index is cached by the exact finalized height and raw block hash.
Each lookup authenticates its own view before it takes the cache lock, so
lookups at an unchanged tip do not wait for each other's disk reads.
Concurrent callers for one identity share a single rebuild. An older identity
is rejected without evicting the current entry, and a different hash at the
same height is treated as finalized-view equivocation. A newer identity
atomically replaces the preceding entry even when its bounded rebuild fails;
there is no last-known-good authority fallback. The index is sorted, so the
order of the registry scan does not affect it. Cache metrics expose only fixed
outcome labels for hit, rebuild, failure, eviction, stale rejection, and fork
rejection.

The scan covers the whole registry once for each new block that a lookup asks
about. An unoptimized build took 54 ms for 65,536 live pins, 230 ms for 262,144
and 943 ms for 1,000,000 (`measure_index_and_lookup_cost`). An optimized build has
not been measured. Near the registry limit these scans are the main cost of routing.
TODO: derive the index of a block from that of its parent and the block's own
registry changes.

## HTTP Routing V1 contract

The implementation follows the current
[Delegated Routing V1 HTTP API](https://specs.ipfs.tech/routing/http-routing-v1/)
for the content and peer GET operations:

- `GET /routing/v1/providers/{cid}` accepts a canonical SoraFS CIDv1 encoded
  as lowercase base32, base36, or base58btc multibase. Other layouts,
  including identity-multihash content CIDs, return `422`.
- `GET /routing/v1/peers/{peer_id}` accepts only the canonical lowercase
  base32 CIDv1 `libp2p-key` form. Legacy Base58btc, base36, uppercase, and
  otherwise non-canonical spellings return `422` without normalization.
- `filter-addrs` supports case-insensitive positive OR filters, `!` negative
  AND filters, and the special `unknown` value. Address filtering changes only
  `Addrs`; a record with no surviving address is omitted.
- `filter-protocols` performs a case-insensitive record match, including the
  special `unknown` value, while preserving the complete `Protocols` array in
  matching records.
- Duplicate parameters, duplicate case-folded terms, contradictory filters,
  unknown parameters, invalid characters, and over-limit queries return
  `422`. Unsupported response media types return `406`.
- Normal responses use `application/json` and the standard `Providers` or
  `Peers` wrapper. Explicit `Accept: application/x-ndjson` returns one peer
  record per line. JSON is capped at 100 records and NDJSON at 1,024 records.
- Every success is deterministically ordered by normalized peer ID, with
  sorted/deduplicated addresses and protocols. Responses include
  `Last-Modified`, `Vary: Accept` and public CORS headers. All responses
  carry `Cache-Control: no-store`, including empty results and errors.
  Errors omit request identifiers and filter payloads from logs.

Peer IDs are derived from the admitted advert's Ed25519 public key using the
canonical libp2p public-key protobuf and identity multihash. Reuse of one peer
key by different governed provider IDs is treated as equivocation and fails
closed rather than merging ownership.

## Resource and corruption bounds

The index holds at most 8,388,608 rows of up to 72 bytes. A live pin uses one
row, one row for each of its orders and one for each completed copy, so the
default registry limit of 1,000,000 pins fits with three copies each. Above the
limit every lookup returns `503`. One lookup joins at most 1,024 pins, those
with the latest retention first. Only pins with a completed order count, so
pinning popular content again cannot hide the existing copies. One pin may have
at most 4,096 orders with 16 MiB of payload together, and one payload at most
1 MiB.
Adverts with more than 32 endpoints, path identifiers above 256 bytes, raw
queries above 2 KiB, and filter/Accept fan-out above their fixed limits are also
rejected. Replication payloads are decoded under Norito allocation/depth
limits, structurally validated, re-encoded, and byte-compared before their
assignments enter the index.

The implementation deliberately skips unsafe endpoint strings rather than
turning them into connectable multiaddrs. A still-authorized peer with no safe
address is represented with an empty `Addrs` array, as allowed by HTTP Routing
V1, and is returned only when address filtering permits `unknown`.

## Validation

Focused tests cover:

- malformed, oversized, non-canonical, and identity-multihash content IDs;
- all supported peer-ID encodings, overlong varints, malformed hashes, and
  oversized identities;
- duplicate/encoded-duplicate parameters, filter case bypasses, contradictory
  and oversized filters, and host-value/protocol confusion;
- positive, negative, mixed, and `unknown` address/protocol filtering;
- pending/expired orders, pending/retired/future pins, future completion,
  corrupt/oversized/non-canonical order payloads, exact replay, and identity
  equivocation;
- concurrent single-flight rebuilding, monotonic stale rejection, same-height
  fork rejection, newer failure replacement without fallback, bounded
  eviction, and identical indexes for any scan order;
- history that takes no index space, inconsistent records that refuse only
  their own pin, and lookups that read only the orders they need;
- expired/missing/unassigned adverts, unsafe endpoints, deterministic ordering,
  result caps, JSON/NDJSON negotiation, cache headers, and payload-safe errors.

## Remaining deployment work

Local implementation does not prove production deployment. SFM-1 remains open
for the following operational evidence:

1. Publish regenerated OpenAPI and SDK artifacts containing both routes and
   pass their cross-language fixture guards.
2. Deploy at least two independently operated regional Torii gateways, replay
   the same committed pin/order state, and prove byte-identical sorted lookup
   results under advert rotation and revocation.
3. Capture signed load, latency, cache, error-rate, failover, and stale-advert
   evidence under the production readiness envelope. Exercise malformed-query
   floods and provider-key equivocation without leaking request payloads.
4. Complete external review of the authority join, peer-ID derivation, cache
   policy, CORS exposure, and regional incident/runbook procedures before the
   production gate can become green.
