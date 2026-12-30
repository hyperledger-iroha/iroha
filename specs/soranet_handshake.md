# SoraNet Handshake & Salt Rotation Draft

This document captures the initial outline for the SoraNet anonymous networking
handshake (roadmap items SNNet-1a/1b/1c). It exists as a living skeleton until
the full RFC is authored.

## Decision Summary (WG Resolution — Feb 2026)

- **Transport:** QUIC transport with embedded Noise XX handshake carrying
  ML-KEM-768 (mandatory) and ML-KEM-1024 (optional) client key shares. Classical
  clients that omit ML-KEM are rejected with a downgrade log entry.
- **Signatures:** Dual Dilithium3 (primary) and Ed25519 (witness) signatures are
  required on salt announcements, relay descriptors, and consensus bundles.
- **Capability TLV registry:** Type codes finalised: `0x0101 snnet.pqkem`,
  `0x0102 snnet.pqsig`, `0x0103 snnet.transcript_commit`,
  `0x0104 snnet.suite_list`, `0x0201 snnet.role`, `0x0202 snnet.padding`, and
  `0x0203 snnet.constant_rate`. GREASE space `0x7F00–0x7FFF` is reserved for
  ossification resistance; other unknown type codes are rejected.
- **Salt governance:** Daily SaltAnnouncementV1 rotations signed by the Salt
  Council (3-of-5 Dilithium3 multisig plus Ed25519 witness). Emergency rotations
  require an incident ticket reference in `notes`.
- **Padding policy** — The gated strict mux uses 1,024-byte DATAGRAM cells.
  Best-effort cover leaves application streams variable in size and timing.
- **Telemetry** — The signed hourly report below is a proposal. See the
  [relay release rules](soranet/reports/privacy_metrics_dp.md) for implemented
  health metrics and their privacy limits.

## Scope

- Define the transport handshake between SoraNet clients and relays (entry,
  middle, exit) with transcript binding and downgrade protection.
- Capture the daily salt rotation procedure used for blinded content IDs and
  error recovery during missed rotations.
- Describe the capability TLV surface advertised by relays/clients to
  negotiate PQ KEM/signature support and future extension points.

## Implementation

- The deterministic handshake simulation, salt tooling, and telemetry builders now live
  in `iroha_crypto::soranet::handshake`. The `soranet-handshake-harness` crate
  re-exports those helpers so runtime components, fixture generation, and SDK tests share
  one implementation.
- `iroha_p2p` drives its outbound and inbound QUIC/TCP handshakes through the same
  module (`build_client_hello`, `process_client_hello`, and
  `client_handle_relay_hello`), so the transport derives the exact transcript
  hash, ML-KEM shared secret, and telemetry payloads published in the fixtures.
## Handshake Message Flow

### Transcript Hashing (Draft)

Regardless of the transport decision, the handshake MUST bind the following
fields into a transcript hash `T`:

1. Relay descriptor hash (`H(desc)`)
2. Client nonce `Nc`
3. Relay nonce `Nr`
4. Serialized capability TLV vector (`caps`) — including GREASE placeholders
5. Negotiated PQ KEM/sig identifiers
6. Any resumed session ticket hash (for 0-RTT resumptions)

Recommended construction:

```text
T = SHA3-256(
    domain_sep || H(desc) || Nc || Nr || len(caps)||caps || kem_id || sig_id || resume_hash
)
```

The two-flight suites use the three contributory X25519 terms from the Noise XX
schedule. With client ephemeral/static secrets `e_c`/`s_c` and relay
ephemeral/static secrets `e_r`/`s_r`, both peers compute these values in the
listed order and abort if any result is all zero:

```text
ee = X25519(e_c, public(e_r))
es = X25519(e_c, public(s_r))
se = X25519(s_c, public(e_r))
```

`LP64(x)` below means `len(x):u64be || x`. The common HKDF input starts with
`LP64("soranet.session-key.ikm.v1") ||
LP64("soranet.handshake.x25519.xx.v1") || LP64(ee) || LP64(es) || LP64(se)`.
NK2 appends `LP64(primary_shared) || LP64(T)`. NK3 appends
`LP64(dual_mix) || LP64(primary_shared) || LP64(forward_shared) || LP64(T)`.
HKDF-SHA3-256 extracts with salt `T` and expands with the negotiated suite's
`soranet.handshake.nk{2,3}.session.v1` label. Consequently neither an ML-KEM
secret nor the X25519 schedule can be omitted without changing the session key.

Classical-only initiators (missing ML-KEM-768 share) MUST abort prior to key
derivation and increment the `downgrade_attempts` metric.

The handshake between a SoraNet client (C) and an entry relay (R) proceeds over
QUIC using one of the required first-release two-flight suites,
`nk2.hybrid.v1` or `nk3.pq_forward_secure.v1`. Clients MUST offer ML-KEM-768
key shares (and MAY additionally advertise ML-KEM-512 or ML-KEM-1024); relays
expose the same capabilities and reject classical-only initiators. The retired
Noise XX/three-flight transcript is not accepted. The flow below records the
normative sequence.

1. **Descriptor fetch**
   - Client retrieves the relay microdescriptor (signed by the directory
     authority) containing relay identity key, supported capability TLVs and
     current salt epoch pointer.
   - Operators provision a private `RelayDescriptorManifestV1` JSON document
     for the relay. It carries the private Ed25519 identity seed as
     `identity.ed25519_private_key_hex` and the raw ML-DSA-65 private key as
     `identity.mldsa65_private_key_hex`; relays reference it via
     `handshake.descriptor_manifest_path`. The handshake configuration schema
     contains no inline identity-private-key field, so private material cannot
     enter distributed relay configuration. Operators inject the manifest only
     as a runtime secret. The manifest must be a direct regular file with no
     group or other Unix permissions. Startup fails if it is unsafe, departs
     from the exact version-1 schema, or contains an aliased, uppercase,
     all-zero, malformed, or certificate-mismatched signing identity. Static
     ML-KEM private or public fields are rejected as unknown: NK2 and NK3
     encapsulate only to the KEM public shares supplied by the client for that
     handshake, so the relay has no persistent handshake KEM key pair.
2. **ClientHello / Noise Initiate**
   - Client sends a random nonce, supported capability TLVs, and padded
     extensions, including the mandatory ML-KEM-768 public share.
3. **ServerHello / Noise Respond**
   - Relay responds with its own nonce, selected capabilities, certificate or
     static Noise key, and PQ confirmation. Transcript binding includes all
     TLVs hashed into the handshake secret to prevent downgrade.
4. **Handshake completion**
   - Both sides derive traffic keys using a dual-KDF: `K = HKDF(classical_inputs
     ∥ pq_inputs, context=transcript_hash)`. Until PQ inputs are mandatory the
     relay must reject mismatched TLVs when the client advertised capabilities
     the relay cannot fulfill.
5. **Application record keys**
   - QUIC/TLS remains the outer transport, but application bytes after the
     handshake MUST use the `SNR1` ChaCha20-Poly1305 record layer derived from
     `K`. HKDF separates client-to-relay from relay-to-client keys and separates
     every QUIC stream by initiator, directionality, and stream index. A stream
     context may be derived only once per session; first-release implementations
     transfer the non-clone negotiated session key into exactly one record-layer
     root and fail closed after 65,536 distinct contexts so nonce-reuse tracking
     is bounded.
   - The authenticated 16-byte header is
     `"SNR1" || sequence:u64be || plaintext_len:u32be`. On ordinary streams, sequences
     are contiguous from zero, plaintext is limited to 1..=64 KiB per record, and receivers fail
     closed before releasing plaintext on any framing, order, or tag error.
     Zero-length records are invalid because they make no application progress
     and could otherwise monopolize an async reader with authenticated work.
     The 32-byte key is
     `HKDF-SHA-256(salt="iroha.soranet.record.hkdf-sha256.v1", IKM=K)`
     expanded with
     `"iroha.soranet.record.chacha20poly1305.key.v1" || direction:u8 ||
     initiator:u8 || stream_kind:u8 || stream_index:u64be`. Direction uses
     `0=client-to-relay, 1=relay-to-client`; initiator uses
     `0=QUIC-client, 1=QUIC-server`; stream kind uses
     `0=bidirectional, 1=unidirectional`; stream index is the QUIC stream number
     with its two type bits removed. The nonce is
     `0x00000000 || sequence:u64be`. The gated strict DATAGRAM mux reserves
     the client-initiated bidirectional context with index `u64::MAX`, outside
     the QUIC stream range. Only that context uses a bounded replay window.
     This inner layer is mandatory: TLS alone must not replace it because TLS
     does not consume the negotiated hybrid secret.
   - Relay QUIC endpoints issue no TLS resumption tickets, which would link the
     connections of one client. They reject TLS 0-RTT, and first-release clients must not
     offer it. Authentication, replay-ledger admission, and hybrid key
     derivation therefore finish before any application stream is processed.
