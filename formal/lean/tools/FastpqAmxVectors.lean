import Fastpq.QuerySampler
import Iroha.Isi.Witness.AmxGlobal
import Lean

/-! Export finite FASTPQ and AMX executions, including every raw input word and
both block coordinates, for replay by the production Rust decoder and block-close step. -/
open Lean Iroha.Isi.Amx Iroha.Isi.Witness.Amx

private def tape (words : List Nat) : Json := Json.mkObj [
  ("words", toJson words), ("positions", toJson (Fastpq.QuerySampler.decode words))]

private def samplers : List Json := Id.run do
  let bad := 2^64 - 1
  let limit := Fastpq.QuerySampler.limit
  return [
    tape (List.range 93),
    tape (List.replicate 6 bad ++ [limit, limit] ++ (List.range 77).reverse ++ List.replicate 8 0),
    tape ((List.range 87).map (fun i => limit - 1 - i) ++ List.replicate 6 bad),
    tape (List.range 77 ++ List.replicate 16 bad),
    tape (List.replicate 93 0),
    tape (List.range 92)]

private def onClose (height time : Nat) (prior : Option Bool) : Json := Id.run do
  let votes := if prior = some true then [(1, 11), (2, 22)] else []
  let entry : Entry := ⟨txBegun, 10, 100, 1000, votes, prior.map
      (fun commit => (if commit then Outcome.commit else Outcome.abort, 11, 101))⟩
  let state := closeBlock { twoSpaces with entries := [entry] } height time
  let writes := state.written.filterMap fun r => match r with
    | .decision d => some (d.outcome == .commit)
    | _ => none
  return Json.mkObj [("deadline", toJson txBegun.deadline), ("expiry", toJson txBegun.expires),
    ("height", toJson height), ("time", toJson time), ("prior_commit", toJson prior),
    ("written_commits", toJson writes), ("retained", toJson (!state.entries.isEmpty))]

private def vectors : String := (Json.mkObj [
  ("samplers", toJson samplers),
  ("closures", toJson ([txBegun.deadline - 1, txBegun.deadline, txBegun.deadline + 1].flatMap fun h =>
    [txBegun.expires - 1, txBegun.expires, txBegun.expires + 1].flatMap fun t =>
      [none, some true, some false].map (onClose h t)))]).compress ++ "\n"

def main (args : List String) : IO Unit := do
  let path := "vectors/fastpq_amx.json"
  match args with
  | ["--write"] => IO.FS.writeFile path vectors
  | ["--check"] =>
    unless (← IO.FS.readFile path) == vectors do
      throw (IO.userError s!"stale {path}; review the model and regenerate with --write")
    IO.println s!"{path} matches FASTPQ and AMX Lean executions."
  | _ => throw (IO.userError "expected --check or --write")
