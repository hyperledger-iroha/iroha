<!--
SPDX-License-Identifier: Apache-2.0
-->

# Bridge finality proofs

Torii serves public reads of the certified chain for bridges, light clients
and other off-chain verifiers. Every proof carries the canonical certified
block with its embedded commit certificate; trust always starts from a signed
genesis, or a checkpoint, that the caller authenticated independently of the
response. There is one proof layout and no alternate decoder.

The types live in `iroha_data_model::sumeragi_finality`. Torii builds each
response from one immutable State view with
`iroha_core::sumeragi::finality::{build_proof, build_bundle, build_attestation}`,
which read the chain through the certified-chain reader
([`sumeragi.md`](sumeragi.md) §12.7).

## Routes

| Route | Response |
| --- | --- |
| `GET /v1/bridge/finality/{height}` | `SumeragiFinalityProof` |
| `GET /v1/bridge/finality/interval/{from}/{to}` | 1–64 consecutive `SumeragiFinalityProof` values |
| `GET /v1/bridge/finality/bundle/{height}` | `SumeragiFinalityBundle` |
| `GET /v1/bridge/finality/attestation/{height}` | `SumeragiFinalityAttestation` |
| `GET /v1/bridge/finality/attestation/latest` | `SumeragiFinalityAttestation` for the durable tip |

Responses are canonical Norito by default and Norito JSON through `Accept`
negotiation. A proof or bundle is served only for a height whose certificate
the certified read verified (genesis: the signed genesis itself), and the node
checks the proof with `SumeragiFinalityProof::decode_checked` before serving
it. A height the State view has not committed, or whose frame or certificate
is missing, returns `NotFound`; every other read or verification failure is an
internal error. Nothing is served from unverified data.

The full native single-proof and interval GETs have one initial memory profile
under `torii.finality_max_working_set_bytes` (384,000,000 bytes by default).
It shares the existing `query_fanout_max_retained_bytes` pool: one quarter of
the default 512,000,000-byte aggregate stays with ingress, leaving 384,000,000
bytes for all concurrent query working sets. The effective finality ceiling is
the smaller of its configured limit and that existing pool. Ordinary query
working sets remain capped at 48,000,000 bytes. A smaller configured pool can
refuse native finality; the ceiling is local resource admission, not a change
to transaction validity or a guarantee that every legal execution fits a proof.

`iroha_core::sumeragi::finality::native_finality_frame_budget_bytes` derives the
source/response corridor from `max(R + B + P + S, 2*R)` plus proof controls.
`R` is the HTTP response limit, `B` the portable native block-frame limit
and `P` the smaller of `B` and the 16 MiB signed availability payload limit.
The reader checks both payload bounds before allocating its writer. It retains
the target payload while reading one gap frame, releasing that frame before
capturing its payload. The source controls `S` include the cursor and two
certificates, each with one header, CommitQC, result preimage and availability
table. They retire before the HTTP encoder runs. The reader drops a decoded
body before decoding the next gap and retains only bounded authenticated
authority metadata. The remaining original grant prepays seven metadata lifetimes and one
transient native verification phase. The signed-genesis epoch, target and gap
results, and old and new three-slot prefixes together retain at most 17
committee vectors. Each result can include the current epoch, two ready
slots, a boundary successor and a prepared committee. The two prefix slot
buffers and up to four canonical election bond magnitudes have separate
allowances. The reader checks actual committee, key, proof and slot backing
before releasing each stage. Both reverse-walk results fit this same inventory.
The old and new committee authorities use a closed bound for at most 31 validators, including member and
proof capacities, key storage, credential Arcs, committee-map backing, pairing
scratch and the authority Arc. Actual owned material is checked against that
bound only after the original native validation succeeds. The result decoder
retains its intrinsic limits. Outer meters accumulate the original work across
all stages. Maximum-payment endpoint qualification also requires live reads.
An undersized initial profile refuses before acquiring pool credit; existing
outer owners retain their original corridors and pool identities. Native work
retains its permit through physical completion, and response bytes, clones and
slices retain the same memory reservation until the last byte is released.
The prepared native decoder also charges DA commitment/policy arrays, penalty
custody and other owned children against that same pool. Universal admission
for every legal combination of those children is not established; actual
charges can refuse without expanding the original grant. The source byte-family
and metadata bounds do not substitute for that remaining full-shape analysis.
The 32 MiB portable native frame limit and the larger committed execution-output
wire limit remain distinct; maximum-payment endpoint qualification alone does
not close that broader resource contract.

