import Conformance

/-!
Print the conformance vectors as one JSON object that maps each file of `formal/lean/vectors/` to
its contents: every case with the outcome its registered model computes. Run with
`lake env lean tools/Conformance.lean`; `scripts/formal/isi_conformance.py` writes the files and
checks that the committed ones are current.

A case names the catalog entry it exercises; the export refuses a case whose model is not that
entry's registered model, so a vector always runs the model the catalog's theorems are about. It
also refuses a case whose run touches a balance the vector cannot observe (one outside the global
scope).
-/

open Lean Elab Command

run_cmd do
  let entries := Iroha.Catalog.entries.getState (← getEnv)
  let mut files : Array (String × Json) := #[]
  for (file, cases) in Iroha.Conformance.files do
    let mut out : Array Json := #[]
    for c in cases do
      let (wire, variant) := c.call.wire
      let some entry := entries.find? (fun e => e.wire == wire && e.variant == variant)
        | throwError "{c.name}: {wire}/{variant} is not a catalog entry"
      unless entry.model == c.call.model do
        throwError "{c.name}: {wire}/{variant} registers {entry.model}, not {c.call.model}"
      unless c.touched.all (·.scope == .global) do
        throwError "{c.name}: the model touches a balance outside the global scope"
      out := out.push c.json
    files := files.push (file, Json.mkObj [
      ("schema", "iroha.isi_conformance.v1"), ("cases", Json.arr out)])
  IO.println (Json.mkObj files.toList).compress
