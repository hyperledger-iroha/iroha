# Sumeragi post-quantum finality

This design explores paired BLS12-381 and ML-DSA-65 signatures for finality, committee
handoffs and signed payload availability. Both halves must verify over the same signing
preimages. The node does not select the paired suite. Section 13 lists the isolated
components and the remaining integration work.

The protocol contract is [`sumeragi.md`](sumeragi.md). The open goal is
[S10](sumeragi_goals.md), and the roadmap outcome is N5 in [`roadmap.md`](../roadmap.md).

## 1. Current truth

The native node (`crates/iroha_core/src/sumeragi/crypto.rs`) and the portable reader
(`ProofCrypto` in `crates/iroha_data_model/src/sumeragi_finality.rs`) support uniform
BLS-normal or ML-DSA-65 committees. The latter use ordered detached signatures.
The proposed paired suite requires separate BLS and ML-DSA keys for each seat.
The table below describes the exposure of a BLS-only deployment.

| Surface | Where | What a BLS12-381 forger can do |
| --- | --- | --- |
| Proposal, Prepare, Commit, timeout and echo signatures (kinds `0x01`–`0x05`) | `sumeragi.md` §3.3 | Sign any message as any committee member whose public key it knows. |
| PrepareQC, CommitQC and TimeoutCert (one 96-byte aggregate) | §3.4 | Produce an exact-quorum certificate for any value, so a forged finality proof is accepted by every verifier. |
| Committee handoffs | §10 | The epoch context commits the ordered BLS roster with proofs of possession, and the incumbent's CommitQC certifies the boundary. A forged boundary certificate installs any roster. |
| RS16 manifest and row statements | §12.8 | Authorize any availability table in the original author's name. |
| Consensus-key lifecycle certificates, threshold-BLS leader beacon, P2P handshake, Torii finality attestation | §1 item 6 registry | Rotate keys, bias leader selection, or impersonate peers on a channel. |

Private settlement certificates (availability, Prepare and Commit) follow the signing
committee's suite ([`private_settlement.md`](private_settlement.md#committee-signature-suites)):
a BLS-normal committee produces a classical 96-byte aggregate, and a committee of ML-DSA-65
validators produces three deterministic ML-DSA-65 signatures with no proofs of possession.
Settlement outputs are encrypted with the hybrid X25519 + ML-KEM-768 `IPH1` codec. Neither
changes the classical consensus surfaces above.

Accounts that authorize with ML-DSA protect their transactions, not the finality of the blocks
that contain them. Hashes (SHA-256 and the chain hash) are not affected beyond Grover's square-root
speed-up; 256-bit outputs stay. Genesis is pinned by hash (`SignedGenesisPinsV1`), not by a
signature.

Every certificate is public and retained. An adversary who can forge BLS12-381 in the future
can therefore build an alternative history from a BLS-only committee whose keys it knows. Moving
the trust root to a post-quantum anchor (§6) is part of the fix, not an option.

## 2. Proposed design choices

These assumptions guide implementation and cost estimates. They await owner confirmation.

| Id | Topic | Proposal |
| --- | --- | --- |
| D1 | Parameter set | **ML-DSA-65** (FIPS 204, security category 3): public key 1,952 bytes, signature 3,309 bytes. It is the SDK account default and `iroha_crypto::Algorithm::MlDsa`, and it already has a fast verifier. The raw signature estimate fits the default 32 MiB P2P frame budget (§11). ML-DSA-44 has no `iroha_crypto` algorithm. |
| D2 | Construction | **Hybrid.** Every consensus signature and certificate carries the unchanged BLS12-381 half and an ML-DSA-65 half over the same preimage, and both must verify. A certificate's ML-DSA half is exactly `q` individual signatures in ascending signer order. No aggregation service, threshold scheme or validator-run side service. |
| D3 | Activation | **A governed consensus-suite change at an epoch boundary after the first release.** This proposal covers networks starting with the BLS suite. The change requires a node release that implements both suites, registered validator ML-DSA keys, and a post-quantum anchor (§5, §6). |
| D4 | SCCP | **Destinations stay classical.** Destination contracts keep verifying the BLS half of global CommitQCs ([`sccp.md`](sccp.md) §3.8). Once a generation's context names the hybrid suite, SCCP forgery evidence requires a certificate that is hybrid-valid. |

## 3. Security goals

