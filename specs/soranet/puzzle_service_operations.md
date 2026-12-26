# Puzzle Service Operations Guide

The `soranet-puzzle-service` daemon (`tools/soranet-puzzle-service/`) issues
Argon2-backed admission tickets that mirror the relay’s `pow.puzzle.*` policy
and, when configured, brokers ML-DSA admission tokens on behalf of edge relays.
The first release uses one static configured difficulty; the retired
`adaptive` key is rejected as unknown so the issuer and verifier cannot drift
while tickets are in flight.
It exposes five HTTP endpoints:

- `GET /healthz` – liveness probe.
- `GET /v1/puzzle/config` – returns the effective PoW/puzzle parameters pulled
  from the relay JSON (`handshake.descriptor_commit_hex`, `pow.*`).
  The response also echoes the PoW revocation store capacity/TTL so operators
  can validate the shared replay cache settings. This unauthenticated metadata
  route neither exposes revocation IDs nor reads or refreshes their file.
- `POST /v1/puzzle/mint` – mints an Argon2 ticket. The JSON body must contain
  `"transcript_hash_hex"` with exactly 32 non-zero bytes and may contain a
  `"ttl_secs"` override:
  `{ "transcript_hash_hex": "<32-byte hex>", "ttl_secs": <u64> }`.
  The service clamps TTL overrides to the policy window and returns a
  single `credential_b64` tagged by `credential_kind` (`raw` or `signed`). It
  returns a canonical ML-DSA envelope over the Argon2 ticket plus its replay
  fingerprint when signing keys are configured. Every returned puzzle
  credential uses Argon2; signing wraps that exact ticket and never selects a
  second work mode. The response schema is
  `{ "credential_kind": "raw" | "signed", "credential_b64": "<base64>",
  "signed_ticket_fingerprint_hex": "<conditional 32-byte hex>", "difficulty": <u8>,
  "ttl_secs": <u64>, "expires_at": <u64> }`; the fingerprint is absent or null
  for raw credentials and required for signed credentials.
- `GET /v1/token/config` – when `pow.token.enabled = true`, returns the active
  admission-token policy (issuer fingerprint, TTL/clock-skew bounds, relay ID,
  and the merged revocation set).
- `POST /v1/token/mint` – mints an ML-DSA admission token bound to the supplied
  resume hash; the request body accepts
  `{ "transcript_hash_hex": "...", "ttl_secs": <u64> }`. All token flag bits
  are reserved in v1 and the service always mints them as zero without exposing
  a request or response `flags` field.

`POST /v1/puzzle/mint`, `GET /v1/token/config`, and
`POST /v1/token/mint` require `Authorization: Bearer <token>`, where the token is
loaded from the mandatory private `--mint-auth-token-path` file. The service
accepts only loopback listeners because this HTTP hop is plaintext; terminate
TLS and any remote client authentication at a local proxy. The token minting
endpoint assigns `issued_at` from the service clock and never accepts a
caller-supplied issuance timestamp. Protected responses send
`Cache-Control: no-store` and `Pragma: no-cache` so proxies do not retain minted
credentials or token-policy output. Serialized mint-response allocations retain
a zeroizing owner until the HTTP body and every backing-buffer clone are
released, and credential-bearing response Debug output is redacted. Relay identity is taken only from the
verified SRCv2 certificate, whose descriptor commitment must match
`handshake.descriptor_commit_hex`; do not mount the relay's private descriptor
manifest into this service.

At most four protected mint requests may run concurrently. A disconnected
client does not release its permit while non-cancellable Argon2 or ML-DSA work
continues. Public metadata uses a non-blocking issuer lookup and fails fast if a
mint owns the issuer; the protected revocation summary performs mutex waiting,
file refresh, and parsing on the blocking pool rather than a Tokio reactor.

Tickets produced by the service are verified in the
`volumetric_dos_soak_preserves_puzzle_and_latency_slo`
integration test, which also exercises relay throttles during volumetric DoS
scenarios.

