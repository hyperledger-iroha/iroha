# Native application polls v1

Application polls are experimental public-choice, anonymous-credential
polls. Their results have no effect on Parliament, runtime selections,
settlement, custody or contract execution. The proof profile is the candidate
row in `iroha_parliament_ballot_proof`. This feature grants no additional
qualification to any proof profile.

## Selection and storage

The governed addition `iroha.governance.application_polls.v1` rebinds
`iroha.set_key_value`. It retains the wire interface and requires the existing
anonymous ballot family on the global root. A root with the original owner
retains ordinary account metadata semantics. The application instruction
requires the selected unrestricted owner. The election table and envelopes
are native durable-state entries under `sc/application_poll_v1/`. Raw IVM
programs cannot access the `sc/` namespace. A contract caller's scope always
has its address digest in the second segment.

The separate `iroha.governance.application_polls_mldsa.v1` owner accepts
the same enrollment encoding. It requires the sole directly signed
instruction of an ML-DSA-65 single-key account on this network. The
executor clears this authority after the instruction. Enrollment and
ballot execution both require a corresponding ML-DSA-65 validator schedule
at the block height. NPoS also requires the `PqV1` beacon. A missing
schedule prevents execution. Neither poll owner can be directly rebound
to the other by the single-rule activation builder.

This local runtime selection enforces the current epoch. A verifier
requiring ML-DSA from genesis must independently authenticate the genesis
authority, every committee transition and every enrollment signature.
Installing this definition changes no existing selection and conveys no
qualification of the anonymous proof.

A self-directed account metadata write with selector `app_poll_register_v1`
carries a JSON string of exactly 416 lowercase hex digits. The 208 decoded
bytes contain an application deployment digest (32), subject digest (32),
opening and closing times (two unsigned big-endian u64 milliseconds), then
a public credential commitment (128). The first 80 bytes form the descriptor.
Applications must derive and authenticate both digests themselves.

The session is SHA-256 over the UTF-8 bytes of `iroha.app.poll.v1`, the raw
network ID and descriptor, concatenated in order. The first enrollment opens
a board keyed by lowercase session hex. Before opening, at most 100 distinct
account IDs may each register one distinct nonzero commitment. Registration
proves account authorization. Possession of the corresponding secret is
checked at voting time. Account uniqueness cannot guarantee human uniqueness.

## Execution

At opening, the ascending bytewise list of commitments becomes immutable.
At least three are required. The poll ID is SHA-256 over the UTF-8 bytes of
`uranai.taira.sealed.v1`, session and concatenated list. The 64-byte
`BallotScopeV1` contains session followed by poll ID. Existing Parliament
boards always have precedence.

Use the canonical V1 envelope and authorization. The stamp payload digest
uses the scope bytes in place of the Parliament context. Require at least 16
leading work bits. In the candidate proof, derive the body digest from the
session and the proposal digest and policy hash from the poll ID. Derive
the credential scope using `uranai/taira/advisory/v1`, proposal digest,
body digest and sealed list digest. Vote codes 0, 1 and 2 denote first
choice, second choice and abstention.

The queue shares the existing verifier concurrency limit, pending identity
index and proposal budget. Charge one verification and the envelope size plus
12,864 bytes of context to the block budget. Execution checks the network,
scope, profile, stamp and proof independently. A valid proof outside the
half-open casting window is rejected before testing for a duplicate. Each
accepted nullifier appears once. Insert its choice and record digest in
nullifier order, increment one count and persist the envelope in the same
transaction. The record digest is SHA-256 over the choice byte, nullifier,
authorization and proof. Append a slash and the digest in lowercase hex
to the board key for the envelope key. Closing is determined by block time.

## Transport

POST one canonical Norito frame to `/v1/gov/anonymous-ballots`. Acceptance
by the ingress service provides no guarantee of inclusion. GET
`/v1/gov/anonymous-ballots/polls/{session}` for the complete committed view.
The JSON envelope contains version, session, height, time_ms and poll. A poll
is null before enrollment. Otherwise it contains opens_ms, closes_ms,
commitments in canonical order, counts and all public records in nullifier
order. Binary fields are lowercase hex. The read endpoint supplies no
individual voter or receipt lookup and no independent finality certificate.

Network timing and source addresses remain observable. Clients must avoid
sending wallet credentials with ballots. A node can misrepresent its own
snapshot. Validation of a full chain or an independently trusted state
commitment is needed to authenticate completeness.