1. **Classical security is never reduced.** The hybrid verifier accepts a subset of what the BLS
   verifier accepts: the same signer bitmap, the same exact-quorum and superset rules, and the same
   BLS check.
2. **Post-quantum agreement.** Assume ML-DSA-65 is unforgeable for the honest seats' keys
   (EUF-CMA). Then agreement, finality and handoff authenticity hold for every height certified
   under the hybrid suite at or above the anchor, even if BLS12-381 is completely broken.
3. **Liveness** is unchanged, provided `q` honest members hold both keys. A member that cannot
   produce both halves abstains and counts as faulty.

The residual classical surfaces are listed in §12.

## 4. Construction

### 4.1 Keys and binding

Each committee member keeps its BLS-normal consensus key as its identity, so canonical member
order is unchanged. Each member also registers one ML-DSA-65 consensus key `pq_m`. This key is
distinct from any account key and is used only for consensus.

- **Distinctness.** The ML-DSA keys of a roster MUST be pairwise distinct. A vote preimage
  names no signer, so a shared key would let one ML-DSA signature count for two seats.
- **Binding proof.** Registration and rotation carry two signatures over the binding message:
  - `bind = ASCII "sumeragi/pq-binding" ‖ network_id ‖ kb(pk_m) ‖ pq_m`;
  - an ML-DSA-65 signature by `pq_m` over `bind` with context `"sumeragi/pq-binding"`;
  - a BLS consensus-key lifecycle signature by `pk_m` over `bind`.

  The executor verifies the binding proof when the key is registered or rotated, and stores
  only the key.
- **Rotation authority.** Rotating `pq_m` also requires a signature by the current `pq_m`, so a
  BLS forger alone cannot replace an ML-DSA key.
  [`runtime_boundary_pq_authorization.md`](runtime_boundary_pq_authorization.md) is evaluating
  dual ML-DSA-87 and SLH-DSA authorization for consensus-key rotation. If that is adopted, it
  governs rotation authority; the signing key stays ML-DSA-65.
- **Epoch context.** The validator epoch context commits the suite and the ordered ML-DSA keys in
  member order. It does not commit the binding proofs: individual signatures have no rogue-key
  attack, and a certified context already attests the registration checks. Every preimage
  carries `E`, the hash of that context (`sumeragi.md` §3.3), so every vote binds the whole
  ML-DSA roster.

Validator registration, the epoch context type and genesis tooling belong to unit R5. R5 follows
the account-ID commitment cutover ([`account_id_commitment.md`](account_id_commitment.md)) and
does not change account identifiers or `iroha_crypto` public-key encodings.

### 4.2 Signing

The ML-DSA half is FIPS 204 `ML-DSA.Sign` in the **deterministic** variant (`rnd = 0^32`), with
context string `ctx = ASCII "sumeragi/consensus"`. It signs the exact allowlisted preimage `P`
itself, while the BLS half signs `SHA-256(P)`.

- The exact-length allowlist of `sumeragi.md` §1 item 6 gates both halves. A preimage that is
  not allowlisted is refused by both.
- Signing is deterministic because the core requires it (`Signer` in
  `crates/iroha_sumeragi/src/crypto.rs`): restart re-creates Commits and timeouts from recorded
  preimages, and the bytes must be identical.
- The hedged ML-DSA path in `soranet_pq` refuses all-zero coins, so the deterministic variant is
  a separate, explicitly named entry point: `soranet_pq::sign_mldsa_deterministic`. The paired candidate
  signs and verifies through `iroha_crypto::mldsa_consensus::{sign, verify}`, which apply the
  allowlist, the context and the ML-DSA-65 parameter set (unit R2). The tests compare the
  deterministic signatures of all three parameter sets with the independent RustCrypto `ml-dsa`
  implementation.
- Deterministic signing gives up the hedged variant's extra protection against some fault and
  side-channel attacks on the signing host.

ML-DSA halves cover kinds `0x01`–`0x05` and the RS16 manifest statement `statement(0)`. RS16
row statements are not ML-DSA-signed (§8).

### 4.3 Messages and certificates

Under the hybrid suite:

| Message | Added field |
| --- | --- |
| Proposal, Vote (Prepare and Commit), TimeoutVote, Echo | `pq_sig`: one 3,309-byte ML-DSA-65 signature over the message's preimage |
| `Qc` (PrepareQC, CommitQC) | `pq_sigs`: exactly `popcount(signers) = q` signatures, in ascending signer index |
| `TimeoutCert` | `pq_sigs`: one signature per entry, in entry order, each over that entry's own `tmo_preimage(…, hq)` |
| `AvailabilityFrame` | `frame_inner = content ‖ manifest_sig ‖ manifest_pq_sig ‖ row_sig_0 ‖ … ‖ row_sig_(N−1)` |

