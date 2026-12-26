# FASTPQ Appendix C with ArkLib

Run the combined proof from the Iroha root with Bash, Git, rsync, patch, Python 3 and a Lean installation managed by elan.

```sh
bash formal/fastpq_ark/check.sh
```

An optional first argument names a working directory for dependencies and build products. The second selects the Lean model source directory. Both paths are resolved relative to the caller. A first build fetches the pinned revision of ArkLib and its Lake dependencies. The mathlib cache can shorten that build. The script falls back to building missing modules locally.

The [main project](../lean/README.md#fastpq-security-reductions) uses Lean 4.30.0 and no external math library. It factors out one coding result as `Curve.Exact`. This project uses Lean 4.36.0 to build that interface with [ArkLib's exact agreement theorem](https://github.com/Verified-zkEVM/ArkLib/blob/5ef00c63169a9e5a51afcc72930b8eefc8a1a5cc/ArkLib/Data/CodingTheory/ReedSolomon/MutualCorrelatedAgreement/Johnson/Curves.lean#L113-L127). The script applies [the compatibility patch](lean436.patch) to a temporary copy. Changes accommodate tactic behavior, type inference and reduction in the newer compiler. All model terms used in the combined result are elaborated again on 4.36.0.

## What the kernel checks

[CurveProof.lean](CurveProof.lean) identifies Horner evaluation with polynomial evaluation and transfers agreement on a given set of points. The same points must be used when restoring query multiplicity. The proof checks the exceptional-set bound for the four large domains. The two smaller domains use interpolation.

[Verified.lean](Verified.lean) specializes the protocol to the Goldilocks field and its quartic extension. All five results below live in `Fastpq.Security.Verified`.

| Theorem | Quantification and inputs |
| --- | --- |
| `interactive` | Every adaptive strategy for an unsatisfiable compiled AIR statement. |
| `classical` | Every budgeted player. The verifier log must be contained in the queried table, and accepted receipts must satisfy `Encoded`. |
| `quantum` | Real-amplitude circuits with a copied verification log. The same `Encoded` conditions apply to accepted outcomes. |
| `privacy` | A single real-valued test of a response, with local sampling and operation evidence in `RawExecution.Realizes`. |
| `adaptive` | Any finite schedule of requests, with the next public data and state determined by history. Each execution satisfies `AdaptiveReplies.Tested` with one witness per history shared by every Boolean decision test. |

The check prints theorem types, audits their axioms and exports the transitive dependencies of the requested results. [check_export.py](check_export.py) requires every named theorem to be present. It checks Lean name components and allows only `propext`, `Classical.choice` and `Quot.sound`. Finally `leanchecker --from-export` replays the declarations in a fresh kernel.

## Correspondence with Rust

`Encoded` ties a successful attempt to the computed roots, serial or parallel authentication log, canonical field bytes, out-of-domain calculation, five compressed layers and terminal degree loop. [WireReceipt](../lean/Fastpq/Security/WireReceipt.lean) proves that the challenges have only one typed interpretation. [DeepEndToEnd](../lean/Fastpq/Security/DeepEndToEnd.lean) derives replay for distinct tagged outputs.

The scripts in `scripts/formal` compare the decoder, schedule, walk and Merkle routines to their Lean translations. They trust Rust name resolution and the translation of standard operations. The additional replays compare compiled code on specific inputs. The universal link from Rust executions to the trace equations and conditional sampling laws remains a separate obligation. The ideal-oracle experiment makes no claim about a concrete hash implementation.
