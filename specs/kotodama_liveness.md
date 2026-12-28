# Kotodama progress under fair settlement

For one active contract instance on one fixed code selection,
`progress finishes(pending, tick);` means the following. If the integer
`pending` is positive, the verified driver `tick` can complete at source
level and each settled invocation decreases it. All other ordinary calls
must preserve or reduce it. Under the service assumptions below, the rank
eventually reaches zero and stays there.

The four-validator [paid settlement test](../integration_tests/tests/threshold_escrow/settlement.rs)
uses this rule. Its expected sequence after activation is 2, 1, 0, 0. The
last invocation fails the positive-rank guard and leaves the state at zero.
Authenticating a finite sequence tests the implementation on those inputs.
The theorem covers all sequences satisfying its hypotheses.

## Source checks

`progress name(rank, driver);` uses the same declaration namespace and
state-only purity rules as a seiyaku invariant. The rank is a mathematical
`int` expression and can be a field or a measure such as `goal - completed`.
The driver is a parameterless `#[verified] kotoage` in the same seiyaku.
Its authorization policy still applies. The declaration emits no instructions.

1. The compiler generates the invariant `rank >= 0`. Activation must establish
   it. Use `--upgrade-from` to check retained state on replacement. An ordinary
   invocation may assume the bound and must preserve it on return.
2. Each ordinary entry must prove that its final rank is at most its initial
   rank. An outer error sees the restored state. A driver starting at positive
   rank must return successfully and strictly reduce the rank. Reopening a
   completed job violates the rule. A new job needs a separate lifetime for
   its rank.
3. The [driver check](../crates/kotodama_lang/src/verify/exec/progress.rs)
   starts again with arbitrary typed state satisfying the invariants and with
   positive rank. It unfolds local calls and unrolls loops without assuming
   guards, helper contracts or settlement. It proves each executable check
   on the path where it is reached, coverage by successful returns, absence
   of outer errors, the modeled necessary commit conditions and strict
   descent on the unfolded outcomes. A guard such as `pending > 1` fails at
   one even when the driver has a successful path elsewhere.
4. The exact driver pass rejects opaque nested dispatch and unsupported or
   over-budget enumeration. A failed, unknown or unsupported obligation
   prevents a production build. A successful proof does not establish that
   any job is created. When the initial rank is zero there is no pending work.

The `progress` report unit carries the independent driver checks. The ordinary
entry units carry the per-return obligations. Run `koto verify --require-coverage
--lean formal/lean --report proof.json contract.ko` to include bytecode
comparison and independent certificate checking. Check the overall result
and the selected image, lifecycle and host profile before relying on a report.
The proof cannot activate a contract, grant permission or pay for gas.

## Trace theorem and limits

[The Lean model](../formal/lean/Kotodama/Liveness.lean) uses consecutive durable
states of an active instance. The observation index need not be a block height.
A refused, rolled-back or charged failure leaves the rank unchanged. This
requires actual rollback of the contract storage and permits an external fee
debit. Rank comparisons across a code replacement require separate evidence.

`Kotodama.Liveness.Fair` separates four environmental hypotheses.

- While work persists, authorized callers keep submitting the driver.
- Recurring submissions receive recurring inclusion.
- Recurring inclusions have recurring opportunities with adequate funding,
  gas, memory, permissions, host conditions and downstream effect availability.
- Such included attempts publish and finalize when the source driver returns
  successfully.

`budget` bounds productive driver commits by the initial rank, even when service
is unfair. `eventually_zero` derives permanent completion under the four
hypotheses. `within_windows` additionally bounds completion by the starting
rank times a supplied service-window bound, in observation steps. The
contract does not supply a wall-clock bound. `failed_settlement_can_stall`
exhibits a trace where submission and inclusion recur forever but every
attempt incurs a charged failure.

`checked_completion` uses `Kotodama.check_sound` on the selected obligations.
Its explicit `Refinement` premise connects each active-state bound, return
condition and committed transition to the corresponding interpretation of
those obligations. It also requires the host rollback property. Source
translation, that interpretation, authenticated execution and the service
hypotheses still need independent justification. Consensus finality alone
does not imply fair application scheduling or successful settlement.

## One direct payment

[`Kotodama.DirectBudget`](../formal/lean/Kotodama/DirectBudget.lean) joins
the nested-call gas model to direct fee accounting. `paid_chain` assumes
the measured root prefix, nested trace and funded suffix. It uses the lesser
of the signed limit and available block work. A first-use controller record
adds gas outside that limit. `failed_copy_fee` keeps the completed return quote.
An abandoned local attempt publishes no row. A healthy output overflow can
retain block work while dropping both the business overlay and the fee.
The arithmetic requires a common exact scale, representable totals, and
no competing fee path, exemption, independent leg or callback work.

The [argument preflight](../crates/ivm/src/argument_record.rs) checks a
schema quote before decoding. `Arguments.maximum` bounds it by 3,465,034
units for a one-MiB record, 64 KiB schema, 8,192 aligned table words and
one MiB of aggregate heap. Complete pointer envelopes are at least 39 bytes.
Copies add at most seven bytes of alignment each. The proof assumes validated
schema counts and lengths, embedded envelopes and the capped aggregate bound.
It accounts for saturating additions. `prepared_iff` compares the available
budget with the larger of the schema quote and the execution peak. The
prepared VM debits the exact plan once plus eight bytes per result word.
`prepared_amount` keeps unused VM gas and any reduction for block capacity
out of the burn. Neither the quote nor these equations guarantee allocation,
valid input, or completion of an unmodeled host call.

`checked_payment` specializes the progress theorem to a single pending unit
and a positive principal. Other commits preserve this unit. A driver can
commit only while it is pending. The `Linked` hypotheses require each
observed attempt to match the authenticated driver outcome and reconcile the
[actual transfer and fee burn](kotodama_settlement.md) on distinct balances
of one asset, excluding unrelated changes. Under those hypotheses and the
original checked obligations, refinement and fairness, the driver eventually
commits exactly once. All later observations show the principal movement
net of every burn, including fees on failed attempts. The payer can be the
sender, the receiver or a separate account. This theorem does not establish
the Rust correspondence, sponsor custody, funding, finality or service
premises. The separate multi-step fixture above has initial rank two.

Recheck the models with `cd formal/lean && lake build Kotodama && lake env
leanchecker Kotodama`. Run the [source regression tests](../crates/kotodama_lang/src/verify/tests/progress.rs)
with `cargo test -p kotodama_lang --lib progress_`.
