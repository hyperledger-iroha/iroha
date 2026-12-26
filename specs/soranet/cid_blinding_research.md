---
title: SoraNet CID Blinding Research Notes
summary: Privacy limits of public cache labels and experimental per-request derivations.
---

# CID Blinding Research (SNNet-2a)

## Motivation

An epoch salt is public. Anyone can evaluate a candidate CID under each
published salt. The resulting cache labels expose equality within an epoch
and permit correlation across rotations. The gateway also knows the canonical
CID. [Private reads](private_reads.md) carry the digest in the encrypted exit
layer and send no gateway header. The exit can still link requests.

## Design Summary

- The Salt Council still publishes a 32-byte salt per epoch via
  `SaltAnnouncementV1`.
- Gateways now accept the `Sora-Req-Blinded-CID` header containing
  `BLAKE3("soranet.blinding.canonical.v1" ∥ salt ∥ cid)` encoded with URL-safe,
  no-pad Base64. The salt epoch is advertised through the
  `Sora-Req-Salt-Epoch` header.
- Responses echo both `Sora-Req-Blinded-CID` (when supplied) and the canonical
  manifest identifier via `Sora-Content-CID`, allowing clients to verify gateway
  behaviour.
- `iroha_crypto::soranet::blinding` also exposes `CircuitBlindingKey` helpers
  for per-circuit and per-request derivations. These APIs remain available for
  the SoraNet handshake rollout, but the gateway currently ships the canonical
  (`salt ∥ cid`) variant while the Noise transport is wired up.

## Prototype & Evaluation

`iroha_crypto` includes targeted unit tests covering the new primitives:

- `canonical_cache_key_matches_reference` locks the canonical digest against a
  known hex output to prevent accidental domain changes.
- `resolver_matches_manifest_by_blinded_cid` exercises the gateway-side resolver
  that maps `Sora-Req-Blinded-CID` values back to canonical manifests.
- The higher-level `CircuitBlindingKey` tests remain in place so the handshake
  rollout can adopt per-circuit/request derivations without regressing coverage.

A request-scoped resolver would require an authenticated session, explicit
nonce handling, bounded lookup work and an interoperability contract.
The canonical gateway header has no alternate session-bound interpretation.