The BLS fields are unchanged. `QC_FIXED`, the frozen external verification surface
(`sumeragi.md` §3.3.1) and every BLS-only verifier keep their layouts. Each suite has its own
declared frame identity. The authenticated epoch context selects the identity a frame must have,
and a frame with any other layout is refused. No decoder infers the suite from the bytes.

### 4.4 Verification

For a certificate whose set signer bits are `s_0 < s_1 < … < s_(q−1)`, verification is all of
the following:

1. Every existing check: instance, epoch, exact bitmap, `popcount = q`, superset rejection, and
   the BLS aggregate.
2. `len(pq_sigs) = q`.
3. For every `i`: `ML-DSA.Verify(pq_(s_i), P, pq_sigs[i], ctx)`, where `P` is the certificate's
   preimage.

A missing, extra, reordered or wrong-seat ML-DSA signature is rejected. Timeout certificates
check entry `j` against the key of entry `j`'s signer and that entry's preimage. Individual
messages need both halves. Evidence (`sumeragi.md` §3.6) verifies both halves of every message
it contains, so a BLS-only forgery cannot slash an honest validator.

The verified-certificate cache keys on the certificate digest, so hybrid verification runs at
most once per distinct certificate.

### 4.5 Digests

Under the hybrid suite, `qc_digest` and `tc_digest` end with `be32(len) ‖ pq_sigs` after the
BLS-suite preimage (`PqSignatures::put_digest_suffix` in `crates/iroha_sumeragi/src/pq.rs`). The
`high_pqc` digest inside `tc_digest` is the hybrid digest of that PrepareQC, its list included.
The BLS-suite preimage parses left to right: fixed fields, the length-framed bitmap or entries,
`be32(len(agg_sig)) ‖ agg_sig` and the tagged optional digest. The suffix is a count of fixed-length
signatures. So the injectivity argument of `sumeragi.md` Appendix E (E9) still holds, and
BLS-suite digests are unchanged.

### 4.6 Formation and refusal

Votes are verified on both halves before they are pooled. A certificate is formed by
concatenating the selected votes' ML-DSA signatures in ascending signer order, which is the order
formation already sorts by. A refused signing or aggregation of either half is a local refusal
under the existing rule (`sumeragi.md` §1 item 6): nothing is published, pooled or cached, and an
earlier sign-once reservation stays binding.

### 4.7 Committee bound

`HeightConfig` names the suite from authenticated state. The hybrid suite requires `n ≤ 31`
(`MAX_VALIDATORS`), and configuration validation refuses larger committees under it. The generic
core bound (`MAX_COMMITTEE_SIZE = 1024`) cannot carry per-signer certificates: one certificate at
`q(1024) = 683` would be 2.26 MB. The core's committee carries the ML-DSA keys aligned to its
members, so verification is a pure function of the authenticated configuration and the
certificate.

## 5. Epoch boundaries and the suite change (D3)

Consensus wire formats and cryptography are not definitions in the live-upgrade graph
([`live_runtime_upgrades.md`](live_runtime_upgrades.md)); new cryptography needs a node release.
The change proceeds as follows:

1. **Release.** A node release implementing both suites (units R2–R7) is selected through the
   usual governed release path.
2. **Registration.** Validators register ML-DSA keys with binding proofs while the chain still
   runs the BLS suite.
3. **Enactment.** For the universal root, the SORA Parliament enacts the hybrid suite. For an
   independent data space root ([`sumeragi.md`](sumeragi.md) §11), that data space's governance
   enacts it for its own committee. The executor writes the hybrid suite into the successor
   epoch context at the first boundary where every successor member has a verified ML-DSA key.
   A boundary where some member has none keeps the BLS suite.
4. **Monotone.** No instruction returns a root to the BLS suite.
5. **Lanes.** A lane incarnation's suite is fixed by the epoch context that pins its committee
   ([`sumeragi_lanes.md`](sumeragi_lanes.md)). The change is complete for a root when no
   BLS-suite incarnation remains active.

The boundary block that installs the first hybrid context is certified by the incumbent's BLS
CommitQC, so that context is only classically authenticated. The anchor (§6) closes this gap.

