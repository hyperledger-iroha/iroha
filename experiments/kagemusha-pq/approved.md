# Disclosed history with original event approvals

The [approved example](examples/approved.rs) is an independent executable
for offline software fixtures. Its public proof reveals amounts, fees,
prior transfers, slots and relationships to peers. Even requesting a
payment discloses the recipient’s contributing history to the payer.
It cannot meet a requirement for private recursive proofs.

## Authorization

The executable fixes the domain `KAGEMUSHA-PQ-EVENT-APPROVALS-V1` in the
allocation, event heads, offers and signed frame context. There is no
profile selector in a frame. Each owner’s ML-DSA-65 delegation covers the
suite, the literal `BOOTSTRAP-ZERO-AND-LOAD-EXACT-ALLOWANCE`, the roster
root and its slot. The [grant](src/disclosed/grant.rs) permits only a
zero bootstrap followed, for funded owners, by the exact prescribed load.
The wallet erases the corresponding unused one-time keys in sequence.

The [monetary replay](src/disclosed/proof.rs) uses the same parent
checks and event tags as [disclosed replay](disclosed.md). Each row’s
events are followed by the original 1,124-byte LM-OTS signatures of every
Send, Receive and Exit in that row, in event order. The enrolled key
index equals the event position including bootstrap and load. A later
valid signature over a different past cannot replace an earlier one.
Reusing a one-time key across forks remains unsafe. Tests use ephemeral
software signers with no rollback-resistant storage.

## Request and transfer

The signed request appends the recipient’s proof to its 113-byte terms,
prior head and nonce. The payer verifies that proof and requires the
recipient’s head and load state to match. Both parties compare
authenticated histories with locally observed prefixes. The payer
checks the union of both histories before spending a key. Shared rows
count once. The signed payment carries the payer’s causal history.
The credit must carry exactly the combined history and the newly signed
receipt. The settlement book can combine many compatible histories.
Only an individual proof has the transfer budget.

A proof has four single-byte row lengths, at most eight deterministic
events, four transfer events (each debit or receipt counts separately)
and one exit. A conservative body bound is
`4 + 8 + 4 × (65 + 1124) + 1 + 1124 = 5893` bytes. A request reserves
two transfer positions and cannot contain an exit. Its body is at most
`113 + 4 + 8 + 2 × (65 + 1124) = 2503` bytes. At the maximum proof size,
the outer signature and Norito frame add 3,367 bytes for a total of
**9,260 bytes**. Both endpoints enforce the 10,033-byte frame ceiling.
Provisioning and carrier overhead are separate. A request, payment and
credit together can exceed the single-frame budget. The exit proof can
also exceed the independent 5,120-byte production proof limit.

A direct payment followed by a return consumes four transfer positions
in the last receipt. The next transfer fails before debit authorization.
The payer can send a stage 6 signed refusal, bound to the exact request,
with its original proof under the owner-prefix role. To release the
reservation the receiver verifies that history, rules out an existing
debit for this offer and verifies permanent exhaustion or a terminal
payer. A compatible extension cannot remove a transfer or undo an exit.
A transient balance error, altered response or refusal for a previous
nonce cannot release a request. This mechanism requires the payer to
respond. A wallet that spent its entire balance can sign a zero-value
close immediately after the debit, so settlement still covers both
parties and cannot reopen the spent row.

Exact retries work while the wallet is alive. TODO: resolve abandoned
requests, insufficient-funds refusals and interrupted debits with durable
custody and a reviewed recovery protocol before any real use.

## Validation

Run in the same local environment as the [disclosed example](disclosed.md).
The four-owner maximum-reserve fixture performs two transfers in each
of two independent pairs and closes all four owners. The prefix-only
fixture separately exercises 32 positions. Their capacity results
are specific to their own formats.

```sh
cargo test --release --locked --example approved --example disclosed
cargo run --release --locked --example approved -- stress
cargo run --release --locked --example approved -- limits
python3 -B -m unittest test_approved_pixel test_approved_compare
```

For a separately authorized USB test build the `approved` example for
arm64 Android as in the disclosed instructions. Pass the stripped
executable and a new output directory to `approved_pixel.py`.
`approved_compare.py` checks three complete runs and three Spartan
controls. Neither timing nor memory observations on a larger phone
establish performance on 4 GB devices.