The SNS lease route `/v1/sns/dataspaces/{alias}/lease/{height}` uses the same
configured finality working-set ceiling for its current-cut read. Its three
original frames (signed genesis, parent and target) share a cumulative decoder
allowance of five eighths of that grant; block and journal byte caps stay
unchanged. At the default ceiling, 240,000,000 decoder bytes and a 64 MiB
journal leave 76,891,136 bytes for the World projection, response and request
controls, including two maximum 32 MiB lease buffers. Cumulative decoder work
can exceed the former half-grant allowance even when these retained owners fit.
The finite pool still refuses excessive source, projection or response work;
smaller configured grants do not promise maximum-payment admission.

## What these reads disclose

Every full proof carries the complete executed block: each transaction, including
the entries merged from lanes, with its result and committed route. On a Global
root the routes check no account and no data space permission, so they also return
the entries of restricted data spaces that Explorer, event and query reads hide.
`torii.require_api_token` is off by default there. An independent private root
always requires its listener token.

These are all Torii reads that return a complete block:

| Route | Complete blocks in the response | Who can read it on a Global root |
| --- | --- | --- |
| `GET /v1/bridge/finality/{height}`, `GET /v1/bridge/finality/bundle/{height}` | the requested height | anyone |
| `GET /v1/bridge/finality/interval/{from}/{to}` | every height of the interval | anyone |
| `GET /v1/bridge/finality/attestation/{height}`, `GET /v1/bridge/finality/attestation/latest` | genesis and the attested height | anyone |
| `GET /v1/ledger/state/{height}`, `GET /v1/ledger/state-proof/{height}` | the requested height | anyone |
| `GET /v1/nexus/validator-committee` | the tip, and the selecting height of a prepared transition | anyone |
| `POST /v1/validation-fee/policy/current/proof` | every height from the caller's checkpoint to the page tip | any account, with its signature |
| `GET /v1/validation-fee/accounts/{account_id}/receipts` | every height that recorded a returned receipt | with its signature: the wallet, its direct multisig signatory or the issuer of its primary alias domain |
| `GET /v1/validation-fee/accounts/{account_id}/statement/head` | the tip | as for the receipts |
| `GET /v1/ledger/resource-names/{challenge}`, `POST /v1/ledger/authority-originals` | genesis and the tip, inside a `SumeragiFinalityAttestation` | with its signature: a holder of `CanReadCertifiedOriginals` or `CanReadAllLedgerData` |
| `GET /v1/ledger/block/{height}`, `GET /v1/blocks/stream`, `FindBlocks` on `POST /v1/query` | the requested blocks | with its signature: a holder of `CanReadAllLedgerData` |
| `POST /v1/runtime/checkpoint/range` | the block store of an exported checkpoint package, as raw file ranges | the node operator, with the operator signature |

`CanReadCertifiedOriginals` is the narrower grant, but its holder can read every
block while that block is the tip, including the entries of restricted data
spaces.

The other certificate reads return no block body: the `/v1/sccp` proofs, the
KAGEMUSHA load and ledger finality reads, the signed
`POST /v1/ledger/state-proof/{height}` row proofs, the SNS lease, the private data
space record proofs and the exports of an independent private root.

Refusing or redacting single heights would stop every caller of the contiguous
verifier below at the first such height, because each step needs the parent header
hash and the complete proposal.
TODO(finality-disclosure): decide whether a Global root keeps these reads public,
and whether `CanReadCertifiedOriginals` keeps carrying complete blocks.
Hiding restricted entries needs a body-free certificate read, a reviewed verifier
step across a withheld body, and inclusion proofs for the caller's own entries
before any height is refused.

## Proof

`SumeragiFinalityProof` has exactly three fields (unknown fields are rejected):

- `block_header`: the Iroha `BlockHeader` of the requested height.
- `block_wire`: the canonical result-bearing `SignedBlockWire`, at most
  `MAX_FINALITY_BLOCK_BYTES` (32 MiB). It embeds the block's
  `CommitCertificate`: the core header, the `CommitQC`, the signed RS16
  availability table and the preimage of the execution result `R`. Under
  [`sumeragi.md`](sumeragi.md) §4.1.1 that preimage is `F ‖ body`: the
  221-byte finality header (`SccpFinalityHeaderV1`, called `X` in
  [`sccp.md`](sccp.md) §3.6) followed by the canonical
  `ExecutionResultCommitment`, at most 64 KiB together, and
  `R = SHA-256(RESULT_TAG ‖ F ‖ H(RESULT_BODY_TAG ‖ body))`. Genesis carries a
  result-only certificate (no core header, `CommitQC` or availability table).
- `committee`: the committee of that height as
  `FinalityValidator { public_key, proof_of_possession }` entries in canonical
  key order.