The JavaScript SDK exposes a lightweight client (`SoranetPuzzleClient`) that
wraps these endpoints with typed DTOs and timeout/header handling so operators
and automation do not need bespoke HTTP glue (see
`javascript/iroha_js/README.md` for usage examples). Its
`mintPuzzleTicket(transcriptHashHex, options)` API requires the same non-zero
32-byte binding before it sends a request.

## Configuring token issuance

Set the relay JSON fields under `pow.token.*` (see
`tools/soranet-relay/deploy/config/relay.entry.json` for an example) to enable
ML-DSA tokens. At minimum provide the issuer public key and optional
revocation list:

```json
"pow": {
  "token": {
    "enabled": true,
    "issuer_public_key_hex": "<ML-DSA-44 public key>",
    "replay_store_capacity": 8192,
    "replay_store_path": "/var/lib/soranet-relay/token_replays.norito",
    "revocation_list_hex": [],
    "revocation_list_path": "/etc/soranet/relay/token_revocations.json"
  }
}
```

The replay store enforces single-use admission tokens with a bounded capacity
and retains each record through the token's late clock-skew allowance.
`AdmissionTokenVerifier` requires that store at construction; there is no
storeless verification mode. Its
admissible retention window is derived from
`max_ttl_secs + 2 * clock_skew_secs`, covering both early and late skew edges,
so replay retention cannot undercut a token the verifier still accepts. The
relay always persists consumed `token_id_hex` entries at `replay_store_path`
and reloads them on restart. Active entries are never evicted: a full store
rejects new token admissions until records expire. A process-lifetime
exclusive sidecar lock makes a second ledger owner fail startup instead of
forking consumption state.
Empty, malformed, over-TTL, or over-capacity snapshots fail startup rather
than silently discarding replay history. Keep the TTL bound aligned with
`max_ttl_secs`, place the snapshot on durable storage, and size the capacity
to cover the expected client burst for the configured retention window. The
first-release capacity ceiling is 65,536 entries. Snapshot reads are capped
from the configured capacity before decoding, reject symbolic links/reparse
points and path replacement, and apply explicit Norito element and allocation
budgets before allocating replay maps.
Relay metrics expose `soranet_token_verify_total{issuer,relay,outcome}` counters
for acceptance, replay, expiry/TTL, mismatch, revocation, and store failures so
dashboards can alert on replay spikes or issuer/relay mismatches.

The puzzle service and the relay both follow the Norito JSON revocation file at
runtime. The file must exist; without revocations it contains `[]`. While it is
missing or invalid, the service mints no tokens and the relay accepts none. Use the `soranet-admission-token` CLI
(`cargo run -p soranet-relay --features dev-tools --bin soranet_admission_token`) to mint and inspect
tokens offline, append `token_id_hex` entries to the revocation file, and audit
existing credentials before pushing updates to production.

`revoke` extends an existing list only. If the file is missing or empty, the command
fails: check the path, and restore a lost list with every token that is still revoked.
A new list with only the latest entry would make the other tokens valid again.

The file holds at most 8,192 entries, and they do not expire. A revocation is
needed until the token itself expires. A token of the puzzle service expires at most
`max_ttl_secs` after its mint. A token that was minted ahead with `--issued-at`
expires at its own `expires_at`, which can be much later. When the latest of these
times plus `clock_skew_secs` has passed for all entries, write `[]` to the file by
an atomic replacement that keeps its owner, group and mode. Do this well before
the file is full, because a full file refuses an urgent revocation.

Pass the issuer secret key to the puzzle service via the CLI flags:

```bash
cargo run -p soranet-puzzle-service -- \
  --config /etc/soranet/relay/relay.json \
  --mint-auth-token-path /etc/soranet/relay/puzzle_mint_auth.token \
  --token-secret-path /etc/soranet/relay/token_issuer_secret.hex \
  --token-revocation-file /etc/soranet/relay/token_revocations.json \
  --token-revocation-refresh-secs 60
```

Create both credential files with mode `0600` and grant access only to the
service account. The relay verifier schema contains no issuer-private-key field;
the puzzle service accepts that key only through `--token-secret-path`, so it
cannot leak through process arguments or distributed relay configuration. Secret
key files contain exactly the lowercase hex encoding, with no newline or other
whitespace and no all-zero placeholder. Startup derives the public key from the
secret and rejects a mismatch with `pow.token.issuer_public_key_hex` before
serving requests. The
revocation file watcher keeps
`/v1/token/config` current; coordinate updates with the
`soranet-admission-token revoke` command to avoid lagging revocation state.

