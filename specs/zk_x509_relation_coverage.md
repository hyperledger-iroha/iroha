# zk-X509 relation coverage

Source contract for the coverage part of task X.3 of the
[ZK delivery plan](zk_delivery_plan.md). It records which predicates of the
native reference relation
(`privacy_engines::zk_x509::relation::validate_reference_relation_v1`) the
verifier forces on a prover who commits arbitrary trace values, and which it
does not. It makes no soundness, zero-knowledge or performance claim, and it
does not replace the [joint relation contract](zk_x509_joint_private_relation.md).

First read on 2026-11-10 at `11d30fb89d`. Second read on 2026-11-11 at
`979baf6cda`, the revision that closes gaps 1 and 2: it covered the strict-DER
segment and the DER-to-RFC source tables, SHA-256, P-256 arithmetic and the
ECDSA layer, the calendar and temporal relations and the lookup arguments,
and it confirmed gaps 3 and 4. A predicate counts as forced only by a residue
the verifier evaluates, a verifier-fixed column or public input, or a
cross-segment join with both endpoints constrained. Checks in witness or
trace-building code do not count. Gaps 1 to 4 and 7 to 9 below were checked
against the constraint code and the verifier's term list at the revision of
their read; gap 5 is one reader's finding on the grammar side. The covered
rows are per-cluster readings with spot checks; the second read's sections
were each read once and their gaps and load-bearing claims re-checked. On
that revision the 1,506 non-ignored `zk_x509` library tests pass in release.
The closures of gaps 3 and 7 are backed by forged traces, of the complete RFC
5280 trace and of the SHA capacity AIR, and the closure of gap 4 by every
zero-flag choice for non-canonical signature encodings and by a malleated sink
on the actual traces; nothing has a forged-proof control yet. A third read on
2026-11-12 at `ad96c39560` covered the verifier-derived fixed columns; it is
recorded under [Verifier-derived fixed columns](#verifier-derived-fixed-columns)
and found gap 10, since closed in source.

## What the verifier adds across segments

`verify_main_deep_constraints_with_ca_v1` is the complete list: the local
residues of each registered segment, then

- 192 terminal links: 8 DER to RFC, 80 P-256 bus, 104 P-256 chain;
- the key plan: 17 key blocks including the four signature-scalar blocks and
  the Projection block, 5 SHA-to-P-256 digest blocks, 2 authoritative CRL
  digest blocks, 2 authoritative CRL time blocks;
- 24 SHA-union links: 16 SHA endpoint, 4 RFC consumer roles, 4 Projection to SHA;
- 108 CA links.

The RFC adapter closes each output role internally, producer product equal to
consumer product. Only an external term carries a role to another segment:

| RFC output role | External term |
|---|---|
| `Projection` | key plan Projection block |
| `CertificateTbsSha`, `CrlTbsP256Message`, `CrlCommitment`, `IssuerSpkiSha` | SHA union |
| `P256Signature` | none |
| `P256PublicKey` | key blocks |
| `GovernedTrustAnchor` | four CA links |
| `CertificateSlotActive` | key block 16 and its I/O block |

`P256Signature` still closes inside the adapter. The signature scalars reach
P-256 another way: the `SignatureScalar` family parses each document's
`signatureValue` from the DER tables, and key blocks 11 to 14 join its output
rows to the `r || s` rows of sinks 0 to 3 (gap 4).

The ByteMemory I/O segment is joined to other segments only by the six key
and selector blocks. Its channel declarations are not evidence of coverage
for any other channel; the Projection block joins the RFC rows to the
Projection segment directly.

## Gaps closed in source

These are closed by relation changes recorded in the
[joint relation contract](zk_x509_joint_private_relation.md). Gaps 1 and 2
were found by the first read, and their controls evaluate plans and residues
directly. Gap 7 was found by the second read; its control builds whole forged
traces of the SHA capacity AIR. None has a forged-proof control yet.

1. **Projection inputs were not joined to the parser.** The leaf SPKI, issuer
   SPKI, leaf serial and disclosed attribute bytes that the Projection segment
   frames and hashes were private input rows constrained only inside that
   segment; the only equality with the RFC outputs was the host check in
   `main_assembly::build_io_material_v1`. A holder of one valid credential
   could publish a nullifier, scoped key digest and attribute digests computed
   from bytes of their choice. The key plan's Projection block now equates
   every RFC `Projection`-role producer byte, raw length bytes included, with
   the Projection input row at the same position. Controls:
   `projection_join_rows_are_the_whole_leading_projection_role_run`,
   `projection_block_pairs_each_rfc_byte_with_the_same_projection_input_row`
   and the power-16 cases of the byte-block quotient tests.
2. **CRL serial comparisons were not forced to cover every entry.** The
   comparison slots were a private active prefix with no tie to the entry
   count, so a prover holding a revoked leaf could leave them inactive; an
   empty CRL produced the same trace shape. The entry census now weighs every
   comparison slot and equals twice the entry count on the last row. Controls:
   `a_revoked_leaf_cannot_deactivate_or_truncate_its_serial_comparisons`,
   `serial_census_balances_only_for_the_complete_comparison_prefix` and
   `entry_census_weights_live_only_on_entry_relations_and_serial_comparisons`.

Closed on 2026-11-11 with the owner's approval. Gap 7 is committed as
`c3191d4c32`, and gap 3, with gap 9, as `f6c5c4cf1b`. Gap 4 was closed on
2026-11-12, also with the owner's approval, and committed as `ad96c39560`.
Gap 10 was closed in source on 2026-11-12 with the owner's approval and is
not yet committed.

- **Gap 7. SHA-256 padding was not forced minimal.** The SHA capacity AIR
  (`evaluate_sha_word_capacity_residues_with_context_v1` in
  `sha_word_stark.rs`) set `final_block` by activity alone, checked the
  marker, the zero fill and the two length words in the final block only,
  and tied the number of active blocks to nothing: after the marker, words 14
  and 15 of a non-final block were merely zero. A prover could activate extra
  all-zero blocks up to the call's capacity, and the digest rows then read
  the compression of `m ‖ 0x80 ‖ 0^(k+64j) ‖ 8L`, not SHA-256(m). Where the
  digest meets a P-256 signature, a governed digest or a CA hash (calls 0 to
  4, 12 and 16 to 28) that needs a compression collision. Where it is itself
  a public output it did not: the Projection calls have a capacity of 33
  blocks against frames of five or six, the certificate nullifier is
  deterministic in the reference relation (`derive_certificate_nullifier_v1`),
  Projection pins call 6's digest to `statement.certificate_nullifier`, and
  consensus marks only the published value consumed (`x509_submission.rs`).
  One certificate could therefore publish up to 29 different nullifiers and
  be presented as fresh up to 29 times; the scoped subject-key digest (call 5)
  had the same freedom. A capacity residue now forbids the marker before word
  14 of any active block that is not final, which is exactly minimal padding.
  The compiled-profile pin is `dd803a10`; `cbf1bd12` is a rejection fixture.
  Controls: `non_minimal_sha_padding_is_rejected_only_by_the_minimal_padding_residue`,
  which builds whole non-minimal capacity traces under the canonical fixed
  schedule and finds every other residue zero and the new one nonzero at
  word 14 of each non-final block after the marker, one per extra block, and
  `compiled_profile_rejects_non_minimal_sha_padding`.
- **Gap 3. `FixedByte` addresses were not anchored.** A run constrained
  `BASE_ADDRESS` only by its increment, while the topology query tied its
  start and exact length to a required node and the byte lookup was keyed by
  document, address and value. The compared bytes could therefore be any
  consecutive occurrence of the pattern in the same document, so profile
  checks on the top-level certificates (algorithm identifiers, version,
  extension and name OIDs, the `critical` byte, the key prefix) could read
  their bytes elsewhere. Exploiting it needed a nonconforming certificate
  signed by a governed CA. One RFC residue now anchors every row,
  `ADDRESS = START + OFFSET`. The compiled-profile pin is `a7d5eaa2`;
  `dd803a10` is a rejection fixture. Controls:
  `a_fixed_byte_run_read_from_another_occurrence_fails_only_the_address_anchor`,
  which evaluates every local residue on every row of the complete canonical
  trace, finds them all zero, then moves the run that checks the leaf's TBS
  signature AlgorithmIdentifier onto the identical outer signatureAlgorithm
  bytes, rebalances the DER byte table, and finds only the new residue
  nonzero, on each row of that run; and
  `compiled_profile_rejects_unanchored_fixed_byte_addresses`.
- **Gap 9. The BIT STRING unused-bit count was not bound to its octet.**
  Closed by masking, with no DER change: the closed grammar admits BIT
  STRINGs only for the two signature values, the public key and the key
  usage root, and the profile patterns that pin their unused-bits octet to
  zero and the whole key usage TLV are now anchored. The DER AIR still
  carries the column without reading the octet, which would matter only if
  the grammar admitted another BIT STRING.
- **Gap 4. Signature scalars were not joined to the documents.** Each P-256
  binding sink takes `(Qx, Qy, r, s, digest)` in its real-input column, and
  nothing joined rows 41,024 to 41,087, which feed the ECDSA writers, so the
  proof showed only that some valid signature on the bound TBS digest exists
  under the bound issuer key, not the document's, and not that the
  document's `signatureValue` is a strict-DER `ECDSA-Sig-Value`. The RFC
  adapter now parses every certificate's and the CRL's `signatureValue`
  through the DER byte and node lookups into fixed 32-byte `r` and `s`, and
  four key blocks join them to those rows of sinks 0 to 3. The compiled-profile
  pin is `82e3b93f`; `a7d5eaa2` is a rejection fixture. Controls:
  `non_canonical_signature_encodings_fail_the_parsing_residues`,
  `canonical_encodings_satisfy_every_residue_and_output_the_padded_scalars`,
  `actual_traces_join_each_documents_scalars_and_reject_a_malleated_sink`,
  `an_absent_third_certificate_group_is_zero_and_a_present_one_is_active`,
  `fixed_layout_reads_the_encoding_and_the_two_scalar_windows`, the key-plan
  tests and `compiled_profile_rejects_unjoined_signature_scalars`.
- **Gap 10. Most verifier-derived fixed tables were not bound by digest.**
  Only the SHA and P-256 log-19 atom schedules entered the compiled profile
  by digest. The RFC 5280 and IO tables reached it only through descriptor
  text and the CA table through the hash of its descriptor. The DER closed
  forms, the Projection table, the P-256 log-5, log-8 and log-16 tables and
  the affine compiler and evaluator reached it not at all. No prover could
  exploit this within one build, but across builds the pin did not name one
  relation. Seven compiled-profile fields, 29 to 35, now carry a descriptor
  and six SHA3-384 digests, computed once per process before the pin
  comparison (`stark/main_fixed_binding.rs`):
  - the DER, CA and P-256 log-5, log-8 and log-16 tables, which are constant;
  - the RFC 5280 public affine schedule that MAIN evaluates, the IO table and
    the Projection table, each at five reference statements fixed in source,
    one per disclosure count.

  In the same pass, the DER closed forms and the shifted affine sums must
  equal direct interpolation at a fixed extension point and at its next-row
  translate, or profile construction fails. No constraint, column, opening
  or proof byte changed in that step. The fixed-width wallet commitment
  subsequently changed only field 33, moving the pin to `e8688e55`.
  After restoring fields 9 and 14, the rejection fixtures
  cover both `694620f9` and the first 29 fields of `e8688e55` (`82e3b93f`). The following tests check these bindings.
  - `compiled_profile_rejects_the_pre_commitment_wallet_projection`
    restores the previous Projection digest on that manifest and rejects the resulting profile.
  - `every_verifier_fixed_source_is_bound_by_a_compiled_profile_field`, a
    census that matches every evaluator kind `prepare_main_deep_fixed_v1`
    uses, exhaustively, to the field that binds it, so a new fixed source
    does not compile until it is bound;
  - `one_changed_cell_in_any_bound_table_moves_the_compiled_profile_pin` and
    `one_changed_cell_moves_every_bound_table_digest`: one changed cell in
    each of the six tables moves its digest and the pin, and a changed DER
    cell makes the closed-form tie refuse the profile;
  - `der_tie_accepts_the_native_table_and_rejects_one_changed_cell`,
    `affine_tie_accepts_a_reference_schedule_and_rejects_a_wrong_translate`
    and `affine_cell_increment_changes_exactly_one_cell`;
  - `table_digest_matches_an_independent_framing_and_observes_every_row_once`,
    `table_digest_moves_with_any_cell_row_order_label_or_width`,
    `reference_statements_are_valid_and_cover_every_shape` and
    `binding_digests_are_deterministic_distinct_and_cached`;
  - `compiled_profile_rejects_unbound_verifier_fixed_tables`, and the
    historical fixtures, which keep their 29-field frames.

## Open gaps

6. **Block time on a quiet chain.** Consensus checks the executing block second
   against the window and the governed CRL, but a proposer can backdate a block
   after an idle period. This is the open quiet-chain item of task X.6.

## Source changes

Profile `bcec5f69` addresses gaps 5 and 8 in the verifier.
The release gate stays closed. Each change requires a fresh proof.

The changes for gaps 3, 4, 5, 7, 8 and 10 affect the relation and
the profile identity. Each requires regenerated descriptors, a compiled
profile pin checked against actual schedules, updated proof fixtures and a
fresh maximum run. Proof sizes below are source-derived from the framing
in the [joint relation contract](zk_x509_joint_private_relation.md).

### Gap 3: anchor every `FixedByte` row (applied)

Applied as proposed on 2026-11-11 with the owner's approval and committed as
`f6c5c4cf1b`; its pin was `a7d5eaa2`.

- **Constraint.** One RFC residue, `ACTIVE · fixed[FixedByte] · (ADDRESS −
  START − OFFSET)`, in the `FixedByte` block. Honest rows already satisfy it:
  the row builder sets `START = address − offset`. With it, every row of a
  topology-anchored run compares the node byte at `START + OFFSET`, where
  `START` is the node's start or content start. The existing continuation
  `next.ADDRESS − ADDRESS − 1` becomes implied inside the block and can stay.
- **Size.** Trace degree two, so the RFC maximum stays four. RFC local
  constraints go from 2,145 to 2,146 (the
  `fixed-equal-decimal-and-name-uniqueness` section gains one). No base or
  auxiliary column, no opening, no X5M1 field: X5M1 stays 1,034 framing bytes
  and the maximum proof 9,436,016 bytes.
- **Profile.** No compiled-profile field bound the RFC 5280 schedule by
  digest until gap 10, so the change reached the pin through the
  `rfc5280-temporal-air` text of field 9, which records the count and the
  rule; the segmented STARK and RFC descriptors record them
  too, and a test ties all three to the actual constant.
- **Ledger.** Unchanged. No new map, so the point exclusion stays
  E = 3,353,141,249. D, B_MAIN = 19,398,656 and B_CA = 40,960 are unchanged
  because the RFC fixed-aware degree is. The alpha term 64/|F| counts one
  cancellation event, whatever the number of constraints. No lookup event is
  added, so the RFC collision term keeps 39 relations of at most 2^19 events.
  The exponents stay [160, 187, 160, 199, 164, 165, 158].
- **Controls.** A whole-trace control on the canonical fixture: every local
  residue on every one of the 2^19 rows is zero for the honest trace. The
  forged trace moves the twelve-row run that checks the leaf's TBS signature
  AlgorithmIdentifier onto the identical outer signatureAlgorithm bytes,
  keeping its node, start and length, and moves the DER byte-table
  multiplicity with it; the auxiliary columns are rebuilt by the prover's
  own replay, which accepts the balanced lookup. Every residue still
  vanishes except the new one, which is nonzero on each of the twelve rows.
  The profile test checks that `dd803a10` differs only in field 9 and is
  rejected.
- **Proofs.** Ordinary and maximum diagnostic proofs of 9,436,016 bytes verify
  with producer self-check and independent replay, and reject the
  wrong-genesis, 32 nonce-byte and tamper mutations; proving took 340 s and
  456 s on a loaded host, still over the 300 s target.

### Gap 4: join `r` and `s` to the documents (applied)

Option A applied on 2026-11-12 with the owner's approval; the pin is
`82e3b93f`. Options A′ and B were not taken.

- **RFC rows.** A new verifier-fixed family, `SignatureScalar`, of four
  74-row groups, one per signature: sinks 0, 1, 3 and 2 in that order, so the
  optional third certificate's group is last and the family's active rows are
  one prefix. Each group reads one document's `signatureValue` BIT STRING:
  six header rows, one row for the first byte of each INTEGER and one for the
  byte after it, then 32 output rows for `r` and 32 for `s`, big-endian and
  left-zero-padded. Group 2 is active exactly when `BASE_CERT2_ACTIVE` is one
  and the CRL group reads document `2 + BASE_CERT2_ACTIVE`; an inactive group
  is all zero, which its dummy sink matches.
- **RFC constraints.** 33 residues, all gated by the family selector: 5 of
  degree two, 22 of degree three and 6 of degree four, so the RFC maximum
  stays four. They pin the document, the grammar role and instance and a
  primitive universal BIT STRING on every row, carry the content start and
  both INTEGER lengths through the group, and require
  `ce − cs = 7 + Lr + Ls`. The first row's node query (domain 92) ties
  `(cs, ce)` to the document's `signatureValue` node. Every other byte comes
  from a DER byte query (domain 91) at `cs + offset + coefficient·Lr +
  coefficient·Ls`, with the offsets and coefficients verifier-fixed. The
  header bytes are `30`, `4 + Lr + Ls`, `02`, `Lr`, `02`, `Ls`; all lengths
  are below `0x80`, so only short-form lengths are admitted. Each length is
  `L = 1 + z + u` with `u` in [0, 31] by five bits, and `z = [c0 = 0]` by a
  zero flag and an inverse on the first byte, whose top bit must be clear. The
  second-byte row reads `c0 + z` and needs its top bit set when `z = 1`. This
  is exactly a minimal positive INTEGER of at most 32 value bytes: a 33-byte
  INTEGER must start with its sign octet. Output row `j` reads `cs + Lr − 27
  + j` for `r` and `ce − 32 + j` for `s`, and is live exactly when `L ≥ 32 −
  j`, by a six-bit range check of `L − (32 − j)` or `(31 − j) − L`; a live
  row queries its byte and any other row is zero. The record proposed a
  separate `g = [L = 33]` flag and a monotone live counter; the zero flag and
  the range check force the same predicate with fewer residues.
- **RFC cost.** No committed column: the rows use the generic base columns
  below `BASE_CERT2_ACTIVE`. One verifier-fixed column, the family selector:
  RFC fixed 147 to 148, the MAIN log19 public fixed matrix 331 to 332. The
  per-row values reuse fixed cells that every other family reads only under
  its own selector: `FIX_EXPECTED` 0 to 8, the temporal document, CRL
  document, role and instance cells, `FIX_DOCUMENT_FIXED` for optional,
  `FIX_LOCAL_FIRST` and `FIX_LOCAL_LAST`, and the global `FIX_REQUIRED_ACTIVE`
  rule. RFC local constraints go from 2,146 to 2,179 (2,150 to 2,183 with the
  terminal residues), 296 of the 232,082 padding rows become family rows, and
  the queries join the existing domain 91 and 92 lookups, so the RFC collision
  term keeps 39 relations.
- **Key plan.** Key blocks 11 to 14 join RFC `BASE_VALUE` on each group's 64
  output rows to sink `t`'s real-input column on rows 41,024 to 41,087,
  through `X^8` from log 19 to log 16. The Projection block moves to 15 and the
  activity pair to 16. Each scalar block is divided and opened while its
  sink's key block has the sink column replayed, so every real-input column is
  still replayed once per phase; the four divisions add 137,935,104 field
  steps.
- **Openings, frame and proof.** Four DEEP openings, each the sink column at
  `scale · z^8`: 17 key blocks, 36 openings, 26 key-and-digest alphas. Each of
  the first four sink columns now carries six opening sets, so its mask closure
  is (2 + 6)(136 + 4) = 1,120 ≤ 1,816. X5M1 goes from 1,034 to 1,162 framing
  bytes and the maximum X5S1 from 9,436,016 to 9,436,144 bytes, 1,040 under
  the 9,437,184-byte cap. The MAIN batch goes from 11,724 to 11,728 weighted
  functions.
- **Ledger.** Four more power-8 maps take the summed MAIN map degree from 709
  to 741, so E = 1 + 741(2^19 + 2^22) + 110(2^12 + 2^16) = 3,504,136,193.
  B_MAIN = 19,398,656 and B_CA = 40,960 are unchanged (8D is below the 32D of
  the digest blocks and every divisor lies in H19), and the algebraic error
  stays at 219 bits. The changed exclusion census still needs the
  independent review that is outstanding for the Projection map.
- **Profile.** Only field 9 changes: `x5m1`, `main-frame-bytes`,
  `main-key-byte-joins`, the 26 key-and-digest descriptors, the `deep-points`
  census, `joint-point-exclusion-bound`, `max-encoded-combined-bound` and the
  `rfc5280-temporal-air` text, which still ends `-39-relations`. The pin is
  `82e3b93f`; `a7d5eaa2`, identical except for field 9, is a rejection
  fixture, and the `dd803a10`, `cbf1bd12` and `f5d2b994` fixtures still
  reproduce. The segmented STARK, MAIN proof, key-join and RFC descriptors
  record the new counts too.
- **Prover resources.** The family selector adds one 4 MiB log19 public
  fixed column to the 12 GiB plan's live buffers (3,872,463,592 to
  3,876,657,920 bytes; every reserve still fits). On the measured maximum
  fixture the weighted terminal-link replay now admits three native device
  columns instead of four: four need 102,318,204 bytes against 102,142,158
  remaining. The device batch is the widest that fits, so proving still
  completes, with a narrower Metal batch on the largest credential.
