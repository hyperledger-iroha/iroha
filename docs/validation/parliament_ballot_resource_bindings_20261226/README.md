# Parliament ballot resource source review

[The delta](source-delta.json) binds 53 changed files and three additions
to the [previous scope](../parliament_ballot_resource_bindings_20261222/codec-scope.json).
It supplies no new executable, measurement, external review or release approval.
The historical inventories and their timings keep their original identities.

The [reconstruction tests](../../../scripts/tests/check_parliament_ballot_resource_accounting_test.py)
check the old 200-package locked closure, the intermediate 201-package
closure with the shared derive syntax crate, and the current 211-package
closure. The last change includes the resolved JSON and URL dependencies
and a Windows dependency edge bringing in the 0.52 target family. Package
membership alone cannot establish which providers reached a binary.
Excluding the standalone XMSS experiment leaves the 211-package closure
unchanged. SCCP token registration adds an instruction ID and gas check
outside the ballot path. The platform guard on the secret file helper leaves
the worker's field layout and registration encoding unchanged.

The workspace now uses a local Apple Blocks dependency for Metal.
That patch and the lockfile edits to the CLI, Core and adoption importer leave the
211-package proof dependency closure unchanged.
The package optimization overrides apply to development and test builds.
They leave the release and deploy profiles used for timing unchanged.

The transport dependency on `aes-gcm` uses its built-in AES provider only
with `iroha_crypto/p2p-accel`. That provider enables the defaults of the
shared AES crate. Other builds use the same AES-256-GCM type with the
explicit AES dependency and a 96-bit nonce. The worker ledger still
requires exactly `zeroize` for portable AES and `hardware` plus `zeroize`
for accelerated AES. Cargo must report these features for the compiled
artifacts. The lockfile includes optional dependencies for both builds.

The primitives and two Norito derive manifests change package metadata
and formatting. Their dependency declarations and feature lists are
unchanged. A compact length below 128 consumes one byte. Continuation
bytes, truncation and overflow still go through the canonical varint
parser. The field ceiling still precedes cumulative allocation in the
original layer order. A nested slice decoder gets its own payload frame. Its guard
restores the prior flags and payload on success, refusal and unwind.
Exposing the field-length check for bounded rereads leaves its limit
comparison unchanged. The reservation path still charges storage after
that comparison. The ballot module no longer re-exports the historical
Taira plan identifiers. Neither those identifiers nor the newly exported
charged Merkle tree occur in a vote or registration frame.
These paths add no heap owner. See the
[slice scope tests](../../../crates/norito/src/core/slice_field_scope_tests.rs).
The bounded prefix helper still debits one field. The exact-copy helpers
for bulk readers leave the positional ballot decoder unchanged. The
parallel hash module leaves the single network marker check and its
diagnostic unchanged.

Norito batches fixed-width scalar sequences. The ballot context still decodes
the commitment and required-body vectors as records, with a span plan and
one destination per vector. Raw byte vectors keep their eight-byte count,
and fixed ballot fields keep their exact widths. The new division shortcut
in `Numeric` leaves bond decoding unchanged. The application poll module
and BLS verification helpers leave the canonical worker's call path unchanged.
The lifecycle receipt edit changes a test diagnostic only.

The signed transaction and its payload each borrow one record decoder.
The decoder retains the layout and reads the current budget layers for
every prefix, including after an instruction decoder returns. A valid
prefix charges the field before a truncated body is rejected. Each child
must consume its entire field. The payload still binds the attachment
descriptor after the final extent check. These changes preserve the four
envelope fields, nine payload fields and their order. A shared thread-local
lookup supplies no evidence about the size of native thread storage.
Reusing a prepared intent or a prior signature check during block
admission leaves the signed registration frame and its witness unchanged.
The economic draw-request lapse uses tag 9 in the lifecycle receipt.
It carries one body and leaves the seal and vote encodings unchanged.

The instruction pair reads the outer name field, the UTF-8 name and
the framed payload field in order. Its byte vector still charges a
separate sequence count. In a canonical direct registration these
lengths charge 51, 50, 160,477 and 160,469 logical allocation bytes.
The borrowed slices do not require four heap copies. The instruction
list must consume its complete field and the signed transaction must
consume its complete executable.

