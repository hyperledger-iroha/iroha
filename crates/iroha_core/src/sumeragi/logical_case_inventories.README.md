# Sumeragi v2 logical-case inventories

The worker, runtime, and effects TSVs bind every logical test in their
live-current include closures. Exact names used by release, CI, formal, and
source-contract tooling remain literal wrappers; all other cases map in source
order to stable family-specific IDs. Every row pins complete test attributes,
body tokens, and ordered assertion/failure tokens.

The replay opening comprises 122,399 Rust lines across 41 files at upstream
revision `c2599ce52c4f66162bbebfb99961e04c63b10410`. The in-place result is
101,415 lines: 21,323 gross deletions and 339 replacement lines yield a
20,984-line net reduction. Opening hashes remain intact as provenance; the
candidate-body column additionally seals the replayed upstream body, including
168 cases whose token streams changed upstream. The three package-local
non-Rust inventories have exactly one `include_str!` consumer apiece:

- worker: 263 cases, 109 stable IDs, 118,554 bytes, SHA-256
  `1d2d31bcfa56c86191ac54d04949bccde20309bba7f296c16992087cacae797a`;
- runtime: 164 cases, 74 stable IDs, 74,143 bytes, SHA-256
  `33aab8fa89cef6852109fa55547fb0336253c4253914fdb406ebf111bf38ee0a`;
- effects: 191 cases, 114 stable IDs, 85,067 bytes, SHA-256
  `690b5b42eeffce7a82cab0da36854c0899b6709581e9fdebca625a410a60fd52`.

Together they preserve all 618 opening logical cases. All 321 operational
selectors remain literal wrappers; 316 retain their opening names and five
carry the authenticated upstream Serve/admission renames recorded by the
manifest.
