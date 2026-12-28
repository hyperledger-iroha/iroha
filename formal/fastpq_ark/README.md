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
four leaf digests to the selected payment. `PlanBounds.Indexed` quantifies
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
caller and reservation conditions above.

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

The standalone run uses the Lean 4.30 ledger sources. The joint run
applies [ledger436.patch](ledger436.patch) to a temporary copy for
Lean 4.36 and checks all four ledger tools. Set `FASTPQ_LEDGER_PROJECT`
to the extracted ledger project when using the source package. Set
`FASTPQ_FUNDED_FIXTURES` to its checks directory to replay paths, tree
snapshots, slot bytes, the three effect tapes, journal hashes and leaf commitments.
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
tape and allocation limits. The remaining node proof must derive the
initial world, first-touch balances, policy selection and archive contents
from authenticated storage and the native producer.

The [arm64 checks](../lean/README.md#fastpq-and-native-amx-safety-and-liveness)
read the object and compare a Mach-O validation bundle with the linked
capture. [Linker](../lean/Fastpq/Security/Linker.lean) reconstructs the
460 words through the first returns of 16 routines. It resolves 37 calls
to local symbols and named import stubs. [ExecutionPath](../lean/Fastpq/Security/ExecutionPath.lean)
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
