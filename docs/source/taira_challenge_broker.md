# Private Taira challenge broker source contract

[`scripts/taira_challenge_broker.py`](../../scripts/taira_challenge_broker.py)
exposes four separate purpose-bound loopback origins. This source does not install
SSH forwarding, provision a host, issue attestations, or verify native signatures.
Transport setup and ownership remain separate operator duties. Upstreams are
exactly `127.0.0.1:8080` through `127.0.0.1:8083`, ordered validator 1 through 4.
An operator using a different machine must first establish four independently
pinned private forwards to those local upstreams. Credentials are never inputs.

The configuration is an absolute nonsymlink path to a single-link, owner-owned
0600 JSON file, at most 64 KiB. Duplicate/unknown members and non-finite numbers
are rejected. Its exact members are:

- `schema`: `iroha.taira.private-challenge-broker-config.v1`.
- `source_sha256`: lowercase SHA-256 of the exact reviewed broker source.
- `transport_owner`: public identifier matching `[a-zA-Z0-9_.-]{1,128}`.
- `network_id`: independently selected canonical `hash:<64 uppercase hex>#<4 uppercase hex>`.
- `signed_genesis_sha256`: lowercase digest of the original signed genesis bytes.
- `roles`: exactly four objects in validator order. Each has `role`
  (`taira-validator-1` through `taira-validator-4`), `upstream` (the corresponding
  `http://127.0.0.1:8080` through `http://127.0.0.1:8083`), `listen_host`
  (`127.0.0.1`), `listen_port` (four distinct operator-selected available ports,
  1024–65535, excluding 8080–8083), and `expected`.
- Every `expected` has exactly `node_id` (canonical `ea0130` plus 96 uppercase hex
  characters), `source_commit` (40 lowercase hex), and lowercase 64-character
  `node_fingerprint`, `build_fingerprint`, `effective_config_fingerprint`.
  These are native expected fingerprints, not hashes guessed from file names or
  an assertion that an observation has been cryptographically verified.

`plan --config /absolute/config.json --expected-config-sha256 <reviewed hash>`
emits the structured `iroha.taira.private-challenge-source-catalog.v1` catalog
without binding ports or contacting nodes. The catalog binds source/config
digests, transport owner, genesis/network selection, exact role origins/Host values,
upstreams and expected native identities. It explicitly records `state: planned`,
`listeners_started: false`, and `signature_verified: false`. Retain its exact
bytes and digest in the handoff; it is unsigned plan metadata, not an attestation.
This source catalog is adapter input: `consumer_adapter_required: true` explicitly
does not claim acceptance by the BPNG selection/transport schema. The consumer's
maintained producer must bind these reviewed origins and pins into its own exact
authenticated selection schema before collection.

Only explicit `serve` with those same two arguments starts listeners. It binds
all four exact ports before accepting traffic and fails if any is unavailable;
there is no automatic alternative port or public bind. Request `Host` must be
exactly `127.0.0.1:<configured port>`, matching standard loopback HTTP clients;
the four ordered pinned ports separate the purpose/role. Allowed GET paths
are `/status`, `/v1/bridge/finality/<height>`, and
`/v1/bridge/finality/attestation/<height>`, where height is canonical positive
decimal within u64. Queries, fragments, encodings, absolute targets, latest,
traversal and all other methods (including HEAD/CONNECT) are rejected. Headers
are restricted to Host, optional JSON Accept, exact identity Accept-Encoding,
close Connection, User-Agent, and the challenge. Request/header lines are at
most 2048 bytes each; header input is at most 16 KiB and 32 lines. Canonical CRLF
and ASCII are required; folded or control-containing headers are rejected.
Bodies, duplicate headers, credentials and forwarding overrides
are rejected. An attestation requires exactly one
`x-iroha-finality-challenge` containing nonzero 32-byte lowercase hex; other
routes reject that header. Native Norito JSON returns uppercase challenge hex.

Upstream requests send only generated Host/JSON Accept/close Connection/identity
Accept-Encoding and the validated challenge. Redirect allowance is zero hops.
Responses must be unambiguous uncompressed JSON with either one canonical
Content-Length or exactly one `Transfer-Encoding: chunked`, never both. Other
transfer encodings, duplicate/mixed framing and compression are rejected. The
stdlib HTTP body decoder removes chunk framing while preserving the native JSON
bytes exactly; the broker also requires exact chunk delimiters, bounded plain
hexadecimal chunk sizes and a complete terminal CRLF without trailer metadata.
Decoded JSON is at most 8 MiB within a total
10-second monotonic request deadline. A request-owned watchdog shuts down/closes
only its exact connected downstream/upstream socket at that deadline, including
blocked header reads; it is cancelled and joined when the request completes.
The upstream inherits the downstream's remaining deadline, so slow headers do
not reset the budget. No global processes, sockets or signals are involved.
Native error JSON, including HTTP 500, is retained byte-for-byte for supported
failure statuses. A connect failure, timeout or absent response yields HTTP 502
with a fixed `transport_unavailable` broker JSON error. Received invalid JSON,
framing, challenge or status yields HTTP 500 with fixed `received_invalid`
broker JSON; this includes a native HTTP 500 response with non-JSON bytes. Those
broker errors use `iroha.taira.private-challenge-broker-error.v1`, are unsigned,
claim `native_response: false` and `signature_verified: false`, and never echo
rejected native bytes or socket/exception details. They must not be interpreted
as native attestations or as an offline-node observation. The planned catalog
records this classification, not a successful observation.
successful attestations must have the exact top-level `body` and `signature`
members and the requested challenge. Response bytes are forwarded unchanged;
the broker neither reconstructs nor signs the body. The consumer must retain
those original bytes and independently verify signatures, challenge freshness,
selected network/genesis, four role identities/build/config pins, finality and
fresh health. A successful transport GET alone establishes none of those claims.

Focused validation: `python3 -m unittest discover -s scripts/tests -p
'taira_challenge_broker_test.py'`. All fixtures use loopback; no live forwarding
or deployment occurs.
