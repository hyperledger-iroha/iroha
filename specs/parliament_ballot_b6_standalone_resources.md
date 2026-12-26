# Standalone ballot resource model

The [checker](../scripts/check_parliament_ballot_resource_accounting.py)
reports conditional allocation ceilings and separate arithmetic, hash and
loop counts. Its standalone inventory binds 87 Rust sources, five build
inputs and the 211 resolved locked packages reachable from
`iroha_parliament_ballot_proof` and `iroha_zkp_vole`. It checks both rows
for diagnostics. Production exposes only the candidate.

```sh
python3.12 -B scripts/check_parliament_ballot_resource_accounting.py
python3.12 -B -m pytest -q scripts/tests/check_parliament_ballot_resource_accounting_test.py
```

A successful source check alone leaves `complete_certificate` and
`profile_qualified` false. Add `--workers "$WORKERS" --require-complete` to
require evidence for both compiled terms. The strict check fails if either
term remains open. See the [resource contract](parliament_ballot_resource_contract.md#source-accounting-and-measurement)
for the separate canonical worker and its evidence requirements.

## Boundary and allocation assumptions

Cold standalone verification borrows the two fields of a bounded
`TEST_RECORD`, compiles the profile, decodes the statement and runs ordinary
verification. Including ordinary verification, it compiles the profile twice.
Cold registration also recomputes the body digest. Cold voting also validates
and hashes the list once. The checker reports the ordinary prelude separately.
Registration uses bounded fields at their caps. Vote costs use the actual list
length `S` from 3 through 1,000. Use the 1,000-seat bound for untrusted input
before validation. Neither proving nor credential generation is included.

The table bounds **simultaneously live requested bytes** over the modeled
phases. The record column adds one backing allocation exactly the length of
the canonical standalone record. Caller spare capacity, allocator internals,
rounding, stack, compiler spills, globals, code and concurrency are excluded.
The 467-byte fixed-field estimate in the standalone report does not describe
the V1 envelope. That frame has 443 bytes besides its 233,012-byte proof.

Assume 64-bit `usize`, a 40-byte `Key<Gf256>` and at most 24 bytes per
`Tree`. The report identifies six Rust 1.99.1 allocation sources by hash.
[RawVec growth](https://github.com/rust-lang/rust/blob/58cf8f9c35b355199727627d07ae34a4e2846d67/library/alloc/src/raw_vec/mod.rs)
takes the maximum of twice the old capacity, the required length and the
small minimum. The model includes growth overlap and traces known frame
appends individually. Profile CRT serialization uses up to 421,520 candidate
or 418,520 comparator bytes. Descriptor construction follows after those
buffers drop and uses at most 796 bytes.

| Row and role | Seats | Verifier bytes | With record | Scalar word products | Vector word products |
|---|---:|---:|---:|---:|---:|
| Candidate registration | — | 2,315,850 | 2,482,022 | 8,250,072 | 9,339,849 |
| Candidate vote | 3 | 3,423,818 | 3,657,798 | 12,244,036 | 13,888,502 |
| Candidate vote | 500 | 3,551,050 | 3,848,646 | 12,251,988 | 13,898,939 |
| Candidate vote | 1,000 | 3,679,050 | 4,040,646 | 12,259,988 | 13,909,439 |
| Comparator registration | — | 6,027,583 | 6,143,105 | 10,892,520 | 11,982,297 |
| Comparator vote | 3 | 6,022,719 | 6,181,761 | 14,886,484 | 16,530,950 |
| Comparator vote | 500 | 6,149,951 | 6,372,609 | 14,894,436 | 16,541,387 |
| Comparator vote | 1,000 | 6,277,951 | 6,564,609 | 14,902,436 | 16,551,887 |

The candidate peaks at the CRT lift. At 1,000 seats the original 1,661,104
column bytes remain live while the verifier writes 1,712,128 row bytes
directly. The other owners are 8,192 bytes of tables, 16,384 of partial
sums, 24,922 of persistent VOLE data, 320 of mask tags and 256,000 of
statement and public list. There is no separate lifted column buffer. The
comparator peaks during BAVC reconstruction. Disjoint phase maxima do not
add. During the later vote relation, the selector uses `40*S` product bytes,
256 subset keys and 1,024 outputs, the last two together occupying 51,200
bytes.

## Arithmetic, hashing and bounded loops

The [field model](../scripts/parliament_ballot_field_products.py) replays
degrees, alignment and batching. The verifier groups up to eight waiting
keys, flushing when full or when the lift changes. Including Booleanity,
registration has 72,576 constraints and voting has 108,931. The multiplexer
forms subset sums over groups of eight products. Its upper bound allows all
1,024 output bits in each group, with degree alignment on first use of a bit.

The two word-product columns are alternative upper bounds. For a sum of `N`
GF(2^256) products with one reduction, the scalar schedule uses `16*N`
carry-less 64-bit products and reduces with shifts. The vector schedule
uses `16*N+5` with PMULL or PCLMULQDQ. Multiplication by a word costs four
or five products respectively. Multiplication by a tripled key costs 48
on either path. The affine leaf check adds the remaining term. Instruction
counts, CPU dispatch, cycles and scheduling delays are outside these units.

The fixed CRT matrices have the following set-bit counts.

| Matrix | Candidate set bits | Comparator set bits |
|---|---:|---:|
| G | 88,281 | 87,345 |
| W_CRT | 30,584 | 31,102 |
| W_TREE | 30,807 | 32,163 |
| W_GATE | 88,020 | 89,170 |

Applying G to the gate heads XORs 32 bytes per set bit. The W_CRT lift
uses tables for groups of four neighbouring columns and transposes sums
of 64-byte strips directly into rows. Packed matrix-vector products visit
every packed word irrespective of weight. The report separates these loops
and checks table shape and padding.

The [AES-256 generator](../crates/iroha_zkp_vole/src/prg.rs) keeps the
schedule local to each expansion and requests no provider heap storage.
With `accel` on a supported CPU, the [instruction path](../crates/iroha_zkp_vole/src/prg/accel.rs)
expands only 15 encryption round keys in place and processes eight lanes
then single blocks. Those arrays occupy 368 bytes. This excludes other stack
locals and spills. The portable fixsliced cipher expands in a temporary and
can return blocks by value. The `aes` crate's `aes_backend="soft"` setting
alone cannot disable the custom AES-256 path. Neither schedule establishes
a compiled stack ceiling or complete erasure of compiler temporaries.

For `I` expanded internal nodes, `R` revealed leaves and byte width `w`,
charge `I + 2*R` keys and `4*I + R*(9 + ceil(w/16))` AES input blocks.
The standalone bound permits all `L-1` internal nodes. With `L=6,400` and
`R=6,367` the candidate allows 19,133 keys and 1,872,026 registration or
2,750,672 vote blocks. The [site model](../scripts/parliament_ballot_site_counts.py)
excludes the hidden root, giving at most 19,132 keys and 1,872,022 or
2,750,668 blocks respectively. Individual openings skip further ancestors.
Logical blocks, key expansions and portable batch calls are distinct counts.

Sponge counts include domain bytes, the 77-byte prefix, padding and extra
squeezes. H5 takes two Keccak-f permutations per gate and challenge 1 needs
an extra output permutation. Verification hashes the supplied counter once.
The [front-end worksheet](../scripts/parliament_ballot_frontend_accounting.py)
also counts bounded parsing, copies, framing and initialization. These
categories do not establish a complete physical cost or a value for `B_work`.

## Remaining certificate terms

The [provider layout receipt](../docs/validation/parliament_ballot_b6/provider-layout.md)
describes a historical 960-byte boxed schedule. The [front-end receipt](../docs/validation/parliament_ballot_b6/frontend_accounting.json),
[frozen lock reconstruction](../docs/validation/parliament_ballot_b6/frozen-accounting-recheck.json)
and [heap comparison](../docs/validation/parliament_ballot_resource_bindings_20261221/charged-peaks.json)
also describe their own snapshots. None supplies current compiled evidence.
The [worker ledger](../scripts/parliament_ballot_worker_obligations.py)
checks schedule correspondence and workspace separately. A source ceiling
alone cannot establish 64 MiB completion, the cold deadline, hardware
qualification, or authority to activate binding ballots.