## 6. Historical authority and the post-quantum anchor

The **anchor** is the checkpoint at the start of a root's first hybrid epoch, together with that
epoch's first hybrid CommitQC. Nodes pin it as their startup floor, as do the finality
checkpoints of light clients and readers. It earns its trust by being pinned while BLS12-381 is
still believed secure, in the same way genesis pins earn trust.

Above the anchor, every certificate is hybrid and every handoff is authenticated by ML-DSA
transitively. Below the anchor, BLS-only certificates are evidence, not authority. After
BLS12-381 becomes forgeable, a verifier that holds only genesis can no longer tell real history
below the anchor from a forgery.

BLS-only certificate verification is deleted under `live_runtime_upgrades.md` §7.4 once every
root's startup floor and every distributed checkpoint is at or above its anchor (unit R9).

Starting hybrid at genesis would make genesis the anchor. That is the alternative to D3 (§14).

## 7. Restart and safety records

- **Deterministic re-creation.** Deterministic signing keeps re-creation after restart
  byte-identical (`sumeragi.md` §7.4 R4).
- **What is persisted.** Persisted proposal and Prepare signatures carry both halves, and
  persisted certificates carry their ML-DSA lists.
- **Suite identity.** The safety record's suite identity (`SIGNATURE_SUITE` in
  `crates/iroha_sumeragi/src/safety.rs`) names the suite of the epoch that the record covers. A
  record is valid only under the suite that epoch's context names; records are never migrated to
  another suite, and `sumeragi.md` §7.4 converts only their layout. A
  boundary crossing into the hybrid suite starts the successor epoch's record under the hybrid
  identity.
- **Bound.** The encoded envelope and checksum must fit `MAX_RECORD_BYTES` (1 MiB).
  At 31 validators, seven certificate lists and three retained successes require
  496,350 raw ML-DSA-65 signature bytes before framing and identity metadata (§11).
- **Custody.** The ML-DSA secret key's custody sits beside the BLS key's: a node-local `[sumeragi]`
  key path, which is a permitted node-local setting.

## 8. Signed payload availability

Under the hybrid suite, the original author signs the manifest statement `statement(0)` with both
halves. RS16 row statements keep their BLS signature and get no ML-DSA half.

### Open outcome: the per-row RS16 signatures are redundant

This was found while designing this record and is recorded here. It is not changed by this
design.

**Evidence.** In `verify_availability` (`crates/iroha_sumeragi/src/availability/artifact.rs`),
every row statement `statement(1) ‖ be32(i) ‖ be32(len_i) ‖ row_hash_i` is fixed by values the
manifest signature already authenticates:

- `i` and `len_i` come from the authenticated layout and the header's `payload_len`;
- `row_hash_i` is an entry of `content`, and `content_digest(content)` must equal the header's
  `availability_digest`;
- that digest is in `statement(0)` and in the block hash `bh`.

The same function first verifies the manifest signature, then all `N` row signatures. Every
reader of the table (native admission, `PortablePrefixFrameV1`, historical readers) receives and
verifies the complete table. No consumer was found that checks a row signature without the
manifest. A received row is accepted by comparing its hash with `content`
(`VerifiedAvailability::accepts_row`), not by its signature.

**What removing them saves:**
- 96·N bytes per availability frame: 9,216 bytes for a 16 MiB payload under the recommended
  4 + 2 layout at 256 KiB chunks (N = 96), and 98,304 bytes at N = 1,024;
- N BLS signings per proposal by the leader;
- N BLS verifications per table by every receiver and reader.

**What removing them requires:**
- the frame layout `4 + 96 + 32·N` in [`sumeragi.md`](sumeragi.md) §12.8 and
  `availability/artifact.rs`, and the removal of the 219-byte row context from the consensus
  allowlist and the §1 item 6 table;
- the signed payload availability Lean model (`Sumeragi.Availability`) and its refinement
  checkers (`scripts/formal/sumeragi_availability_refinement.py` and the related checkers listed
  in `AGENTS.md`), updated together;
- the §13.4 availability mutations re-targeted, keeping the row-hash check's mutation (`MS20`)
  killed, plus a mutation and a named test showing that a table whose manifest signature is
  invalid is refused;
- the portable-prefix and historical-reader frame bounds.

It belongs to the lane that owns §12.8.

## 9. Consumers

