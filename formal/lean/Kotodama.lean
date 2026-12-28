import Kotodama.Soundness
import Kotodama.Liveness
import Kotodama.NativeGas
import Kotodama.Dispatch
import Kotodama.SubscriptionBudget
import Kotodama.SubscriptionEntry
import Kotodama.CallBudget
import Kotodama.DirectBudget
import Kotodama.ArgumentInstall
import Kotodama.FlowBudget
import Kotodama.GuardedFlow
import Kotodama.LoopBudget
import Kotodama.ObserverBudget
import Kotodama.QueryBudget
import Kotodama.StateRead
import Kotodama.Examples

/-!
# The obligation logic of Kotodama verification

* `Kotodama.Syntax`: obligations and certificates
* `Kotodama.Semantics`: models and validity
* `Kotodama.Checker`: the certificate checker
* `Kotodama.Soundness`: a checked certificate proves the obligation (`Kotodama.check_sound`)
* `Kotodama.Liveness`: a checked ranking argument reaches permanent completion under fair service
* `Kotodama.NativeGas`: peak and net gas of reserved Oracle native queues, conditional on host prices
* `Kotodama.Dispatch` tracks reservation, refund and deferral through host and logging failures
* `Kotodama.SubscriptionBudget`: conditional payments, staged writes, trigger renewal and refusal
* `Kotodama.SubscriptionEntry` proves the precedence of an earlier output error over new effects
* `Kotodama.CallBudget`: nested call escrow, return charges and rollback under measured host work
* `Kotodama.DirectBudget`: direct fee accounting and conditional settlement of one payment
* `Kotodama.ArgumentInstall`: direct prepayment, table debit and combined INPUT and HEAP preflight
* `Kotodama.FlowBudget`: finite path bounds, per-step refunds, failed calls and direct charges
* `Kotodama.GuardedFlow`: decoded words, edges and gas prices for the two-guard private-call fixture
* `Kotodama.LoopBudget`: finite loop prefixes, early failure and ranked completion
* `Kotodama.ObserverBudget`: reserve floors, public reads, saturation and execution summaries
* `Kotodama.QueryBudget`: query item budgets, response charges and conditional balance bounds
* `Kotodama.StateRead` covers conditional state reads, logging limits and error propagation
* `Kotodama.Examples`: accepted and rejected certificates
-/
