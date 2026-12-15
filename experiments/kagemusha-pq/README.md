# KAGEMUSHA · experimental recursive wallet

This standalone Rust workspace runs offline with freshly generated software
keys and a local allocation. It has no node entry point, wallet import,
production proof selector, deployment path or network client. The existing
KAGEMUSHA protocol and its accounts keep their existing behavior.

## What is verified

* Four independent ML-DSA-65 verification keys are pinned. Three sign a
  canonical Norito grant binding the whole roster, scope, circuit and four
  enrollment entries. The verifier supplies the expected scope, circuit and
  total reserve. It rejects duplicate owners, signers and overflow. A grant
  is an experimental allocation. Only an independently secured ledger could
  establish that money was actually reserved.
* The circuit exposes the common grant root, slot, sequence, operation, state
  head, operation tag, event digest, bounded history and cyclic verifier data.
  Each step reopens the enrollment leaf using a private owner secret. It binds
  the previous balance to the previous head, using four range-checked 32-bit
  limbs with explicit carry and borrow constraints.
* Bootstrap forces zero. Load consumes the exact approved allowance only
  immediately after Bootstrap. Send debits amount plus fee. Receive verifies
  the recipient's predecessor and the actual sender proof in the same circuit.
  It recomputes the sender's transfer tag from the grant, parties, recipient's
  exact predecessor, nonce, amount and fee. Only the amount is credited.
  Redeem closes the wallet for the entire balance at its enrolled destination.
  The final event is reserved for redemption.
* Both recursive verifier gadgets always run. An absent child selects a
  separately domain-separated, fixed, empty circuit. Every active child uses
  the current verifier and carries the same verifier data. The outer verifier
  checks those data against the locally compiled key. It never selects a
  circuit from payment bytes.
* Every occupied history position carries an ML-DSA-65 approval of its
  grant root, slot and sequence index, and head. Subsequent recipients and
  the settlement verifier check the complete ordered set against the proved
  history. These signatures are checked **outside** the arithmetic circuit.
  ML-DSA-65 also signs the Request, Payment, Credit and Redemption envelopes.
  Domain-separated SHA-384 transcripts bind lengths, roles and preceding
  records. The payment proof binds the transfer terms. The recipient's credit
  proof binds the sender's resulting head and tag.
* The settlement book checks signed, proved exits, rejects a second payout per
  slot and rejects conflicting histories before mutation. Separate books
  cannot enforce global uniqueness. In-process retries can retrieve a pending
  request, payment, receipt or redemption note.

## Proof and transport boundaries

The backend is [qp-plonky2 1.6.0](https://docs.rs/qp-plonky2/1.6.0/).
The circuit uses Goldilocks with a quadratic extension, a Poseidon2
permutation, polynomial commitments using Merkle trees, FRI and witness
blinding. Native and recursive hash modes agree on overwrite absorption,
length-tagged leaves and constrained sibling order. See [suite.rs](src/suite.rs).
This profile uses 130 wires, 80 routed wires, 43 queries, rate 1/8, one
grinding bit, arity-eight reductions and cap height four. The backend's 128-bit
target is a conjectured FRI estimate. A reviewed quantum security level,
zero-knowledge analysis of this composition, hash parameter review, recursive
index decomposition assumptions and side-channel assessment are outstanding.
The [ML-DSA standard](https://csrc.nist.gov/pubs/fips/204/final) covers the
signature primitive. It does not certify this wallet or proof system.

The local Norito envelope uses one V1 compact layout, twelve bounded slots
and a 2 MiB frame cap. Each field is bounded by 1 MiB and by the stage's
specific shape. The raw backend proof is opaque to Norito. Its decoder checks
the locally derived proof shape, every base-field encoding, all path depths,
public count, full consumption and bytewise round trip before verification.
Approvals have one fixed 3,309-byte signature per occupied position in
wallet-major order. No signature bitmap or history length comes from a peer.
The records exceed current KAGEMUSHA compact transport limits.

## Run locally

Use an isolated Cargo target directory with the repository's normal Rust
toolchain. These commands start in `experiments/kagemusha-pq`. The native
program takes no wallet data or keys.

```sh
export RAYON_NUM_THREADS=4 RUST_MIN_STACK=16777216
cargo test --release --locked -- --test-threads=1
cargo run --release --locked
cargo run --release --locked -- pin
```

The no-argument run creates a new allocation of 100, sends 10 to a second
wallet, spends 4 back with a fee of 1, then verifies payouts of 94 and 5.
It checks both replays. `run PIN ROUNDS NEW_DIR` additionally checks the
64-character lowercase circuit pin and saves the first round's public test
records. `verify PIN DIR` rechecks both payouts and requires both exchanges to appear
in their authenticated histories in a separate process. Its roster comes from the exported test session. An independent trust
anchor is required for a real counterparty. The export includes clear payment
terms and public keys. No owner secret, signing seed or witness is exported.

For the USB runner, build the same locked package with cargo-ndk for
`arm64-v8a`, API 26, strip a copy of the executable with the NDK
`llvm-strip`, then run the following with a separately compiled host pin.

```sh
python3 -B test_pixel.py
python3 -B pixel.py "$ARM64_EXE" "$NEW_OUTPUT_DIR" --pin "$PIN" --rounds 1
```

The runner targets a single USB Pixel 6. It creates a temporary directory,
checks the transferred executable, runs four workers, verifies ten public
outputs by SHA-256 and removes its own temporary files. It installs no APK.
Stage times are monotonic wall times. Android VmHWM is a cumulative process
high-water mark. The two wallets share one engine. Compilation includes the
inactive proof. Each new state is proved and checked before local mutation.

## Outstanding work

TODO: replace the fixed four-slot, eight-event public history with a reviewed
bounded-memory design satisfying KAGEMUSHA privacy and longevity requirements.
Current heads are linkable. A copied software wallet can create two valid
branches before their histories meet. Detection at settlement cannot guarantee
an offline recipient will be paid.

TODO: implement a separately reviewed hardware-backed authorization and
anti-rollback boundary, durable atomic wallet and settlement state, authenticated
funding, revocation and recovery. An interrupted session loses in-memory state.
The experiment has no production account, chain finality, protected display,
confidential transport or activation authority. Keep all tests local.