There is no further message. The relay's signed response completes the
handshake, and a relay knows no salt epoch.

Every first-release client prepends an Argon2-backed `PowTicketV1` credential to
the Noise stream before transmitting `ClientHello`. Relays verify the credential
against the configured Argon2 policy before processing the hello:

```norito
struct PowTicketV1 {
    version: u8,
    difficulty: u8,
    expires_at: u64,
    client_nonce: [u8; 32],
    solution: [u8; 32],
}
```

The fixed-width `client_nonce` slot carries an exact binding commitment rather
than caller-selected randomness:

```text
BLAKE3("soranet.pow.ticket_binding.v1"
       || u64be(len(descriptor_commit)) || descriptor_commit
       || u64be(len(relay_id))          || relay_id
       || u64be(len(transcript_hash))   || transcript_hash)
```

For general relay admission, `transcript_hash` is
`BLAKE3("soranet.pow.admission_transcript.v1" || u64be(len(hello)) || hello)`.
The hello bytes include the resume field when present and exclude the outer
length prefix. The [private-read profile](soranet/private_reads.md#circuit-protocol)
derives a service-specific commitment from this hash.

Relays compare that commitment in constant time before performing proof work,
then derive the challenge as
`BLAKE3("soranet.pow.challenge.v1" ∥ descriptor_commit ∥ relay_id ∥
transcript_hash ∥ client_nonce ∥ expires_at)`. The solution digest must
have the required number of leading zero bits. Tickets must not be excessively
far in the future and must remain valid for the configured TTL window; relays
abort with a downgrade alert if the ticket is missing or invalid.

### Relay admission and shared addresses

The production QUIC startup and strict constant-rate gates remain closed.
The relay component enforces these bounds on its dormant transport path.

- **Before TLS.** An unvalidated QUIC address receives Retry. The relay retains
  at most 64 pending handshake slots, including at most
  `min(16, congestion.max_circuits_per_client)` per validated client network.
  A client network is one IPv4 address or one IPv6 /64 network, because an IPv6
  host usually controls a whole /64. Every per-client limit of the relay counts
  client networks. Changing the UDP port or using an IPv4-mapped IPv6 address
  leaves that identity unchanged. Clients behind one NAT or in one /64 share
  this allowance. At either
  slot limit the relay refuses new arrivals without spawning a task. A slot stays owned
  through durable replay checks and circuit registration, and cancellation
  releases it. QUIC migration remains disabled.
- **Before application admission.** QUIC advertises one concurrent bidirectional
  stream, zero unidirectional streams and 131,074 bytes of connection receive
  credit, enough for two maximum-size length-prefixed frames. This limits
  outstanding data and does not establish an exact memory bound. The server
  checks negotiated ALPN and SNI before reading credentials. Frame storage
  is scrubbed on drop, including short reads and cancellation. Two process-wide
  blocking workers at most can hold puzzle or token verification, replay
  persistence for those credentials, ML-KEM and relay signing. Further
  handshakes wait for a worker in the order of arrival. The pending slots bound
  that queue, and the 30-second deadline of the whole handshake bounds the wait.
  The worker retains its permit even when the waiting task is cancelled. Only a registered
  ordinary circuit receives the larger 4 MiB connection window and concurrent
  stream allowances of 32 bidirectional and 8 unidirectional streams.

- **What these limits do not stop.** They bound the relay's resources and the
  share of one network. The quota table holds at most `pow.quotas.max_entries`
  networks. When it is full, an unknown network is admitted without a quota and
  counted in `soranet_handshake_untracked_remote_total`; otherwise one IPv6 /48,
  which has 65,536 /64 networks, could lock everybody else out. An attacker with many networks can still take the
  pending slots or keep both workers busy with invalid tickets, because the
  relay must run Argon2 once to refuse a well-formed ticket. New circuits are
  then slow or refused. Established circuits are unaffected.

- **Static difficulty.** The issuer and verifier use the same configured
  `pow.difficulty` for the lifetime of the process. The first-release schema has
  no adaptive controller; an `adaptive` key is rejected as unknown so stale
  configurations cannot cause issuer/verifier drift. Operators can monitor the
  requirement via the `soranet_handshake_pow_difficulty{mode=…}` Prometheus gauge.
- **Per-hop quotas.** Each validated attempt with a pending slot is checked
  before TLS acceptance. TLS failures and timeouts consume the same quota
  as application handshakes. Handshake bursts per client network are capped (`pow.quotas`), with optional
  hop-specific overrides exposed via `pow.quotas_per_mode` so entry, middle, and exit relays
  can enforce independent ceilings. The relay-static descriptor cannot isolate unauthenticated
  clients, so the schema has no descriptor quota. Exhausting a remote quota increments its
  Prometheus counter, updates the live cooldown gauge, and records a compliance log entry
  including a structured `throttle` payload that captures the enforced scope, cooldown, burst
  limit, and observation window. A burst overrun lasts through the later of
  the fixed window boundary and the configured cooldown. A slowloris penalty
  preserves previously used burst capacity. A zero burst disables ordinary
  burst accounting only. The separate congestion cooldown runs from the last
  reservation. Rejected retries cannot extend that interval for NAT peers.
- **Emergency throttles.** Directory consensus can ship an emergency throttle list via
  `pow.emergency`. The relay periodically reloads the file (or inline `descriptor_commit_hex`
  list) and rejects handshakes whose descriptor commitments appear in the set. These events
  increment `soranet_handshake_throttled_emergency_total`, emit privacy telemetry via
  `soranet_privacy_throttles_total{scope="emergency"}`, and record `scope="emergency_consensus"`
  compliance entries so operators can correlate throttles with governance directives.
  The configuration accepts an optional `file_path` pointing to a Norito JSON document with
  `descriptor_commit_hex` (array) and optional `cooldown_secs`; the relay merges the file with
  any statically configured entries and refreshes the set every `refresh_secs`. A document
  without `cooldown_secs` uses the configured cooldown. A document that cannot be read at a
  refresh, or that has one invalid entry, leaves the last policy in force. At startup, it is
  an error.
- **Slowloris detection.** Clients that repeatedly time out or take longer than
  `pow.slowloris.max_handshake_millis` accrue penalty points. Hitting the threshold applies
  the same throttle path so padding/congestion resources are not tied up by intentionally
  slow peers. Time that the relay itself spends on puzzle verification or replay records is
  not counted against the client. The detector retains only active non-zero scores, reclaims them at the
  observation-window boundary, and uses the mode-effective `pow.quotas.max_entries` ceiling;
  fast first-time outcomes never allocate detector state. Fast invalid
  credentials cannot clear earlier timeout scores.
- **Credential replay.** Replay consumption is keyed only by the verified PoW ticket,
  signed puzzle ticket, admission-token, or VPN helper-ticket identity and uses the
  corresponding bounded durable store. The schema has no descriptor replay filter; stale
  `pow.replay_filter` input is rejected as an unknown field.

The bounded thresholds are configurable in the relay JSON (`pow.quotas`,
`pow.quotas_per_mode`, `pow.slowloris`) so deployments can tune the policy to
their client population without changing ticket difficulty at runtime.

### Argon2 Puzzle Service (SNNet-6a)

SNNet-16D ships one mandatory first-release admission policy: the Argon2 puzzle
gate is always present and the default difficulty is `6`. The schema has no
admission or puzzle enable toggle. Difficulty zero is rejected because
it would make the relay pay the Argon2 verification cost without requiring
client work. The relay verifies the incoming
ticket by hashing the client solution against the descriptor commitment with
Argon2id. Tickets retain the exact same on-wire layout
(version/difficulty/expiry/nonces), whether carried directly or inside a signed-ticket envelope.

- **Parameters.** Operators control the Argon2 cost factors via
  `pow.puzzle.memory_kib` (RAM in KiB), `pow.puzzle.time_cost` (iterations), and
  `pow.puzzle.lanes` (parallelism). `pow.difficulty` is the single static work
  factor shared by the issuer and every verifier.
- **TTL enforcement.** Puzzle tickets reuse the existing `pow` `min_ticket_ttl_secs`
  and `max_future_skew_secs` bounds. Verification rejects expired tickets, TTLs that
  fall below the policy minimum, or expiry windows that exceed the allowed skew.
  Minting re-anchors the expiry-bound challenge before every Argon2 candidate,
  checks the clock and remaining lifetime after that candidate, and never extends
  an expiry after solving. The target mint TTL must exceed the minimum remaining
  TTL and stay within the maximum future-skew corridor.
- **Issuance service.** The `tools/soranet-puzzle-service` daemon exposes Norito JSON
  endpoints at `/v1/puzzle/config` and `/v1/puzzle/mint`, allowing edge relays to delegate
  ticket minting. Config responses surface the active difficulty and TTL bounds, while
  protected mint requests accept an optional `ttl_secs` override and return exactly one
  base64-encoded Argon2 credential with expiry metadata. When an ML-DSA verifier key is
  configured, the response is the canonical signed envelope and raw tickets are rejected.
  A `/healthz` endpoint publishes readiness for relay supervisors.
- **Telemetry.** The relay exports Prometheus counters for negotiated handshakes
  (`sn16_handshake_mode_total`), downgrade reasons (`sn16_handshake_downgrade_total` –
  reported as deterministic snake-case slugs such as `suite_no_overlap` or
  `relay_suite_list_missing`), transferred bytes (`sn16_handshake_bytes_total`), and a
  summary pair for Argon2 verification time
  (`sn16_puzzle_verify_seconds_sum`/`_count`). These feed the Grafana
  “SoraNet SNNet-16 Handshake Observability” board and the Alertmanager rules
  covering mixed-mode detection, downgrade surges, and slow puzzle verification.

#### Dashboards & Alerts

- **Grafana dashboard.** The `dashboards/grafana/soranet_sn16_handshake.json` board
  visualises handshake suite mix, downgrade reasons, byte volume, and puzzle
  verification latency with a 5-minute lookback. Operators can filter by relay
  mode to correlate PQ rollout stages with observed behaviour.
- **Alerting.** Prometheus rules in `dashboards/alerts/soranet_handshake_rules.yml`
  raise `SoranetSn16MixedMode` when NK2 and NK3 each make up more than 5 % of
  recent handshakes, and `SoranetSn16DowngradeSpike` when downgrade counters exceed
  the burst budget. Both suites are hybrid; NK3 is no downgrade. Average puzzle
  verification above 350 ms raises a warning and above 750 ms a critical alert.
  The companion test at
  `dashboards/alerts/tests/soranet_handshake_rules.test.yml` exercises the rule
  logic for CI.
- **Log schema.** Relay handshake logs now emit on the `soranet.handshake` target
  with structured fields (`mode`, `handshake_bytes`, `downgrade`
  `warnings`, etc.), making it easier to link alerts to raw event volume and to
  feed proxy policy automation. No log line contains a client address or port,
  a token or ticket identifier, or a circuit identifier. Only the compliance
  log can correlate a client: it hashes the client network, without the port,
  under a private key of the relay.
- **Proxy remediation feed.** The relay admin service exposes `/policy/proxy-toggle`
  alongside `/privacy/events`. The admin listener is loopback-only and every
  route including `/healthz` requires the bearer token loaded from
  `admin_auth_token_path`. Remote consumers must use a separately authenticated
  and encrypted local proxy. The proxy feed carries individual downgrade failures
  with minute-resolution times. Keep it restricted to remediation consumers.
  An orchestrator whose configuration has a `downgrade_remediation` block
  switches its local proxy to metadata-only while a relay reports many
  downgrades. A relay reports a downgrade when a client offers it too little, so
  any client can cause these reports and the switch. The orchestrator therefore
  does not react without that block. The separate `/privacy/events` endpoint
  applies the [relay release rules](soranet/reports/privacy_metrics_dp.md).

Clients must update their puzzle minting loop to iterate over 32-byte solutions until
the Argon2 digest satisfies the advertised difficulty. The sample harness in
`iroha_crypto::soranet::puzzle::mint_ticket` demonstrates a reference implementation.

For operators that want external issuance, the `soranet-puzzle-service` binary (under
`tools/soranet-puzzle-service/`) exposes a minimal HTTP API backed by a relay JSON
configuration. The service loads `handshake.descriptor_commit_hex` **and** the relay
identity from the independently verified SRCv2 certificate configured under
`handshake.certificate`. Startup requires the certificate's descriptor commit
to match `handshake.descriptor_commit_hex`; the service never receives the
relay's private descriptor manifest. This binds
every minted puzzle ticket to the relay identifier plus the mandatory admission
transcript commitment so tickets cannot be moved to another relay or client
hello. The commitment is
`BLAKE3("soranet.pow.admission_transcript.v1" || u64be(len(ClientHello)) || ClientHello)`;
clients must build the final client hello before minting and must send those
exact bytes after the ticket. It derives the puzzle parameters from
`pow.*`/`pow.puzzle.*` and offers two endpoints:

- `GET /v1/puzzle/config` — returns the active difficulty, timing bounds, puzzle cost
  factors, and a public token-policy summary so clients can size their workloads.
  The public summary never includes active token revocation identifiers and never
  reads or refreshes the privileged revocation file.
- `POST /v1/puzzle/mint` — mints a fresh ticket and returns a base64 payload.
  Callers must supply the 32-byte admission commitment as
  `transcript_hash_hex`; they may also provide `{ "ttl_secs": <override> }`.
  The service clamps TTL overrides to the configured policy.
- `GET /v1/token/config` — surfaces the ML-DSA admission-token policy (suite, TTL bounds,
  issuer fingerprint, relay identifier, and active revocations) when `pow.token.enabled = true`.
- `POST /v1/token/mint` — returns a base64 admission token bound to the supplied
  `transcript_hash_hex`. The service assigns the issuance time from its own
  clock. Configure the issuer secret through the private `--token-secret-path`
  file; operators may optionally point the service at a revocation file
  (`--token-revocation-file`) and control the reload cadence with
  `--token-revocation-refresh-secs`.

The mint endpoints and `/v1/token/config` require an exact bearer credential
loaded from the mandatory private `--mint-auth-token-path` file. Inline signing
secrets are not accepted. The plaintext service binds only to loopback; expose
it remotely only through a local TLS-terminating, authenticated proxy.

The service opens descriptor, secret-key, and revocation files as stable direct
regular files and rejects symbolic links, replacement/growth races, and bytes
beyond their first-release corridors before decoding. Descriptor JSON is
lexically preflighted and decoded under explicit allocation limits. Revocation
reloads retain at most 8,192 unique 32-byte identifiers from a file no larger
than 4 MiB; ML-DSA secret-key files admit exactly the lowercase hexadecimal
encoding of the configured suite width with no whitespace. Public keys reject
inert material, and both admission-token and signed-ticket public/secret pairs
must match cryptographically at startup.

The issuance service is optional—clients can still mint locally—but it provides a
deterministic way to pre-authorise uploads or seed tickets into orchestration pipelines.

All handshake messages must be padded to fixed frames (multiple of 1024 bytes)
with GREASE TLVs to resist traffic analysis.

### Admission Tokens

Relays can bypass the puzzle gate for trusted clients by provisioning ML-DSA-44
admission tokens. Tokens bind to a relay identifier and the exact client-hello
admission commitment described above, and carry an issuance/expiry window constrained by
`pow.token.max_ttl_secs` and `pow.token.clock_skew_secs`. Verification rejects
tokens whose revocation digest appears in either inline configuration or the
external revocation list loaded from disk.

- **Minting.** The `soranet_admission_token` binary mints a token for one relay and one
  admission transcript. It uses ML-DSA-44, the only suite that relays accept:

  ```bash
  cargo run -p soranet-relay --features dev-tools --bin soranet_admission_token -- mint \
    --issuer-public-hex "$(cat issuer_mldsa_public.hex)" \
    --issuer-secret-file /etc/soranet/issuer_mldsa_secret.hex \
    --relay-id-hex "$RELAY_ID_HEX" \
    --transcript-hash-hex "$ADMISSION_TRANSCRIPT_HEX" \
    --ttl-secs 300 \
    --format json
  ```

  The command emits a Norito JSON object with one base64 bearer encoding, token
  identifier, issuer fingerprint, flags, and RFC3339 timestamps. Set `--output`
  to persist the JSON bundle or switch `--format` to `base64`/`hex`/`binary` for the
  raw frame alone. `inspect` and `revoke --token-file` read the `binary` form. File output
  is owner-private and refuses to replace an
  existing path. The issuer-secret file must be owned by the invoking user,
  have no group/other permissions, and have exactly one link. Use
  `--issuer-secret-file -` for bounded standard-input delivery.

  The general `iroha app sorafs handshake token issue` command applies the same
  non-argv rule: `--issuer-secret-key` names an owner-private, single-link raw
  ML-DSA-44 key file of exactly 2,560 bytes; the public-key file is
  opened without following links and must have exactly 1,312 bytes. `--output` is mandatory, creates a new mode-0600 file without
  clobbering an existing path, and the command reports only token metadata on
  stdout. `iroha app sorafs handshake token id` likewise accepts bearer bytes only
  from an owner-private bounded binary `--token` file. `issue` writes base64url
  unless `--token-encoding binary` is given, and prints the same identifier. The retired
  `--issuer-secret-hex`, `--token-hex`, and `--token-base64` argv forms are not
  accepted. Explicit `--issued-at`/`--expires-at` values must use whole-second
  precision, matching the v1 wire fields; only the implicit current-time
  default is floored to its completed Unix second.

- **Inspection.** `soranet_admission_token inspect --input <path>` decodes an
  owner-private, bounded binary frame and prints non-bearer metadata, including
  its bound relay/admission transcript. Use `--input -` for bounded standard
  input. The inspection command parses structure only; signature verification
  requires the issuer public key at the admission verifier. Bearer token bytes
  are never accepted in process arguments or echoed by inspection.

- **Revocation.** Maintain a Norito JSON array of token identifiers (each a
  canonical lowercase 32-byte hex string; uppercase input is rejected). The CLI
  provides a safe helper:

  ```bash
  cargo run -p soranet-relay --features dev-tools --bin soranet_admission_token -- revoke \
    --list /etc/soranet/relay/token_revocations.json \
    --token-id-hex "$TOKEN_ID_HEX"
  ```

  `--dry-run` previews the entry without touching disk and `list-revocations`
  prints the merged set. Revocation updates hold a stable, owner-private, no-follow
  sibling lock across the full read-modify-replace transaction, use a
  same-directory atomic replacement, refuse linked or writable-by-others state,
  and durably sync the file and its custodied parent directory. Concurrent helpers
  therefore cannot silently lose an accepted revocation. The command extends an
  existing list and never creates one: after a loss, a list with only the new entry
  would make every earlier revoked token valid again. The new file keeps the group and mode of the old one, so an
  administrator can revoke tokens while the relay reads the list under its own
  account.

- **Configuration.** Enable tokens with `pow.token.enabled = true` and supply the
  ML-DSA public key via `pow.token.issuer_public_key_hex`. Inline token IDs live
  in `pow.token.revocation_list_hex`, while `pow.token.revocation_list_path`
  points to the JSON document maintained by the CLI. The file must exist when the
  relay or the puzzle service starts; without entries it contains `[]`. Both
  programs read it again every `pow.token.revocation_refresh_secs` (default 30),
  so a revocation needs no restart. While the file is missing or invalid, the
  relay refuses every admission token, the puzzle service mints none, and both try
  again after a second. Clients can still present a puzzle ticket.
  `pow.token.replay_store_path` is the mandatory durable ledger of consumed
  tokens, bounded by `pow.token.replay_store_capacity`; active records are never
  evicted, and unreadable, malformed, or exhausted stores fail closed. A relay
  identity must have exactly one authoritative replay ledger. Do not run cloned
  active replicas with the same identity and independent stores. The terminal
  `.lock` suffix is reserved for the sibling ownership lock; case-folding and
  trailing-dot/space aliases of that suffix are rejected as well.

Every token is scoped to a single relay and exact client hello: clients must
mint a new credential whenever the serialized hello changes. When
`pow.token.enabled = false` the relay uses the mandatory puzzle gate.
Token-authenticated
sessions still emit downgrade telemetry and compliance log entries so operations
retain a full audit trail.

### PoW replay guard

- The relay reads and structurally parses the bounded client hello, derives its
  admission commitment, and verifies/consumes the ticket before invoking the
  handshake engine or performing any relay-side ML-KEM operation.
- The relay/node loads a bounded Norito revocation store on startup using
  `pow.revocation_store_capacity`, `pow.revocation_store_ttl_secs`, and
  `pow.revocation_store_path`. The revocation TTL must be at least
  `pow.max_future_skew_secs` so every ticket admitted by the verifier can remain
  consumed through its expiry. Each verified PoW or puzzle ticket is inserted
  into the store; replays return `pow::Error::Replay` and the handshake fails.
- The store prunes expired entries as part of bounded ledger operations. Active
  records are never evicted to make room: exhausted capacity rejects new
  handshakes until records expire.
  Capacity/TTL validation or an unreadable path raises a
  `HandshakeSoranet` error during startup, so operators will see explicit
  failures rather than silently disabling replay protection.
- Telemetry: `soranet_pow_revocation_store_total{reason}` increments when
  consumption fails (for example, exhausted capacity or an unwritable
  snapshot), so dashboards can alert on misconfigured paths and permissions.
  The standalone relay counts these refusals, and those by a failed token store,
  revocation list or expired certificate, in `soranet_admission_faults_total`.
- The store never goes back in time. When its latest time is more than 30 s ahead
  of the clock, the relay does not start, and a running relay reports the store
  instead of calling the client's ticket expired. The deployment guide describes
  the [recovery](../tools/soranet-relay/deploy/README.md#after-a-wrong-clock).
- Snapshots are compact Norito lists of fingerprints. Do not replace or delete
  an active snapshot: doing so discards single-use history that must survive
  restarts. Snapshot paths follow the same reserved `.lock` suffix rule as token
  replay ledgers.
- The persistent PoW, token and private-read stores keep the last published
  snapshot open. Before replacement the writer briefly locks that file and
  checks both its identity and the sibling ownership lock again. A writer
  cannot overwrite a successor's snapshot even if its original ownership
  lock was moved away and restored between checks. An initial publication
  uses exclusive creation. A synced enrollment marker on the sibling lock
  prevents silently recreating a missing snapshot. Reopening an intact
  snapshot with a missing lock restores and syncs the marker before checking
  the ledger namespace. A damaged marker disables a live writer. Protect both files against deletion,
  rollback and independent copies of the same relay identity.

### Relay descriptor manifest

Relays expect a private manifest emitted by the directory tooling containing
the secret material required for the handshake. The daemon consumes the file
via `handshake.descriptor_manifest_path` and rejects startup if any key material
is malformed. The only accepted first-release document is the exact object
below: root fields are `version` and `identity`, while `identity` contains only
the two mandatory signing-key fields shown. The placeholders are deliberately
invalid; replace them at deployment time without committing real key material:

```json
{
  "version": 1,
  "identity": {
    "ed25519_private_key_hex": "REPLACE_WITH_EXACTLY_64_LOWERCASE_HEX_CHARACTERS",
    "mldsa65_private_key_hex": "REPLACE_WITH_EXACTLY_8064_LOWERCASE_HEX_CHARACTERS"
  }
}
```

`ed25519_private_key_hex` MUST contain exactly 64 lowercase hex characters and
must not decode to the all-zero seed. `mldsa65_private_key_hex` MUST contain
exactly 8064 lowercase hex characters, must not be all zero, and must decode as
an internally valid raw ML-DSA-65 private key. The derived Ed25519 and
ML-DSA-65 identities MUST equal `identity_ed25519` and `identity_mldsa65` in the
authenticated SRCv2 certificate. Unknown fields—including
`ml_kem_private_key_hex` and `ml_kem_public_hex`—aliases, recursive wrappers,
arrays, alternate types, omitted signing-key fields, and any version other than
integer `1` are errors. The relay configuration has no inline
identity-private-key alternative: operators MUST inject the complete manifest
from a runtime-only secret source. NK2 and NK3 encapsulate only to client
public shares, so no static relay KEM secret or public-key mirror belongs in
this manifest.

First-release relay admission limits this JSON manifest to 16 KiB, one decoded
string to 8 KiB, all decoded strings to 12 KiB, one collection to 8 entries,
the whole document to 16 entries, nesting to 4 levels, and owned allocation to
128 KiB. The loader performs an allocation-free JSON preflight before
constructing an owned value. It opens only a direct regular file without
following a final symbolic link or Windows reparse point, reads the opened
file's reported length plus a one-byte growth probe, and rejects an identity,
length, or metadata change during the read.

Relays can also ingest the signed directory artefacts directly via the
`handshake.certificate` section. Supplying a CBOR-encoded
`RelayCertificateBundleV2` (`bundle_path`) alongside the governance issuer
keys (`issuer_ed25519_hex`, `issuer_mldsa_hex`) causes the daemon to verify the
dual signatures, adopt the certified descriptor commitment, and cache the
authenticated handshake suite ordering advertised in the bundle. Both the
Ed25519 witness signature and the ML-DSA-65 signature are mandatory, and
omitting the ML-DSA issuer key fails
configuration validation. Startup also fails if either local signing identity
(Ed25519 or ML-DSA-65) diverges from the certificate, ensuring both manifest
secrets and the authenticated relay identity remain in lock step. The
certificate contains no static relay KEM public key or KEM-rotation metadata;
NK2 and NK3 authenticate their negotiated suite and encapsulate only to the
ephemeral client shares carried by that handshake.
Certificate bundle files use the SRCv2 protocol maximum of 64 KiB and the same
stable direct-file read rules; the bounded SRCv2 decoder then enforces its
certificate, endpoint, tag, suite, and signature field limits. Accepted bundle
bytes MUST equal `RelayCertificateBundleV2::try_to_cbor()` output byte for byte.
That rule requires shortest integer and length encodings plus ascending integer
map keys at the bundle, certificate, signature, and endpoint levels; a semantic
equivalent with reordered fields is rejected as non-canonical.

## Salt Announcement Schema

### Example Salt Announcement Payload

For regression testing the Norito salt payload serializes as JSON (before
signing) similar to the following:

```json
{
  "epoch_id": 42,
  "valid_after": 1767225600000000000,
  "valid_until": 1767312000000000000,
  "blinded_cid_salt_hex": "ee4fd5a8a2b4e9c0f1dc1a67c962e8d9b4a1c0ffee112233445566778899aabb",
  "previous_epoch": 41,
  "emergency_rotation": false,
  "notes": "Routine rotation",
  "signature": null
}
```

The canonical Norito encoding stores the `blinded_cid_salt` as raw 32-byte data
and the timestamp fields in nanoseconds since Unix epoch. Fixtures expose the
salt as a hex string for readability; test vectors MUST re-encode this payload
and verify the signature envelope.


Salt rotations are published daily via a Norito payload signed by the Salt Council
(3-of-5 Dilithium3 qSig) and countersigned by the directory authority with
Ed25519. The private-read client and the standalone relay do not use salt announcements yet.

```norito
struct SaltAnnouncementV1 {
    epoch_id: u32,               // Monotonic epoch counter (seconds since Unix epoch / 86400)
    valid_after: Timestamp,
    valid_until: Timestamp,
    blinded_cid_salt: [u8; 32],   // Random 256-bit salt used for CID blinding
    previous_epoch: Option<u32>,  // Expected predecessor; None for genesis
    emergency_rotation: bool,     // True if rotation triggered outside schedule
    notes: Option<String>,        // Optional operator notes or mitigation guidance
}
```

- The announcement is wrapped in a Norito header advertising KEM/signature
  requirements.
- Signature envelope: Ed25519 or Dilithium (dual signatures recommended). The
  signature covers the serialized Norito payload plus a domain separation tag
  `"soranet.salt_announcement"`.
- Distribution: published via SoraNS under `soranet.salt.<epoch_id>` and pushed
  to relays over the control plane.

**Recovery workflow**
- Clients track the latest `epoch_id`. Missing epochs trigger a recovery RPC to
  the directory service to fetch intervening announcements.
- Emergency rotations set `emergency_rotation=true`.

### Schema Versioning & Signed Test Vectors

- **Wire envelope.** Salt announcements are wrapped in the Norito header
  `SaltAnnouncementWire` with `version_major = 1`, `version_minor = 0`, and
  feature-bit set `0x01` (`pq-required`). Future breaking changes bump the major
  version; additive fields bump the minor version. Relays MUST reject payloads
  whose major version they do not recognise and SHOULD log minor-version bumps.
- **On-chain manifests.** The salt authority manifest lists the active version
  tuple and public keys; governance updates MUST roll the manifest alongside the
  code so peers can pin expected versions.
- **Regression vectors.** Once the Salt Council approves the production key set,
  the council generates three signed announcements (normal rotation, emergency
  rotation, and recovery catch-up) and stores them under
  `docs/assets/soranet/salt_vectors/v1/`. Each vector includes: Norito binary
  (`.to`), JSON projection, Dilithium3 signature, Ed25519 witness signature, and
  a README describing the validation procedure. CI jobs use these artefacts to
- **Validation tooling.** `tools/soranet-handshake-harness` exposes a
  `salt-verify --vector <path>` command that deserialises the payload, enforces
  the version policy above, and checks both signatures against the manifest.
  Operators run this command before promoting new council keys.

## Baseline Requirements

1. **Security Goals**
   - Confidentiality and integrity for relay circuits.
   - Mutual authentication of relay descriptors; client anonymity against
     network observers.
   - Downgrade resistance when classical-only peers connect to PQ-capable
     relays.
2. **Protocol Constraints**
   - Build on QUIC transport with either embedded Noise patterns or a PQ-ready
     TLS 1.3 profile (decision pending).
   - Capability negotiation via TLV vectors embedded in handshake extensions.
   - Deterministic replay detection so multiple peers produce identical
     decisions under the same transcripts.
3. **Operational Considerations**
   - Salt epoch publication cadence (target: 24 h) with governance-approved
     signing keys.
   - Recovery workflow for clients that miss one or more salt rotations.
   - Deterministic logging and telemetry hooks for downgrade alarms and failed
     circuit establishment.


## Capability TLV Encoding

### Format

Capability advertisements travel inside a **Capability Vector** placed in both
the client and relay handshake messages. The vector is a concatenation of TLV
records:

```
CapabilityVector = 1*CapabilityTLV
CapabilityTLV    = Type(2 bytes, BE) || Length(2 bytes, BE) || Value(Length bytes)
```

The serialized vector is hashed into the transcript prior to the dual KDF so any
modification (stripping or reordering TLVs) changes the derived keys and is
detected.

### Registry

Types below `0x4000` are controlled by SoraNet governance. Clients MUST send the
TLVs they are prepared to use sorted by type; relays MAY respond in any order
but SHOULD maintain the same ordering to simplify transcript analysis. The
`0x7Fxx` range is reserved for GREASE values and MUST be ignored by parsers.
Parsers MUST reject every other unknown type, malformed fixed-width payload,
undefined flag bit, and duplicate singleton instead of assigning it fallback
semantics. Only `snnet.pqkem`, `snnet.pqsig`, and GREASE may occur more than
once in a capability vector. Repeated algorithm identifiers within either
multi-entry algorithm capability are rejected even when their flags differ.
The complete encoded vector is limited to 4,096 bytes.

| Type (hex) | Label                | Payload layout                                                                 | Notes |
|-----------:|----------------------|--------------------------------------------------------------------------------|-------|
| 0x0101     | `snnet.pqkem`        | `kem_id:u8` `flags:u8`                                                         | `flags & 0x01` marks the KEM as *required* for the advertising side. |
| 0x0102     | `snnet.pqsig`        | `sig_id:u8` `flags:u8`                                                         | V1 accepts only Dilithium3 (`sig_id = 0x01`), so a successful vector contains exactly one entry. |
| 0x0103     | `snnet.transcript_commit` | `sha256` digest (32 bytes) of the descriptor-advertised capabilities.       | Relays with a certificate state it. Clients do not read it: they compare the descriptor commitment in the signed relay body with the certified directory (see client verification below). Clients may omit it; a relay refuses a different value. |
| 0x0104     | `snnet.suite_list`   | `ordered:u8[]` handshake suite identifiers (first byte MSB marks *required*) | Values: `0x04` = `nk2.hybrid.v1`, `0x05` = `nk3.pq_forward_secure.v1`. The list must be non-empty and contain each identifier at most once; every other identifier, including the retired pre-release `0x02`/`0x03` values, rejects the entire capability. Clients list suites in preference order; relays intersect and select the client's highest-ranked common entry. Negotiation aborts when the TLV is missing or no overlap exists. |
| 0x0201     | `snnet.role`         | `role_bits:u8` (`0x01` guard, `0x02` middle, `0x04` exit)                      | Relays MUST emit exactly one entry; clients omit. |
| 0x0202     | `snnet.padding`      | `u16` padded cell size (little-endian)                                         | Used to negotiate circuit padding buckets. |
| 0x0203     | `snnet.constant_rate` | Exactly four bytes: `version:u8` `flags:u8` `cell_bytes:u16` (little-endian) | Advertises SNNet-17A pacing support; v1 requires `cell_bytes = 1024`, and `flags & 0x01` requires strict constant-rate transport. |
| 0x7Fxx     | GREASE fillers       | Arbitrary bytes                                                                | Implementations MUST ignore and preserve order. Clients emit ≥2 per handshake. The relay repeats them in its reply, whose vector is also limited to 4,096 bytes, and leaves at least 1,024 bytes for them. |

For `snnet.pqkem`, `snnet.pqsig`, and `snnet.constant_rate`, bit `0x01` is the
only defined first-release flag; parsers reject every reserved flag bit. The
suite-list first-byte MSB uses its separate required-bit encoding described
above.

The shipping relay opens no QUIC endpoint.
[Transport qualification](soranet/transport_qualification.md) states why and
which evidence would change that.

The relay parses the strict constant-rate flag but does not accept strict circuits. Configuration
with `constant_rate_capability.enabled=true` and `strict=true` fails validation, and the handshake
preflight rejects a negotiated strict result before the relay answers or registers a circuit.

#### Handshake suites (SNNet-16)

SNNet-16 adds an explicit suite negotiation surface so the relay and client
agree on the transport pattern before the Noise/QUIC machinery runs. The
`snnet.suite_list` TLV encodes the caller’s preference order; the first byte’s
MSB is recycled as the existing “required” bit so parsers strip it
automatically. Negotiation proceeds as follows:

> **Deployment note:** the staged rollout for these suites is now documented in
> `specs/soranet/pq_rollout_plan.md`. Update `sorafs.gateway.rollout_phase`
> (and the client-side `sorafs.rollout_phase`) according to that playbook so
> the SNNet-16G promotion progresses in lock-step across relays and SDKs.

1. Parse both vectors, reject unknown, retired, or duplicate suite identifiers,
   and preserve the declared preference order.
2. Identify the first suite in the client list that also appears in the relay
   list; that suite is selected.
3. Abort the handshake as a downgrade if the chosen suite is not the first entry
   of both lists. A client must therefore put the suite first that the certified
   directory names first for the relay; supporting both suites is not enough.
4. Abort the handshake when the TLV is missing or no overlap exists; the
   transcript hash still incorporates the advertised suite so mismatch
   manifests as a different key schedule.

Relays MUST reject `ClientHello` frames whose `kem_id` or `sig_id` do not appear
in the negotiated capability intersection. When a relay is configured with a
certificate bundle it advertises the suite order from the certificate;
otherwise it defaults to `[nk2.hybrid.v1, nk3.pq_forward_secure.v1]`.

Supported suite identifiers are:

| ID | Label                 | Description |
|----|----------------------|-------------|
| 0x04 | `nk2.hybrid.v1`          | Two-message hybrid handshake that carries classical and ML-KEM material in the first flight. |
| 0x05 | `nk3.pq_forward_secure.v1` | Forward-secure variant with dual ML-KEM commitments. The keys of a circuit do not change after the handshake. |

The first-release suite registry contains only `0x04` and `0x05`. Parsers reject
every other identifier, including the retired pre-release `0x02` and `0x03`
values, and reject duplicate entries rather than deriving alternate transcript
or session material.

`NK2` and `NK3` now ship on the runtime path. When either suite is negotiated
the relay responds with the new hybrid/PQFS frames and the client derives the
session key immediately. `process_client_hello` returns the relay response and
the relay's completed session, while `client_handle_relay_hello` returns the
client's completed session. There is no finish payload, relay-finish API, or
third-flight state in V1. Deterministic unit tests exercise each path and assert
that both peers produce identical transcript hashes and session keys for NK2
and NK3 handshakes.

##### NK2 hybrid (`nk2.hybrid.v1`) state machine

```mermaid
sequenceDiagram
    autonumber
    participant C as Client
    participant R as Relay

    C->>R: HybridClientInit<br/>nonce_c, suite_list,<br/>X25519 e_c and s_c,<br/>ML-KEM public,<br/>capability TLVs[, resume_hash]
    R->>R: Select mutually supported suite/KEM/sig<br/>Validate capabilities
    R->>C: HybridRelayResponse<br/>nonce_r, X25519 e_r and s_r,<br/>ML-KEM ciphertext,<br/>confirmation tag,<br/>transcript_hash,<br/>fixed Ed25519 + ML-DSA-65 authentication tail
    Note over C,R: transcript_hash = SHA3-256("soranet.transcript.v1" || H(descriptor_commit) || nonce_c || nonce_r || len(capabilities) || capability bytes || kem_id || sig_id || suite_id || resume_hash?)
    Note over C,R: relay_auth_digest = H(LP(domain) || LP(version) || LP(scheme) || LP(suite_id) || LP(client_frame) || LP(relay_body) || LP(transcript_hash) || LP(ed25519_public) || LP(mldsa65_public) || LP(authenticated_binding_digest) || LP(ALPN) || LP(TLS_name)); both keys sign it
    Note over C,R: ee = DH(e_c,e_r), es = DH(e_c,s_r), se = DH(s_c,e_r); reject any all-zero output<br/>HKDF salt = transcript_hash<br/>session info = "soranet.handshake.nk2.session.v1"<br/>confirm info = "soranet.handshake.nk2.confirm.v1"<br/>IKM order = X25519 domain, ee, es, se, primary_shared, transcript_hash (all LP64)
```

- Relay-only confirmation lets the client detect tampering and complete the
  session from the relay response. Runtime coverage compares the two peers'
  completed session material and ensures negotiated warnings stay empty when
  suite lists align. The client public key is the only ML-KEM encapsulation key:
  the relay encapsulates directly to it and neither generates nor serializes an
  unrelated relay ML-KEM key pair.

##### NK3 forward-secure (`nk3.pq_forward_secure.v1`) state machine

```mermaid
sequenceDiagram
    autonumber
    participant C as Client
    participant R as Relay

    C->>R: PqfsClientCommit<br/>nonce_c, suite_list,<br/>X25519 e_c and s_c,<br/>primary & forward ML-KEM publics,<br/>forward commitment,<br/>capability TLVs[, resume_hash]
    R->>R: Verify commitment & capabilities<br/>Select suite/KEM/sig
    R->>C: PqfsRelayResponse<br/>nonce_r, X25519 e_r and s_r,<br/>primary & forward ML-KEM ciphertexts,<br/>confirmation tags, dual_mix,<br/>transcript_hash,<br/>fixed Ed25519 + ML-DSA-65 authentication tail
    Note over C,R: transcript_hash = SHA3-256("soranet.transcript.v1" || H(descriptor_commit) || nonce_c || nonce_r || len(capabilities) || capability bytes || kem_id || sig_id || suite_id || resume_hash?)
    Note over C,R: relay_auth binds the exact client frame, relay body, transcript hash, both directory identities, authenticated binding digest, QUIC ALPN, and TLS server name with length prefixes
    Note over C,R: ee = DH(e_c,e_r), es = DH(e_c,s_r), se = DH(s_c,e_r); reject any all-zero output<br/>dual_mix = SHAKE256-expand("soranet.kem.dual.mix.v1", primary_shared, forward_shared, transcript_hash)<br/>HKDF salt = transcript_hash<br/>session info = "soranet.handshake.nk3.session.v1"<br/>IKM order = X25519 domain, ee, es, se, dual_mix, primary_shared, forward_shared, transcript_hash (all LP64)<br/>The transmitted primary/forward confirmations remain ML-KEM-secret + transcript checks
```

- The client recomputes the forward commitment and dual-mix before accepting.
  Tests cover the validation path and the requirement that NK3 derives the key
  without emitting an additional frame. Each ciphertext encapsulates directly
  to its corresponding client public key; the response contains no relay-side
  ML-KEM public-key slot.

### Algorithm identifiers

| `snnet.pqkem` `kem_id` | Meaning              | Status |
|------------------------|----------------------|--------|
| `0x00`                 | ML-KEM-512 (Kyber)   | Lightweight PQ profile; opt-in when guarding mobile/edge peers. |
| `0x01`                 | ML-KEM-768 (Kyber)   | Required by the default client and relay policies. |
| `0x02`                 | ML-KEM-1024 (Kyber)  | Reserved for high-security tier. |

| `snnet.pqsig` `sig_id` | Meaning         | Status |
|------------------------|-----------------|--------|
| `0x00`                 | Ed25519         | Not accepted as `pqsig` in the first-release wire protocol. |
| `0x01`                 | Dilithium3      | The only accepted first-release `pqsig` policy identifier. |
| `0x02`                 | Falcon-512      | Not accepted in the first-release wire protocol. |

The signature capability identifier is transcript-bound handshake policy and
compatibility metadata, not certificate metadata or an algorithm-negotiation
switch for online authentication. The first-release wire protocol
unconditionally requires real Ed25519 and ML-DSA-65 signatures under the exact
identities selected from the authenticated directory. The client verifies
Ed25519 and then ML-DSA-65 before KEM decapsulation and session-key acceptance.
There is no unauthenticated client-signature slot.

Governance maintains the canonical registry in
`specs/soranet/capability_registry.md` and the directory service publishes
matching manifests. Any new identifier MUST ship with fixtures and downgrade
simulation cases before activation.

### Negotiation rules

1. **Client advertisement** — Clients send all capability TLVs they can support.
   TLVs with `flags & 0x01 == 1` indicate the client will abort if the relay
   fails to echo the capability.
2. **Relay filtering** — For the KEM and the signature the relay takes the first
   entry of its own list that the client offers too. Padding and constant-rate
   parameters must match exactly. If a capability that either side requires is
   missing, the relay ends the handshake. It counts the reason in its handshake
   metrics.
3. **Echo** — Relays respond with a Capability Vector containing the selected
   capabilities. The required flag is set if either side requires the entry.
4. **Client verification** — Clients verify the relay's signatures over the exact
   frames, the transcript hash, that required TLVs are present, and that the
   descriptor commitment in the signed relay body is the one in the certified
   directory. They do not read `snnet.role` or the `snnet.transcript_commit` TLV.

Relays MUST NOT advertise a capability they cannot sustain for the entire
lifespan of the circuit.

### Example vectors

Example client advertisement (hex, ASCII comments):

```
01 01 00 02 01 01  # snnet.pqkem { id=0x01 (ML-KEM-768), required }
01 02 00 02 01 01  # snnet.pqsig { id=0x01 (Dilithium3), required }
01 04 00 02 84 05  # snnet.suite_list { preferred=[nk2.hybrid.v1, nk3.pq_forward_secure.v1], required }
02 02 00 02 04 00  # snnet.padding { 1024-byte cells }
7F 10 00 04 DE AD BE EF  # GREASE
7F 11 00 04 CA FE BA BE  # GREASE
```

Example relay echo for a PQ-capable guard:

```
01 01 00 02 01 01
01 02 00 02 01 01
01 03 00 20 <32-byte SHA-256 descriptor commit>
01 04 00 02 84 05
02 01 00 01 01
02 02 00 02 04 00
7F 12 00 04 12 34 56 78
```

Every first-release NK2/NK3 relay must echo the selected `snnet.pqkem` entry.
Missing, unsupported, or mismatched required KEM metadata aborts the handshake;
there is no classical-only fallback.

## Handshake suites

The negotiated suite (advertised via the required `snnet.suite_list` TLV) now
controls the shape of the transcript and informs the HKDF domains used by the
session key schedule:

| Suite | Messages | Purpose |
|-------|----------|---------|
| `nk2.hybrid.v1` | `HybridClientInit` → `HybridRelayResponse` | Two-message hybrid handshake that folds the confirmation and classical+PQ material into the relay response while still hashing the descriptor commit and capability vector. |
| `nk3.pq_forward_secure.v1` | `PqfsClientCommit` → `PqfsRelayResponse` | Forward secure profile that binds two ML-KEM commitments (baseline + FS) and carries a mix commitment alongside the transcript hash. |

All suites continue to hash the same capability bytes and descriptor commit to
guarantee downgrade detection. The transcript hash feeds the labelled HKDF
domains (`soranet.handshake.nk2.*.v1`, `soranet.handshake.nk3.*.v1`) so telemetry and session keys
diverge across suites even when the same nonces circulate.

`HybridClientInit` and `PqfsClientCommit` carry key agreement and negotiation
material only; they contain no inert signature bytes. Relay KEM fields are
ciphertext-only: NK2 carries the primary ciphertext and NK3 carries the primary
and forward ciphertexts. A relay ML-KEM public-key field is not part of either
first-release response, and decoders reject frames that insert one. Each relay
response ends with `scheme=0x01`, a 64-byte Ed25519 signature, and a 3,309-byte
ML-DSA-65 signature, with no authentication public keys or length prefixes.
Both signatures cover the same SHA3-256 digest of length-delimited domain,
version, scheme, and suite;
the complete client frame; the complete relay response body preceding
authentication; the transcript hash; the exact directory Ed25519 and
ML-DSA-65 public keys; the nonzero 32-byte authenticated binding digest; the
QUIC ALPN; and the TLS server name. ML-DSA uses the fixed FIPS 204 context
`soranet.handshake.relay-auth.v1`. Clients verify Ed25519 and then ML-DSA-65
before KEM decapsulation. Relay responses also surface the negotiated suite in telemetry JSON
(`handshake_suite` field) so downstream tooling can flag mixed-mode sessions.

### Parser sketch

```text
fn parse_cap_vector(buf):
    caps = OrderedMultiMap::new()
    cursor = 0
    while cursor + 4 <= buf.len():
        ty = read_u16_be(&buf[cursor..cursor+2])
        len = read_u16_be(&buf[cursor+2..cursor+4])
        cursor += 4
        if cursor + len > buf.len():
            raise Error("capability TLV truncated")
        val = buf[cursor..cursor+len]
        cursor += len
        if 0x7F00 <= ty && ty <= 0x7FFF:
            continue // GREASE
        caps.insert(ty, val)
    if cursor != buf.len():
        raise Error("extra bytes in capability vector")
    return caps
```

Implementations MUST preserve duplicate TLVs for multi-entry capabilities
(`snnet.pqkem`, `snnet.pqsig`) and reject duplicate singleton TLVs. Unknown
non-GREASE types are rejected in v1. Malformed lengths are rejected.

### Interop fixtures

The handshake interop suite MUST publish Norito fixture bundles under
`tests/interop/soranet/capabilities/`. Regenerate them with
`cargo xtask soranet-fixtures` (defaults to the same directory; use
`--out <path>` to redirect, or `--verify` to compare against the checked-in
artifacts). Each bundle is a Norito map encoded in canonical
order with the schema below:

```norito
struct CapabilityFixtureV1 {
    fixture_id: String,
    description: String,
    client_vector_hex: String,
    relay_vector_hex: String,
    descriptor_commit_hex: String,
    client_nonce_hex: String,
    relay_nonce_hex: String,
    resume_hash_hex: Option<String>,
    kem_id: u8,
    sig_id: u8,
    transcript_hash_hex: String,
    warnings: [String],
    expected_outcome: String,
    expected_alarm: Option<DowngradeAlarmStub>,
    fixture_signature: Option<String>,
}

struct DowngradeAlarmStub {
    relay_id: String,
    capability_type_hex: String,
    reason: String,
    capability_value_hex: Option<String>,
}
```

Initial fixtures to ship:

| Fixture ID | Purpose | Notes |
|------------|---------|-------|
| `snnet-cap-001-success` | Successful negotiation: both sides advertise ML-KEM-768 + Dilithium3, transcript digest matches. | `expected_outcome="success"`, `expected_alarm=None`. |
| `snnet-cap-002-downgrade` | Relay strips `snnet.pqkem`; client aborts and records alarm with `reason="pqkem_missing"`. | `expected_alarm` populated. |
| `snnet-cap-003-digest-mismatch` | Relay echoes PQ TLVs but modifies `snnet.transcript_commit`. Clients abort due to digest mismatch. | `expected_outcome="digest_mismatch"`. |
| `snnet-cap-004-grease` | Vector contains two GREASE TLVs; negotiation succeeds and transcript hash matches value in fixture. | Validates GREASE preservation. |
| `snnet-cap-006-constant-rate` | Client requires `snnet.constant_rate` while the relay omits it; handshake aborts with a downgrade warning/telemetry slug for SNNet‑17A2 dogfood. | `expected_outcome="downgrade_abort"`, warning includes `type=0x0203 (snnet.constant_rate)`. |

Example (success case) encoded as Norito JSON:

```json
{
  "fixture_id": "snnet-cap-001-success",
  "description": "PQ-capable guard echoes ML-KEM-768 + Dilithium3",
  "client_vector_hex": "0101000201010102000201010104000284050202000200047f100004deadbeef7f110004cafebabe",
  "relay_vector_hex": "0101000201010102000201010103002076d0f4f511391e6548e6f9c80f30ed61c4cbbb98b5ecec922d8af67233f21f1f01040002840502010001010202000200047f12000412345678",
  "descriptor_commit_hex": "76d0f4f511391e6548e6f9c80f30ed61c4cbbb98b5ecec922d8af67233f21f1f",
  "client_nonce_hex": "2c1f64028dbe42410d1921cd9a316bed4f8f5b52ffb62b4dcaf149048393ca8a",
  "relay_nonce_hex": "d5f4f2f9c2b1a39e88bbd3c0a4f9e178d93e7bfacaf0c3e872b712f4a341c9de",
  "resume_hash_hex": null,
  "kem_id": 1,
  "sig_id": 1,
  "transcript_hash_hex": "fd92a86d953dfa161d27c79785d495108bfd6991d3ed3baff11752baff4e0bf8",
  "expected_outcome": "success",
  "warnings": [],
  "expected_alarm": null,
  "fixture_signature": null
}
```

> **Note:** The harness recomputes the transcript hash from the descriptor
> commit, nonces, and capability vectors before emitting the fixture. CI must
> verify that recomputing the hash from those fields reproduces
> `transcript_hash_hex`.

All fixture files also carry a `fixture_signature` field when published in CI,
produced by the interop harness key to guarantee tamper detection. Clients and
relays SHOULD refuse to consume unsigned fixtures in automated test runs.

Telemetry fixtures accompanying downgrade scenarios live under
`tests/interop/soranet/telemetry/`. For example,
`snnet-cap-002-downgrade-alarm.norito.json` mirrors the schema from
DowngradeAlarmReportV1, wiring the computed `transcript_hash_hex`, relay identity,
and reason code into a ready-to-validate sample.

### Exit Stream Negotiation (`RouteOpenFrame`)

SoraNet circuits open application streams by issuing a fixed-length
`RouteOpenFrame` on a fresh bidirectional QUIC stream before sending any
payload.

| Offset | Field        | Description |
|--------|--------------|-------------|
| `0`    | `tag`        | `0x01` designates a Norito stream; `0x02` designates a Kaigi conferencing stream. |
| `1`    | `reserved`   | Must be zero. Non-zero values are rejected before route lookup. |
| `2..34`| `channel_id` | 32-byte blinded channel identifier used for logging and policy. All-zero identifiers are rejected. |

The frame proves nothing about the client, so a route needs a credential after it:

- **Kaigi** (`0x02`): a signed grant, a single-use ticket and a proof of the
  holder's key for this circuit and stream.
  [Opening a route](soranet/kaigi_over_soranet.md#opening-a-route) has the
  protocol. The relay dials only a hub in its own configuration.
- **Norito** (`0x01`): no credential is defined, so the relay refuses every
  such stream.

The relay has no route catalog and no spool of route tokens.

### Torii CLI helpers

- `iroha app sorafs handshake show` fetches `/v1/config` and prints the live descriptor commit, capability vectors, negotiated suite identifiers, resume hash, and PoW admission window. Operators can diff this output against the directory bundle before rotating relays.
- Handshake policy has no runtime mutation command. Operators change the
  validated startup configuration and restart the node; Torii exposes only the
  read-only configuration snapshot. This prevents a local operator request from
  changing peer-admission rules midway through a process lifetime.

## Open Design Items

- **Interop harness:** Build cross-language fixtures that replay successful and
  rejected handshakes (Rust harness owner).
- **Automation:** Extend CI to generate GREASE TLVs and verify transcript hash
  parity for each test vector.
- **Fixture bundle:** Produce signed handshake transcripts and
  SaltAnnouncementV1 samples for SDK parity suites.
- **Telemetry export:** Automate ingestion of hourly `SoraNetTelemetryV1`
  records into monitoring dashboards.

## Next Steps

1. Draft the full RFC text (with diagrams) and circulate for cross-team review by **2026-03-15**.
2. Implement a reference handshake harness (`soranet-handshake-harness`) that validates transcript hashes, TLV parsing, and padding rules by **2026-04-01**.
3. Generate the signed fixture bundle (`fixtures/soranet_handshake/`) — handshake transcripts, capability vectors, SaltAnnouncementV1 samples — and integrate into CI by **2026-04-15**.
4. Track padding and telemetry metrics in nightly testnet runs and report progress in `status.md`.

### SDK Parity Guidance

- **Checkout & verification.** Every SDK pins the fixture bundle at
  `fixtures/soranet_handshake/` and runs
  `cargo run -p soranet-handshake-harness --features dev-tools -- fixtures --verify` as part of its
  CI smoke step. This guarantees the vendored vectors match the canonical set.
- **Transcript parity.** SDK harnesses replay the provided capability vectors and
  transcripts, comparing their computed transcript hash against the JSON emitted
  by `cargo run -p soranet-handshake-harness --features dev-tools -- simulate --json-out - …`.
  Mismatches fail the build and instruct contributors to regenerate bindings or
  fix parsing bugs.
- **Salt payloads.** For SaltAnnouncementV1 fixtures, SDKs decode the `.json`
  projection, re-encode to Norito, and verify Dilithium3 + Ed25519 signatures
  before accepting the payload. Languages without native Norito bindings call
  `salt-verify --vector …` to cross-check expected fields.
- **Reporting.** Each SDK publishes a short `docs/soranet_handshake_parity.md`
  (or equivalent) summarising supported capability TLVs, verified transcript
  hashes, and salt announcement versions so operators can confirm parity at a
  glance.


## Circuit Padding & Traffic Shaping

Both paths remain behind the relay QUIC gate.

- **Best-effort cover** sends one fixed-size DATAGRAM of zeros at a fixed interval. A circuit that
  negotiated best-effort constant rate uses the 1,024-byte cell and the tick of the relay's profile.
  Any other circuit uses `padding.cell_size` and `padding.max_idle_millis`, and skips a cell when the
  optional budget that all circuits share is empty. The relay warns at startup if
  `padding.global_rate_limit_bytes_per_sec` cannot cover `congestion.max_active_circuits`.
  No circuit runs both. Application data stays on
  variable-length SNR1 streams next to the cover, so its volume and timing remain visible.
- **Strict V1** has its own activation gate. Each side sends one 1,024-byte DATAGRAM per tick, which
  carries payload, a repair or cover, and always a receipt for what arrived. A slot that the host or
  the path misses is skipped and counted, never made up. A circuit whose path cannot carry the rate,
  or whose peer falls silent, is closed. It never switches to streams.
  [Strict V1 delivery and repair](soranet/constant_rate_profiles.md#strict-v1-delivery-and-repair)
  has the details and limits. The fixed size applies to the DATAGRAM payload. The circuit, its
  endpoints and its lifetime remain observable.

## Directory Publication Flow (Draft)

Not implemented. The directory that ships is the signed `GuardDirectorySnapshotV2`, which
`soranet-directory` builds and clients pin by its digest
(`specs/sorafs/developer/orchestrator.md`).

1. Directory authority aggregates relay descriptors + capability vectors.
2. Generates consensus bundle `consensus.car` with:
   - Relay microdescriptors
   - Salt announcement pointers (`soranet.salt.<epoch_id>`)
   - Capability registry version
3. Publishes bundle to SoraNS under `soranet.consensus.current` with signature.
4. Relays fetch consensus hourly; clients fetch on startup and when notified via
   gossip.
5. Consensus diff format: binary Merkle diff (`consensus_diff.car`). Quorum =
   4/5 directory operators; emergency quorum 3/5 with incident ticket logged in
   the governance ledger.


## Telemetry & Governance Hooks (Proposal)

Nothing in this section is implemented in the relay or in a client. The relay
exports the counters under [Dashboards & Alerts](#dashboards--alerts).

### Downgrade alarm schema

Each downgrade during capability negotiation would emit a Norito record matching
the schema below within 5 seconds of detection.

```norito
struct DowngradeAlarmReportV1 {
    relay_id: String,              // base58 relay identity key
    relay_role: u8,                // bitfield: guard/middle/exit
    client_id: Option<String>,     // opaque client telemetry ID (if opt-in)
    capability_type: u16,          // offending TLV type
    capability_value_hex: Option<String>, // raw value if available
    reason_code: DowngradeReason,
    transcript_hash: [u8; 32],     // SHA-256 transcript hash
    observed_at: Timestamp,
    circuit_id: Option<u64>,       // anonymized circuit handle
    counter: u32,                  // running count for rate limiting
    signature: DetachedSignature,  // Ed25519 or Dilithium signature
}

enum DowngradeReason {
    ClassicalOnlyFallback,
    MissingRequiredKEM,
    MissingRequiredSignature,
    TranscriptCommitMismatch,
    CapabilityParseError,
}
```

### Hourly telemetry report (proposal)

The proposed `SoraNetTelemetryV1` hourly report has the following fields:

```norito
struct SoraNetTelemetryV1 {
    epoch: u32,
    downgrade_attempts: u32,
    pq_disabled_sessions: u32,
    cover_ratio: f32,
    lagging_clients: u32,
    max_latency_ms: u32,
    incident_reference: Option<String>,
}
```

Alerts fire when `lagging_clients > 0.05 * total_clients` or
`pq_disabled_sessions > 0`. Relays have one hour to resolve and attach the
incident reference (ticket ID) to the telemetry feed.

- `relay_id` and `relay_role` align with directory descriptors so governance can
  corroborate alarms.
- `counter` increments for each alarm emitted by the same relay per epoch to
  support tamper-evident rate limiting.
- `signature` covers the serialized payload with domain separation tag
  `"soranet.downgrade_alarm.v1"`.

Relays would persist the last 100 alarms locally for 7 days. Governance tooling
would aggregate alarms into the following metrics:

- `snnet.downgrade.attempts` (counter, labels: `reason`, `relay_role`)
- `snnet.downgrade.clients_impacted` (gauge)
- `snnet.transcript.mismatch` (counter)

### Additional telemetry

- Track salt rotation adoption (`current_epoch`, `lagging_clients`).
- Emit aggregate traffic stats (cover vs data ratio) for SLO tracking.
- Governance watchers consume telemetry via signed Norito reports; failure to
  meet thresholds triggers compliance workflows.


## Working Group Review Checklist (Draft)

- [ ] Confirm transport selection (QUIC+Noise vs PQ-TLS) and update message flow accordingly.
- [ ] Validate transcript hash inputs and downgrade logging requirements against the published fixtures.
- [ ] Approve capability TLV registry (type codes, semantics, GREASE policy).
- [ ] Ratify SaltAnnouncementV1 governance process and signature envelope.
- [ ] Review circuit padding parameters and target overhead budgets.
- [ ] Agree on directory consensus publication cadence and diff format.
- [ ] Review DowngradeAlarmReportV1 telemetry schema, alert thresholds, and governance escalation path.
- [x] Produce signed fixture bundle for CI (cap vectors, salt announcements, transcript hashes) and ensure generator tooling runs in CI (`cargo test -p soranet-handshake-harness` now exercises `verify_fixtures` against the canonical bundles).
- `cargo xtask soranet-fixtures` now emits capability fixtures under
  `tests/interop/soranet/capabilities/` together with sample telemetry and
  salt announcements in `fixtures/soranet_handshake/`.
- Developers can inspect raw TLVs or render SaltAnnouncement payloads via
  `cargo run -p soranet-handshake-harness --features dev-tools -- inspect …` and `-- salt …` while the full
  handshake simulation is being implemented.