For a preallocated framed byte sink, the compact encoder can reserve
three bytes for up to 16 prefixes. Each reservation requires at least
16,387 spare bytes. A body shorter than 16,384 bytes fits with that
temporary prefix. Longer bodies need at least three prefix bytes in
the final frame. The encoder patches the actual minimal width before
checksumming. Fixed lengths still occupy eight bytes. The reservation
uses the existing buffer and adds no separate heap owner. The
[encoder tests](../../../crates/norito/src/core/encoder_tests.rs)
cover prefix widths, nesting and reuse of preallocated storage.

Norito now borrows the compressed input when expanding a complete
Zstandard frame. The general stream reader still owns its output buffer.
Neither path supplies ballot verification. The ballot header check and
canonical admission decoder reject compression before expansion. The
tolerant instruction decoder makes the same check before decoding a
signed registration. The reader change adds no ballot allocation or
copy. A new worker build must still bind the changed Norito sources.

The framing review covers canonical compact lengths, nested ballot and stamp
records, fixed proof sizes, bounded decoding, diagnostic owners and refusal
paths. The [standalone model](../../../specs/parliament_ballot_b6_standalone_resources.md)
accounts for inline AES schedules, separate scalar and vector product
counts, the embedded CRT tables and selector work. The backend owns the
selected value and sum buffers. The request model accounts for initial
vector growth for small electorates and short body lists.

For the largest modeled valid vote, the requested lengths sum to
7,769,565 bytes. Rounded buddy requests total 9,276,096 bytes and
the conditional placement bound is 12,994,048 bytes. These are
source calculations. They assume the modeled sequence and allocator
rules. They do not measure live memory, stack depth or elapsed time.

Before staging or installing the allocator observer, the CLI rejects
injected libraries for journal and cold runs. The plain site run alone
uses the counter server thread. Its separate self-test must refuse a
taken branch without crediting a hit. This changes the source identity
and the observer controls while preserving the modeled request sequence.

The supervisor checks the failed input named by the worker's staging
report and requires an integer zero for its allocation count. The
supplemental controls use absent paths and empty directories for both
inputs. The CLI retrieves the envelope first. If context retrieval then
fails, the caller drops its envelope before starting a worker. These
controls precede admission and carry no debit. They change the reviewed
supervisor source and leave the primary fixtures and timing series intact.

A diagnostic deadline fixes the verdict at operational failure. The supervisor
waits for the child to exit without signalling it, reads the shared debit and
retains the raw exit and output. This wait can extend past the deadline.
A late acceptance or resource report cannot replace the timeout verdict.

For each accepted and late-invalid fixture, the supplementary campaign
replays the original buddy journal, including releases. At each new peak
of live rounded block bytes, a quota one byte lower must produce the
exclusive exhaustion exit with the original debit. At the full peak the
outcome, verifier stage and journal must match the original. A fatal page
does not identify the failing request. These controls cover observed
quota boundaries and leave other allocation sequences unproved.

The cold checker now verifies regular, unaliased paths before the first
launch and on recheck. For each reviewed feature target it requires one
Cargo entry with exactly the selected feature list. Reconciliation checks
the progress lines emitted after saving each launch. These checks change
the supervisor identity only. They leave the worker, measured interval,
case order, raw sample retention and exclusive time limit unchanged.
Registration site observations belong to a separate instrumented process.
The cold runner checks for build activity before each canonical launch,
charged launch and standalone series. It waits between invocations when
another build occupies the host. Waiting consumes no sample and cannot
replace an earlier result. The check cannot reserve the machine during
a running process.

The separate context and diagnostic inventories include Norito's
`prepaid_validation_error`. The ordinary formatting closure was renamed.
Prepaid validation still returns a fixed `InvalidValue` without calling
that closure. The diagnostic allocation bounds are unchanged.

The ballot module also re-exports a deployment-specific bootstrap
authorization constant. It changes neither the compact envelope nor
the signed registration fields. Bootstrap authority still requires
the matching deployment and activated plan. Equal-scale quantities now
compare borrowed mantissas directly. The other scales use the existing
inline product comparison. Neither branch adds a diagnostic owner.

The envelope, registration and diagnostic reviews also bind the shared
sortition validator. It accepts a nonzero, scale-zero citizenship bond
through `u128::MAX` inclusive. This path compares quantities and never
uses the new whole-number addition, subtraction or limb-wise sum check.
The decoded quantity, its lifetime and the policy refusal remain unchanged.
The zero constructor now returns the same zero mantissa and scale as
the first branch of `Numeric::try_new`. The strict decoder still checks
the original fields before admission. No new formatting path is reached.

