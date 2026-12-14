# Torii hosted HTTP target binding

Torii matches a public Inrou path against one service version and process
generation. Both must still be current at target selection. The request hash
chooses a one-based slot across the admitted replica count, independent of
the healthy subset. Only an empty GET or HEAD may select a different healthy
slot before dispatch. Those reads prefer connected peers and local listeners
in cyclic slot order. Body-bearing requests and other methods fail closed if
their slot cannot serve.

Readiness and ingress share the same health check. A replica observation
must fall between the current process's audited start and the timestamp
of the committed view. If the start event is missing, belongs to another
revision or generation, or disagrees with the admitted manifest hashes,
no replica qualifies. This also covers rollback to a previously healthy
revision on the same host. A peer still checks the running worker's
generation before dispatch.

## Peer contract

The `ToriiHostedHttpProxyRequestV1.headers` list carries exactly one Torii-owned
`x-iroha-inrou-target-v1` field. Its value is the lowercase hex BLAKE3 digest
of the canonical Norito V1 frame produced by `norito::encode_canonical` over
this tuple, in order.

1. `"iroha.soracloud.inrou.target.v1"` as `&str`
2. Service name as `Name`
3. Service version as `String`
4. Deployment process generation as `u64`
5. Admitted and materialized bundle hash as `Hash`
6. Complete `SoraInrouReplicaPlacementV1`, including lease start and placement incarnation
7. Open reporter epoch as `u64`

Ingress strips client-provided platform headers before adding the field.
The hosting peer resolves the exact revision and local slot and compares the
field with its own calculation before contacting the guest. Missing, duplicate,
noncanonical and stale commitments fail closed. The guest receives only
sanitized request headers. Torii stamps the response with the same commitment
and the five public served-revision headers. Ingress checks them and removes
the internal field before returning the response.

## Dispatch and response

Torii rechecks placement, lease and runtime eligibility before dispatch and
before returning response headers. Local delivery also checks the listener
after connection setup. State locks do not span network I/O. An already
started response stream can outlive a later deployment change.

Each selected target receives at most one admitted attempt. Torii preserves
tenant responses, including 502, 503 and 504, within normal response limits.
An ambiguous P2P transport failure after admission returns 504 with code
`hosted_http_outcome_unknown`. A timeout cannot establish that the guest
did not execute the request. Torii never resends the request to another slot.