## Signed-ticket revocation store

Accepted puzzle/PoW tickets are consumed in a Norito replay snapshot on disk.
The store keys both signed and unsigned presentations by the same
domain-separated BLAKE3 fingerprint of the fixed 74-byte underlying Ticket.
The Ticket already commits to descriptor, relay, and transcript, so randomized
re-signing cannot create a fresh replay identity. Configure
`network.soranet_handshake.pow.{revocation_store_capacity,revocation_store_ttl_secs,revocation_store_path}`
for nodes, or the equivalent top-level `pow.*` fields for the standalone relay.
Place the snapshot on durable storage, keep the directory writable by the relay
user, and size the TTL/capacity to cover the longest accepted ticket lifetime
and peak issuance rate. Active entries are never evicted: a full store rejects
new handshakes until records expire. An attacker who solves
`revocation_store_capacity / max_future_skew_secs` puzzles per second can therefore
shut out every puzzle client. The relay's defaults, 65,536 tickets and 300 seconds, put
that rate at 218. The relay accepts at most 900 seconds; a longer lifetime or a smaller
store lowers the rate. Nodes have the same defaults. A missing snapshot starts as an empty
persistent store at the configured path; an unreadable or malformed snapshot
fails startup instead of silently discarding consumption history. Capacity is
hard-limited to 65,536 entries in the first release. The loader admits only a
stable direct regular file within the capacity-derived byte envelope and uses
explicit Norito decode and allocation limits; persistence streams through the
same envelope without retaining a second encoded snapshot buffer.
Telemetry exposes `soranet_privacy_pow_rejects_total{reason}` with `relay_mismatch`,
`replay`, and `store_error` reason labels so dashboards can distinguish cross-relay
presentation from genuine replay attempts and correlate spikes with store errors or relay
ID rotation. Alert on sustained `store_error` spikes; they usually indicate an
unwritable snapshot path, exhausted capacity, or corruption. A persistence
error on live traffic rejects the handshake; address the underlying filesystem
issue. The store drops expired entries by itself. `revocation_store_ttl_secs` must
be at least `max_future_skew_secs`, or the relay does not start.
Set `pow.signed_ticket_public_key_hex` in the relay JSON to advertise the ML-DSA-44 public
key used to verify signed Argon2 tickets; the `/v1/puzzle/config` endpoint now echoes both the
public key and its BLAKE3 fingerprint (`signed_ticket_public_key_fingerprint_hex`) so clients
can pin the verifier key. The standalone relay validates signed tickets against
the relay ID and transcript bindings, applies the configured Argon2 timing and
work policy, and consumes the underlying ticket identity in the shared
revocation store. Relays with a configured signed-ticket verifier key reject
raw 74-byte tickets; raw tickets are only accepted by relays that do not
configure a signed-ticket verifier key. This optional signed-envelope policy
belongs to the standalone SoraNet relay; the direct Iroha P2P handshake accepts
the mandatory raw Argon2 ticket format.
For both raw and signed tickets, the 32-byte `client_nonce` field carries the
domain-separated commitment to the exact descriptor, relay ID, and admission
transcript. Relays compare it in constant time before Argon2 work, so a wrong
relay or transcript fails deterministically rather than with the puzzle's
probabilistic false-accept rate.
Pass the signer secret via the private `--signed-ticket-secret-path` file when
launching the puzzle service; startup rejects mismatched keypairs if the secret does not
validate against `pow.signed_ticket_public_key_hex`, and rejects a verifier key
without both an Argon2 policy and signer secret. The same exact lowercase-hex,
no-whitespace file rule applies. `POST /v1/puzzle/mint` returns one
Norito-encoded `credential_b64`; `credential_kind` is `signed` when the keypair
is configured and `raw` otherwise. Signed responses also include
`signed_ticket_fingerprint_hex` so clients can pin the replay fingerprint. The
client does not select this mode per request.
The p2p handshake path records every accepted PoW ticket into its bounded durable
Norito snapshot and rejects handshakes while that replay ledger is unavailable.

