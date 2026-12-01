# Dual post-quantum authorization for runtime boundaries and key rotation

## Decision under evaluation

Prototype ML-DSA-87 plus SLH-DSA-SHA2-256s as an additional authorization on rare runtime boundary changes and privileged consensus-key rotations. Both signatures would be required from each approving authority. This proposal would require a new governed definition. Ordinary transactions use ML-DSA-87 under a separately selected transaction authorization definition with an enrolled key for each participating account member. [Transaction authorization](transaction_mldsa87_authorization.md)

CIRG reports that the new quantum result is asymptotic and far more expensive at the standardized parameters than previously known attacks. Its recommendation to diversify mathematical assumptions motivates pairing a module-lattice signature with a stateless hash-based signature. The SHA2 variant also uses a different hash family from ML-DSA's SHAKE. Both still depend on collision-resistant commitments and the integrity of the authority registry. [CIRG statement, November 30, 2026](https://cirg.org/statements/1/)

## Who must sign

Runtime adoption anchors and startup floors require a statement from **every** validator. Each node authenticates its own certified history. For floor statements it must also restore the checkpoint and replay certified history. A dual attestation would supplement that validator's existing statement after those checks. The relayer has no authority to select the keys. The existing exact-quorum block certificates continue to authenticate history. [Runtime checkpoint records](runtime_upgrades.md#checkpoint-records)

For `RotateConsensusKey`, the authorized account would supply the dual approval. The executor would still check management permission, retained-validator binding, the proposed key record and its required proof of possession, the old/new pair, overlap and uniqueness. The authorizing key pair and the consensus key being installed have separate roles. [Rotation executor](../crates/iroha_core/src/smartcontracts/isi/world.rs)

## What both signatures cover

Enroll the two public keys together under one authority, role, immutable policy identifier and key epoch in committed State. Sign identical domain-separated canonical Norito bytes under the two named schemes. Include the network ID, execution root and governed selection, action type, authority, epoch and identifiers of both enrolled keys. For a boundary, bind the exact canonical record, its height, committee and relevant state and block commitments. For rotation, bind the full instruction, both key records or their canonical commitments, the activation height and a consumed monotonic sequence. The verifier resolves membership and keys from the authorized predecessor State. Each authority counts once only when both signatures validate.

Exercise substitution across signers, records, networks, roots, purposes and epochs, as well as missing halves, repeated members and stale rotation sequences. Loss of either signing key halts that authority's dual approvals. A deployment needs an independently governed recovery and enrollment process, including a way to revoke a compromised pair. Recovery must not turn a single surviving component into authority for an ordinary dual approval.

## Storage and execution

| Raw object | ML-DSA-87 | SLH-DSA-SHA2-256s | Pair |
| --- | ---: | ---: | ---: |
| Public key | 2,592 B | 64 B | 2,656 B |
| Detached signature | 4,627 B | 29,792 B | 34,419 B |

With pre-enrolled keys, one rotation approval adds 34,419 signature bytes. All-member checkpoint approvals add 137,676 bytes for four validators or 1,066,989 bytes for 31. These are exact raw additions, before Norito framing, existing signatures, authority IDs and the rest of the transaction. For comparison, the faster-signing SHA2-256f variant uses 49,856 signature bytes per member, taking the pair to 54,483 bytes. [FIPS 204, Table 2](https://doi.org/10.6028/NIST.FIPS.204) · [FIPS 205, Table 2](https://doi.org/10.6028/NIST.FIPS.205)

Before selecting a definition, encode full four- and 31-member transactions and check actual per-transaction, block, transport and storage limits. Measure SLH signing, both verifications and replay on supported nodes, including rejects. The existing ML-DSA verifier timings cover only one component. The SLH verifier, enrollment state, composite wire definition and activation would be separate implementation work.