- **Controls.** `non_canonical_signature_encodings_fail_the_parsing_residues`
  builds the group's rows from synthetic `signatureValue` contents, with every
  DER lookup answered by those contents, for every choice of the two zero
  flags: an extra leading zero (a 33-byte INTEGER and `00 01`), a missing
  leading zero, a 33-byte INTEGER with a nonzero first byte, a wrong SEQUENCE
  length with the true or matching INTEGER lengths, a trailing byte, and a
  zero-length INTEGER are each rejected by the named parsing residue or by the
  lookup. `canonical_encodings_satisfy_every_residue_and_output_the_padded_scalars`
  accepts canonical encodings with exactly one choice of flags and outputs
  the padded scalars. `actual_traces_join_each_documents_scalars_and_reject_a_malleated_sink`
  builds the depth-two and depth-three RFC traces, checks that each group's
  output rows equal `r || s` as the `p256` crate parses the document's DER,
  and that a sink holding the malleated `(r, n − s)`, another valid signature
  that certificate sinks admit, differs from the joined rows only where the
  scalar block reads, while the key and digest block rows are unchanged.
  `an_absent_third_certificate_group_is_zero_and_a_present_one_is_active`
  checks activity. The whole-trace control of gap 3 evaluates every local
  residue, the new ones included, on every row of the canonical trace.
  The key-plan tests check the four blocks' coordinates, the census of 36
  opening maps and the work counts.