| Consumer | Change under the hybrid suite |
| --- | --- |
| Native finality readers (`iroha_data_model::sumeragi_finality`: compact certificate, checkpoints, portable prefix, certified result; `ProofCrypto`) | Verify both halves. Bounds grow (§11). |
| Torii block proofs and finality routes | Serve the ML-DSA halves. Response bounds grow. |
| SCCP native verification on Taira | Verifies both halves. Forgery evidence (`SubmitSccpForgeryEvidenceV1`) for a hybrid generation must be hybrid-valid (D4). |
| SCCP destination contracts | Unchanged: they verify the BLS half and stay classical (D4, §12). |
| SDKs (JavaScript, Kotlin, Swift) | They delegate finality verification to the native Rust verifier, so only byte bounds and fixtures change. |
| Kura executed-block wire | Carries the hybrid CommitQC bytes. Bounds grow. |
| Lane sync | Carries hybrid lane CommitQCs for hybrid incarnations. `LaneMerge` carries no certificate, so global payloads do not grow. |
| Evidence API ([`sumeragi_evidence_api.md`](sumeragi_evidence_api.md)) | Evidence carries both halves. |

## 10. Formal model

The Lean safety model does not name a signature scheme. Signatures are opaque backends
`Nat → List UInt8 → Nat → Bool` and aggregates are `List Nat → List UInt8 → Nat → Bool`. The
agreement theorems use one premise: honest-key unforgeability over the verification events a
receiver reached (`VoteOrigin.HonestOrigin`, `RouteOrigin.HonestOrigin`). Malleability is allowed
by that premise.

For a conjunctive hybrid, the premise holds whenever it holds for either half, because acceptance
requires both halves. A per-signer list checked in signer order meets the certificate premise
when the individual backend meets the vote premise, given distinct seat keys.
`formal/lean/Sumeragi/HybridOrigin.lean` proves this with no premise beyond the existing
unforgeability premise of one half:

- `voteOrigin_of_left`, `voteOrigin_of_right`, `routeOrigin_of_left` and `routeOrigin_of_right`
  transfer both premises from either half;
- `hybridAgg_left` shows that hybrid acceptance implies BLS acceptance;
- `routeOrigin_of_list` is the list lemma;
- `routeOrigin_of_pq` and `checked_of_pq` authenticate a checked hybrid certificate from the
  ML-DSA vote premise alone, and `checked_of_bls` from the BLS certificate premise alone;
- `Witness.separates` takes a complete BLS forger: the BLS premise fails, the ML-DSA premise
  holds, and two checked hybrid CommitQCs are authenticated and agree.

The theorems depend only on Lean's standard axioms (`propext`, `Classical.choice`, `Quot.sound`).

The Rust obligations behind the model are: distinct roster ML-DSA keys bound to their seats, and
each list position verified against its own seat's key. In `crates/iroha_sumeragi/src/pq.rs`,
`PqRoster::new` refuses a key shared by two seats and `PqVerifier` is `listAgg`; the
`sumeragi.md` §13.4 mutations MQ1–MQ6 remove each check in turn.

When unit R3b changes the Rust certificate verifier, the compiled-verifier translators
(`scripts/formal/sumeragi_reducer_refinement.py` and the MIR checks in `AGENTS.md`) must project
it onto the hybrid aggregate, not onto the BLS aggregate alone.

## 11. Cost and limits

The arithmetic below is exact. Sizes are from FIPS 204. Verification times are this repository's
Apple M3 Max medians for distinct keys
(`crates/soranet_pq/benches/results/mldsa-distinct-shared-m3-max.md`): 14.5, 22.5 and 35.6 µs
for ML-DSA-44, ML-DSA-65 and ML-DSA-87. The BLS check stays: one pairing verification per
certificate, independent of `q`. There is no in-repository BLS timing.

