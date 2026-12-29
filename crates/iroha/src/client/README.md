# Client test-case registry

`logical_case_inventory.v1.tsv` records the current-aware consolidation of 34
logical client tests at opening revision
`1db922ca891cf0f1ec8c8487b0975bc6a875c141`. The opening `client.rs` contained
35,889 Rust lines and had SHA-256
`2dc094c9ef79ac44466ed659223932b6b21b9f45425040a1228e72eb03b04c5c`.

The candidate keeps the externally selected
`submit_transaction_uses_norito_content_type_header_and_signed_transaction_payload`
wrapper. The other 33 names are internal and map to 12 typed, concrete test
targets. The registry has 36 lines, 5,284 bytes, and SHA-256
`dda6cffa46c55655167a021dcff738d12fc11799ffc75303a7ff6d157fce76df`.
Its stable IDs, order, opening names, candidate targets, and exposure classes are
part of the audit contract.

The cumulative in-place Rust accounting for `client.rs` is 35,889 opening
lines, 9,205 gross deletions, 2,269 replacement lines, 28,953 closing lines,
and a 6,936-line net reduction. The already accepted helper tranche supplied
the first 500 lines. Against its accepted live opening, the complete six-file
literal test closure moved from 36,563 to 29,574 lines: this registry/assertion
tranche contributes another 6,989-line net reduction after counting every
existing Rust companion. Production code is unchanged. The donor's Rust
test-module splits are deliberately not used.

The opening and candidate counts in the registry header are the guard-selected
top-level lexical inventory (371 to 350). The recursive AST inventory is the
complete Cargo-visible contract: 402 opening tests became 381 candidate tests
after 33 internal wrappers mapped to 12 concrete targets. The guard authenticates
the non-Rust inventory during execution-free PR validation; Rust does not parse
the TSV at test runtime.

`logical_case_inventory.v2.tsv` is the complete ordered logical contract. Its
402 stable rows map onto all 381 candidate tests and record the exact opening
attributes, inherited cfgs, ignore/`should_panic` state, body token and shape
hashes, and ordered assertion/fallible-outcome inventory. It also binds each
case to the candidate's macro-expanded semantic body hash. Seventeen logical
names are externally bound by release gates or executable source contracts;
the other 385 are classified internal. The candidate deliberately retains
per-test libtest isolation for internal cases whose stateful bodies cannot be
safely coalesced without compilation and runtime validation. The v2
inventory has 404 lines, 265,236 bytes, and SHA-256
`b0daa7ba3a5434d04d13cef3939c963ae2c57ffed2dce982f3c8c75e45cad69d`.
The Python registry guard is its sole consumer and pins the inventory together
with `client.rs` and all five literal test companions. The independent
macro-expansion and semantic parity report is bound by SHA-256
`43e9f3e08ef3d67d880b033cd87bbeac67dc9955e7be8977af627236567c72ee`.
