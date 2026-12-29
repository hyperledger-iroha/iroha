import Amx.RelayHistoricalHandoff

/-! Replay carrier searches, scheduling and the certified expiry guard. Window
vectors start after verification of a contiguous prefix with no matching effect.
Expiry vectors supply the native tip, block time, signed deadline and inclusion bit. -/
open Amx.RelayDelivery
open Amx.RelayHistoricalHandoff (Negative Window visit boundary)

private def missed (h : Nat) : Option Amx.RelayHistoricalHandoff.Proof :=
  some ⟨true, h, true, []⟩

private def negativePrefix (tip : Nat) (pos : 0 < tip) : Negative missed where
  key := ⟨1, 2, 3, 4, 5, 6⟩
  tip := tip
  verifier := 1
  proof := ⟨true, tip, true, []⟩
  positive := pos
  saved := rfl
  missed := by
    intro j _ _
    by_cases block : 2 ≤ j <;>
      simp [Amx.RelayHistoricalHandoff.check, missed, Amx.RelayHistoricalHandoff.verifyStep,
        block, Amx.RelayHistoricalHandoff.search]

def main : IO Unit := do
  let stdin ← IO.getStdin
  repeat
    let line ← stdin.getLine
    if line.isEmpty then break
    let [tip, target, kind, height, applied, failed] :=
      (line.trimAscii.toString.splitOn " ").map String.toNat!
      | throw (IO.userError "invalid carrier search vector")
    if kind == 4 then
      let observed := boundary (tip == 1) (target == 1) (applied == 1)
        (if failed == 1 then .confirmed 2 else .held 1) (some ⟨7, 7⟩)
      IO.println observed.1
      continue
    if kind == 5 then
      if pos : 0 < tip then
        let window : Window missed := ⟨negativePrefix tip pos, target⟩
        match visit window (if failed == 1 then none else some applied) (some ⟨7, 7⟩) true with
        | .workflow _ => IO.println "workflow"
        | .walk next => IO.println s!"inspect {next.through}"
        | .readCarrier _ next => IO.println s!"carrier {next.through}"
        | .refused => IO.println "refused"
      else throw (IO.userError "missing inspected handoff prefix")
      continue
    if kind == 6 then
      IO.println (certifiedExpiry tip target height (failed == 1))
      continue
    let locator ← match kind with
      | 0 => pure (Locator.located height)
      | 1 => pure Locator.absent
      | 2 | 3 => pure Locator.unavailable
      | _ => throw (IO.userError "unknown locator response")
    match search ⟨target, tip⟩ locator (if failed = 1 then none else some applied) with
    | .walk n retry => IO.println s!"walk {n} {retry}"
    | .identicalRetry => IO.println "identical"
    | .wait => IO.println "wait"
