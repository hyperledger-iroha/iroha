# Mochi proofs

The Proofs view presents [`iroha.proof_report.v1`](../kotodama_verification.md) reports:
contract verification and the instruction catalog of
[`formal/lean`](../../formal/lean/README.md). It decides nothing about a proof.

| Source | Origin shown | What the view may claim |
| --- | --- | --- |
| Bundled `formal/lean/report.json` | bundled with this Mochi | theorems about Lean models, accepted by Lean's kernel when the report lists `lean` as checked |
| Opened `*.proof.json` | the file | what the report states; not re-checked |
| Proved `.ko` | proved here | the listed checkers accepted it in this run |

- A report is refused when its totals disagree with its obligations, when a certificate
  accompanies an unproved obligation, when a counterexample accompanies one that is not
  refuted, or when a proved catalog theorem lists no axioms.
- The seal is stamped only when every obligation is proved, at least one checker is
  `checked` and none is `failed`. An empty report is never sealed. A bundled or locally
  proved report is sealed white on red (白文); a report read from a file is sealed red on
  paper (朱文) and called "Sealed by the report".
- Instruction theorems are about the models; reviewed source digests tie the models to the
  Rust handlers. No text calls the Rust code verified.
- Level 3 (bytecode) is shown only for a listed checker that covers bytecode.
- Verification runs on its own thread. Cancelling or starting another run discards the
  earlier result; proving never blocks the desktop or a network action.
- Status is carried by petal shape and by text as well as by color, and the garden, its
  legend, the stages and the seal expose accessible labels.

Source ownership and checks are in [the Mochi README](../../mochi/README.md).
