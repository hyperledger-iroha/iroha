# Standalone ballot resource model

The [checker](../scripts/check_parliament_ballot_resource_accounting.py) binds
these formulas to 86 Rust source files, five build inputs and the
[locked packages](../docs/validation/parliament_ballot_resource_bindings_20261222/README.md#lockfile-identity)
that the two ballot crates can reach.
It fails if any of them changes. This is a conditional requested
allocation ceiling and a separated arithmetic/hash/loop inventory for the
standalone implementation. It is **not complete verifier work, a production
allocation certificate, a cycle/deadline bound, or profile qualification**.
The production `complete_certificate` and `profile_qualified` flags stay false.

```sh
python3.11 scripts/check_parliament_ballot_resource_accounting.py
python3.11 -m pytest scripts/tests/check_parliament_ballot_resource_accounting_test.py -q
```

`--require-complete` intentionally exits 1. The generated JSON contains each
phase's buffers, primitive counters, table weights, source hashes and
assumptions. Routine Rust benchmarks are not repeated for this model.

**The pinned source is older than the current verifier, so the checker rejects the
current tree.** The tables and counts here describe the pinned source. The text
below names where the current source differs; its model needs a new audit before
any figure is restated.

## Boundary and allocation assumptions

The cold path is a bounded `TEST_RECORD` slice, profile compilation, statement
decoding, and ordinary registration/vote verification. The record decoder
borrows its two fields. Decoding bounds copied fields before allocation.
Ordinary verification is also reported separately: it compiles one profile;
the cold path compiles two. Cold registration additionally recomputes the body
digest; cold vote additionally validates/hashes its list once. No prover or
credential-secret operations are included.

The allocation model counts requested `GlobalAlloc` layouts, with 64-bit
`usize`, `Key<Gf256>` of 40 bytes, and `Tree` metadata at most 24 bytes. Those
are explicit target/layout assumptions, not language-level representation
promises. Slices, vector headers, fixed objects and stack frames are excluded.
An existing caller's `Vec` can have arbitrarily large spare capacity even when
its length is valid. Therefore caller-owned inputs are excluded; the optional
record column below adds **exactly** a canonical record's length, assuming that
is its complete backing allocation. It does not bound arbitrary callers.

The checked allocation policy is Rust 1.99.1 commit
`58cf8f9c35b355199727627d07ae34a4e2846d67`. Its
[RawVec growth](https://github.com/rust-lang/rust/blob/58cf8f9c35b355199727627d07ae34a4e2846d67/library/alloc/src/raw_vec/mod.rs)
uses the larger of twice the old capacity, the required length and its small
minimum; its stored capacity follows the request. Six relevant alloc sources
were checked byte-for-byte against this toolchain's installed rustdoc HTML;
their SHA-256 hashes are in the JSON. The model bounds grow-only buffers by
twice final length, with another half-capacity during reallocation. Known
frame appends are modeled individually. This does not bound internal malloc
metadata, size classes or temporary allocator storage.

Profile compilation's CRT word and byte buffers have a conservative envelope
of 421,520 candidate / 418,520 comparator bytes, including growth overlap.
After those buffers drop, descriptor construction holds 12 parameter bytes,
16 dimension bytes and its growing frame; its 796-byte envelope is separately
listed and is dominated by the CRT phase. The profile returned is fixed-size.

The [provider layout receipt](../docs/validation/parliament_ballot_b6/provider-layout.md)
compiles the pinned AES provider for four 64-bit targets in both feature modes.
Each provider requests 960 bytes; alignment differs. The checker validates
the source hashes and retained LLVM IR before specializing its symbolic
provider term. In the pinned source only one provider Box can be live: node
expansion, leaf commitment and small-VOLE expansion construct/drop theirs
sequentially. The current generator keeps its key schedule on the stack and
requests no heap memory. This receipt executes no target code and establishes no
provider stack bound.

| Row / role | Seats | Verifier-owned requested bytes, upper bound | With exact-capacity canonical record |
|---|---:|---:|---:|
| Candidate registration | — | 2,327,194 | 2,493,366 |
| Candidate vote | 3 | 3,452,826 | 3,686,806 |
| Candidate vote | 500 | 3,580,058 | 3,877,654 |
| Candidate vote | 1,000 | 3,708,058 | 4,069,654 |
| Comparator registration | — | 6,028,543 | 6,144,065 |
| Comparator vote | 3 | 6,023,679 | 6,182,721 |
| Comparator vote | 500 | 6,150,911 | 6,373,569 |
| Comparator vote | 1,000 | 6,278,911 | 6,565,569 |

The charged worker decodes the statement inline. The separate timing
example retains a boxed statement and starts with the record already live.
The [measured heap comparison](../docs/validation/parliament_ballot_resource_bindings_20261221/charged-peaks.json)
accounts for both differences before comparing their peaks.

These are conditional source-model bounds, not measured RSS. Candidate peaks
at transposition; comparator peaks during BAVC reconstruction. The JSON
explicitly includes BAVC's return offset/hidden-index copies; seed storage and
conversion scratch; retained gate/delta/mask buffers; QuickSilver scratch and
vote selector products. In the pinned source the original columns drop before row
allocation. The current source has no lifted copy: the rows (1,712,128 bytes for a
candidate vote) are made from the original columns (1,661,104 bytes), which stay
live, with 24,576 bytes of tables and sums. Gate-head
buffers and mask-product temporaries drop before the lift. Some small disjoint
temporaries are summed conservatively. Large phases are never summed together.

## Arithmetic, hashing and bounded loops

Let `l` denote witness bits, `C` total constraints, `R` revealed leaves, and
`S` list entries. Full GF(2^256) multiplication, `mul_u64`, `mul_bit`, and
GF(2^256)-by-GF(2^768) leaf multiplication are separate units. Each leaf also
performs one affine GF(2^256) multiplication. Full products use 16 carry-less
word products, scalar products four and extended leaf products 48.
`clmul64_calls_upper_bound` counts these logical products. The portable path
uses `clmul64`. With `accel`, supported CPUs use PMULL or PCLMULQDQ.
The current source reduces the sum of up to eight products once and computes seven
powers of each evaluation point for that; the products of the sums are the same.
Both paths give identical results.
CPU detection, instruction costs and scheduling delays are outside this count.

The relation's addition-degree alignment is included. Registration emits
75,136 products, 192,044 alignment products and 36,736 constraints. Vote emits
`113024+S` products and at most 289,864 alignment products, plus 55,427
constraints. Every constraint has a full multiplication to lift its degree,
even when the corresponding power is one. Booleanity, both universal hashes,
Delta powers, masking and coefficient evaluation are additionally counted.
Coordinate masking and **public-bit construction** both use `mul_bit`.

For vote multiplexer work, `P` is the number of set bits in the list and `Z`
the number of bit columns containing a one. The model uses `P<=1024*S` and
`Z<=1024`. This is a safe ceiling; no claim is made that a sorted distinct list
attains both maxima. The fixed CRT matrices instead use actual table weights:

| Matrix | Candidate set bits | Comparator set bits |
|---|---:|---:|
| G | 88,281 | 87,345 |
| W_CRT | 30,584 | 31,102 |
| W_TREE | 30,807 | 32,163 |
| W_GATE | 88,020 | 89,170 |

Column application XORs `width*weight` bytes while testing every matrix entry.
For `W_CRT` the current source instead adds entries of byte tables, one per four
neighbouring columns, to 64-byte strips of every row.
The independent all-bits ceiling is also reported. Matrix/vector multiplication
visits every packed word regardless of weight; it uses distinct word-and-XOR,
parity and output-bit operations. Shape and padding checks reject malformed
table parses.

PRG bounds include separate provider constructions/Box allocations, logical
AES input blocks, calls to the provider's slice-encryption interface and output
bytes. The bounds permit all `L-1` internal GGM nodes, although hidden paths
are skipped. Every revealed leaf has a leaf expansion and a small-VOLE
expansion. The current source allocates no provider and prepares no decryption
state; the pinned source did both. Batching may compute unused lanes, which are
not priced as AES blocks. Verification hashes the supplied counter once and never grinds.

Sponge counts include every domain byte, the 77-byte prefix, absorb padding,
and additional squeezes. H5 takes **two** Keccak-f permutations per gate;
challenge 1 needs an additional output permutation. Profile, body/list,
authorization and message hashes are separated from backend hashes. Registration
uses maximal bounded body/context fields; vote reports S=3, 500 and 1,000.

The JSON separately bounds tree traversals, padding checks, mask folding,
corrections, matrix application, transposition and list comparisons. Finite
byte-copy, initialization, drop-zeroization, encoding/decoding and ordinary
scalar control/check work are **not a complete charged schedule** here. In
particular, a list of cryptographic counts must not be presented as total
`B_work` or used to set an admission stamp difficulty without those terms and
an explicit charge model.

The separate [front-end charge worksheet](../scripts/parliament_ballot_frontend_accounting.py)
and [receipt](../docs/validation/parliament_ballot_b6/frontend_accounting.json)
add named logical bytes and checks for test-record parsing, bounded field/list
copies, frame writes, profile CRT serialization and explicit public-buffer
initialization. The current worksheet and model share one source inventory.
The linked receipt is historical. The focused tests use
independent frame bytes, fixture CRT digests and decoder traces, including
oversized fields and a declared-size mismatch after list allocation. A per-`S`
bound applies to actual list length, never the untrusted declared size; arbitrary
vote inputs use the 1,000-entry bound. These categories are not equal-cost
machine instructions, and hash input bytes must not be counted again as sponge
permutations. Backend/provider byte and scalar work, relocation and compiler
effects remain outside this additional subset.

## Remaining certificate terms

The [V1 accounting extension](../docs/validation/parliament_ballot_resource_bindings_20261221/README.md)
checks the envelope and shared context, work stamp, signature and transaction
framing, logical verification schedule and conditional allocator placement.
Binding activation remains disabled. A complete 64 MiB workspace bound
also needs target-specific stack/provider scratch, compiler spill/copy effects,
allocator overhead, failure behavior and concurrency scope. Constant-time and
secret erasure need independent implementation review; verifier inputs are
public, and resource ceilings do not establish prover leakage properties.
This model changes no Rust protocol implementation or activation gate.

An unrelated root-lock edit invalidated the earlier source pin.
The [provenance and frozen lock](../docs/validation/parliament_ballot_b6/post-qualification-lock-change.json)
preserve the reviewed source. The [isolated reconstruction](../docs/validation/parliament_ballot_b6/frozen-accounting-recheck.json)
reproduces all three accounting reports byte for byte and passes 38 tests plus
six subtests; it does not qualify the changed current tree. The live lock and
reviewed pin were not rewritten to make that check pass. The model now pins
the resolved packages, so an edit elsewhere in the lockfile no longer
invalidates it.

The later [resource proposal](parliament_ballot_resource_contract.md) now fixes
a standalone whole-call/actual-byte reservation, cold-input entry point and
caller/concurrency/failure scope, and implements an arena plus supplied native
stack. Its [separate campaign](../docs/validation/parliament_ballot_resource_contract/README.md)
passes 120 calls; it does not rewrite this model's source pin or historical
bounds. Full runtime/System/TLS coverage and all-valid-input sufficiency remain
open. Qualified physical cost is still needed to derive `B_work`, stamp costs
and admission capacity; unequal operation categories are not simply summed.
The 64 MiB requirement is unchanged.