- **Proofs.** Ordinary and maximum diagnostic proofs of 9,436,144 bytes, the
  new maximum, verify with producer self-check and independent replay, and
  reject the wrong-genesis, 32 nonce-byte and tamper mutations; proving took
  336 s and 330 s on a loaded host, still over the 300 s target.

### Gap 7: force minimal SHA-256 padding (applied)

Applied as proposed on 2026-11-11 with the owner's approval and committed as
`c3191d4c32`; its pin was `dd803a10`.

- **Constraint.** One SHA capacity residue, `INPUT_WORD · LENGTH_HIGH_WORD ·
  row_active · (1 − final_block) · padding_phase`: in an active block that is
  not final, the marker must not have occurred before word 14. With the
  existing final-block checks this is exactly minimal padding: either the
  marker lies in bytes 0 to 55 of the final block, or in bytes 56 to 63 of the
  block before it, and an extra all-zero block is rejected at its word 14
  because the phase is already one there. `padding_phase` is the phase before
  the row's word, so the honest boundary case, a marker in word 14 or 15 of
  the next-to-last block, still satisfies it.
- **Size.** Degree five with its two fixed selectors, inside the SHA maximum
  of six. Capacity residues go from 335 to 336 and SHA local constraints from
  593 to 594 (801 to 802 with the CA boundary equations) in every
  registration. It reuses the fixed `INPUT_WORD` and `LENGTH_HIGH_WORD`
  columns, so the four fixed schedules and their digests are unchanged; the
  SHA call-bus descriptor, a compiled-profile field, records the count and
  the rule, so the profile identity changes. No column, opening or X5M1
  field; the maximum proof stays 9,436,016 bytes.
