import Lean
import Sumeragi.TimerConfiguration
import Sumeragi.ViewDeadline

/-! Complete Rust items rendered by the timeout and deadline rules. -/
open Sumeragi

def main : IO Unit := IO.println <| Lean.Json.compress <| Lean.Json.mkObj [
  ("maxTimeout", TimerConfiguration.maxTimeoutRust),
  ("initialize", TimerConfiguration.initializeRust),
  ("update", TimerConfiguration.updateRust),
  ("uncapped", TimeoutTableRefinement.uncappedRust),
  ("levelCap", TimeoutTableRefinement.levelCapRust),
  ("viewTimeout", TimeoutTableRefinement.viewTimeoutRust),
  ("allowance", ViewDeadline.allowanceRust),
  ("anchorFormula", ViewDeadline.anchorFormulaRust),
  ("deadline", ViewDeadline.deadlineRust),
  ("anchor", ViewDeadline.anchorRust),
  ("eligible", ViewDeadline.eligibleRust),
  ("tick", ViewDeadline.tickRust)]