Certificates are per node (§12.7): two honest nodes may serve different valid
`CommitQC`s (any `q` signers) for the same block, header and result.

### Structural check

`SumeragiFinalityProof::decode_checked` checks a proof without selecting a
trust root. It requires:

1. a non-empty, bounded, canonical block wire that matches `block_header` and
   carries execution results, with valid proposal commitments and output
   Merkle cache;
2. a committee of the exact first-release global geometry (`3f + 1`, 4..=31
   members) of distinct BLS-normal keys, each with a valid proof of
   possession, in canonical order;
3. a result preimage that decodes through `CertifiedResultV1::decode`, the
   only decoder of `F ‖ body`, with scope `TairaGlobal` for the global
   instance (kind 0, index 0) and `NonGlobal` for every other root. `decode`
   checks C1–C4 and the scope rule of [`sccp.md`](sccp.md) §3.6: `F` parses
   (fixed magic and flags; an inactive `F` is all zero after its flags; an
   active `F` has a nonzero generation and committee root, consistent
   message-count, history and rotation fields, and a nonzero height) and
   `F.height` equals the body's height; `F.network_id` equals the network of
   the epoch context the schedule assigns to that height; an active `F` names
   `committee_root` of that context's committee, and a boundary decision in
   the body whose successor committee differs is reflected as a rotation to
   exactly that root; and a `NonGlobal` scope requires an inactive `F`. The
   proof holds the block, so it then calls
   `CertifiedResultV1::check_block(height, timestamp_ms)` with the block
   header's height and canonical time, which checks C5: `F.height` and
   `F.timestamp_ms` equal them. The body names the block's
   height, lists exactly this committee as its current epoch context, and
   commits the exact executed-wire length and hash and the block's transaction
   input and output commitments; a beacon pulse in the result must name the
   block's parent. `R` is `result_of_preimage(F ‖ body)`;
4. at height 1, a result-only certificate; at every later height, a non-empty
   block and a Commit `CommitQC` of the core header's height, instance, block
   hash and result `R`, in the committee's epoch, over the canonical
   resultless proposal (payload length and hash), with a structurally valid
   availability table and an exact-quorum BLS aggregate signature that
   verifies under the committee with the consensus suite of
   [`sumeragi.md`](sumeragi.md) §1 item 6 (`DST_SIG` over `SHA-256` of the
   Commit preimage).

A successful structural check is not authentication: the committee is the
proof's own claim. The SCCP fields of an active `F` (commitment root, message
count, history, generation, rotation validity) cannot be derived from the
body; their only authority is the quorum signature, and SCCP's forgery
evidence holds the signers to them ([`sccp.md`](sccp.md) §4.9).

**Status.** Nodes produce the `F ‖ body` layout and sign the `F`-bound result
under the consensus suite. `decode_checked` uses
`iroha_data_model::sumeragi_finality::certified_result::CertifiedResultV1`
for the same structural, scope and block bindings as the certified-chain
reader. The body-only layout and its result digest are retired. Component
verification does not establish whole-node or cross-chain readiness; the
current qualification and external gates are recorded in [`sccp.md`](sccp.md)
§12.

### Contiguous verification

`SumeragiFinalityVerifier` is the only constructor of `VerifiedSumeragiBlock`,
the authenticated receipt that applications consume.

- `SumeragiFinalityVerifier::new(genesis, chain_id, validators)` takes a signed
  genesis whose signature the caller has verified and the validators it
  registers (keys and proofs of possession, equal to the genesis epoch
  committee). It derives the global consensus instance from the genesis hash
  and the chain id. It never learns trust from a proof.
- `verify(proof)` admits only the next height of the authenticated prefix.
  Height 1 must reproduce the selected genesis: header hash, canonical
  resultless proposal, committee and epoch context. Every later proof must
  extend its parent: its schedule is a valid successor of the parent's
  authenticated schedule, its core header names the verifier's instance and
  the parent's core hash and result, its Iroha header names the parent block
  hash, and its committee is the configuration the parent scheduled for this
  height. At an epoch boundary the selection anchor must be the parent block,
  and the next leader seed and any frozen election seed must derive from the
  parent's certified beacon pulse. The signed RS16 availability table and
  every original row must verify against the canonical proposal under the
  scheduled height configuration (`verify_payload_availability`).
- `verify_retained_decision` and `verify_same_decision` re-verify another
  certificate witness for a height already in the prefix; every decision
  field must match.
- `VerifiedSumeragiBlock::verify_committed_transaction` checks that a
  successful external transaction, with its network, signature and output,
  is included in the authenticated block. Genesis execution needs a certified
  successor or independent node statements.