- **Ledger.** Unchanged: no map, no lookup event, no degree increase. E stays
  3,353,141,249 and the exponents stay as they are.
- **Controls.** Whole non-minimal capacity traces, built by a test-only hook
  under the canonical fixed schedule, at the capacities of a certificate TBS
  call (4,096 bytes) and a Projection call (2,048 bytes, up to 28 extra
  blocks) and at 127 bytes, including a marker in word 14 or 15 followed by
  an extra all-zero block: every other residue vanishes and the new one is
  nonzero exactly at word 14 of each non-final block after the marker. The
  honest traces of the same messages, markers at bytes 56 and 63 of a block
  included, keep every residue zero. The profile test checks that the
  descriptor records the actual count and that `cbf1bd12` differs only in
  that field and is rejected.
- **Proofs.** Ordinary and maximum diagnostic proofs of 9,436,016 bytes verify
  with producer self-check and independent replay, and reject the
  wrong-genesis, 32 nonce-byte and tamper mutations; proving took 492 s and
  441 s on a loaded host, still over the 300 s target.

### Gap 10: bind every verifier-derived table (applied)

The original table binding used `694620f9`. The approved sketch digested the constant tables directly and
the statement-dependent ones at a reference statement for each disclosure
count. Choices made within it:

- The constant tables, and the IO and Projection tables at their reference
  statements, are digested cell by cell: big-endian cells in row order,
  hashed in blocks of 4,096 rows, then the block digests under the table's
  label, log size and width.
- The RFC 5280 digest covers the affine segments that MAIN compiles and
  evaluates, not the 3.1 GB of raw cells at five statements. The segments
  determine the table, and a different but equal decomposition moves the
  pin, as for the atom schedules.
- The five reference statements share one window, key usage, EKU list, CRL
  number and disclosure set per disclosure count. Together they cover one to
  three EKUs, CRL numbers of one to nine content bytes, every disclosure
  index and a window across the 2050 time-encoding boundary.
- Digests alone bind data, not the code that evaluates it. Two checks in the
  same pass therefore cover the two schedule-specific evaluators, the DER
  closed forms and the shifted affine sums: each must equal direct
  barycentric interpolation at a fixed extension point and, with independent
  weights, at its next-row translate. The generic evaluators (barycentric
  interpolation, the CA inverse FFT and the X5K1 atoms) remain bound only by
  their code and, for X5K1, field 20, as before.
- Cost, measured once on a loaded host: the six digests take about 8 s of
  CPU once per process, of which the five RFC 5280 compiles take about 7 s;
  each verification already runs one such compile. The computation peaks at
  about 390 MB above the process baseline, 64 MB of it the tie weights, and
  frees it all. A cheaper option, not taken, would compile only the 148 RFC
  5280 columns: the 184 SHA public columns in the same schedule are already
  bound by fields 22 to 26. Its saving is unmeasured.

### Sibling order

Gap 8 concerned the missing link between a non-root node's semantic
ordinal and its DER position. The old domain-95 multiset of document,
parent, child and count admitted a permutation. Two same-tag siblings
could exchange roles without changing their positions. Validating
provenance in the builder could not establish order for an arbitrary
commitment.

The new factor in `rfc5280_stark.rs` uses two previously zero coordinates
for start and exclusive end. The ordinal table reuses the same columns
inside its existing retained prefix. The sort scratch holds the source
node ID in place of a separately recomputed count. The base builder
copies count and span from that node. The scalar column oracle and the
batch replay check both endpoints.

At an active ordinal row let N indicate an active successor in this
family and E indicate N and an equal parent key. Both are constrained
Boolean. The old group-end checks used disjoint gates N−E and 1−N on
the same count equation. Their union is 1−E. Using one count equation
leaves a slot for `E · (next.start − end)`. Both multiply the active
ordinal selector. This keeps degree four and 34 ordinal residues.
The rule-table check below uses the same slot on disjoint fixed rows.
Neither new equation adds a query, column, challenge or private opening.

Work on the fixed native schedules with all local residues zero. Assume exact
multiset equality for DER stack push/pop, the DER-to-RFC node join and RFC
domain 95. The byte join additionally identifies the consumed bytes with the
RFC byte table. Exact domain 94 is needed to bind the parent's own child count
and role metadata. These are statements outside the first-move collision
events, before any batching error. No property of a witness constructor enters
the lemma.

**Positive TLV intervals.** In `der_stark.rs`,
`evaluate_zk_x509_der_stark_base_residues_into_v1` enforces a nonempty parser
prefix within 65,536 slots. The first parser row has document, node count,
offset and depth zero, an empty frame and identifier-first phase. A root
boundary with a successor advances the document by one and resets the other
fields. The constant five-bit final document and its slack sum to 18. Thus
document indices are in 0 through 18. Boolean one-hot selectors, the packed
phase and the phase transitions give the following successors to phases
0 through 6, respectively, while parsing continues.

`{1,2}, {1,2}, {3,4}, {3,4}, {0,5,6}, {5,6}, {0,6}`.

Consequently phase 7 cannot occur in the parser. The offset increases by one
on identifier, length and primitive-content rows, and is preserved on
finalization and within-document boundaries. Each header starts at the current
offset, consumes at least its identifier and first length octets and carries
its start until finalization. The length octet selects a short length or one
or two continuation bytes. `remaining_one`, `remaining_two` and the
`256·accumulator + byte` step give a nonnegative length L at most 65,535
even without the tighter high-byte checks. At finalization,
`CONTENT_START = OFFSET` and `CONTENT_END = CONTENT_START + L`.
All these integer sums are below the field characteristic. Thus the full TLV
interval [start,end) is strictly positive, including for empty content.
Finalization emits one `node_tuple_v1` with the current node count and
increments that count on continuation. No other within-document transition
changes it. Identifier-first forbids count 2,048 by the inverse test on
`2048 − NODE_COUNT`. Ordinals are unique per document in 0 through 2,047.

**Frame identity and completion.** Induct on parser transitions with a
mathematical stack of unfinished constructed nodes. Depth equals its size.
A constructed finalization pushes its own ordinal, start and end into the
active frame and increases depth. Its `stack_push_tuple_v1` records the
previous frame under (document, new node ordinal, prior depth). Primitive
finalization preserves the frame. Identifier, length and primitive rows
carry the frame fields. On a constructed boundary depth must be positive.
The current frame ID is the top ordinal by induction, so
`stack_pop_tuple_v1` uses exactly the key of that earlier push, with depth
minus one. No other push can have this key, even later in the trace. Exact
stack equality therefore forces all eight payload fields to that push's
saved frame. The next frame restores its parent identity and extent,
updating the previous-child fields for the just-completed node. A primitive
boundary uses the current parent frame directly. A root boundary empties
the stack. This proves the induction without assuming a priori that equal
push/pop multisets imply last-in-first-out order. In particular every pop
consumes an earlier distinct push and exact equality leaves no pending push.