| At n = 31, q = 21 | ML-DSA-44 | **ML-DSA-65** | ML-DSA-87 |
| --- | ---: | ---: | ---: |
| ML-DSA half of one QC or TC (the BLS half today is 96 B) | 50,820 B | 69,489 B | 97,167 B |
| Stage-0 height, network total (1,990 ML-DSA signatures; breakdown below) | 4.82 MB | 6.58 MB | 9.21 MB |
| Proxy-tail egress per height / leader egress per height | 3.05 / 1.67 MB | 4.17 / 2.28 MB | 5.83 / 3.19 MB |
| ML-DSA verifications per height for a non-tail member (proposal, PrepareQC, CommitQC, manifest) | 44, 0.64 ms | 44, 0.99 ms | 44, 1.57 ms |
| Failed view (930 timeouts carrying locks, TC to 30 peers): egress per node | 1.60 MB | 2.18 MB | 3.05 MB |
| Idle `Status` keepalive (each carries the CommitQC, every 5 s to 30 peers): egress per node per 5 s | 1.52 MB | 2.08 MB (3.3 Mbit/s) | 2.92 MB |
| ML-DSA roster keys per epoch context | 40,672 B | 60,512 B | 80,352 B |
| Safety record, raw ML-DSA signature bytes (7 lists and 3 retained signatures) | 363,000 B | 496,350 B | 694,050 B |
| Proposal frame growth (TC, its high PrepareQC, parent CommitQC, 2 signatures) | 157,300 B | 215,085 B | 300,755 B |
| Block store: one CommitQC per block at 1 block/s | 4.4 GB/day | 6.0 GB/day | 8.4 GB/day |

The parent CommitQC, proposal justification TC and its high PrepareQC, recorded timeout's
high PrepareQC, lock, high TC and its high PrepareQC occupy seven list positions in
[`SafetyRecord`](../crates/iroha_sumeragi/src/safety.rs). Norito encodes repeated
certificates at each position. At `q = 21`, the proposal, latest Prepare and preserved first Prepare
bring the signature count to `7 × 21 + 3 = 150`.

For a change of committee, the raw ML-DSA-65 increment of a proposal
carrying all three lists is `3309 × (2 × q_current + q_parent + 2)` bytes.
The TC and its high use the current quorum. The parent CommitQC uses
the parent quorum. With 31 members followed by four the result is 95,961
bytes. With four in both committees it is 36,399 bytes. The maximum
remains 215,085 bytes before metadata and framing. The Lean models
[`HybridAccounting`](../formal/lean/Sumeragi/HybridAccounting.lean) and
[`HybridGroups`](../formal/lean/Sumeragi/HybridGroups.lean) check these
counts and the BLS timeout message grouping under the stated list and
committee assumptions. Actual wire sizing and the compiled paired adapter
still require verification.

The stage-0 height count is: 30 proposals × 23 signatures, 40 votes, and 60 certificate sends
× 21 signatures.

At n = 4 the ML-DSA-65 figures are 9,927 bytes per certificate, 122 KB per height and 0.18 ms of
verification per height. At n = 7 they are 16,545 bytes, 364 KB and 0.27 ms. A light client
following epoch handoffs at n = 31 receives about 130 KB per handoff: the roster keys plus one
CommitQC.

**P2P cap.** For a 16 MiB payload, `max_block_bytes + 2·FRAME_OVERHEAD` is
`16,777,216 + 2 × 5,970,122 = 28,717,460` bytes. Charging 215,085 extra bytes
to each allowance gives 29,147,630 bytes, leaving 4,406,802 bytes under the
default 32 MiB plaintext cap. This is a projection. The candidate still needs
measurements of complete encoded frames and their envelopes.

**Other existing limits:**
- The 2 MiB control-frame cap holds a `Status` with four ML-DSA-65 certificates (278 KB).
- The 31-validator restart qualification must measure the complete suite-bound record
  with all seven lists and both retained signature pairs against `MAX_RECORD_BYTES`.

**Bounds to check before adoption** (units R3b, R4 and R7) include compact
certificate and checkpoint encodings, durable QC metadata, the availability
frame with its second manifest signature, and the SDK limits.

**Verdict.** A concatenated certificate is affordable at this protocol's bound. The real costs are
about 6.6 MB of consensus metadata per committed height at n = 31, idle keepalive traffic until
`Status` stops repeating the full CommitQC (unit R8), record write amplification, and about
6 GB/day of certificates in the block store under continuous load.

## 12. Residual classical surfaces and limits of the design

- **SCCP destinations (D4).** Once BLS12-381 is forgeable, every destination that verifies the BLS
  half accepts forged certificates. BLS-only evidence cannot then attribute the forgery. Closing
  this needs destination-side post-quantum verification and new route revisions enacted by the
  Parliament.
- **History below the anchor (D3).** It is only as trustworthy as the anchor pin. BLS-only proofs
  that were already distributed stay forgeable for parties that never adopt the anchor.
- **Leader beacon and P2P channels.** The threshold-BLS beacon is classical, and it affects
  fairness and liveness, not safety. P2P channel authentication is classical; the safety argument
  does not rely on it (`sumeragi.md` §1 item 4).