## Checkpoints and pages

`SumeragiFinalityVerifier::export_checkpoint` exports the authenticated tip as
a `SumeragiFinalityCheckpoint`: network id, chain id, the canonical signed
genesis, the genesis committee, the retained decisions of the tip and at most
two predecessors, and the tip proof (canonical encoding at most 68 MiB).
Importing it with `from_trusted_checkpoint` is an explicit trust-root
operation: the caller must select the checkpoint independently, and a peer
response never becomes its own checkpoint. Import re-verifies the tip
certificate and the genesis bindings.

`verify_checkpoint_page` verifies a page of consecutive proofs that starts at
the checkpoint height, within caller-chosen bounds of at most 65 536 proofs and
64 MiB, and returns the page tip with the next checkpoint. Callers persist that checkpoint only
after their own application checks succeed. `iroha_core::sumeragi::finality::build_checkpoint`
exports a checkpoint from the node's own history for local self-checks.

## Bundle

`SumeragiFinalityBundle` has exactly two fields: `network_id`, the
genesis-derived network of the serving node, and `finality_proof`, the proof
above. Consumers compare `network_id` with the network they selected
independently before verifying the proof.

## Node attestation

`GET /v1/bridge/finality/attestation/{height}` returns a node-signed statement
about the node's durable tip. The request carries a fresh nonzero challenge in
exactly one `X-Iroha-Finality-Challenge` header (64 lowercase hexadecimal
characters). The requested height must be the node's durable tip; `latest`
selects the tip of the State view that builds the statement. On `latest`, when State has
published the committed block and the driver reports the preceding nonzero
applied height, the admitted worker can wait for that one acknowledgement.
It drops the view before each pause and schedules at most 255 ms of waits
within the original query and route deadlines. It must acquire a fresh view
and check the driver again before attempting the proof. Fixed heights and
the failure contract are unchanged.

`SumeragiFinalityAttestation` is `{ body, signature }`. The body carries the
challenge, the genesis-derived network id, the node's BLS `PeerId` and its
fingerprint, the build and configuration fingerprints, the genesis block hash,
the genesis proof, the node's `SumeragiStatus` at the tip and the tip proof.
The node signs `H("iroha:sumeragi-finality-attestation:v1\0" ‖ Norito(body))`
with its BLS-normal node key, under the existing w3f transcript, never under
the consensus suite's `DST_SIG`: a chosen-challenge statement can never verify
as a vote or a certificate share ([`sumeragi.md`](sumeragi.md) §1 item 6).
`SumeragiFinalityAttestation::verify` checks the
body's internal bindings (nonzero challenge, node identity and fingerprint,
genesis-derived network, a non-halted status of the current protocol version
whose committed and applied heights equal the tip, the status instance, and
the structural check of both embedded proofs) and the signature. Callers
select the node independently
and verify both embedded proofs with their own verifier; a statement from one
node authenticates only that node's observation.

The failure contract (`bridge_finality_attestation_failure`), status codes and
retry rules are in [`torii/api_contract.md`](torii/api_contract.md). Every
attestation response is `no-store`, carries `X-Content-Type-Options: nosniff`
and varies by `X-Iroha-Finality-Challenge, Accept`. The
[genesis readiness probe](bridge_genesis_readiness.md) is built on this route.

## SDK

The Rust client reads these routes with `Client::get_sumeragi_finality_proof`
(structural check only), `Client::get_next_sumeragi_finality_proof` (admits the
proof into the caller's verifier), `Client::get_sumeragi_finality_attestation`
and `Client::poll_sumeragi_genesis_readiness`. Successful responses are bounded
by twice the 32 MiB block bound plus 4 MiB.

`get_sumeragi_finality_attestation` returns an opaque
`AuthenticatedFinalityAttestation` after its canonical decode, body and node-signature
checks and exact requested height, challenge, network and peer binding. The carrier
allows only immutable borrowing or consuming conversion to the raw statement; raw
conversion discards authentication provenance. Deployment HTTP observations retain
this carrier to avoid repeating the same structural and node-signature verification.
They still independently bind every response to the observation's selected peer,
challenge and network and verify its tip against the authenticated contiguous prefix
and committee. Arbitrary raw sources undergo the full attestation verification.

The deployment verifier retains the exact tip capability produced by checkpoint
import and successful observation. Within a prefix, it can reuse that capability
only when the complete offered proof equals the retained tip, including its header,
canonical block and certificate bytes, ordered committee and proofs of possession.
Different witnesses still undergo native verification; every node statement still
needs fresh request binding and authentication. Active enclosing decoder budgets
retain the original physical reads, allocation charges and refusal behavior.
