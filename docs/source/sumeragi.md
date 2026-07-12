# Sumeragi consensus

This release ships one live consensus protocol: **Sumeragi v2**. It is a
breaking first-release protocol, not an upgrade mode for the former actor.
Validators using another protocol version or consensus fingerprint are
rejected during the peer handshake, and a deployment must start from a fresh
genesis rather than mix protocol implementations.

The complete protocol, persistence rules, proof boundary, and operator profile
are documented in [Sumeragi v2 consensus](./sumeragi_v2.md).

## Live architecture

- `iroha_sumeragi_core::Reducer` is the sole executable consensus state
  machine. `iroha_core` calls this reducer directly; there is no reference
  engine or actor-mode selector.
- Every height freezes a signed `HeightContext`: chain/protocol identity,
  parent CommitQC, epoch, ordered roster and powers, Nexus/AMX commitment, DA
  layout, leader seed, and dual quorum policy.
- Global votes have only Prepare and Commit phases. A PrepareQC certifies the
  exact validated and durably stored body; a CommitQC decides it.
- View changes require a durably installed TimeoutCertificate. A local timer
  persists and broadcasts one timeout vote but never advances the view by
  itself.
- Every correctness-critical vote is persisted before signing. Lock and Commit
  intent are one atomic WAL record, and a decision is durable before block
  application.
- Control votes and certificates are retransmitted to the whole voting roster.
  There are no correctness-critical collectors.

## Configuration

The node-local `[sumeragi]` table contains only the constant round timeout,
validator/observer role, bounded block and queue limits, key policy, and NPoS
epoch/election policy. Consensus mode, DA layout, cadence, roster, voting
power, and Nexus/AMX context come from signed genesis/finalized state. Runtime
mode changes and DA disablement are rejected.

The Taira profile uses a 1-second block cadence and one constant 10-second
round timeout. The retransmission interval is derived as one fifth of that
timeout. All consensus-relevant shared settings are covered by the peer
handshake fingerprint.

## Torii and operations

`GET /v1/sumeragi/status` returns the authoritative v2 reducer snapshot,
including protocol/build/config fingerprints, height-context ID, durable
height/view, expected leader, lock/highest QC/last TC, body state, pending
persistence, and last committed block.

The former global endpoints `/v1/sumeragi/rbc*` and
`/v1/sumeragi/collectors` are not mounted. Global RBC READY/DELIVER,
collector routing, adaptive pacing, unilateral view changes, missing-QC
reacquisition, and runtime consensus-mode switches are not live protocol
features. Lane-local RBC commitments and deterministic chunk repair remain
lane/transport mechanisms and do not authorize global finality.

Operators must not delete or edit the v2 safety WAL to recover a stalled node.
Startup replays and re-synchronizes every complete hash-chained prefix before
network ingress opens, discards only an incomplete final append, and fails
closed on earlier corruption, identity drift, or a broken hash chain.

## Correctness boundary

Safety assumes authenticated signatures, collision-resistant hashes,
deterministic validation, faithful durable-write acknowledgements, and fewer
than one-third Byzantine validators by both count and voting power. Liveness is
conditional on post-GST delivery, a responsive dual quorum, terminating body
construction/validation/fsync, and a successful-round duration below the
configured timeout.

TLAPS modules under `docs/formal/sumeragi_v2/` prove the protocol invariants
and conditional temporal properties. Verus checks the executable reducer and
WAL-effect ordering; TLC remains a finite counterexample and trace-replay
tool. The exact outstanding proof boundary is maintained in
`crates/iroha_sumeragi_core/VERIFICATION.md` and must be empty before a full
deductive production-correctness claim is made.