A nonempty primitive consumes until the zero test on
`CONTENT_END − OFFSET − 1` selects its last byte. Empty values go straight
to a boundary on continuation. A nonempty constructed value starts a child
at its content start. On each non-root child boundary, `boundary_delta`
tests the actual parent's end minus the current offset, using
`FRAME_END` for a primitive and saved payload cell 2 for a constructed
child. Equality forces a constructed parent boundary at the same offset.
Inequality starts the next child at that offset. No non-root boundary can
terminate the parser because `last_parser` forces `root_completion`.
Every constructed node eventually pops. A nonempty one can only pop after
the equality test, and an empty one pops at its content start. Hence its
immediate children concatenate exactly from content start to content end.
Positive lengths and the nonwrapping offset rule out overshooting and later
returning to that end. This gives nesting, disjoint siblings, and one root
covering all consumed bytes per document.

The last-row detail matters. `last_parser` forces `CHECK_IS_ZERO` and
`root_completion`, without explicitly forcing phase 6. Phases 0–3 cannot
have this zero flag. A final constructed header would leave an unmatched
push. The other possibilities besides a root boundary are an empty primitive
root's finalization and a primitive root's last content byte. In the latter
case that row consumes the byte at OFFSET, so the exclusive end is OFFSET+1.
The private `DOCUMENT_LEN` is equated to OFFSET on the final parser row
and earlier root transitions do not require a zero length discrepancy.
Use the consumed byte intervals for the statement. Do not assume that
every private length field is the true extent or that the internal document
product has a verifier endpoint.

**Transfer and order.** In `rfc5280_stark.rs`, `fixed_row` assigns
SourceNode slots by (document, ordinal) and marks exactly ordinal zero as
root. The exact node join in `evaluate_rfc5280_relation_with_context_v1`
therefore transfers each finalization's parent frame, start, content start
and end to its unique slot. Domain 95 in `grammar_ordinal_factor_v1`
transfers exactly the non-root tuples
`(document, parent, child, G, start, end)` to the ordinal table, using D
there in place of G. The common nonzero tag 95 fixes scalar association.
Each child occurs once, including children of root ID zero. The root itself
is excluded by `FIX_SOURCE_NODE_NON_ROOT`.

`private_geometry_residues_v1` and the required first ordinal row give a
single active table prefix. On it the key `A = 2048·document + parent` is
injective on parent identities and at most 38,911. With an active successor
in the family, B is the next key minus the current one, and
`push_reused_gated_zero_safe_inverse_v1` forces EQUAL exactly for B zero.
At a change, `B = 1+C` with C an unsigned 16-bit integer, so a decrease
modulo p is impossible. Thus each parent forms one group. The first group
and every new group start at CHILD zero. Within a group CHILD increases by
one and D is constant. At every group end `1−ORDINAL_EQUAL_CONTINUE`
forces D equal to the last CHILD plus one, including at a full physical
table boundary. No count wraps. Domain 94 equates the parent's D-weighted
tuple to unit queries carrying each child's G. Uniqueness of the parent
slot and the bounded counts ensure that the parent's D is its actual
number of children, including zero.

For consecutive rows of one group, the new equation forces the next start
equal to the current end. Each end strictly exceeds its start, so the
group is strictly increasing by start. The group is a permutation of all
actual children by exact domain 95. Its only possible order is their DER
order. In particular its first and last endpoints are already the parent's
content endpoints by the partition above. A single child is covered by the
same argument. `populate_degree_normalization_helpers_v1` and the helper
residues use CHILD as the non-root grammar ordinal. This establishes the
sibling-order implication independently of the separate proof that the
grammar, role instances and all semantic consumers are complete.

Controls include `adversarial_activity_restart_inactive_payload_and_document_count_fail`,
`adversarial_bus_challenge_shape_and_terminal_mutations_fail_closed`,
`document_product_has_a_recurrence_but_no_verifier_endpoint`,
`ordinal_product_binds_both_endpoints_and_rejects_coordinated_sibling_swap`
and `ordinal_group_end_checks_count_at_key_change_prefix_end_and_physical_boundary`.
The swap checks the two-factor equality and targeted local residues. It
does not constitute a full-proof mutation replay.

### Absent `revokedCertificates` sequence and entry count

Gap 5 concerned the difference between an absent OPTIONAL sequence and a
present zero-length one. `certificate.rs::parse_revoked_certificates_v1`
rejects the latter. The old grammar allowed the wrapper with no children.
Also, counting time slots alone would not count an entry with no children.

For each verifier-fixed grammar rule use its child role r, its domain-93
multiplicity m in `BASE_A`, and the globally carried entry count n. On
rule rows only, `BASE_B` now carries a quotient b. Require

```
(r − CrlEntry) (r + 65536 n − CrlEntries) b = m − n.
```

The fixed roles fit u16 and the entry census lies in 0 through 64. Thus
the coefficient is zero for the unique CrlEntry rule and for the unique
CrlEntries rule at n=0. Then every b forces m=n. Otherwise the builder
takes the unique quotient, using inverse-or-zero for uniform handling.
Each rule row is required active. Its fixed selector is disjoint from the
fixed ordinal selector. Multiplication by just the fixed rule selector
leaves the combined equation of degree at most four.

Under exact domain-93 equality a present wrapper makes a unit query to
rule 69. Even all 38,912 node slots together cannot wrap the characteristic.
There is one CRL root, one CrlTbs position and at most one wrapper there.
Its CrlEntry children all query rule 71. The equation on that rule
equates their count with n. If the wrapper were empty, n would be zero,
forcing wrapper multiplicity zero too. Absence remains possible for n=0.
For positive n, rules 72–74 admit at most one time per entry. Given exact
domains 100 and 101, all n distinct entry times are required by the census.
Each entry must therefore have a time and hence both required children.
This step relies on the temporal identity and serial census arguments.

`empty_crl_requires_absent_entries_even_with_arbitrary_rule_helper`
checks both unique rules and the key range, tests arbitrary b at the
singular points and perturbs the count and quotient separately.

### BIT STRING scope

- **Gap 9.** Closed by masking with gap 3; no DER change was made. A DER
  residue binding `BASE_UNUSED_BITS` to the octet on the first content row of
  a BIT STRING stays available should the grammar ever admit another BIT
  STRING.

## Reported covered