- **Implementation assurance.** Before an ML-DSA verifier can halt consensus, the `soranet_pq`
  ML-DSA implementation, including its NEON paths, needs independent review. Under the hybrid
  suite a verifier that wrongly rejects halts the chain safely; a verifier that wrongly accepts
  leaves the BLS half as the only protection.
- **Qualification.** Simulator coverage is not network qualification. The figures in §11 still
  need 4- and 31-validator measurements.

## 13. Implementation units

| Unit | Scope | Completion criteria |
| --- | --- | --- |
| S1 | This record and the current-truth corrections | Done. |
| S2 | Lean: hybrid origin lemmas (§10) | Done: `Sumeragi.HybridOrigin` builds and passes `leanchecker` with no added axiom. |
| R2 | Deterministic ML-DSA-65 consensus signing (`soranet_pq`; `iroha_crypto` when no account-ID file is touched) | Done: `soranet_pq::sign_mldsa_deterministic` equals RustCrypto `ml-dsa` for ML-DSA-44, -65 and -87; `iroha_crypto::mldsa_consensus` refuses non-allowlisted preimages, other contexts, other parameter sets and other algorithms. No account-ID file or public-key encoding changed. |
| R3a | The ML-DSA half as pure core components (`crates/iroha_sumeragi/src/pq.rs`): wire values, the seat-aligned roster, position-bound list checks, formation order, the digest suffix and a simulator fake | Done: unit tests; `sumeragi.md` §13.4 mutations MQ1–MQ6 (superset list, absent list, list not position-bound, wrong-seat key, list omitted from the digest, key shared by two seats), each killed by a named test. No `Core` path selects it yet. |
| R3b | Select R3a in the core under the hybrid suite: ML-DSA fields on `Proposal`, `Vote`, `TimeoutVote`, `Echo`, `Qc` and `TimeoutCert`; suite and roster in the per-height configuration; `Verifier`, `form_qc` and `form_tc` call R3a and refuse lists under the BLS suite; certificate digests append the suffix; signing produces both halves | Simulator scenarios under the hybrid suite; a `sumeragi.md` §13.4 mutation leaving the ML-DSA half unchecked, killed by a named test; compiled-verifier translators refreshed. |
| R4 | Node adapter, signer, driver, safety-record suite identity, durable codec bounds (`iroha_core`) | Driver and restart tests under the hybrid suite. |
| R5 | Validator ML-DSA key registration, binding, rotation, epoch context, genesis tooling | After the account-ID cutover; executor tests for binding refusal and distinctness. |
| R6 | Suite selection at a boundary, monotone switch, anchor pinning | Simulator boundary scenarios; a restart across the switch. |
| R7 | Consumers (§9) | Reader, SCCP-native, Torii and SDK tests against hybrid fixtures. |
| R8 | Bandwidth: `Status` carries the CommitQC by reference, and timeouts stop repeating high PrepareQCs | A liveness seed that fails before and passes after, plus a mutation. |
| R9 | Delete BLS-only certificate verification below the anchors | Floors and checkpoints at or above every anchor. |
| R10 | Qualification | Frame, CPU, restart and view-change measurements at 4 and 31 validators. |

### Isolated R3b verification

`pq::HybridVerifier` takes one externally authenticated instance, height, epoch,
committee, suite and ordered ML-DSA roster. The native test adapter checks admission of
every BLS key and the fixed ML-DSA-65 key encoding, including seats absent from a
certificate. A detached ML-DSA committee cannot occupy the BLS side of a pair. R5 still has to authenticate the binding, rotation and selection in the
epoch context. A peer cannot supply these authority inputs.

The candidate checks paired Prepare and Commit votes, exact-quorum QCs and their
digests, and timeout votes with any carried high PrepareQC. Formation requires exactly
`q` verified inputs, sorts the list by seat and, for a TC, copies the list belonging
to the selected high QC. Before returning either pair, formation verifies the
backend's new BLS aggregate against the scheduled keys and the assembled
certificate. For a TC this also rechecks the carried high QC's aggregate.
The checked ML-DSA signatures are reordered by seat without any new ML-DSA
operation. MQ7 removes the QC list check from the paired verdict. MQ8 and MQ9
omit the respective QC and TC aggregate output checks.

