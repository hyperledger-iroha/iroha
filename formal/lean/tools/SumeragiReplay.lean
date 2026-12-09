import Lean
import Sumeragi.TraceAgreement

/-! Elaborate the two fresh Core exports to literal lists of observations. The kernel
checks both acceptance propositions by reduction and instantiates the finality
theorems on exactly those lists. The elaborator handles only file I/O and parsing. -/

open Lean Elab Term Sumeragi.Trace

set_option maxRecDepth 8192

deriving instance ToExpr for Sumeragi.Value
deriving instance ToExpr for Action
deriving instance ToExpr for Row

private def capture {α : Type} [ToExpr α] (variableName : String)
    (decode : String → Except Failure α) : TermElabM Expr := do
  let some path ← IO.getEnv variableName | throwError "missing {variableName}"
  let input ← IO.FS.readFile path
  match decode input with
  | .ok observation => return toExpr observation
  | .error e => throwError "could not decode {path}: {repr e}"

elab "restartCapture%" : term => capture "SUMERAGI_LEAN_TRACE_OUT" parse
elab "silentCapture%" : term => capture "SUMERAGI_LEAN_SILENT_OUT" parseSilent

private def restart : List Row := restartCapture%
private def silent : Nat × List Row := silentCapture%

example : CertifiedProgress restart (· < 4) :=
  verifiedFinality (by rfl)

example : (silent.1 < 4 ∧ ∀ r ∈ silent.2, r.withoutSilent silent.1 = true) ∧
    CertifiedProgress silent.2 (fun p => p < 4 ∧ p ≠ silent.1) :=
  verifiedSilentFinality (by rfl)
