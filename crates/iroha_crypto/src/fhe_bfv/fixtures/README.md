# BFV test registries

These package-local files are versioned test inputs. They are not generated at
build time and are not part of Iroha's wire format or runtime ABI.

`release_audit_cases.v1.tsv` replaces repeated release-audit test setup with
287 ordered cases in 24 domain groups. Column one is the stable case ID. The
Rust harness decodes each operation into an exhaustive enum and pins the byte
length, whole-file SHA-256, group order, decoded-byte transcript SHA-256, and
single `include_str!` consumer. The asset contract is:

- bytes: `62618`
- SHA-256: `2d35bac83dc4d06515778a2aa589cfea20a49400071a687daf60f6c0a01b0548`
- decoded transcript SHA-256: `3600f8c1741b236d1c9282c92ce92157da3284af49b8d6bae33256f69510169b`
- rows/groups/asset consumers/logical consumers: `287` / `24` / `1` / `25`

`test_inventory.v1.tsv` pins the ordered externally visible Rust test surface:
245 unique names, six `bfv-accel`-gated tests, and zero ignored tests. Its
contract is 18,772 bytes with SHA-256
`669d288658312ae5e384e41ac07878b9e919c3b959093b0cfbca302b061696c3`.
The newline-delimited ordered-name SHA-256 is
`d750fee9be5c76eeeb5b6508c2e83e96a65e1f98da0b04ee9c078c9f48d6f024`.

`logical_case_inventory.v2.tsv` binds those same 245 Cargo-visible names to
their ordered attributes, exact compact Rust bodies, and 684 ordered assertion
calls. The registry transformation keeps every original test name (including
all six `bfv-accel` cases) while representing each test as one source-bound
macro row. Its contract is 66,739 bytes with SHA-256
`47ed15ac0bb0dcf8065ee8d0855dcb9b7e7e91243cb52c61f600516ebbd791f0`.
The audited live source preimage was 22,369 Rust lines with SHA-256
`ec7c155d20f60b0a246d9c3e17ea79e14bd46aae7290787256aad96cbad905d8`;
the registry source is 5,192 lines with SHA-256
`565d68f663b51d60cb67353237bfcd870d49eac0c7fc5df396d6d23cdaf74cb0`,
an honest in-place reduction of 17,177 Rust lines with no Rust companions.

The audited source preimage is
`d130c985:crates/iroha_crypto/src/fhe_bfv/tests.rs` (65,011 lines, 2,794,176
bytes, SHA-256
`be159b5f89b3e7eeaad6ac552d04dbe463b1e5beb25dec48c9cc2440bccd3a57`).
The clean target's current-only change was commit `46c18ebe76`, which retained
the same 245-name/attribute inventory while moving diagnostic strings into four
TSV files (61,630 Rust lines, 2,597,160 bytes, SHA-256
`2294e32764f724ca0dcca710f9f1ee20d1c80378a86eb10debe732af68d54588`).
The case registry does not byte-for-byte subsume that diagnostic prose, so all
four files remain unchanged as zero-Rust-consumer provenance evidence (the
static guard is their sole consumer). The guard pins their byte lengths, row
counts, hashes, ordering, and consumer state:

- admission: 22,753 bytes / 174 rows / `5032124491ec01b56d7f45c45e5fb133c826469ac4e29c0729cc9a24cfef63f4`
- evidence: 89,516 bytes / 799 rows / `d6017b783aecd768f4a2a989dbd1ac4bd94d28f4b61af5264f1c758cbf297358`
- package: 53,647 bytes / 481 rows / `75e349022e4a19f4a614c9429b3a336e07918260c5fd5174cf8e99890e76d1c1`
- witness: 70,750 bytes / 653 rows / `22eb134eb9eaf25d8767636ad60d2bdff5092278348be822b3be2fd320588df2`

The positive, negative, adversarial, and feature-gated behavior remains in the
same named tests and is source-bound by the stable registry rows.

Run `python3 scripts/check_bfv_test_registry.py` to verify bytes, hashes,
ordering, packaging, consumer counts, logical body/assertion parity, and
test-name/feature-gate parity
without invoking Cargo.
