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

## Finite retry funding

The [payment window](../formal/lean/Kotodama/PaymentWindow.lean) specializes
this single pending payment to distinct physical balances of one asset.
Only the sender or receiver pays fees. Both balances must be nonnegative.
The sender must also cover principal. A receiver paying fees cannot count
the incoming transfer toward admission of that same payment.

- `funds_iff` gives the exact threshold for this conservative funding rule
  at each pending observation. The opening fee balance, after setting aside
  any principal, must cover all earlier rejection burns plus the next signed
  fee limit. A funded VM trap or deterministic application failure charges
  completed work and the applicable first-use record once. A funded
  application failure also charges for controller records reserved before
  the failure. Abandonment and overflow of business output after successful
  application burn zero.
- `deliver` uses these measured thresholds. In the
  [two-attempt example](../formal/lean/Kotodama/PaymentWindowCases.lean)
  the limits are 28 and 21. The first attempt burns 10, leaving an opening
  requirement of 31 for fees. The second transfers seven and burns 18.
  A sender paying fees needs 38 initially. A receiver paying fees needs 31
  and finishes with 10.
- `payment_window` permits a prospective check. Choose an upper bound for
  each signed fee limit before the run and fund their sum, 49 in this
  trap example. The theorem bounds cumulative burn on every prefix and proves
  both balances stay nonnegative through the deadline. The principal moves
  exactly once and rank stays zero afterward. Later failed attempts may
  still burn fees beyond the funded window.

The [Core executor](../crates/iroha_core/src/executor.rs) records completed
VM work before applying queued artifacts. In the model, `artifact_rejection`
preserves that successful VM return. If validation or application fails
deterministically, the rejection settlement determines the fee. An
uncharged rejection retains no fee, and local deferral publishes no row.
In the synthetic `retry_funding` example two successful SCALLs spend 17
of 20 units. The application fails. With four controller units and a base
fee of one the first burn is 22. The next signed limit is 21. The opening
fee balance must cover 43, so a paying sender needs 50 including principal.
The second attempt burns 18 and transfers seven under either payer choice.

`Measured` requires the supplied VM trace and a separate application verdict
to agree with the execution stages. Only a successful VM can reach artifact
application. Its usable budget is the lesser of signed gas and available block
work after reserving the authority's first-use record. The signed quote
prices the signed gas plus that authority record. Instruction-level
controller records share the signed gas with completed VM work.

The [Core fee meter](../crates/iroha_core/src/executor_execution_fee.rs)
checks each requested record against both the signed and block limits.
In the model, `reserveWrites` stops at the first refusal. On a funded
rollback, `denied_prefix` retains the earlier reservations and excludes
the refused request and all later ones. On success, `accepted_receipt`
includes every requested record. For example, with 100 available units,
70 of completed work and a new record costing 30, another unit is refused.
The VM returned 30 unused units. After the record, none remain to refund.
An authority record of four, a base fee of one and a unit gas price give
a total charge of 105. This example uses synthetic prices.

These relations assume accurate rates, record eligibility and costs,
ordered requests, VM events, application verdicts and ledger observations.
They do not authenticate those inputs or establish a queue reservation.

`Service` requires a submitted, certified opportunity with the other
resources if the payment remains pending and affordable throughout the
window. The certificate must cover that particular input. The caller must
relate it to inclusion and show resource availability, healthy dispatch,
successful application of all queued artifacts if reached and durable
output capacity for the ready driver. A VM trap skips application and also
meets the condition that application did not reject. The `skipped_trap`
example shows why the dispatch path is essential. The selected path covers
ordinary debits and logged SCALLs with five-unit entry, affordable quotes
and successful public replies within each reservation. The proof derives
VM success and publication for that path. It assumes the source refinement,
rollback and principal correspondence described above. The deadline counts
observations. No elapsed time, automatic inclusion, finality or sponsor
funding guarantee follows.

Recheck the models with `cd formal/lean && lake build Kotodama && lake env
leanchecker Kotodama`. Run the [source regression tests](../crates/kotodama_lang/src/verify/tests/progress.rs)
with `cargo test -p kotodama_lang --lib progress_`.