The standalone TC verifier takes the certificate, the ordered timeout list and
an optional high-QC list. It obtains group messages directly from successful BLS
multi-aggregate verification and maps them to entries using the authenticated
committee keys. The verifier accepts no message map from a peer. At most 21
distinct preimages are retained for one check. The carried list must be present
exactly when a high QC is present. After checking both lists the verifier replaces
the canonical tagged high digest with the paired digest and appends the timeout
list. A mismatched terminal field in the internally encoded frame is an error.

The paired proposal check derives the current leader from the authenticated
height configuration and demotions supplied by the committed prefix. Its
separate inputs are the trusted tip and genesis height, a historical hybrid
verifier for every non-genesis parent, and borrowed ML-DSA signatures and
lists. It checks exact parent CommitQC and view-change evidence and uses
`TAG_ATT ‖ opt(paired_tc_digest) ‖ opt(paired_parent_digest)` for both leader
signatures. An unchanged authority generation cannot switch its ML-DSA
mapping. A proposed hybrid child of a classical parent still needs a separate
authenticated transition rule under R6.

The original manifest author can differ from the reproposing leader. The
candidate calls the existing original-pool verifier, which checks the full
BLS table including every row. It additionally requires the original
author's ML-DSA signature on the same canonical manifest statement. This
returns only a block hash. Actual payload custody remains separate. The
echo check binds both signatures to the outstanding nonce, reported
height, epoch and exact seat. The recovery reducer still owns freshness
and the thresholds for anchoring.

### Isolated first signatures

`pq::HybridSigner` binds one local BLS signer and one ML-DSA signer to the
same seat in a `HybridVerifier`. The native fixture's `MlDsaSigner` borrows a dedicated
ML-DSA-65 key. It uses the existing deterministic consensus context, refuses
non-consensus inputs and excludes RS16 row statements. The BLS table
continues to cover every row. Account signing remains hedged.

The first Prepare uses the Core request and original execution admission.
A fresh proposal reuses the reader's checks of the leader, signed manifest,
parent and timeout attachments. It requires the exact paired digest on the
Core request, original funded payload, matching commitment and original
publication admission. The leader signature is separate from the borrowed
attachments. Only the newly returned pair can be used on a draft. Neither
entry point accepts a certified exception on the strength of a classical
record. Each rechecks both signatures against the enrolled seat and same
preimage. On a local refusal it returns neither signature. The original
caller keeps its reservation and must recheck admission on retry.

Only the simulator and tests compile the paired first-signature producer.
The production reducer keeps its closed set of signing sites. Adoption requires
an explicit extension of the compiled signing model and its proof before the
producer can enter the reducer. The caller must still authenticate the
suite and roster. Wire integration, certified reproposals, the remaining
signing paths, durable paired successes, slashing evidence, the reducer and
compiled-verifier correspondence remain open. The standalone Lean list
origin theorem assumes the authority and per-signature premise. It does
not establish those integrations.

## 14. Rejected alternatives

- **ML-DSA only.** It breaks the frozen SCCP destination surface: a new route revision would be
  needed, and no affordable on-chain verifier exists. It loses classical security if ML-DSA or
  its implementation fails, and it saves only about 100 bytes per certificate.
- **BLS consensus plus a separate post-quantum attestation chain.** That is a second account of
  finality on its own schedule. It requires a validator-run side service or a lagging attestation
  that leaves a classical window, and consumers would have to reconcile two objects.
- **Lattice aggregation, threshold post-quantum signatures, or proof-wrapped certificates.** These
  need an aggregation service or a heavy prover. At `q ≤ 21`, concatenation is affordable.
- **SLH-DSA per vote.** Its signatures are 7.8–49.9 KB and signing is slow. It stays reserved for
  rare dual approvals.
- **Hedged ML-DSA for votes.** It contradicts the deterministic `Signer` contract that restart
  re-creation depends on.
- **ML-DSA-signing every RS16 row.** Up to 3.39 MB per table at ML-DSA-65 (1,025 signatures), and
  redundant with the manifest signature (§8).
- **Opaque suite-bound signature bytes inside the crypto adapter.** This would hide the hybrid
  from the core, its Lean model and the refinement anchors. It would also change the fixed-length
  `agg_sig` that every BLS consumer reads. Explicit ML-DSA fields keep the BLS bytes identical.
- **Hybrid from genesis in the first release.** This would make one protocol with no transition
  machinery and no BLS-only history. It would gate the Taira fresh genesis and Minamoto adoption
  on units R2–R7. D3 proposes the governed change.
