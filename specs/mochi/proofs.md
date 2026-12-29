# Mochi proofs

The Proofs view reads [`iroha.proof_report.v1`](../kotodama_verification.md)
for contracts and the [instruction catalog](../../formal/lean/README.md).
The verifier owns the verdict.

| Source | Origin shown | What the result covers |
| --- | --- | --- |
| Bundled `formal/lean/report.json` | Bundled with this Mochi | Theorems about Lean models, accepted by Lean's kernel when the catalog lists `lean` as checked |
| Opened `*.proof.json` | Report from a file | Claims in that file. Mochi did not re-check them. |
| Locally proved `.ko` | Proved here | The obligations and checkers in that run, bound to the compiler's input graph |

## From source to deployment

Dropping a `.ko` anywhere opens **Contracts** with the path filled in. **Prove**
runs locally and **Prepare deployment** starts the independent deployment
workflow. **Open proof garden** selects the retained report for that source.
**Open in Contracts** carries a locally proved path back without submitting it.
A `*.proof.json` drop always opens Proofs.

Local verification retains the exact source excerpts used by the compiler.
The desktop compares a fresh compiler fingerprint of the root, companion
sources and artifacts when verification finishes and periodically while the
result is visible. A changed or unreadable input suppresses the seal. **Prove
again** checks the current files. Opening an external report compares its
declared source digest to the available local text at load time. A mismatch
suppresses both the seal and misleading source highlights. The report never
qualifies the deployed bytecode or replaces deployment review.

**Try MochiShop offline** on the welcome screen or **Try a contract** on Home
stages [MochiShop.ko](../../mochi/fixtures/proofs/MochiShop.ko)
in a temporary directory, disables automatic approval and starts a local proof.
It leaves project files untouched. After reviewing and applying the deployment,
load the order preset, review and submit `hajimari` once with `{"cups":"3"}`.
After that call applies, load `quote` and run the view with `{}`. The expected
result is `30`. Selecting either preset only fills the form.

## Reading a result

- A report is refused when its totals disagree with its obligations, a
  certificate accompanies an unproved obligation, a counterexample accompanies
  an obligation other than a refutation, or a proved catalog theorem omits the
  axioms field. An explicitly empty axioms list is valid.
- The seal requires at least one obligation, all obligations proved, at least
  one checker marked `checked` and no checker marked `failed`. Contracts also
  require source obligations, a checked `kotodama-kernel` and affirmative
  `specified` and `proved` verdicts. The final stage explains a missing seal.
  Bundled and local reports use white on red (白文). An opened report uses red
  on paper (朱文) with the label “Sealed by the report”.
- Reviewed source digests tie instruction models to Rust handlers. Theorems
  apply to those models. Level 3 appears only for a listed bytecode checker
  and shows that checker's status.
- Verification and local source comparisons run on worker threads. **Ignore
  result** discards the pending result while its worker finishes. A newer run
  also supersedes an earlier one.
- Petal shape and text carry status alongside color. The garden, legend, stages
  and seal expose accessible labels. The first open condition is selected
  automatically. Use `N` and `P` to step through open conditions matching the
  current filter. Details show the relevant source clause and any recorded
  counterexample.

Source ownership and checks are in [the Mochi README](../../mochi/README.md).
