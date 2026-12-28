import Kotodama.Soundness
import Kotodama.Liveness
import Kotodama.NativeGas
import Kotodama.CallBudget
import Kotodama.DirectBudget
import Kotodama.FlowBudget
import Kotodama.GuardedFlow
import Kotodama.LoopBudget
import Kotodama.Examples

/-!
# The obligation logic of Kotodama verification

* `Kotodama.Syntax`: obligations and certificates
* `Kotodama.Semantics`: models and validity
* `Kotodama.Checker`: the certificate checker
* `Kotodama.Soundness`: a checked certificate proves the obligation (`Kotodama.check_sound`)
* `Kotodama.Liveness`: a checked ranking argument reaches permanent completion under fair service
* `Kotodama.NativeGas`: peak and net gas of reserved Oracle native queues, conditional on host prices
* `Kotodama.CallBudget`: nested call escrow, return charges and rollback under measured host work
* `Kotodama.DirectBudget`: direct fee accounting and conditional settlement of one payment
* `Kotodama.FlowBudget`: finite path bounds, per-step refunds, failed calls and direct charges
* `Kotodama.GuardedFlow`: decoded words, edges and gas prices for the two-guard private-call fixture
* `Kotodama.LoopBudget`: finite loop prefixes, early failure and ranked completion
* `Kotodama.Examples`: accepted and rejected certificates
-/
