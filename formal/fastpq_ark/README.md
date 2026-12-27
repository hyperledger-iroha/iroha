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
typed writer, frame charge and unsigned replay parser. General text validation,
signature verification and ledger state remain inputs.
`Authenticated.resource_event` equates the loaded effect event with a serial
decision that visits the groups and siblings before committing each round.
`Authenticated.subset` projects a win to the same machine experiment.
This bounds accepting a false AIR statement under the extra checks.
It gives no probability bound for signature forgery or incorrect
external state.

| Theorem in `Fastpq.Security.Linked` | Result at the q77 query budget of $2^{40}$ |
| --- | --- |
| `classical` | The win probability is below $2^{-157}$ for an adaptive player. |
| `quantum` | The win probability is at most $2^{-114}$ in the copied-log experiment. |
| `coherent` | For $m$ adaptive requests, the absolute difference between the real and simulated history scores is at most $\min(1,m2^{-72})$. |

The script prints theorem types and audits their axioms. Its exports
include the supporting results from [ExecutionPath](../lean/Fastpq/Security/ExecutionPath.lean),
[AdmittedGame](../lean/Fastpq/Security/AdmittedGame.lean),
[NativeAdmission](../lean/Fastpq/Security/NativeAdmission.lean) and
[Payment](../lean/Fastpq/Security/Payment.lean), together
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
and a leaf function. The registered instruction model is checked separately
in [Lean 4.30](../lean/tools/FastpqTransferBridge.lean).

The [arm64 checks](../lean/README.md#fastpq-and-native-amx-safety-and-liveness)
read the object and compare a Mach-O validation bundle with the linked
capture. [Linker](../lean/Fastpq/Security/Linker.lean) reconstructs the
460 words through the first returns of 16 routines. It resolves 37 calls
to local symbols and named import stubs. [ExecutionPath](../lean/Fastpq/Security/ExecutionPath.lean)
connects the linked wrappers to the MIR decision and gives the extra
conditions for actual vector capacity. The results rely on the capture,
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
