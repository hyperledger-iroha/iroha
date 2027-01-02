# Experimental receiver for XMSS attestations over Sumeragi commits

This crate shares the [existing proof relation](../../../crates/fastpq_prover/src/backend/xmss_stark.rs),
[verification code](../src/stark.rs) and [kernel](../kernel/src/lib.rs).
The default build excludes witness generation and the prover.
The optional `iroha_core` feature `xmss-finality` enables the prover for
the experimental node integration.

The [batched Keccak reduction](../README.md#one-keccak-reduction-across-both-domains)
uses transcript domain `iroha:fastpq:xmss-160:joint80-gkr12-whir4:v1`.
Update both endpoints together and regenerate experimental proofs. The
receiver rejects proofs produced with the earlier pair of reductions.

## Authority and inputs

The caller must authenticate the epoch and the ordered XMSS public keys independently.
The founding signature must cover the initial seat associations. Every change of keys
needs authentication by the preceding schedule. Never accept a self-described
committee, permutation, statement root or set of public inputs from a proof server.

For each decided successor, rebuild the 165-byte canonical Commit signing preimage
from the verified QC and take its seat mask. The view in this preimage is the view
of the block header: `view_change_index`, equal to the native `origin_view`. Nodes can
keep valid certificates of different views for one block, and the header gives all of
them the same message. When using the experimental paired verifier,
`HybridVerifier::verify_commit` checks both the ML-DSA-65 list and the BLS aggregate.
The returned handle exposes the original BLS QC for external SCCP, the native
hybrid digest and the certified vote with its signer mask. Apply the header view to
that vote before passing it to this receiver.
The caller must still establish global finality and the execution history.

Supply keys in the original committee order. Bit i identifies seat i.
`Batch::push` requires an exact quorum, 4–31 seats of size 3f+1, contiguous
heights after genesis and a single instance and epoch context. Start a new batch
at each epoch boundary and after 256 commits. The caller checks continuity across
batches. Each 40-byte message binds the ordered roster and the original vote.
The [schedule](../src/receiver.rs) uses a distinct domain from synthetic benchmarks.

## Qualification limits

Only use disposable test keys. The experimental index is 2 × height − 1.
Only one finalized attestation may consume an index under a given key, including
across restarts and conflicting views. A deployment needs crash-safe index
reservation, recovery, key rotation before exhaustion and an audited signer.
This package supplies none of those services. It does not enable a consensus
suite, alter the SCCP verifier, or change genesis. The batch proof concerns
validator attestations. Anonymous ballot validity is checked separately.

Run the receiver tests from this directory with the pinned Rust compiler,
Python 3 and Git available.

```sh
cargo test --locked --release --features prover --test commits
```

The additional ignored test consumes the public test export produced by the
Uranai poll replay suite. It generates disposable keys from the complete test
corpus and never reads a validator key.