| Predicate cluster | Mechanism |
|---|---|
| Statement against governed records, replay, binding to transaction, account and chain | native consensus checks in `validate_privacy_zk_x509_statement_state_v1` and the X.509 submission executor, before proof verification |
| Chain length, private depth | one Boolean `BASE_CERT2_ACTIVE`, constant across the trace, read by every depth-dependent rule and joined to P-256 sink 2 |
| Window against every certificate and the CRL | required relation slots with the public window as fixed cells and range-checked slack |
| Leaf and CA basic constraints, key usage, extended key usage, path length | verifier-fixed profile patterns, anchored to their nodes since gap 3, and path-length slots |
| Name chaining and key identifiers, including the root and the CRL issuer | fixed equality slots joined by a copy product |
| Signature messages, keys and their pairing for all five signatures | fixed output sources, SHA union, digest and key blocks; sinks other than slot 2 are required active |
| Wallet ownership digest and low `s` | verifier-fixed Projection constants, SHA call 11, digest block 4 |
| CRL number, digests and exact timestamps | profile pattern and the four authoritative blocks |
| Trust-anchor membership | governed-root producer rows of document `1 + depth bit`, four root links, 104 hash links, public root on a fixed CA row |
| Projection frames to SHA and public digests | verifier-fixed frame constants and expected digests, four Projection-to-SHA links |
| Strict DER encoding | minimal identifiers (one initial octet and up to five base-128 tag-number octets, no `0x80` lead), the universal tag set and form, no end-of-contents; definite minimal lengths up to `0x4000`; canonical BOOLEAN, NULL, INTEGER, ENUMERATED and OID contents; SET OF order by pair products and a zero-safe byte comparator (`der_stark.rs`); BIT STRING unused bits only through the anchored profile patterns (gap 9) |
| DER structure and node table | offset one per consumed byte, frame push and pop products equal at the last row with frame identity the unique node ordinal, so spans nest, siblings are contiguous, parents close exactly and the root covers the document; node ordinals unique per document and every node field in the tuple; document count at most 19 with indices one apart (document lengths are checked on the last document only and never exported) |
| DER to RFC source tables | the eight DER-to-RFC links equate the byte and node products (multiset equality of `(document, address, byte)` and of node tuples); `SourceNode` rows sit at fixed `(document, ordinal)` with prefix activity, so they equal the DER nodes row for row; `SourceByte` rows fix `(document, address)` below 4,096 per top-level document and are otherwise pinned by the multiset equality |
| Grammar | role, tag, parent role and count by the rule lookup against the verifier-fixed table and the parent lookup with multiplicity the parent's count; exact ordinals and counts force the required children; `(document, role, instance)` unique because the instance formulas are injective and name ordinals are bounded; span adjacency in domain 95 fixes each sibling position |
| Embedded documents | each embedded root is node 0 at start 0, its bytes equal the extension value bytes through the copy census (domain 104, live prefix equal to the span), and a fixed slot map assigns its kind, the extension OID being tied to the instance by an anchored `FixedByte` pattern in DER sibling order |
| TBS bytes hashed | the variable-output producer reads `(document, START + i)` for every byte of the `CertificateTbs` span through the byte lookup, authenticates the node through the node lookup, and fixes the count to `CONTENT_END − START` |
| SHA-256 compression and chaining | evaluated through `evaluate_zk_x509_sha_batch_local_residues_over_field_v1`, the capacity AIR and the inner word AIR (`sha_word_stark.rs`); IV and the 64 round constants verifier-fixed as in FIPS 180-4; σ and Σ as XORs of Boolean rotated bits, Ch and Maj by 8-bit chunks; additions mod 2^32 with three carry bits over range-checked operands, at most 5·2^32 so no wrap; fixed circuit addresses, active execution and sorted memory tied by [per-call products](zk_x509_joint_private_relation.md#sha-first-move-lemma); blocks chained through fixed addresses, activity a block prefix, inactive rows zero and event-free |
| SHA-256 padding, message and digest rows | marker `0x80`, zero fill, word 14 zero and word 15 eight times the exact count in the final block, at most one marker; message bytes a prefix with exact count; RFC calls through the SHA union with the carried 13-bit length; Projection calls through the shared products (512 words, length, digest); frame-prefix bytes by fixed masks; eight digest rows forced active at `active_blocks·680 + j`, read by every join on the call's fixed final rows |
| SHA union endpoints | the 24 union links close the SHA, RFC-role and Projection products at verifier-fixed points (see Observations); calls 13 to 15 are computed but no join reads them |
| P-256 field and group arithmetic | 16-bit limbs; every operand and result below the selected modulus by a borrow chain; `a·b = c + q·m` and `a ± b = c ± q·m` as exact integer identities with row residues below 2^41; complete Renes–Costello–Batina formulas for a = −3; one-hot window selection with constant Boolean bits, verifier-fixed generator table kG for k ≤ 15; `Z·Z⁻¹ = 1`, so R is not the identity; digest and `x(R)` reduced mod n with the result below n; strict low-s for the wallet; Q on the curve (`p256_air.rs`, `p256_group_air.rs`, `p256_window_air.rs`, `p256_reduction_air.rs`) |
| ECDSA equation and P-256 buses | complete schedule in `constrain_p256_ecdsa_from_source_v1`: `r·r⁻¹` and `s·s⁻¹` asserted equal to a pinned 1 with canonical operands, so `1 ≤ r, s < n`; e from the joined digest bytes as bits2int, reduced mod n; `u1 = e·s⁻¹`, `u2 = r·s⁻¹`; the 256 bits of each joined to the window bits by the scalar-bit bus; `x(R) mod n` asserted equal to r; value bus with verifier-fixed ids, limbs and access kinds and `EQUAL_NEXT` chains; cross-trace chain writer to window to reductions to low-s to sink, both ends one; every link per signature; optional sink 2 selects the dummy only when its Boolean activity, joined to the RFC, is zero; sinks 0 to 3 take `r` and `s` from the document's strict-DER `signatureValue` through the `SignatureScalar` family and key blocks 11 to 14 (gap 4) |
| Calendar arithmetic | decimal bytes anchored at content start plus a fixed position; digits 0 to 9 and `Z`; tag 23 or 24 matching the encoding; UTCTime 1970 to 2049 and GeneralizedTime 2050 to 9999; one-hot month; Euclidean year division by 4, 100 and 400 with bounded remainders and exact Gregorian leap flag; day at most the month's days, hour at most 23, minute and second at most 59; Unix seconds as a bounded integer below 2^38 (`rfc5280_calendar.rs`, `rfc5280_binding_glue.rs`) |
| Temporal relations | fixed relation slots with verifier-fixed operands, nextUpdate the only strict one; slack below 2^38 through `RangeByte` and copy domain 99; required slots active, slot 2 with the certificate selector; CRL entry times through domains 100 and 101 with the entry census setting the multiplicity |
| Lookup arguments | the gated zero-safe inverse forces its gate Boolean and pins `(zero, inverse)`; log-derivative sums start and end at zero, with an exact singular count; four independent base-field lanes; homogeneous factors are non-proportional within a domain through the constant domain tag, with an affine offset where domains share an accumulator (96 and 97, 100 and 101); table rows verifier-fixed (grammar rules in fixed cells, profile entries pinned by residues, DER byte and node rows at fixed document, address and node identifiers); multiplicities are free, so a lookup proves membership only, and "exactly once" comes from a pinned multiplicity, as for the topology table |

## Verifier-derived fixed columns

Read on 2026-11-12 at `ad96c39560`, with test-only controls added in the
worktree and not committed.

In production, MAIN evaluates fixed columns only at the DEEP point z and,
for the AIRs that read a next row, at ω·z (`prepare_main_deep_fixed_v1` in
`stark/main_oods.rs`). No fixed column enters a query row: every query-row
fixed evaluator (`evaluate_query_indices_v1`, `opened_all_v1` and the
sampled-opening helpers) is `#[cfg(test)]`, and `AggregateDeepProofV1`
carries only trace openings and composition values. The CA subproof
follows the same design. The prover interpolates native tables; the
verifier does the following.

| Columns | Verifier at z | Native table the prover interpolates | Verdict |
|---|---|---|---|
| DER, log 19, 14 columns | closed forms from Lagrange weights and their prefix sums, at shifts 0 and 1 | `ZkX509DerStarkFixedScheduleV1::fixed_row` | same polynomial; next row cyclic; `FIX_FINAL_DOCUMENT` is zero on both sides and read by no AIR |
| RFC 5280, 148 columns, and SHA public, 4 × 46 | affine schedule compiled losslessly at verifier entry from the native rows | RFC `fixed_row` through `build_fixed_column`; SHA `fixed_row_v1` | same polynomial for all five disclosure shapes |
| SHA, 4 × 137 | atom schedule compiled from the word-circuit topology, at z and ω·z; columns 91 to 136 cross-checked against the affine schedule at runtime | `fill_fixed_matrix_v1`, equal to `fixed_row_v1` on every cell | same polynomial for all five shapes; the SHA AIR reads no next-row fixed value |
| P-256 log 19, fifteen registrations over six role schedules, 404 columns | atom schedule sliced by adapter, local instance and role | `P256MainVerifierFixedSourceV1`, the same object the prover's bound source holds; the arithmetic registration through a linear basis transform | same polynomial for each of the fifteen; aliasing exact |
| P-256 log 5, 8 and 16, Projection, IO | direct barycentric interpolation of native rows | the same row functions: `P256MainVerifierFixedSourceV1::fixed_row_v1`, `compile_zk_x509_projection_stark_fixed_rows_v1`, `compile_main_io_fixed_schedule_v1` | same polynomial by construction, compiled from the public statement |
| CA, log 12, 80 columns | inverse FFT and Horner of the native columns | the constant `compile_ca_accumulator_fixed_columns_v1()` | same polynomial by construction |

- **Same polynomial.** Holds for every column of every registration.
  - Two new controls interpolate every native log-19 column at two fixed
    Fp4 points with weights built in the test, and require the verifier's
    values to be identical.
    `compiled_log19_public_sha_and_der_schedules_equal_native_interpolants`
    covers the RFC 5280, SHA public, SHA and DER columns at both points and
    their ω·z translates, for all five shapes.
    `compiled_p256_log19_role_schedules_equal_every_registrations_native_interpolant`
    covers all 404 columns of the fifteen P-256 registrations at both
    points. The tests sum contributions from every row, including the
    boundaries. Agreement at fixed points checks for regressions. The
    random-point error bound requires a fresh independent point and does
    not apply to these deterministic tests. Polynomial identity follows
    from equality on every native row together with the degree bound.
  - Existing tests:
    - `full_domain_native_equivalence_is_exact` compares all SHA atoms with
      the native rows (default suite).
    - `public_fixed_matrix_preserves_every_canonical_cell_for_all_supported_shapes`
      compares the prover's SHA matrix with the rows (ignored; run).
    - `maximum_fixed_polynomials_match_verifier_at_extension_point_and_native_shifts`
      compares all 49 registrations' actual prover coefficients, after the
      prover's own transforms, with the verifier at an Fp4 point (ignored;
      run).
