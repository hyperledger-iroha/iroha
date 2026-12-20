import Amx.RelayDelivery

/-! Replay the next search action for one pending signed carrier. A nonfinal
status, transport error or absent status with no readable tip cannot prove absence. -/
open Amx.RelayDelivery

def main : IO Unit := do
  let stdin ← IO.getStdin
  repeat
    let line ← stdin.getLine
    if line.isEmpty then break
    let [tip, target, kind, height, applied, failed] :=
      (line.trimAscii.toString.splitOn " ").map String.toNat!
      | throw (IO.userError "invalid carrier search vector")
    let locator ← match kind with
      | 0 => pure (Locator.located height)
      | 1 => pure Locator.absent
      | 2 | 3 => pure Locator.unavailable
      | _ => throw (IO.userError "unknown locator response")
    match search ⟨target, tip⟩ locator (if failed = 1 then none else some applied) with
    | .walk n retry => IO.println s!"walk {n} {retry}"
    | .identicalRetry => IO.println "identical"
    | .wait => IO.println "wait"
