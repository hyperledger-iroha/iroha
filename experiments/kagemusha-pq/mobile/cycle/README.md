# Two-parent packed wallet

The [overlay](wallet.patch) uses the [four-lane argument](../packed/README.md)
for every proof, including bootstrap, credit, re-spending and redemption.
A return credit can be spent again. **No profile here qualifies for use
with money.** This fixes the recursive interface. The proof still exceeds
both size limits, and privacy and post-quantum proof security remain open.

## Local reconstruction

Each step contains one monetary transition and two proof inputs. The
selectors determine which of the two parent slots must be active. Both
slots execute a complete verifier.

An active state has 147 monetary inputs followed by the four words of the
circuit digest and four words of the fixed-column root. Both values are
recomputed from a local build. The grant and independent pin bind their
ordered hash. Every active parent carries the same suffix as the child.
An unused slot contains a real proof for a constant inactive key with the
same geometry and 155 zero inputs. Its relation and key are compiled
before finalizing the active circuit. Only the prover constructs that proof.

Each sizing pass incorporates the prior common data. The builder checks
exact equality of common data after inserting the inactive key. The measured
pre-finalization counts were 24,385, 25,283, 25,322, 25,322. The final
domain has 32,768 rows. The pin identifies a circuit, not an issuer roster.

Both parents check the two PLONK quotient identities, derive all ten
normalized projections, run seven column folds, and authenticate all 165
claims via 42 interleaved groups plus the shifted opening of group 30.
This profile uses three arity-16 folds with 32 final coefficients. The
stock FRI geometry comments in the common builder concern its sizing
parameters. Upper path hashes are shared in the circuit. The encoded
opening still carries all seven full paths at each of 22 positions.

## Reproduce

From the experiment directory use a new external directory and the
offline Cargo cache used by the packed study. Keep the public records
from separate builds in distinct directories. The compile step derives
the fixture pin independently of any transfer. The program generates
temporary identities and uses no live issuer or funds.

```sh
set -eu
umask 077
out=$(mktemp -d)
python3.12 -B mobile.py --cycle-study "$out/stage"
cd "$out/stage/wallet"
export CARGO_TARGET_DIR="$out/target" RUST_MIN_STACK=33554432 RAYON_NUM_THREADS=6
cargo build --locked --release --offline
cargo test --locked --release --offline --lib --bins -- --test-threads=1
cargo test --locked --release --offline --test relays --test reserve -- --test-threads=1
bin="$CARGO_TARGET_DIR/release/kagemusha-pq-recursive"
"$bin" pin > "$out/pin.log"
pin=$(sed -n 's/^pin=\([0-9a-f]*\) .*/\1/p' "$out/pin.log")
"$bin" run "$pin" 1 "$out/public"
"$bin" verify "$pin" "$out/public"
```

The reader uses 13 public files. These are the test roster, signed grant,
three requests, three payments, three credits and two signed redemptions.
The roster is a disposable fixture. A real deployment would require
independent approval of the issuer keys. The settlement example accepts
the circuit pin directly and independently checks the roster, grant and
journal checkpoints. No serialized proving key or public column cache
is accepted in these profiles.

## Three transfers from a 100-unit reserve

| Sender | Recipient | Amount | Fee | Signed payment | Standalone Send proof | Signed credit |
|---|---|---:|---:|---:|---:|---:|
| A | B | 10 | 0 | 129,748 | 126,500 | 129,684 |
| B | A | 4 | 1 | 129,845 | 126,597 | 129,684 |
| A | B | 3 | 0 | 129,909 | 126,661 | 129,684 |

Sizes are bytes. Standalone includes restored public inputs and history.
The largest standalone proof across all transfers and exits is 126,725
bytes. The complete 126,253-byte opening is constant across these proofs.
The three signed requests each occupy 3,650 bytes. Settlement pays 91 and
8, retains 1 as the fee and rejects a second settlement of either note.
The [padded variant](../padded/README.md) uses the same lengths.
