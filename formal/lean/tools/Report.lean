import Iroha
import Iroha.Core.Witness

/-!
Print the instruction catalog as JSON: every entry with each theorem's statement and the axioms its
proof uses, including the entry's success witness. Run with `lake env lean tools/Report.lean`; `tools/isi_catalog.py` consumes the output.
-/

open Lean Elab Command Meta

private def typeString (n : Name) : CommandElabM String := do
  let some info := (← getEnv).find? n | throwError "missing {n}"
  liftTermElabM do
    let fmt ← withOptions (fun o => (o.set `pp.fullNames false).set `pp.unicode.fun true) do
      ppExpr info.type
    return fmt.pretty

private def axiomNames (n : Name) : CommandElabM (Array String) := do
  let axs ← liftCoreM (collectAxioms n)
  return (axs.map (·.toString)).qsort (· < ·)

run_cmd do
  let es := Iroha.Catalog.entries.getState (← getEnv)
  let ws := Iroha.Catalog.witnesses.getState (← getEnv)
  let mut out : Array Json := #[]
  for e in es do
    let mut facts : Array Json := #[]
    let shown := ws.filter (fun w => w.wire == e.wire && w.variant == e.variant)
    for f in e.facts ++ shown.map (fun w => { kind := "witness", decl := w.decl }) do
      facts := facts.push <| Json.mkObj [
        ("kind", f.kind), ("theorem", f.decl.toString),
        ("statement", ← typeString f.decl),
        ("axioms", toJson (← axiomNames f.decl))]
    out := out.push <| Json.mkObj [
      ("wire", e.wire), ("variant", e.variant), ("model", e.model.toString),
      ("module", e.module.toString), ("rust", toJson e.rust), ("facts", Json.arr facts)]
  IO.println ((Json.mkObj [("entries", Json.arr out)]).compress)