- **Evaluator math.** Holds.
  - Barycentric weights carry a sum-to-one check.
  - Atoms are evaluated as the X5K1 descriptor states: affine ranges by
    cyclic prefix sums, repeated strides by gcd cycles, a reduced-stride
    modular inverse and cyclic weight and ordinal prefixes.
  - A point with z^N = 1 is rejected, and DEEP admissibility excludes every
    trace subgroup for both z and ω·z.
- **Next rows and translates.** Holds. DER, which reads next `PARSER` and
  `COMPARATOR`, and SHA receive next-row values at ω19·z, cyclic in the last
  row. RFC 5280, P-256, Projection, IO and CA take current fixed values only,
  by their evaluator signatures, so no AIR reads a next-row value the
  verifier does not supply.
- **No host branches, no prover-supplied fixed values.** Holds.
  - `prepare_main_deep_fixed_v1` takes no proof input and branches only on
    the public layout (adapter and trace log) and on canonicality.
  - `FIX_DIGEST` and every other selector enter the Fp4 residues only as
    multipliers.
  - Outside tests, the only branches on a fixed value are in witness
    construction (`build_aux_row_v1`, `build_sha_word_capacity_base_with_fixed_v1`)
    and in native table construction from the public manifest
    (`emit_sha_batch_fixed_row_from_word_v1`). None reads an opened or
    prover-supplied value.
- **Binding.** Gap 10, now closed in source: only the SHA and P-256 log-19
  schedules were bound by digest, everything else by descriptor text or not
  at all. Fields 29 to 35 now bind every other table.

### SHA fixed-column compression

In `fixed_algebraic_sha.rs`, `compile_sha_fixed_segment_v1` checks the
first, adjacent and last call boundaries in each log-19 segment. For B
capacity blocks one call has `16 + 1064B` local and `16 + 2136B` memory
rows. Even the 66-block call fits in one slot. The compiler walks the
zero-message circuit of the prescribed maximum length. The word indices,
operation topology and addresses in `sha256_word_air.rs` depend only on
the block count. The capacity evaluator masks the input-byte constants
and replaces the dummy digest with a read at the actual final block.

The invariant of `NonzeroSeriesV1` is that flushed atoms plus pending
points reproduce precisely the observed nonzero cells. Each point retains
its actual row and value. Two points define a stride and field difference.
A third extends the sequence only if both differences match, otherwise
the first is emitted alone. Longer sequences check both differences at
every extension. Flushing emits exactly the indicated count, including
one- and two-point tails. Thus grouping by position across blocks or by
block and position across contiguous equal-geometry calls preserves the
sum, even across irregular gaps. The planner uses the call axis for
strictly more calls than blocks. Its cost estimates need no soundness
assumption.

* `emit_operation_v1` assigns each sigma or add one row and each Ch
  or Maj four rows. The event addresses occur only on the first row
  of a Boolean operation. Relative to a compute block the Boolean chunks
  occupy `160 + 14r + t + j`, with `r=0..63`, `t=1,7`, `j=0..3`.
  Each operation supplies four selectors, four byte scales, one first,
  one last, three continuation flags and three next scales. The two
  direct emitters replace exactly those 32 series. The round form repeats
  at stride 14. The block-gap form uses `1064=76·14` and emits
  `76(B−1)+64` positions per series, subtracting offsets 64 through 75
  at stride 1064 in every block except the last. The surviving positions
  and scales are identical.
* `interleaved_execution_memory_v1` inserts definitions before use, reads
  each operand before writing its output and ends with eight digest reads.
  It checks the sorted result against the circuit. Execution writes cover
  each of `8+680B` words once. The operation read axis partitions each
  block into `48·6 + 64·18 + 8·2 = 1456` reads by phase and operand.
  A zero address still advances the read index. The direct and grouped
  paths are mutually exclusive, and the digest suffix is emitted separately.
* The sorted path records address, write flag and, except at the last row,
  exactly one same/new flag. Keys identify the phase or word position and
  occurrence, with separate initial words. The phase path also consumes
  counts by address and direction, requiring one write first, consecutive
  addresses and exhaustion. Both paths keep the physical row in each point.

These identities concern public preprocessing. Native equality and the
degree bound below 2^19 imply equal interpolants, assuming the generic
atom evaluator implements its additive semantics. Controls include
`full_domain_native_equivalence_is_exact`,
`boolean_block_gap_axis_is_exact_and_cancels_every_gap_row`,
`operation_read_phase_axis_is_exact_and_matches_its_atom_cost` and
`sorted_memory_phase_axis_is_exact_and_rejects_malformed_topology`.

## DEEP binding of the original columns

