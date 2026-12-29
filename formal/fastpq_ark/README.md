# FASTPQ Appendix C with ArkLib

Run the combined proof from the Iroha root with Bash, Git, rsync, patch, Python 3 and a Lean installation managed by elan.

```sh
bash formal/fastpq_ark/check.sh
```

An optional first argument names a working directory for dependencies and build products. The second selects the Lean model source directory. Both paths are resolved relative to the caller. A first build fetches the pinned revision of ArkLib and its Lake dependencies. The mathlib cache can shorten that build. The script falls back to building missing modules locally.

The [main project](../lean/README.md#fastpq-security-reductions) uses Lean 4.30.0 and no external math library. It factors out one coding result as `Curve.Exact`. This project uses Lean 4.36.0 to build that interface with [ArkLib's exact agreement theorem](https://github.com/Verified-zkEVM/ArkLib/blob/5ef00c63169a9e5a51afcc72930b8eefc8a1a5cc/ArkLib/Data/CodingTheory/ReedSolomon/MutualCorrelatedAgreement/Johnson/Curves.lean#L113-L127). The script applies [the compatibility patch](lean436.patch) to a temporary copy. Changes accommodate tactic behavior, type inference and reduction in the newer compiler. All model terms used in the combined result are elaborated again on 4.36.0.

## What the kernel checks

[CurveProof.lean](CurveProof.lean) identifies Horner evaluation with polynomial evaluation and transfers agreement on a given set of points. The same points must be used when restoring query multiplicity. The proof checks the exceptional-set bound for the four large domains. The two smaller domains use interpolation.

[Verified.lean](Verified.lean) specializes the protocol to the Goldilocks field and its quartic extension. All seven results below live in `Fastpq.Security.Verified`.

| Theorem | Quantification and inputs |
| --- | --- |
| `interactive` | Every adaptive strategy for an unsatisfiable compiled AIR statement. |
| `classical` | Every budgeted player choosing a byte submission after adaptive reads. The host constructs the log from cells in the charged table. |
| `quantum` | Every finite real-amplitude circuit in the copied-log experiment. The verifier decodes the submitted bytes and compares the copied log with its generated trace. |
| `sampling` | For every valid witness, the honest prover and simulator give the same total for every real-valued score of the public tapes and algebraic reply, including failure. |
| `privacy` | One test of a response. A `RawOperations.LayoutCircuit` supplies the local sample encodings, basis maps, gate operations and register for the report. |
| `adaptive` | A finite sequence of requests. The next statement and state may depend on history. `RawOperations.LayoutTests` fixes a witness per history across all Boolean decisions. |
| `circuit` | For observers with finite classical control, `Observer.Source` and `Observer.Verified` supply the sample layouts, program and checks on register wiring. Lean derives the adaptive bound for this program. [ObserverRouting](../lean/Fastpq/Security/ObserverRouting.lean) constructs the intermediate wiring from the encodings at each operation and at measurement. |

[CompiledBounds.lean](CompiledBounds.lean) states the soundness bounds
for the projected return and the privacy bound for a measured circuit.
[Linked.lean](Linked.lean) specializes them to the loaded AIR program,
the verifier's return payload and the generated observer operations.
The soundness theorems take a successful `ConcreteAir.load` as input.
They count a win when the model returns a root and an oracle receipt
for a statement that fails `ConcreteAir.Pointwise`. The receipt records
proof data. The native success payload holds the root and work counters.

[Machine.lean](Machine.lean) proves the same classical and quantum
bounds for `Codegen.accepts` on the recovered `Link.program`. A submission
can choose new caller limits after adaptive reads. The callback body
uses the typed verifier. Both games retain the AIR load hypothesis.

[Authorized.lean](Authorized.lean) uses the effect entry at a caller-supplied
load offset. A win requires both the independent transfer check and verifier
acceptance without a corresponding authorized witness. `Authorized.subset`
reduces that event to a `Machine` win for the same oracle answers. The proof
lifts inclusion through each adaptive read and the copied-log measurement.
The probabilities are joint bounds. Conditioning on admission could change
the denominator.

[Authenticated.lean](Authenticated.lean) adds the canonical signed payment,
uncached Ed25519 check, captured block, archive and selected segment.
[Payment](../lean/Fastpq/Security/Payment.lean) supplies the nine-field reader,
typed writer, frame charge and unsigned replay parser.
[FundedPayment](../lean/Fastpq/Security/FundedPayment.lean) binds the signed limits,
fee calculation, balances and reserves to the same network, block and route.
A deferred read cannot count as fee admission. General text validation,
signature verification and ledger state remain inputs.
`Authenticated.resource_event` equates the loaded effect event with a serial
decision that visits the groups and siblings before committing each round.
[PaymentOrigin](../lean/Fastpq/Security/PaymentOrigin.lean) checks that the
signed bytes appear in the ordered block inputs, the signed entry hash is
unique and the replay cutoff matches the candidate height.
[BlockReader](../lean/Fastpq/Security/BlockReader.lean) derives those
inputs from the gated block slots and ties the selected position to the
prepared owner, route and archived entry. An accepted walk rules out
overflow at all seven counter updates and five report additions.
`ReturnedPayment.accepts_eq` proves that checking the 112 bytes returned
to the caller preserves the loaded decision for every history.
`Authenticated.subset` projects a win to the same machine experiment.
This bounds accepting a false AIR statement under the extra checks.
It gives no probability bound for signature forgery or incorrect
external state.

[CheckedPayment](CheckedPayment.lean) starts with a signed wire and a
ledger context. It recovers the transaction and transfer, checks the
signing digest and Ed25519 equation, and uses the external entry digest
for the replay index. It requires a readable caller result after all
seven cleanup calls and the physical observer. `executed` derives transfer
authority and the two state writes. `witness` relates every satisfying
witness to that same submission. `subset` projects a false acceptance
to the machine game on the same oracle table. The classical and quantum
bounds follow for a valid frame and the loaded AIR.

[RetainedPayment](RetainedPayment.lean) constructs all 39 retained
vector headers, derives the cleanup permissions from one live table
and recovers the original payment result. `authorized` shows that the
signing key also passes the five-limb arithmetic check. `storage`
links the decoded bytes to the releases and the observer's copy of the
work report. The constructor assumes valid allocator placements and
uses the supplied frame for bytes outside the header slots.

[ConstructedPayment](ConstructedPayment.lean) starts from the signed
transaction and the verifier decision. For profiles shorter than
$2^{60}$ bytes, it constructs a serial frame and a disjoint allocation
layout for every accepted proof. The seven cleanup calls succeed and
the observer receives the same report as the caller. The authorization
theorem uses the translated 64-bit Fiat field routines to check the
key and binds the witness to the two ledger writes. The allocation
layout proves existence in the model. The native allocator can choose
other addresses, covered by `LocalReceipt.issued` when they satisfy
its layout and grant conditions.

[ManifestPayment](ManifestPayment.lean) uses the strict point expressions
extracted from Rust and reconstructs the complete source manifest.
The entry digest includes the calls that have no quantity effects.
A successful check determines the ledger authority, fee check, two
writes and manifest. The additional AIR witness gives correspondence
to the same signed submission. The classical and quantum bounds apply
to the event that this joint conclusion fails on acceptance. The
probability proofs require a loaded AIR. The profile size bound applies
only to the separate serial return construction.

[BundlePayment](BundlePayment.lean) lifts both bounds to the two
captured call paths for every allowed slide. A successful invocation
determines the proof slice and the segment policy used in the
probability game. The verifier uses instructions from the mapped file
for the selected wrappers. It retains the typed public relation and
verifier body, external calls and the caller preconditions described in
[the Lean proof guide](../lean/README.md).

[IteratorPayment](IteratorPayment.lean) starts the effect path with a
canonical outer frame and a publication history. The chosen frame must
occur at the same ordinal as the signed effect. The joint witness theorem
also recovers its row root in the ordered result of the modeled loop.
The probability event concerns one selected payment. It does not sum
risks across a bundle. The proof assumes prepared typed relations, a
consistent starting world, sealed carrier identities, a valid memory
layout and, for linked iteration, the specified symbol resolutions.

[ProviderPayment](ProviderPayment.lean) derives those two resolutions from
the captured provider's export trie. It constructs the layout from
successful reservations, reads pending commitments from the pre-block
view and checks that the loop releases the frame storage. Its witness and
probability results concern the same selected payment. The model takes
the initial world, publication edits, outer identities, load addresses,
allocator responses and other typed submissions as inputs. The proof
does not derive them from a running node.

[BudgetPayment](BudgetPayment.lean) adds the charged transaction reader
and a valid provider location. It checks the account, key and signature
on the original signed payload. The process proof uses one byte map
through the final exhausted call when the provider and data are disjoint.
`BudgetPayment.subset` projects a successful execution to ProviderPayment
with the same evidence, state and submitted statement. This transfers the
classical and quantum bounds for one selected payment. The signer check
uses the modeled verification equation. The bounds exclude forgery.

The kernel also checks [LocatedPayment](../lean/tools/FastpqLocatedPayment.lean)
and [PaymentAccounting](../lean/tools/FastpqPaymentAccounting.lean).
Given the captured file and external symbol values, the former constructs
a disjoint placement and proves that the relocated execution returns the
same result. The latter derives the final counters from a list of debit
requests. [ComputedPayment](../lean/tools/FastpqComputedPayment.lean)
instantiates the budget with readers for the transfer, fees and metadata.
[PaymentSchedule](../lean/tools/FastpqPaymentSchedule.lean) proves that
the requests reconstructed from the signed body have the same total as
the authenticated payload's bill. The reduction applies to that budget
through its general input parameter. Compiler and loader correctness,
host allocation and concurrent changes to the counters remain open.

[RoutedPayment](../lean/tools/FastpqRoutedPayment.lean) joins a successful
ambient route to this transfer through the submitted debit path. The
permission proof uses the signer and asset from the decoded payload.
The standalone runner compares the ordered checks with saved Rust rows
when `FASTPQ_ROUTED_ROWS` names `routed-input.txt` beside `routed-rust.txt`.
In the current repository it also compiles the Rust source selectors
against projected state reads and admission results.

The eight roots in `results/FastpqBoundPayment.ndjson` include
[BoundPayment.submitted](../lean/tools/FastpqBoundPayment.lean).
The proof follows both lazy binding orders through the byte interpreter
and the final exhausted call for the same signed payment. The selected
provider file, import targets and disjoint caller slots are explicit inputs.

[PlanBounds](PlanBounds.lean) imports the registered numeric transfer
and [PlanPayment](../lean/tools/FastpqPlanPayment.lean). The general
result takes a successful producer run for the signed bytes, initial
world and entry census. Both routes must fit 64 bits.
Acceptance binds the recorded plan, final world, two assigned paths and
four leaf digests to the selected payment.
[TransferDispatch.bound](../lean/tools/FastpqTransferDispatch.lean)
reads the singleton transfer and absent attachments from the signed
payload. On the registered Initial path, the signer remains the debit
authority. The program, recorded plan and final world agree for every
choice of the modeled swap snapshots. `PlanBounds.executed` includes
this result for every satisfying witness of the submitted statement.
The host selects the executor and handler. The proof covers the
registered native path. [DispatchMir](../lean/tools/FastpqDispatchMir.lean)
executes the two direct adapters. A successful transfer establishes
the fallible account and permission lookup in
[InitialPermission](../lean/tools/FastpqInitialPermission.lean).
[InitialGate](../lean/tools/FastpqInitialGate.lean) proves when the call
returns from the handler, including when the handler returns an error.
Permission errors and denial cannot reach that call.

`PlanBounds.executed` combines the arm64 dispatch results.
[DispatchNative.verified](../lean/tools/FastpqDispatchNative.lean)
shows that the two adapters select the same transfer program as the
MIR for the four input references. Its run produces the recorded
post-state. Normal return requires the saved stack words to remain intact.
[DispatchMeter.verified](../lean/tools/FastpqDispatchMeter.lean)
derives those references from the meter's singleton input.
The first iterator call yields the signed transfer. A second call on
the advanced cursor skips capture. Both lifecycle branches deliver
the same arguments for any origin tag.

[DispatchScope.verified](../lean/tools/FastpqDispatchScope.lean) relates
the 31 lifecycle MIR blocks to the source operation. Without a journal
the callback runs directly. Otherwise the scope restores the previous
origin in any journal remaining after the callback, including on a
validation error or caught panic. Panic refusal follows restoration.
It marks any existing seal as violated and overrides an output limit
while preserving earlier allocation failures and refusals. Cleanup
skips moved values and the scope resumes with the same panic payload.

[DispatchFeeMir](../lean/tools/FastpqDispatchFeeMir.lean) tracks the
signed transaction through the fee input, the validator and the Initial
meter. The authority and first instruction come from that same transaction.
Set `FASTPQ_DISPATCH_FEE_MIR` to the full Core dump or `dispatch-fee.mir`
to compare 35 rows of assignments and calls across nine compiler items.
[DispatchConstructor](../lean/tools/FastpqDispatchConstructor.lean)
models the arm64 constructor, both cell initializers and the transaction
accessor. [DispatchFee](../lean/tools/FastpqDispatchFee.lean) follows
the fee input in X3 to the transaction pointer at SP+816, which the
origin call loads into X1. Reference validity, allocation and the effects
of intervening calls still require a proof.

[DispatchFootprint](../lean/tools/FastpqDispatchFootprint.lean)
checks the constructor's writes at byte granularity, including both
initializers and all three copies. [PlanStorage](PlanStorage.lean)
applies the result to the payment in `PlanBounds.captured_witness`.
The constructor preserves the world pointer, journal tag and origin
when they lie outside the 288-byte stack region and 80-byte output buffer.
The runner replays this corollary separately after `PlanBounds`.

[DispatchOrigin.verified](../lean/tools/FastpqDispatchOrigin.lean)
uses the pointer, index and direct-body flag at the metered origin call.
It proves that a copy at a different address cannot acquire the original
instruction's direct origin. The proof requires typed state and identity
reads. Set `FASTPQ_DISPATCH_ORIGIN_MIR` to the Core dump or the five-item
`dispatch-origin.mir` selection for the 52-block comparison.

[DispatchOriginWords](../lean/tools/FastpqDispatchOriginWords.lean)
records the arm64 selector and journal instructions.
[DispatchOriginLayout](../lean/tools/FastpqDispatchOriginLayout.lean)
specifies the active fields of each 12-byte origin.
[DispatchDecision](../lean/tools/FastpqDispatchDecision.lean) checks
the eight branch decisions and both early returns.
[DispatchSelect](../lean/tools/FastpqDispatchSelect.lean) preserves the
enclosing callback index in the derived origin and checks both outcomes
of the conversion to `u32`. Overflow returns the derived origin.
[DispatchProvenance](../lean/tools/FastpqDispatchProvenance.lean)
follows the selected value from the buffer passed in X8 through the
meter's eight-byte and four-byte loads to the lifecycle argument.

[DispatchGuards.verified](../lean/tools/FastpqDispatchGuards.lean)
joins all eight origin tests to that execution for the singleton transfer.
[DispatchFlags](../lean/tools/FastpqDispatchFlags.lean) tests journal
or seal presence, the direct-body bit, callback depth and entrypoint
index presence. [DispatchSlot](../lean/tools/FastpqDispatchSlot.lean)
reads the ordinary instruction vector and compares the candidate's
address with the signed slot. [DispatchGuardFrame](../lean/tools/FastpqDispatchGuardFrame.lean)
extends the constructor's preservation proof to the seal, depth,
entrypoint tag and 24-byte vector header under the same separation rule.
The native proof assumes that the represented vector
matches the meter's input and intervening calls preserve the live fields.

[DispatchIdentity](../lean/tools/FastpqDispatchIdentity.lean) links
successful memo replies to the hash installed by admission.
[DispatchDigest](../lean/tools/FastpqDispatchDigest.lean) carries the
three 33-byte options through fee construction under the same separation
rule. It checks the stack copies and tag stores for the network entrypoint,
call and transaction comparisons. [DispatchCompare](../lean/tools/FastpqDispatchCompare.lean)
uses the option tags before reading the payloads. With both tags present
it uses the zero result of a 32-byte `memcmp`.

[DispatchWarm.trace](../lean/tools/FastpqDispatchWarm.lean) specializes
the selector trace to two cache hits. It follows the acquire load, the
tag and digest stores, the successful `Result::expect` arm and both
hash returns. [DispatchMemo.observed_iff](../lean/tools/FastpqDispatchMemo.lean)
requires the published bytes to equal the external digest only when
the synchronization word is zero.

[PlanPublication.captured_witness](PlanPublication.lean) extends the
same payment witness to a first hit or a successful first miss.
[DispatchWriter](../lean/tools/FastpqDispatchWriter.lean) starts with a
typed computation result or a prepared identity and follows the stores
to the transaction. [DispatchAtomic](../lean/tools/FastpqDispatchAtomic.lean)
models claims, waiter registration and the completion or poison exchange.
[DispatchPublication](../lean/tools/FastpqDispatchPublication.lean)
proves that only the owner initializes the cell and completion freezes
the published value. [DispatchAcquire](../lean/tools/FastpqDispatchAcquire.lean)
derives the hit condition under a per-byte ordering assumption equivalent
to reading the latest stores. [DispatchCache](../lean/tools/FastpqDispatchCache.lean)
follows the winning value through both hash returns and origin selection.
[DispatchLookup](../lean/tools/FastpqDispatchLookup.lean) constructs a cold
lookup, a hit and a retry for every valid frame.
The runner replays this corollary separately.
[CheckPublication](CheckPublication.lean) checks its transitive axioms
and follows proof terms to the payment, both writer paths, the ordering
argument and the retry construction. The theorem assumes valid frames,
normal lookup returns and the modeled histories for one immutable
transaction. Native serialization, library calls, waiter lifetimes and
wakeup, and the Arm memory ordering proof remain open.

[PlanComparison.captured_witness](PlanComparison.lean) uses the block
position and authentication result from the same charged payment as the
AIR witness. It recovers the external slot and prepared owner and follows
the first four MIR rows into the fee constructor. Under the arm64 calling
convention the selected pointer goes into X0. The proof recovers that
pointer from both the result buffer and the accessor. It follows the
Network writes and specializes the selector to direct instruction zero.
The proof requires a live journal or seal, zero callback depth and
preservation of the affected bytes. Distinct references that Rust compares
structurally remain outside this path.

The same theorem follows the selected input through receipt retention,
admission, the ordered worker results and the quarantine decision.
For a missing receipt the node must verify the payload signature. With
a receipt the node first compares the full signed body hash. Either
encoding can fail locally. The proof distinguishes a deferred block
from a completed rejection. On the successor path, only admitted
signed inputs marked for quarantine compete for the frozen allowance.
The theorem identifies the overlay argument after the dispatch guards
pass. It does not establish that the runtime satisfies those guards
or that every overlay attempt commits. See the
[Network proof guide](../lean/README.md) for the host assumptions.

For each comparison, the theorem constructs a process snapshot from the
State field and the selector's temporary option. Lean relates the three
field offsets in the development archive to the linked Core test, follows
the calls through the lazy stub, and proves the 32-byte comparison using
the captured arm64e platform routine. The selected image, loader contract
and valid operand ranges are explicit. These snapshots leave production
code generation, whole-image loading and concurrent binding open.
[CheckComparison](CheckComparison.lean) checks the axiom list and follows
the proof back to the writer and comparison instructions. The runner
checks this corollary separately from the twenty payment exports. Set
`FASTPQ_DISPATCH_MEMCMP_LIVE=1` on the matching macOS build with
`llvm-mc` on PATH to include the live library comparison.

[DispatchJournal](../lean/tools/FastpqDispatchJournal.lean) derives
tag 255 for an absent journal from the getter's test of the journal's
first word. A seal alone keeps lifecycle tracking enabled while the
callback runs directly. When a journal is present the scope installs
the selected origin, then restores the saved one in any journal
remaining after the callback. The proofs require valid state and journal
layouts, the Core calling convention, private spill slots and normal
helper returns.

The arm64 [catch path](../lean/tools/FastpqDispatchTransit.lean) follows
five copies of the 48-byte callback argument into the thunk.
[DispatchResult](../lean/tools/FastpqDispatchResult.lean) and
[DispatchOutcome](../lean/tools/FastpqDispatchOutcome.lean) follow
eight copies of the 120-byte return storage back to the meter when
the first word differs from the panic marker `2^64 - 2`.
[DispatchResume.connected](../lean/tools/FastpqDispatchResume.lean)
joins both normal returns to the policy call and its X8 result pointer.
The direct branch writes straight into the meter's buffer and reaches
the common epilogue through two signed jumps. Both paths restore the
meter's frame pointer, stack pointer and return address.
[DispatchPanic](../lean/tools/FastpqDispatchPanic.lean) starts at the
`__rust_try` landing pad. If cleanup returns two payload words, the
catch path publishes the marker and the lifecycle code saves both
words before refusal. This proof assumes host exception delivery,
the cleanup and `memcpy` contracts, the inner result layout, valid
borrows and private stack storage preserved across intervening calls.
Native panic refusal, payload ownership and resumption remain open.

[DispatchSites](../lean/tools/FastpqDispatchSites.lean) collects the
83 direct calls in the joint proof, including 20 `memcpy` and
three `memcmp` sites.
[DispatchLink](../lean/tools/FastpqDispatchLink.lean) checks both
branch decoders. [DispatchImage.verified](../lean/tools/FastpqDispatchImage.lean)
joins these calls and the four `PAGE21`/`PAGEOFF12` relocations for
`do_call` and `do_catch` in one text image. It proves the exact range,
alignment and overlap conditions. Direct calls can share a word only
when their targets agree. The four callback words exclude direct calls.
With symbol addresses and prior text fixed, the installed image is
unique and preserves all other words.

The runner compares the 98 instruction windows and 1,265 words of this
image with the arm64 records. The two-hit corollary adds 15 windows,
163 words and nine calls. The two writers and Rust's `Once` queue add
35 windows, 810 words and 47 calls. The checks identify the owner, byte
offset and target of each direct call. [DispatchPublishLink](../lean/tools/FastpqDispatchPublishLink.lean)
checks these 47 calls, five page pairs and both callback tables at a
sample placement.
The unwind records also include two indirect `BLR` sites. Symbol binding,
veneers and the final executable mappings remain open. To compare the
MIR edges, set `FASTPQ_DISPATCH_MIR` to the full Core dump or the
retained selection. To re-extract the objects, set
`FASTPQ_DISPATCH_RLIB` to the pinned `iroha_core` archive and
`FASTPQ_DISPATCH_ITERATOR_RLIB` to the pinned `iroha_data_model` archive.
Set `FASTPQ_DISPATCH_PROVIDER_DEPS` to the directory containing that
archive and the matching `toml`, `num_bigint` and `k256` archives.
The directory supplies the 28 writer windows. With the Core archive
the runner also checks the 13 digest windows and 15 cache and return
windows. Set `FASTPQ_DISPATCH_STDLIB` to the output of
`rustc +1.99.1 --print target-libdir` on arm64 macOS to compare all
seven queue windows against `libstd`.
The [meter replay commands](../lean/README.md#metered-instruction-dispatch)
also run the caller, iterator and unwind comparisons separately.

`PlanBounds.Indexed` quantifies
over successful reservations for those keys. The indexed AVL walk must
reproduce the statement's entire path map and lookup count while retaining
the original backing and a valid free list. For a loaded AIR the classical
and quantum theorems bound acceptance without a corresponding witness
in their respective experiments. The bounds exclude signature forgery.

`PlanBounds.produced` derives the same producer result from a typed
execution tape, with explicit checks for both route widths. The tape
determines the incarnation, common scale, keys, chronological entries
and selected ordinal. `authenticated` computes the authority digest
from the signed account. `tape_witness` uses the original submitted AIR
statement. `tape_event` identifies the strengthened event with the
general event for every oracle table. `retained` preserves the mapped
iterator image at each modeled instruction under the import, placement,
caller and reservation conditions above. Given a full caller reservation
and separate input storage, [BundleProcessLoop.joined](../lean/tools/FastpqBundleProcessLoop.lean)
places the provider and scratch regions outside the caller. Both binding
orders recover the frame and policy from the iterator returns and current
memory. The caller reads its instructions and the verifier wrapper from
that image. The checked byte copies preserve the relation and nine limits.

For each accepted frame, [BundleRootBytes.accepted](../lean/tools/FastpqBundleRootBytes.lean)
recovers its 32-byte commitment from offset 41. The caller and getter
supply these bytes to the external push stub. Given allocated storage and
the modeled behavior of a push within capacity,
[BundleRootVector.finished](../lean/tools/FastpqBundleRootVector.lean)
recovers the concatenation of the frame commitments from the output
buffer. `captured_witness` includes the ordered roots and work total for
the same charged payment. The native allocation, external push provider
and intervening caller code still require verification.

`PlanBounds.archived` starts with a successful parse of the submitted
tape and a separate store of archive bytes keyed by entry hash.
[ArchiveJournal](../lean/tools/FastpqArchiveJournal.lean) derives the
digest of each admitted leaf from ordered, canonical effect frames.
[ArchiveBinding](../lean/tools/FastpqArchiveBinding.lean) links the
selected tape, count and ordinal to the caller segment.
[SignedAmount](../lean/tools/FastpqSignedAmount.lean) proves equality
of the two embedded amount byte strings. The purpose hash uses the
[direct transfer policy](../lean/tools/FastpqUserPurpose.lean).
`archive_witness` adds these conclusions to the witness theorem.
`archive_event` proves equality with the general event on each oracle
table under the same preparation and admission requirements.

`PlanBounds.materialized` keeps the original submission while deriving
the comparison rows, ordering hash and root chain from the parsed tape.
It identifies the selected compact segment byte for byte, including its
ordinal, and connects the indexed proof to the linked wrapper's modeled
return. The borrowed verifier's independent expectations must match the
source commitment, statement digest and public inputs. The complete
statement contains the sorted sequence. The tree applies the same rows
in chronological order, even when two legs share a path.

`materialized_witness` identifies both public AIR updates and their
adjacent roots for every satisfying witness of that submission.
`materialized_event` proves equality with the general adverse event for
every oracle table under the same input and preparation conditions.

`PlanBounds.captured` builds the archive from successful modeled Core
batches. [CaptureArchive](../lean/tools/FastpqCaptureArchive.lean)
uses the first snapshot matching the submitted entry hash. The registered
transfer and the capture read opening balances and supply from the same
ledger. The snapshot supplies the incarnation tokens separately. Each
tape effect matches a committed batch by ordinal, operation, authority
digest and purpose. [CaptureTrace](../lean/tools/FastpqCaptureTrace.lean)
connects the acknowledged writes to the initial and final quantities
on every touched path. `captured_witness` adds this history to the
registered transfer and its two public AIR updates. It also proves that
the executor computes the selected entry hash from the signed payload.
The registered transfer, signer digest and staged transcript share that
identity. Cache publication and reads agree for every modeled interleaving
of the immutable transaction under the `OnceLock` contract.

[SignatureRoute](../lean/tools/FastpqSignatureRoute.lean) checks the same
envelope on both RustCrypto paths and the Graviola path for arm64. The
SHA-512 proofs cover all 80 rounds and any partition of the three inputs.
The release test image supplies 66 Iroha adapter words, 1,313 words in
the key validator and its helpers, 412 in four Dalek routines, 551 Graviola key
constructor words, 11 wrapper words, all 5,822 verifier words and 349
words in three hash callees.

[GuardDecision.accepts](../lean/tools/FastpqGuardDecision.lean) proves
that the projected validator accepts the submitted bytes exactly when
the strict decoder yields a point. The two roots in the membership test
give a root of the affine coordinate equation.
[GuardSchedule](../lean/tools/FastpqGuardSchedule.lean) follows the 16 calls
in the 370-word strict test. [GuardStrict](../lean/tools/FastpqGuardStrict.lean)
executes the resulting operations, including both calls to the 108-word
root helper and the final 169-word preimage test. The decision depends
only on the submitted key, for every initial assignment of field values.
[GuardKeys](../lean/tools/FastpqGuardKeys.lean) follows the submitted
bytes through both uses of the shared root buffer.
[GuardRootNative](../lean/tools/FastpqGuardRootNative.lean) follows
the relocated calls through the saved register pairs and the returns
to words 159 and 183. [GuardLeafBridge](../lean/tools/FastpqGuardLeafBridge.lean)
checks the argument pointers, private saves, result stores and returns
of the two products and one square in the root plan. Four spilled words
and X25 retain the first root while the second call overwrites the
buffer. [GuardPair](../lean/tools/FastpqGuardPair.lean) derives the
live inputs to [GuardHandoff](../lean/tools/FastpqGuardHandoff.lean),
which proves all three 40-byte preimage reads.
[GuardChild](../lean/tools/FastpqGuardChild.lean) derives the saved
registers from the caller and checks the return to word 360 at every
permitted image slide. [GuardAttempt](../lean/tools/FastpqGuardAttempt.lean)
retains the stack on every exit, including both failed root probes.
The strict epilogue restores six register pairs. The validator receives
the decision and the updated stack.
[GuardTrace](../lean/tools/FastpqGuardTrace.lean) follows the 68 validator
words through all six return codes. It tracks the staged key, option
tag and conditional 160-byte point copy. For every diagnostic arithmetic
response, the caller continues exactly when strict decoding succeeds.
[GuardEntry](../lean/tools/FastpqGuardEntry.lean) passes the restored
arguments and returned memory to the next check. For every accepted key,
[KeyChain.decoded](../lean/tools/FastpqKeyChain.lean) proves that the
constructor recovers the same affine point from the 32 key bytes.
The Graviola path continues at [SignatureExit.entry](../lean/tools/FastpqSignatureExit.lean),
which rejects an incorrect signature length or identity R before
[KeyMachine.execute](../lean/tools/FastpqKeyMachine.lean) runs the constructor.
On success the [return buffer](../lean/tools/FastpqKeyStore.lean)
contains a zero tag, X, Y and the original encoding. A nonzero tag
returns an error before the wrapper call. The constructor model uses
separate byte regions for its frame, borrowed key and return buffer.
The verifier checks the scalar bound before double-scalar multiplication.
[GroupPath](../lean/tools/FastpqGroupPath.lean) maps the two scalars,
the negated key and the linked code to the table construction and the
unsigned top digit followed by 63 signed windows.
[GroupEquation](../lean/tools/FastpqGroupEquation.lean) proves that the
result has the same affine coordinates as `[k](-A) + [S]B` for every
decoded key and pair of canonical scalars. `SignatureExit.agreement`
carries the resulting encoding through the comparison with R and the
caller’s decision.

The register and slot proofs cover 65 field sites and four point helpers.
[InvMachine](../lean/tools/FastpqInvMachine.lean) reads Z from the final
accumulator and supplies the reciprocal to both field products. Lean
matches the 1,028 inversion words and proves that the ten rounds of 59
divsteps compute the reciprocal for every nonzero residue and return zero
otherwise. [InvTests](../lean/tools/FastpqInvTests.lean) exercises the
mapped fetch checks and the four-limb input range.
[GroupReplay](../lean/tools/FastpqGroupReplay.lean) checks 5,550 field
results, eight table rows, all 64 accumulators, the ten inversion rounds, both
affine coordinates and the return code in each of two 333,023-step runs
on the shared transfer. The strict test still needs a single instruction
trace through the power routine, the other field calls and the code
between calls. The Dalek arithmetic responses remain inputs.
[ImportSchedule](../lean/tools/FastpqImportSchedule.lean) derives seven
SHA-512 calls at four branch sites for a signed transfer.
[ImportLoader](../lean/tools/FastpqImportLoader.lean) reads the selected
rebase and bind records, then resolves the binder and both library symbols
through captured export tries. [SignatureRoute.loaded_gate](../lean/tools/FastpqSignatureRoute.lean)
uses the wrapper's inner stack frame and the same post-binding image for
the signature and admission checks. This result assumes the selected cache
images and ordinary binding without interposition.
[PlatformGate.signed](../lean/tools/FastpqPlatformGate.lean) follows
the six copies and one clear through the short arm64 library paths.
It derives their buffer effects and normal returns from 32 mapped words.
[CallerVerify.exact_call](../lean/tools/FastpqCallerVerify.lean) starts
with the original three buffers and an arbitrary stack. Validation and
construction preserve the bytes outside that stack. [CallerCopy.executed](../lean/tools/FastpqCallerCopy.lean)
follows the tag check, three paired loads and stores and the branch to
the wrapper. [CallerMapped.reached](../lean/tools/FastpqCallerMapped.lean)
reads the resulting arguments and checks the scalar and all seven calls.
[CallerDecision.decision](../lean/tools/FastpqCallerDecision.lean) uses
the block in the returned map, stores the digest and reloads it for
reduction. The signature equality covers rejection as well as acceptance.
`CallerVerify.admit_eq` lifts it to arbitrary submitted payment bytes.
[PlatformFaults.invoke](../lean/tools/FastpqPlatformFaults.lean)
identifies the first denied data request on each mapped short path.
The placement and lookup rules remain model inputs. Host dyld execution,
the remaining instructions between calls, CPU dispatch, portable arithmetic
and compilation of the whole verifier remain open.

The payment runner checks the locked Cargo sources and retained image
and replays the signature modules from `ShaBlock` through
`SignatureRoute`. [KeyTests](../lean/tools/FastpqKeyTests.lean) checks
both sign bits, both root choices, decoder refusals and error stores.
[SignatureRouteTests](../lean/tools/FastpqSignatureRouteTests.lean)
checks the verifier and generator table at both slide limits. It also
checks the 128 padded bytes for the signed transfer, the order of all
seven library calls and rejection of an altered word at each call. It
reruns the seven calls at two cache slides and tests a missing entry
instruction at each site. To compare
the original release test binary and five Graviola object members, set
`FASTPQ_SCALAR_TARGET` to its absolute Cargo target directory. The checker
compares the complete constructor in the object and the executable,
including its 29 helper calls and six branches. It verifies 14 Graviola
source inputs and uses rustc and Clang to reassemble the 492-word
decoder and the group, reduction and negation code.
On arm64 macOS the runner also compares the compiled reduction and
negation routines with Lean and Python.

The capture replays the cursor and completion decision using initialized
rows, three MIR key predicates, canonical quantity comparisons and native
permit application or cancellation. Each committed batch accounts for
the original bytes under the modeled allocator responses. Its planned
and observed quantities fit the Rust domain. `captured_event`
proves equality with the general adverse event for each oracle table
under the same capture and admission conditions. The caller supplies
the initial state, mutation requests, policy and allocation responses.
With a complete balance inventory, [CaptureProducer](../lean/tools/FastpqCaptureProducer.lean)
computes key ranks and retirement checks and emits the required snapshot
after checking its encoding. The runner checks four methods and three
closures against the retained compiler output. It also checks the sparse
arm64 capture of the Core test binary. Set `FASTPQ_PERMIT_MIR` to the
component MIR file and `FASTPQ_PERMIT_TARGET` to the original Cargo target
directory for full input comparisons. Both paths should be absolute.
The native proof assumes the calling layout, valid borrows and a reserved
mapping. It covers the linked application and drop methods.
See the [proof guide](../lean/README.md#fastpq-and-native-amx-safety-and-liveness)
for the storage, sparse tree and imported-call boundaries.

The standalone run uses the Lean 4.30 ledger sources. The joint run
applies [ledger436.patch](ledger436.patch) to a temporary copy for
Lean 4.36. It replays the registered transfer and all its imports together
in a fresh kernel before it checks the nine ledger tools.
Set `FASTPQ_LEDGER_PROJECT`
to the extracted ledger project when using the source package. Set
`FASTPQ_FUNDED_FIXTURES` to its checks directory to replay paths, tree
snapshots, slot bytes, all three tapes, journal hashes, transition rows,
root chains and full statement frames. The
[capture replay](../lean/tools/FastpqCaptureReplay.lean) compares the
eight Core writes in physical and key order for separate and grouped
execution of the four operations.
The [batch proof](../lean/tools/FastpqFundedBatch.lean)
also identifies the committed prefix and counter after a lookup refusal.
The separate [memory proof](../lean/tools/FastpqFundedBytes.lean)
constructs aligned field writes given a suitable block. The actual allocator,
native loads and stores and the caller’s other allocations remain outside
that result. In a working checkout, `FASTPQ_PORT_DEPS` enables the
compiled comparisons described in the
[proof guide](../lean/README.md#fastpq-and-native-amx-safety-and-liveness).

Run the additional checks from the repository root. In a full checkout
the script compiles Rust's opening planner and compares all 19 vectors
on 44 sets of 77 positions, compares the serial tape and buffer
layouts, checks the strict point and Cargo-locked Fiat translations and
compares 72 source frames against the compiled data model. Set
`FASTPQ_MANIFEST_EXPECTED` to a retained oracle TSV to check those
frames in the standalone proof package.
Use Python 3.11 or later (`PYTHON`, default `python3.12`) with the
locked crates cached. The second command uses the work directory
populated by `check.sh`. It exports seven roots to
`results/CheckedPayment.ndjson`, three to
`results/RetainedPayment.ndjson`, four to
`results/ConstructedPayment.ndjson`, ten to
`results/ManifestPayment.ndjson`, six to `results/BundlePayment.ndjson`,
nine to `results/IteratorPayment.ndjson`, seven to
`results/ProviderPayment.ndjson` and seven to `results/BudgetPayment.ndjson`.
Each file goes through the axiom
allowlist and a separate replay in an empty kernel.

```sh
bash formal/fastpq_ark/check_payment.sh --standalone
bash formal/fastpq_ark/check_payment.sh formal/fastpq_ark/.lake/check
```

The cryptographic functions are executable specifications. Establishing
that all optimized Rust kernels and dispatch paths implement them is
open. The proof still relies on the state observations, live heap grants,
the ABI, bounded external writes and normal returns. The separate
allocation accounting theorem checks the correspondence between the
decoder's destination vectors and the descriptors seen at destruction.

| Theorem in `Fastpq.Security.Linked` | Result at the q77 query budget of $2^{40}$ |
| --- | --- |
| `classical` | The win probability is below $2^{-157}$ for an adaptive player. |
| `quantum` | The win probability is at most $2^{-114}$ in the copied-log experiment. |
| `coherent` | For $m$ adaptive requests, the absolute difference between the real and simulated history scores is at most $\min(1,m2^{-72})$. |

The script prints theorem types and audits their axioms. Its exports
include the supporting results from [ExecutionPath](../lean/Fastpq/Security/ExecutionPath.lean),
[AdmittedGame](../lean/Fastpq/Security/AdmittedGame.lean),
[NativeAdmission](../lean/Fastpq/Security/NativeAdmission.lean) and
[ReturnedPayment](../lean/Fastpq/Security/ReturnedPayment.lean), together
with the `CompiledBounds`, `Linked`, `Machine`, `Authorized` and
`Authenticated` results. [check_export.py](check_export.py) checks each name
component and permits only `propext`, `Classical.choice` and `Quot.sound`.
For each export, `leanchecker --from-export` replays the proofs and
their dependencies in a fresh kernel.

## Correspondence with Rust

[ByteVerifier](../lean/Fastpq/Security/ByteVerifier.lean) takes bytes,
the sealed relation views, the statement context, budgets, hash results
and worker choices. [NoritoProof](../lean/Fastpq/Security/NoritoProof.lean)
checks the whole frame and exact re-encoding. [ProofArrays](../lean/Fastpq/Security/ProofArrays.lean)
places the proof's siblings in the missing slots of the seven trees.
[CompiledVerifier.toGame](../lean/Fastpq/Security/CompiledVerifier.lean)
equates the receipt of the normal-return projection with the receipt used
by the two soundness experiments. The projected return also retains the
row root of this same proof. [FrameBinding](../lean/Fastpq/Security/FrameBinding.lean)
encodes the exact tree, round, level and index. Two typed frames have
the same address exactly when their context and fields agree.
[TraceSchedules](../lean/Fastpq/Security/TraceSchedules.lean) covers
every legal serial and parallel interleaving in the model.
[TraceAcceptance](../lean/Fastpq/Security/TraceAcceptance.lean) proves both
directions of the log check. Its `initial_value` theorem connects the four
301-word dot products, quotient weights and final mask addition to the
first fold input. The two oracle games derive the typed receipt equations
from verification.

[EntropyProgram](../lean/Fastpq/Security/EntropyProgram.lean) accounts for
every attempted word through the three mask arrays. With independent uniform
input words, [EntropySuffix](../lean/Fastpq/Security/EntropySuffix.lean)
proves that the continuation still receives fresh words at the actual
cursor. [RawLayouts](../lean/Fastpq/Security/RawLayouts.lean) constructs the
hybrid cuts from sample layouts and individual operations.
[RawProjector](../lean/Fastpq/Security/RawProjector.lean) derives all
Boolean tests from one circuit description per history when the output
has a definite classical label on each sample.

The [source checks](../lean/README.md#fastpq-and-native-amx-safety-and-liveness)
compare the compiled artifacts with the Lean inputs separately from
kernel replay. Run the MIR and AIR comparisons from the repository root
with the main project's pinned toolchain.

```sh
python3 -B scripts/formal/fastpq_verifier_mir.py --check
python3 -B scripts/formal/fastpq_concrete_air_replay.py
```

[MirExtract](../lean/Fastpq/Security/MirExtract.lean) parses the
[captured instructions](../lean/Fastpq/Security/MirCapture.lean).
`MirChecked.projected` identifies their normal control flow with the
projection of the typed register execution for each reviewed function
and its supplied call data. [RustLibVerifier](../lean/Fastpq/Security/RustLibVerifier.lean)
carries the parsed proof and context into verification. It preserves the
original result across the reporting callback and proves agreement with
[Implementation.returned](../lean/Fastpq/Security/Implementation.lean)
after converting the result to an option.

[ConcreteAir](../lean/Fastpq/Security/ConcreteAir.lean) checks predecessor
references, maximum degree and every phase selection at import. It
equates satisfiability with zero residues on the base-field subgroup
for a trace of 301 columns. The [AIR replay](../../scripts/formal/fastpq_concrete_air_replay.py)
compares the Rust graph, mask pool and term order, then compares every
register and hash slot on three inputs. The caller supplies the
authenticated public source. [LedgerExecution](../lean/Fastpq/Security/LedgerExecution.lean)
extracts the physical rows and connects both paths to the ordered balance
writes for a supplied prepared pair.
[TransferPolicy](../lean/Fastpq/Security/TransferPolicy.lean) proves that
the same satisfiable AIR statement is compatible with opposite permission
decisions. [TransferAdmission](../lean/Fastpq/Security/TransferAdmission.lean)
checks permission, bytes, paths and ordered balances independently for an
ordinary transfer. The caller supplies authenticated state, key allocation
and a leaf function. The stronger `PlanBounds` result derives
the selected paths and leaf function from the signed instruction,
[registered transfer](../lean/tools/FastpqTransferBridge.lean), canonical
tape and allocation limits. The capture result derives the archive and
first-touch balances from a modeled run. The remaining node proof must
connect the initial state, policy and complete write history to
authenticated storage and the native producer.

The [arm64 checks](../lean/README.md#fastpq-and-native-amx-safety-and-liveness)
read the object and compare a Mach-O validation bundle with the linked
capture. [Linker](../lean/Fastpq/Security/Linker.lean) reconstructs the
460 words through the first returns of 16 routines. It resolves 37 calls
to local symbols and named import stubs. [BundlePC](../lean/tools/FastpqBundlePC.lean)
runs the retained wrapper instructions by address and follows X30 on
return. [ExecutionPath](../lean/Fastpq/Security/ExecutionPath.lean)
connects the linked wrappers to the MIR decision and gives the extra
conditions for actual vector capacity.
[BodyLink](../lean/Fastpq/Security/BodyLink.lean) checks the next three
functions at both entries, including code beyond the first return.
[ReportVerifier](../lean/Fastpq/Security/ReportVerifier.lean) runs the branch
projection, the reporting instructions and the loaded wrapper.
`CounterWalk.counted` uses the accepted schedule and the linked work
updates to compute both source tuples. `ReturnedPayment.transferred`
runs the successful Rust branches, replays the report copies, checks
the five local releases and follows the result to caller memory.
The experiment instantiates an explicit heap and stack. The general
cleanup theorem `ReturnCleanup.replay_eq` requires live disjoint owners,
the supported transcript phase and reference count, and frame conditions
for the outer destructors and observer. `ReportPayment.from_leaves`
also permits other disjoint placements for the initial report copies.
The results rely on the capture,
the target layout, live disjoint buffers, the modeled ABI and synchronous
normal returns. They leave general compiler and linker correctness,
dynamic resolution and the remaining native routines open.
[NativeLoading](../lean/Fastpq/Security/NativeLoading.lean) checks the
pointer cells and binding records for all imported calls, through the
binder request or the supplied destination. [AuthenticatedExecution](../lean/Fastpq/Security/AuthenticatedExecution.lean)
assumes consensus finality, a preverified original, inner field encoders,
ledger projections and cryptographic primitives. The subproofs compare
the bytes passed to those functions.

## Observer requirements

[ObserverReal.Generated.sequential](../lean/Fastpq/Security/ObserverRealDevices.lean)
derives the controlled swap and XOR gates on the nonzero support of the
prefix. It extends the resulting address assignments to permutations,
applies the chosen real isometries and measures the final state. One
draw may yield several classical histories. Each conditional circuit
must agree with one global program on supported draws. The observer
supplies sample layouts, injective register routes and isometries.
The prefix and output labels are fixed by the branch. The suffix may
depend on the operand.

The Rust process callback receives a work report or rejection. The
observer circuit is an input to the privacy experiment. The bounds
assume ideal oracles, and the sampling argument assumes independent
uniform words.