The crypto crate now exposes file custody and message authentication
helpers. Only crate tests record the cleared session key on drop. Direct
registration uses none of these paths. Its witness encoding, field lengths
and charges are unchanged.
SCCP proof verification uses batch checks for BLS committees and Ed25519
signatures, which may use helper threads. Solana attestations use a
separate aggregate check for committed committee keys. Solana address
validation also uses a separate point check. Direct registration
still checks its one witness on the calling thread. The SCCP wallet and
RPC dependency changes leave the proof dependency closure unchanged.

For a single Ed25519 witness the unmetered compact root encoder can reuse
a successful length for a 32-byte key. The cache retains a length only.
The tag, key width and both field prefixes are fixed. Nested, metered and
prepaid operations still run the encoder. The registration model charges
the same encoded width on a cache hit or miss. The source reports change
only in the reviewed file lists and digests.

The Core gas table now reads the native transfer cost from the IVM
constant, still 180. Registration uses separate rates. Its 160,429 bare
instruction bytes cost five units each, plus 1,000 base units, 250,000
proof units and 750,000 verification units. The total remains 1,803,145
whether registration succeeds or fails. This accounts for the existing
instruction charge and grants no approval for a new tariff.
The earlier dispatch of individual transfers cannot match the distinct
registration instruction. For a single configured lane, transaction
admission still checks the target's data space at the current height
before resolving authority over that lane. This path borrows the alias
and avoids a temporary lane set. These node admission costs are outside
the verifier's workspace. The registration wire and debit are unchanged.
Core shares native prices with the IVM. Its batch meter visits borrowed
instructions in order and stops at the first refusal. The Parliament
registration rates and proof debit stay independent of those shared prices.
The staking meter adds charges for individual staking instruction types.
It returns no price for credential registration, which still reaches the
same proof charge and payload calculation.

The staking capacity constant and the charges for Orchard and Ironwood
submissions leave the registration meter unchanged. The signerless ballot
entrypoint now accepts either the Parliament or application poll family.
Signed credential registration keeps its own admission rules. The new
compact Parliament bootstrap instruction has a separate wire ID. The
bootstrap authorization and BLS helper exports leave the ballot fields
unchanged. The reconstructed accounting report differs only in eleven
source digests.

The game meter branches on concrete game instructions. It returns no
charge for a Parliament credential, which still reaches the registration
meter. Declaring the installed sponsor module alongside the other installed
instructions leaves the registration fields and their encoding unchanged.
The separate economic operation has a tolerant registry entry and its
own metering branch. Its economic mandate and facility tags belong to
the producer finance addition. The shared proposal type exposes the
economic proposer. Both generic attempt creators reject economic mandates
before proposal lookup. The producer finance module has its own creator.
Moving the module declaration leaves the credential meter and the ballot
policy's body tags unchanged. The signed field reader still borrows its decoder for the
returned slice, with the lifetime now inferred.

The [worker ledger](../../../scripts/parliament_ballot_worker_obligations.py)
reconstructs commands and raw observations. Ordinary cold reports and
instrumented journals must give the native allowance as an integer equal
to 64 MiB minus the reservation. Both must report that native storage is
unenforced. This changes no worker allocation or timing boundary.

The ARM64 reader considers alternative page addresses at control-flow
joins and backward branches. Those candidates alone cannot delimit jump
tables. The cleanup check includes the launch block and its callers even
when the final call goes through a native stub. Direct stack accounting
keeps finite paths when a sibling path recurses. Recursion still prevents
a complete stack bound.

The canonical shape sweep ends
at stamp refusal. It cannot establish the full proof path for every
shape. The schedule's updated scope note distinguishes the signed
registration preflight from typed verification. Its numerical bounds are
unchanged. The separate signed fixture, standalone registration and scalar
loop readers need matching current native observations. Historical vote
counters cannot supply those observations. Darwin allocation notifications
follow acquisition. Native
pre-admission, TLS, indirect calls, exceptional exits and complete stack
and refusal coverage remain open. The [resource contract](../../../specs/parliament_ballot_resource_contract.md)
specifies what each observation covers. Production remains unavailable.