This source read covers the verifier’s opening maps and their algebraic
consequences conditional on the [joint argument](zk_x509_joint_private_relation.md#restored-degree-and-paired-configurations).
Let `w_h` generate the order-`2^h` subgroup and let `d` count disclosures.

### Exact map from each X5M1 value to the MAIN relation

`stark/main_key_joins.rs` and `stark/main_digest_joins.rs` reconstruct
the following zero-based order from verifier-owned registrations, the RFC
shape, I/O declarations and SHA schedule. For a run starting at source
row `a` and target row `b` of log size `h`, the target polynomial opens
at `w_h^b (z / w_19^a)^k`. At source row `a+j` this lands on target row
`b+j` for the ordinary maps and `b+4j` for digest bytes.

| X5M1 index | Source run | Committed target | k |
|---|---|---|---:|
| `2i`, i=0…4 | RFC key, 65 bytes | I/O `EXEC_VALUE`, producer of channel `[14,17,20,27,28][i]+2d` | 2 |
| `2i+1` | Same run without the first byte | P-256 sink i real bytes starting at 40,960 | 8 |
| 10 | RFC activity byte | I/O producer of channel `11+2d` | 2 |
| `11+i`, i=0…3 | RFC `SignatureScalar`, 64 bytes | Sink i real bytes starting at 41,024 | 8 |
| 15 | All `301+264d` RFC Projection bytes | Projection input starting at row zero | 16 |
| `16+4i+t`, i=0…4, t=0…3 | Eight final digest words of SHA call `[0,1,2,3,11][i]` | Sink i real bytes starting at `41,088+t` | 32 |

The source is always the ordinary base opening at z. Key block 16 uses
both ordinary activity-column values and divisor `z−1`. Thus its index
does not consume X5M1 value 16. Digest block i uses the sum of the four
targets weighted by `2^(24−8t)`. Its root identity is
`w_19^32 = w_16^4`. Each run divides by the product of `X−w_19^(a+j)`
over its source rows. The 17 key blocks, five digest blocks, two public
CRL digest blocks and two public timestamps use 26 alphas. The last four
use ordinary openings only.

### Exact map from X5S1 to the two original auxiliary commitments

In `accumulator_private_links.rs`, for CA call `16+r` let `a,e` be its
first and last physical MAIN rows within its SHA segment. For source
family `f=0`, digest family `f=1` and lane `l`, link `8r+4f+l` divides

```
M(X) − c M(w_19^(a−e) X) A(w_19^(128u−e) X)
```

by `X−w_19^e`. At the divisor root the translations give row a of
the same MAIN product M and CA row u of A since `w_19^128 = w_12`.
For the leaf source use `u=103`, CA column `120+l` and the public leaf
product c. Otherwise use `u=r`, column `96+l` or `116+l` respectively
and `c=1`. Links `104+l` compare RFC column `252+l` at the last MAIN
row directly to CA column `124+l` at row 103, without a start factor.
This proves the stated product equalities even at zero. Any inference
requiring cancellation still needs the move-one nonzero-factor argument.

`stark/main_ca_links.rs` resolves the MAIN group and auxiliary offset
for every occurrence. Since `e−a=9,631` throughout, first-occurrence
deduplication by owner and multiplier yields 24 starts. The 108 CA
values stay in link order. The external record is MAIN24 then CA108.
The cross quotients enter MAIN's composition. CA verifies its own local
composition and authenticates each CA value through its own FRI.

### Binding and mask rank

`engine.rs` uses the same point and paired opening record for both
finishes. Each branch absorbs its current and next base and auxiliary
values and composition chunks. MAIN also absorbs X5M1's 36 canonical
fields. `JointOriginalOpeningsV1::bind_both_v1` hashes both resulting
states and the 4,224 canonical outer bytes and absorbs the result with
separate branch labels. Both finishes check their context, state and
record before mixing. MAIN consumes 36, 24, 108 unused, six composition
and 11,662 trace draws. CA consumes 1,646 trace, four composition and
108 local supplemental draws. Only the latter 108 weight CA translations.

In `aggregate_stark.rs`, `verify_deep_query_bindings_v1` uses each
authenticated current value `f(x)` in all its ordinary and extra terms
`(f(x)−v)/(x−t)`, adds the authenticated affine mask and checks that FRI
path. Assuming common agreement on more than K local positions, every
degree-below-K representative R restores `(X−t)R+v` of degree at most K.
All restorations of this column agree on those positions and therefore
everywhere, even for coincident points. This proves each claimed value
on the recovered polynomial without intersecting shifted agreement sets.
Use K=589,824 or 9,216 respectively. The largest translated numerator
degrees are `32·589824` and `589824+9216` for the digest and cross links.
All their divisors divide the log-19 vanisher.

The map degree sum including z is `1+6·2+9·8+16+20·32=741`. Other MAIN
translations preserve the native log-19 subgroup and the evaluation
coset. The two local and 108 translated CA evaluations are linear.
The joint predicate therefore excludes at most 3,504,136,193 points.
For fixed verifier coins the I/O value column and first four real sinks
each need at most `(2+6)(136+4)=1120` scalar mask coordinates. The
busiest CA columns, 116–119, need `2(136+4)+13(136+4)=2100`, including
translated MAIN queries. Conjugate points share a single Frobenius orbit.
The native vanisher is invertible at each required point by admission at z
and the odd-order component of the coset shift at queries. Interpolation
modulo the coprime orbit polynomials is onto under independent uniform masks.
This gives no spare CA coefficient and leaves the adaptive oracle, leakage
and entropy hypotheses in the joint argument.

Check `plan_and_all_openings_are_transcript_bound_before_mixing`,
`weighted_fp4_verifier_equations_bind_each_digest_opening_and_owner`,
`each_of_108_quotients_binds_original_main_start_and_ca_fields`,
`all_ca_calls_end_at_native_memory_rows_with_no_source_or_digest_event`
and both `aggregate_stark::reduced_trace_tests::supplemental_openings_*`
controls. The latter use reduced layouts. The CA joint fixture uses a
component MAIN transcript. Neither tests a coordinated forged credential.

## Observations

Not gaps under the standard, but load-bearing and easy to break:

- A `FixedByte` run cannot continue past the end of its family block only
  because the first `EqualByte` row is a required, node-anchored slot; the
  continuation is not gated by a family-local selector.
- `Relation` rows set `FIX_LOCAL_LAST` on every row, so the grouped-activity
  residue is vacuous there; the activity of a relation pair is forced only by
  `FIX_RELATION_CONTINUE`.
- Each SHA-union endpoint omits its own row's factor, which is safe only
  because every SHA segment ends on a call without RFC events (calls 20, 25,
  9 and 28).
- The P-256 verifier hard-codes operations 13 and 14, value ids 47, 48, 52,
  53, 58 and 849 and derived value 14,826 in several modules and never checks
  them against the compiled topology; only the prover and tests do.
- The DER document-count product is accumulated but closed only in the
  prover, and the 4 KiB top-level document cap holds only through the output
  and census capacities. Nothing observable depends on either today.
- The `SignatureScalar` family has a selector of its own but reads its
  per-row offsets, coefficients, document, role and instance from fixed cells
  that other families also fill: `FIX_EXPECTED` 0 to 8, the four temporal
  identity cells, `FIX_DOCUMENT_FIXED` and the local first and last cells.
  That is safe only because every other reader of those cells multiplies them
  by its own family selector, or by the temporal or relation selector.
- `FIX_FINAL_DOCUMENT` is a dead DER fixed column: zero in the native table
  and the closed form, read by no AIR. The test-only
  `der_fixed_row_at_point_for_shape_v1` still encodes a retired parameterized
  DER schedule, with a nonzero final document and variable active rows, and
  its tests compare it with a test-local table, so they say nothing about the
  production closed form. Both are candidates for deletion.
- The CRL number in RFC 5280 fixed cells comes from the authoritative CRL
  record that the statement names by `crl_record_digest`, never from the
  proof. It is not itself a statement field, so it is bound only through
  that record and the CRL digest joins; a verifier must read it from exactly
  that revision. Once the statement is fixed, the required purpose-13
  rows force at most one u64 per candidate base vector. See the
  [adaptive selection argument](zk_x509_joint_private_relation.md#adaptive-statements-and-changing-authoritative-records)
  and `crl_number_bytes_are_forced_even_with_zero_lookup_multiplicity`.
- No workflow or script runs the ignored full-domain fixed controls:
  `every_native_cell_matches_without_materializing_a_width_404_matrix`,
  `maximum_fixed_polynomials_match_verifier_at_extension_point_and_native_shifts`,
  `public_fixed_matrix_preserves_every_canonical_cell_for_all_supported_shapes`
  and the two new interpolation controls. The last four each finished in
  under 35 s in release here. The default suite checks SHA on the full
  domain, but compares P-256 with its native source only at sampled rows.
  Those samples omit the sorted active edge at rows 362,751 and 362,752,
  where a separate test checks only the schedule's own flags.

## Closing a gap

A gap closes with a constraint change and a control at the verifier level: a
trace or proof that violates the predicate while satisfying every other
residue must be rejected by verifier-evaluated terms, not by witness-side
validation. A relation change alters the profile identity, so descriptors,
pins and fixtures are regenerated from the actual compiler and the maximum
proof is rerun.

TODO(X.3) Add full forged-proof controls for gaps 1, 2, 3, 4, 5, 7 and 8.
Recheck the SHA, I/O, Projection and DEEP arguments against the complete
verifier on each relation change. These reads establish conditional local
implications. They do not establish the full credential theorem.
