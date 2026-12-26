# Torii hosted HTTP

The client contract is in
[`specs/soracloud/cli_local_control_plane.md`](../../../specs/soracloud/cli_local_control_plane.md#hosted-http-ingress).
This page describes how Torii keeps it. The code is in `src/hosted_http.rs`,
`src/hosted_http/peer.rs`, `src/tenant_lane.rs`, `src/shares.rs` and
`src/tenant_gateway.rs`.

## Admission

The gateway works in this order, so that a refused request costs as little as
possible.

1. Check the affinity key, the `Host` and the rate limit.
2. Take a permit of the public lane and count the request against its client.
3. Match the route and count the request against its service.
4. Read the body within its size limit and deadline.
5. Choose the replica and dispatch.

Three lanes hold hosted requests: the public lane, the forwarding lane to other
nodes and the hosting lane for other nodes. The last two are separate, so two
nodes that forward to each other cannot starve each other. Each lane limits all
requests together, each service and each client. The two lanes between nodes
also limit each peer. A response body keeps its permit until it ends or reaches
the hold deadline, so without the client limit a few slow clients could occupy
the lane for every service.

The hosting node counts the client by the address that the ingress determined.
It copies an admitted request and gives the buffers back to the P2P transport
before the tenant runs, because a tenant decides how long its request takes. The
hosting lane bounds these copies: at most `proxy_max_inflight`, each no larger
than one peer message.

## Target selection

The affinity key chooses a one-based slot across the admitted replica count,
healthy or not. Leaving out an unhealthy replica would move the clients of the
others to different disks. Only a `GET` or `HEAD` without a body may use another
healthy slot, and only before dispatch. It prefers connected peers and local
listeners in cyclic slot order.

Hosting nodes refuse what an unregistered node forwards. An ingress therefore
applies their rule to itself: if the ledger does not list it, a read goes to its
own replica, a write fails before dispatch, and readiness reports the remote
slots as `Unreachable`.

The matched path belongs to one service version and process generation. Both
must still be current at target selection.

Readiness and ingress share the same health check. Readiness also asks whether
the replica runs the current config entries. Ingress does not: a host replaces
its worker after a config change, and until then the previous worker serves. A
replica observation must
fall between the current process's audited start and the timestamp of the
committed view. If the start event is missing, belongs to another revision or
generation, or disagrees with the admitted manifest hashes, no replica
qualifies. This also covers rollback to a previously healthy revision on the
same host. A peer still checks the running worker's generation before dispatch.

## Peer contract

The hosting node accepts a hosted request only from a registered peer or a
validator, and only for a service with a public route. It checks the sender
before the request takes a place in the lane.

One task owns the exchange with the hosting node, and its place in the
forwarding lane. The task ends with the answer, at the request's deadline or at
shutdown. A client that goes away does not end it, because the tenant keeps
running and keeps its place at the hosting node.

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
noncanonical and stale commitments fail closed.

The hosting node stamps a tenant response with the same commitment and the five
public served-revision headers. This is how ingress tells a tenant response from
the hosting node's own refusal. A tenant cannot imitate either, because the
hosting node removes `x-iroha-*` headers from what the tenant sends.

- With the commitment, ingress checks the served-revision headers and returns
  the response. A mismatch proves nothing, so its outcome is unknown.
- Without it, a known reject code decides. Codes that precede dispatch become
  `hosted_http_not_dispatched`, or 400 `hosted_http_request_invalid` if the
  request can never succeed. Everything else has an unknown outcome, including
  a deadline, because a timeout cannot show that the guest did not execute the
  request.

An informational status is not an answer, on either path.

## Dispatch

Torii checks placement, lease and runtime eligibility again after it connects to
the guest and before it sends the first byte. State locks do not span network
I/O. After that point the guest's answer stands.

The local HTTP client reports whether it wrote any part of the request. Only a
request that was returned unwritten counts as not dispatched. Torii never sends
a request twice.

Torii writes the framing of every response itself. It removes the tenant's
`Transfer-Encoding` and replaces its `Content-Length` with the length of the
body it sends. A tenant that sends contradictory framing therefore cannot make a
client read part of its body as another response from this node. An answer to
`HEAD` states the length only if the tenant states it, and 204 and 304 never
state one. These bodies are empty streams, because the router would give an
exactly empty body a length of zero.

## The boundary to Torii's own contract

Torii marks a committed tenant response with a private response extension.
Layers that rewrite errors, content types or CORS headers skip a marked
response. Failures that Torii itself writes are unmarked and keep Torii's error
contract and the operator's CORS policy. On the gateway routes, Torii also
leaves `Accept` negotiation, preflights and trailing slashes to the application.

The gateway marks a refused `OPTIONS` request that no tenant could have
received, and the CORS layer then answers the preflight itself. Every other
failed preflight stays a failure, also while a service is inactive. The tenant
might have refused it, and an approval would let the browser send what the
tenant refuses, even after an upgrade has restored the service.

A tenant route shares its browser origin with whatever else its host serves.
Operators must give tenants their own host names and never the API's. Torii does
not enforce this.