## Key rotation playbook

1. **Collect the new descriptor commit.** Governance publishes the relay
   descriptor commit in the directory bundle. Copy the hex string into
   `handshake.descriptor_commit_hex` inside the relay JSON configuration shared
   with the puzzle service.
2. **Review puzzle policy bounds.** Confirm the updated
   `pow.puzzle.{memory_kib,time_cost,lanes}` values align with the release
   plan. Operators should keep the Argon2 configuration deterministic across
   relays (minimum 4 MiB memory, 1 ≤ lanes ≤ 16).
3. **Stage the restart.** Restart the service once governance
   announces the rotation cutover. The service has no hot-reload support; a
   restart is required to pick up the new descriptor commit.
4. **Validate.** Issue a ticket via `POST /v1/puzzle/mint` with a fresh,
   non-zero `transcript_hash_hex` and confirm the
   returned `difficulty` and `expires_at` match the new policy. The soak report
   (`specs/soranet/reports/pow_resilience.md`) captures expected latency
   bounds for reference. When tokens are enabled, fetch `/v1/token/config` to
   ensure the advertised issuer fingerprint and revocation count match the
   expected values.

## Emergency hardening procedure

1. Use a non-zero `pow.difficulty` and configure the Argon2 cost parameters.
   First-release configuration has no admission or puzzle enable toggle, and
   stale toggle fields are rejected.
2. Enforce `pow.emergency` entries to reject stale descriptors while the service
   is degraded.
3. Restart both the relay and the puzzle service after cost or emergency-list
   changes.
4. Monitor `soranet_handshake_pow_difficulty` to ensure the advertised policy
   matches the expected Argon2-backed value, and verify `/v1/puzzle/config` reports
   the active puzzle parameters.

## Monitoring and alerting

- **Verification cost:** Track the mean of `sn16_puzzle_verify_seconds`
  (`_sum` divided by `_count`). The relay exports no handshake latency. The
  [soak test](reports/pow_resilience.md) provides calibration data for guard
  throttles.
- **Quota pressure:** `soranet_abuse_remote_cooldowns` and
  `soranet_handshake_throttled_remote_quota_total` show networks under a penalty of
  `pow.quotas`. `soranet_guard_capacity_report.py` suggests looser limits for circuits
  and cooldowns only while there are none.
- **Puzzle alignment:** `soranet_handshake_pow_difficulty` must match the static
  difficulty returned by `/v1/puzzle/config`. Divergence means the issuer and
  relay loaded different configuration and should fail deployment readiness.
- **Token readiness:** Alert if `/v1/token/config` drops to `enabled = false`
  unexpectedly or if its revocation count differs from the file. Operators
  should add a token to the Norito revocation file via the CLI when it is
  withdrawn before it expires.
- **Token outcomes:** Track `soranet_token_verify_total{issuer,relay,outcome}`.
  Sustained increases in `outcome=replay|ttl_exceeded|store_error|issuer_mismatch`
  indicate token reuse, clock skew, or misconfiguration; page when replay/error
  counts exceed baseline.
- **Service health:** Probe `/healthz` in the usual liveness cadence and alert
  if `/v1/puzzle/mint` returns HTTP 500 responses (indicates Argon2 parameter
  mismatch or RNG failures). Token minting errors surface through HTTP 4xx/5xx
  responses on `/v1/token/mint`; treat repeated failures as a paging condition.

## Compliance and audit logging

Relays emit structured `handshake` events that include throttle reasons and
cooldown durations. Ensure the compliance pipeline described in
`specs/soranet/relay_audit_pipeline.md` ingests these logs so puzzle
policy changes remain auditable. Archive the minted puzzle-ticket samples and
the Norito configuration snapshot with the rollout ticket for future audits.
Admission tokens minted ahead of maintenance windows
should be tracked with their `token_id_hex` and `expires_at` values. Add one to the
revocation file when it must not be used any more. An expired token needs no entry.
