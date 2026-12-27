# Disclosed monetary history on a phone

This isolated [example](examples/disclosed.rs) tests how small a self-contained
opening can be if the verifier sees the dependency graph. It replaces the
private polynomial openings and recursive SNARK verifier with a bounded
recursive check of the underlying monetary events and their authorizations.
It uses a separate allocation, signature domains and frame schema. No node,
production wallet, or private proof decoder accepts it.

**Only use fresh software test allocations.** A holder learns previous amounts,
fees, owner slots, references between transfers and opening nonces for
completed credits. The verifier reconstructs balances. This removes the
privacy of the private circuit. Latest-prefix approval also changes the
authorization guarantee. A holder cannot infer each earlier event's original
approval from the latest signature. An owner controlling an unused later key
can endorse an inconsistent past even without reusing a key. Two recipients
cannot detect a fork until sufficient evidence meets in the same book.

The separate [approved example](approved.md) requires the original
signature at each debit, receipt and exit. It changes the allocation
domain, the signed request, the row encoding and the history limit.
The rest of this document describes the disclosed example.

The approved example also supports a signed capacity refusal and a
terminal zero-value exit after spending the full balance. In the
prefix-only example an exhausted payer cannot close, which prevents
the settlement book from establishing coverage in that case.

Both examples retain authenticated receipt histories locally. Wallets
compare later histories with all observed prefixes before accepting them.
This neither adds unrelated rows to outgoing proofs nor detects a fork
that was never observed by the wallet.

## Verification contract

1. Provision a fresh [allocation](src/disclosed/grant.rs), 32-byte scope and
   four independent issuer pins. All four owners sign the roster and three
   distinct issuers certify those delegations. Each owner enrolls one ML-DSA-65
   key, a 16-byte identifier and eight independent one-time verification keys.
   The grant has a 36 KiB cap. Neither a proof nor a quote supplies the pinned
   issuer set or expected reserve.
2. The [wallet](src/disclosed/wallet.rs) issues an ML-DSA-signed request bound
   to the sender, recipient, amount, fee, recipient head and a fresh nonce.
   The payment signs the request digest and proof. The credit signs the
   payment digest and proof. A redemption signs the closing proof. Check
   canonical encoding and the outer signature before opening any history.
3. The [proof](src/disclosed/proof.rs) contains only events reachable from
   its root. Every local event follows the previous one. A credit also opens
   a specific debit in another row. The verifier recursively evaluates both
   parents, caches checked nodes, rejects cycles and missing parents, and
   requires every encoded event to be reachable. It checks unsigned 128-bit
   balance changes, fees, one exact load per funded owner, recipient and
   predecessor binding, single use of a debit, and full-balance exits.
4. Each head commits to the scope-bound grant, owner and sequence, previous
   head, debit head for a credit, balance, payout and encoded event. Each
   nonempty row ends with an [LM-OTS signature](src/disclosed/ots.rs) on
   its terminal SHA-384 head. The verifier recovers and compares the
   public key for that row and position. The grant pins the keys directly.
   The one-time component follows [RFC 8554 §4](https://www.rfc-editor.org/rfc/rfc8554#section-4)
   with SHA-256, n = 32 and w = 8. Tests include the final one-time signature
   from [Appendix F](https://www.rfc-editor.org/rfc/rfc8554#appendix-F).
   No LMS tree, hardware attestation or reviewed security claim is implied.
5. The settlement book replays each exit, rejects conflicting prefixes and
   repeated payouts, and checks the reserve before mutation. Transfer
   coverage requires both owners to have exited and every credited row to
   be a prefix of the settled history. The example verifies both exchanges
   against the exits. There is no external payout.

## Disclosed V1 framing

The [canonical Norito frame](src/disclosed/frame.rs) contains version 1,
stage, owner slot, one bounded body and a fixed 3,309-byte signature.
Stage 2 carries a request. The body is the payer byte, little-endian u128
amount and fee, 48-byte recipient head and 32-byte nonce. Stages 3, 4 and
5 carry a payment, credit and exit respectively. Their proof bodies start
with four single-byte row lengths and then each owner's row and its
1,124-byte signature in slot order. Empty rows have no signature.
An event's first byte fixes its entire layout.

| Event | First byte | Remaining bytes |
| --- | --- | --- |
| Bootstrap, load, exit | 0, 1, 2 respectively | None |
| Send | 0x20 plus recipient slot | LE u128 amount, LE u128 fee, SHA-256 offer commitment |
| Receive | 0x40 plus sender slot times eight plus sender event index | 32-byte quote nonce |

The event index is zero-based. A row can contain a one-byte bootstrap,
at most six intermediate events of at most 65 bytes each and one exit byte.
A conservative maximum body is `4 × (1 + 1 + 6 × 65 + 1 + 1,124) = 6,068`
bytes. At this length the Norito framing, header fields and signature
occupy 3,367 bytes. The resulting upper bound is **9,435 bytes per frame**.
The encoder and decoder also enforce an absolute maximum of 10,033 bytes.
This bounds the signed packet, excluding separate initial provisioning and
any outer carrier. An entire request, payment and credit exchange has three
packets. There is no proof fragment, pending remote check or per-payment
side file.

## Local checks

From this standalone workspace use Rust 1.99.1 with the locked dependencies,
the NDK tools on PATH, cargo-ndk and a fresh output directory. The first
command sequence requires no phone.

```sh
export RUSTUP_TOOLCHAIN=1.99.1 RAYON_NUM_THREADS=4 RUST_MIN_STACK=16777216
export CARGO_NET_OFFLINE=true
OUT="$(mktemp -d)"
export CARGO_TARGET_DIR="$OUT/build"
cargo test --release --locked --example disclosed
cargo run --release --locked --example disclosed -- run "$OUT/records"
cargo run --release --locked --example disclosed -- stress
python3 -B -m unittest test_disclosed_pixel test_disclosed_compare
cargo ndk -t arm64-v8a --platform 26 build --release --locked --example disclosed
llvm-strip --strip-unneeded -o "$OUT/disclosed" \
  "$CARGO_TARGET_DIR/aarch64-linux-android/release/examples/disclosed"
```

For an authorized USB Pixel 6 run
`python3 -B disclosed_pixel.py "$OUT/disclosed" "$OUT/replay-1"`.
The [runner](disclosed_pixel.py) checks the model, executable and extracted
records, launches an independent public verifier with the captured
SHA-256 hashes of the pins, scope and grant, runs a separate four-wallet
exercise, and removes temporary files. The captured hashes identify the
fixture for replay. They confer no issuer authority. The verifier takes
`verify DIR PINS_SHA256 SCOPE_SHA256 GRANT_SHA256` in that order.

Use three fresh processes under `replay-1` through `replay-3` and three
matching signed-parameter Spartan control logs `spartan-1.log` through
`spartan-3.log` in the same directory. Run
`python3 -B disclosed_compare.py "$OUT" "$OUT/disclosed"` for the
[offline comparison](disclosed_compare.py). This checks capture
consistency and sizes. It grants no physical 4 GB qualification.

TODO: independent cryptographic and custody review, privacy-preserving
openings, proof of each original event approval, durable atomic one-time
state, abandoned quotes, genuine reserve funding, revocation, cross-book
conflict handling and real 4 GB qualification remain open. Each of the
four wallets has just eight positions. A successful run cannot establish
unbounded offline circulation or the security of the private proof system.
