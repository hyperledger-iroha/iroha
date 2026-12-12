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

/-- Whether a name occurs in `e` after unfolding the project's own definitions and predicates. -/
private partial def reaches (env : Environment) (target : Name) (e : Expr) : StateM NameSet Bool := do
  for n in e.getUsedConstants do
    if n == target then return true
    unless (`Iroha).isPrefixOf n do continue
    if (← get).contains n then continue
    modify (·.insert n)
    let bodies : List Expr := match env.find? n with
      | some (.defnInfo d) => [d.value]
      | some (.inductInfo d) => d.ctors.filterMap fun c => (env.find? c).map ConstantInfo.type
      | _ => []
    for body in bodies do
      if ← reaches env target body then return true
  return false

/-- A characterization whose right-hand side runs the registered model again says nothing. -/
private def circular (model decl : Name) : CommandElabM Bool := do
  let env ← getEnv
  let some info := env.find? decl | throwError "missing {decl}"
  let right ← liftTermElabM <| forallTelescope info.type fun _ body => do
    match body.getAppFnArgs with
    | (``Iff, #[_, r]) => return some r
    | _ => return none
  match right with
  | some r => return (reaches env model r).run' {} |>.run
  | none => return false

run_cmd do
  let es := Iroha.Catalog.entries.getState (← getEnv)
  let ws := Iroha.Catalog.witnesses.getState (← getEnv)
  let mut out : Array Json := #[]
  for e in es do
    let mut facts : Array Json := #[]
    let shown := ws.filter (fun w => w.wire == e.wire && w.variant == e.variant)
    let examples : Array Iroha.Catalog.Fact := shown.map fun w => ⟨"witness", w.decl⟩
    for f in e.facts ++ examples do
      facts := facts.push <| Json.mkObj [
        ("kind", f.kind), ("theorem", f.decl.toString),
        ("circular", f.kind == "characterization" && (← circular e.model f.decl)),
        ("statement", ← typeString f.decl),
        ("axioms", toJson (← axiomNames f.decl))]
    out := out.push <| Json.mkObj [
      ("wire", e.wire), ("variant", e.variant), ("model", e.model.toString),
      ("module", e.module.toString), ("rust", toJson e.rust), ("facts", Json.arr facts)]
  IO.println ((Json.mkObj [("entries", Json.arr out)]).compress)
