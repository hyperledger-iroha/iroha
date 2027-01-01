# Contextual BLS single-signature verification

Both BLS orientations use `uncached.rs` for point decoding, for the
single-signature relation and for same-message aggregates. The fixed blst core
decides acceptance with one decode per point: only the canonical compressed
encoding of a nonidentity point of the prime-order subgroup passes. For refused
bytes `canonical.rs` runs the W3f/Ark decoder, whose roundtrip uses fixed
96-byte backing, only to name the reason; its answer never makes the input
acceptable. That reason must stay exact, because a refused consensus-key
registration records its text in the block. The synchronous blst hash-to-curve call borrows the message without
retaining it.

The transcript is Iroha's existing W3f basic-ciphersuite prefix followed by
`for signing messages` and the message, with the one-byte hash-to-field DST
`[1]`. It is not the Ethereum PoP transcript. Wire bytes and this transcript
are shared across all hardware.

`Signature::verify` validates the public key first, then returns `BadSignature`
for all-zero or wrong-length signature material. The typed `BlsImpl::verify`
diagnoses all-zero signature material before typed-key identity. Other parser
reasons retain exact canonical/identity/decoder distinctions. Supplied typed
keys must also pass subgroup validation; manually constructing a point does
not bypass the public verification contract.

Ordinary verification may retain an exact positive-verdict cache. The digest
only selects a bucket; full public-key, message and signature bytes establish
a hit, after canonical parsing. It does not retain a prepared-key cache or
enter the generic decoded-key cache for BLS. Admission calls the same parser
and relation without any retained verification cache.

The parser retains the actual typed `ark_serialize::SerializationError`; it
never infers a decoder reason from input flags. The supported borrowed point
decoders return allocation-free failures. The ordinary public `Error::Parse`
adapter materializes its exact diagnostic String outside that core.
Positive-cache backing, public diagnostic Strings, aggregate verification,
PoP cache retention and signing allocations have separate lifetime owners.
This single-signature boundary does not establish their funding or complete
authenticated-State capture.

`uncached_tests.rs` verifies independently generated W3f and blst signatures,
exact upstream message points and allocation observation. Permanent
`consolidation_tests.rs` controls assert a compact table of specified parser
diagnostics, facade precedence, every compressed-flag family, field boundaries,
suffixes, typed subgroup tripwires and retained-cache bypass. `uncached_tests.rs`
also compares both decoders over generated encodings, including every prime
component of both cofactors, and generated aggregates with the retired W3f
relation, which is compiled for tests only. Shipping source contains no copied
retired parser or single-signature verifier.

## Shared pairing product

The contextual and consensus suites and the Ethereum sync-committee verifier
hash their messages under their respective domains before entering the shared
pairing code. For checked G1 keys and a checked G2 signature, bilinearity gives
`Π e(pk_i, H_i) = e(g1, σ)` exactly when `Π e(pk_i, H_i) · e(-g1, σ) = 1`.
The compact orientation checks `e(H, pk) · e(σ, -g2) = 1`. Each product checks
one signature or one aggregate. Independent signatures retain independent verdicts.

`pairing.rs` appends the inverse signature term before flushing the remaining
message terms, sharing Miller-loop squarings within blst's eight-term buffer.
The committed product needs one final exponentiation. For G1 keys a final
identity hash is flushed before the signature to preserve blst's single-term
infinity rule.
Tests compare both orientations with separate pairings and cover the signature
filling a buffer or starting a fresh one.

## Consensus suite

`consensus.rs` (`iroha_crypto::bls::consensus`) is the only BLS API that signs
under the IETF min-pk proof-of-possession tag `DST_SIG`
(`specs/sumeragi.md` §1 item 6). The verify-only Ethereum sync-committee API
uses the same hash-to-curve tag. Consensus signs `SHA-256(P)` only for a preimage `P`
that matches one allowlist row exactly (Sumeragi kinds `0x01`–`0x05` and the
RS16 availability statements); `ConsensusDigest` has no other constructor.
Signing reuses the checked scalar decoding and blinded split of `signing.rs`
with no augmentation. Verification requires canonical, in-subgroup,
non-identity points, a non-identity aggregate key, PoP-admitted keys without
repetition (per group) or keys from an authenticated committee root, and
distinct digests across `AggregateVerify` groups. Every consensus verifier runs
on one `blst` pairing context; `ConsensusAggregateScratch` admits its exact
backing before allocation like `BlsNormalAggregateScratch` and then verifies
without heap allocation. Both owners reserve the exact checked upstream u64
layout fallibly, retain the original physical allocator error separately from
the caller's admission refusal, and deallocate before releasing their custody.
The free functions and portable verdict-only adapters use a bounded stack
context with the same raw operations and verification relation. Its audited
size is checked against the linked blst implementation before entering C; no
physical allocator failure is converted into a cryptographic rejection. A
linked context outside `1..=4096` bytes would make those adapters reject every
valid signature, so `consensus::check_pairing_geometry` reports it and node
startup refuses such a build; the heap owners refuse an empty context with a
typed `UnsupportedGeometry` error before reserving or entering C. Relation
tests cover 1 to 21 message groups, crossing blst's eight-term buffer flush, against an
independent multi-Miller-loop reference. The
w3f transcript above and the w3f proof of possession are unchanged, so neither
suite's signatures verify in the other.
`fixtures/sccp/bls_consensus_rust_v1.json` holds the shared vectors; its unit
test regenerates the file and fails on any difference.
`consensus/tests/python_reference.rs` reproduces every row of the independent
Python reference `bls_consensus_v1.json` (`scripts/sccp_reference`), including
RFC 9380 vectors and a captured Ethereum mainnet sync-committee aggregate.
