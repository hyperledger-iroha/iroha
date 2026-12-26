# Pinned first-release history

These canonical frames contain the node-test genesis and two certified `Log`
blocks from four validators. The manifest pins their bytes, block hashes,
complete World root and execution tip. Strict replay must reproduce every
stored certificate and the pinned State.

The manifest also holds the Makoto observer bootstrap in `observer_checkpoint`.
The capture derives it from the signed genesis, the executed genesis receipt
and the chain label. The observer selects its current certificate reader with
`wire_profile = 2`. A matching bootstrap alone establishes no successor receipt.

The synthetic genesis selects the [ABI V1 host](../../../specs/runtime/ivm_host_profiles.md)
through the baseline runtime catalog. The signed payload retry interval is
250 ms. Both successors carry CommitQCs with length-prefixed signature bytes.
The third proposal binds the parent certificate. Regenerate the executed
genesis and both certified successors together.

The history uses the fixed 221-byte SCCP finality header followed by the canonical
execution-result body. Its World schema includes SCCP committee generations,
liability clock, degradation state, retained anchor state, `merge_hint_roots`
and `merge_global_state_root`. Native proposal, vote, timeout, echo and
signed-availability messages use the allowlisted SHA-256/DST_SIG consensus suite.
Changes to these canonical wire, State or signature formats require a fresh
genesis and store for this first release.

The capture is produced by `capture_pinned_first_release_history` with four
real validators, the current compiled SCCP profiles and the confidential-policy
digest. Its signed genesis carries exactly one `crypto_admission_policy_v1`
parameter with Ed25519, Secp256k1 and BLS-normal enabled, a 16 MiB block cap,
10 MiB transaction cap and 64 KiB block reserve. Strict replay must reproduce
the pinned World root and execution tip and reject altered stored frames. The
actual capture digest is recorded in `specs/first_release_history_cutover.json`.

This local fixture cutover does not reset or change a live network. The producer,
replay check and regeneration procedure are defined in
[`specs/first_release_history_cutover.md`](../../../specs/first_release_history_cutover.md).
