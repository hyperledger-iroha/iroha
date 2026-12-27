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

The check prints theorem types and audits their axioms. It exports 59
theorems from the combined project. Six standard-library exports cover
four trace results, five measurement results, seventeen decision and
reporting results, six wiring results, 70 results for register execution,
resource accounting, statement binding and coherent observers, and eight
results for ordered debits, refusals and frame admission.
A final [combined export](CompiledBounds.lean) proves the classical and
quantum bounds using the returned decision, and the adaptive bound for
coherent circuits with a measured history. [check_export.py](check_export.py)
checks each name component and permits only `propext`, `Classical.choice`
and `Quot.sound`. For each export, `leanchecker --from-export` replays
the proofs and their dependencies in a fresh kernel.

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
compare the transcript, array layout, Merkle traversal, fold walk,
payloads, frames, masks, query composition and verifier policy. The
[MIR comparison](../../scripts/formal/fastpq_verifier_mir.py) checks the
default library's normal control flow. [MirTranslation](../lean/Fastpq/Security/MirTranslation.lean)
proves the lowering from projected registers to branch trees.
[Implementation](../lean/Fastpq/Security/Implementation.lean) uses one
source for both the absorbed label and public inputs. Its decoder derives
the resource demand from the typed vectors and the available budgets.
The link from compiler output to the projected registers relies on
the extractor. Library behavior outside the modeled operations, the
target's data layout and native code generation are also trusted.

[CoherentPrivacy](../lean/Fastpq/Security/CoherentPrivacy.lean) takes
finite real matrices, sample layouts and local column and label checks.
It derives the transition laws for the measured histories and allows
interference within each request. [ObserverCompiler](../lean/Fastpq/Security/ObserverCompiler.lean)
specializes to reversible operations on basis states. The Rust process
observer receives a work report or rejection. The circuit belongs to
the privacy experiment. The probability bounds use ideal oracles
and independent uniform input words.
