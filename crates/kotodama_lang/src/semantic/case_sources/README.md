# Kotodama semantic case sources

This directory contains the versioned source texts consumed by semantic tests in
`semantic.rs`. The 49 inputs repair missing `include_str!` preimages in
revision `1db922ca891cf0f1ec8c8487b0975bc6a875c141`.

Each donor preimage is independently recorded by
`donor-layer-inventory.v1.jsonl` (SHA-256
`227b6b6bf0fb7c1e2278511a977a2e2ed293c755ea169fe71ffccc44cc9c47c9`).
The audited donor is based at
`d130c985b46ff8beb99c20b25b36bbdeb506e4c9`; it remains design evidence
only. The catalog pins every donor byte length and hash alongside the checked-in
asset length and hash.

The exact opening `semantic.rs` preimage has SHA-256
`cf69c6f8f0e9c96a71cdd1ac310ca01ebbfd113dd55dc745287d674aa460eb16`.
`inventory.v1.tsv` maps its 206 opening test wrappers, original order, and
attributes to retained wrappers or stable semantic registry case IDs.

The audited 19,025-line closing source has SHA-256
`742e71d3934fd54b852132fa4e61b46b3049de080846eb634b1cca947b05a14a`.
The inventory, SHA-256
`674bbf4ec807840ebf3b17f1b8c5934a2a71f6aa4685b1cae784afe1239d0bae`,
maps all 206 opening owners to 234 stable case IDs. Three concrete internal
runners replace the 141 formerly retained internal wrappers; the existing
semantic rejection runner covers the other 65 owners. A repository-wide scan
of workflows, scripts, code, and documentation found no externally selected
semantic wrapper name. Tests included from `semantic_sum_tests.rs` are outside
this opening inventory and remain untouched. The exact ordered 141 internal
case IDs hash to
`c83af16395fd52bceaf2f261b87818a59b5a68182894256f479462776b45e6f7`.

Assets use one deterministic, semantics-preserving normalization of the donor
text: trim outer whitespace, remove blank-only lines, retain every nonblank line
byte-for-byte (including indentation), then append one LF. The static guard
checks the catalog order, hashes, this exact normalization mapping, the complete
49-file package inventory, and exactly one `include_str!` consumer per asset.
