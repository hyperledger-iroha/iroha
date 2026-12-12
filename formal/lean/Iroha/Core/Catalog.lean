import Lean
import Iroha.Core.Tx

/-!
# The instruction catalog

`isi` registers one instruction's model and its theorems under its canonical wire identifier. The
command refuses a registration whose theorems do not have the required shape, so a catalog entry
cannot point at an unrelated or weaker statement:

* `characterization` must be `(exec …).run w = .ok … ↔ …` for the registered model: the exact
  condition under which the instruction succeeds and the exact state it then produces;
* `refusal` (for instructions that never succeed) must be `(exec …).run w = .error …`;
* `effects` must be `(exec …).Within …`;
* every further theorem must mention the registered model.

`tools/Report.lean` exports the catalog with each theorem's statement and axioms.
-/

open Lean Elab Command Meta

namespace Iroha.Catalog

/-- One theorem of a catalog entry. -/
structure Fact where
  kind : String
  decl : Name
  deriving Inhabited, Repr

/-- One instruction, or one variant of a boxed instruction. -/
structure Entry where
  wire : String
  variant : String
  model : Name
  rust : Array String
  facts : Array Fact
  module : Name
  deriving Inhabited, Repr

initialize entries : SimplePersistentEnvExtension Entry (Array Entry) ←
  registerSimplePersistentEnvExtension {
    addEntryFn := Array.push
    addImportedFn := fun as => as.foldl (· ++ ·) #[]
  }

/-- Kinds a fact may have, in report order. -/
def kinds : List String :=
  ["characterization", "refusal", "effects", "authority", "conservation", "invariant", "property"]

private def mentions (e : Expr) (n : Name) : Bool := (e.find? (·.isConstOf n)).isSome

/-- The proposition under every `∀`/`→`, with instance and let binders removed. -/
private partial def conclusion (e : Expr) : Expr :=
  match e.consumeMData with
  | .forallE _ _ b _ => conclusion b
  | .letE _ _ _ b _ => conclusion b
  | e => e

private def isRun (e : Expr) (model : Name) : Bool :=
  e.getAppFn.isConstOf ``Iroha.Prog.run && mentions e model

private def checkFact (model : Name) (kind : String) (decl : Name) : CommandElabM Unit := do
  let env ← getEnv
  let some info := env.find? decl | throwError "unknown theorem {decl}"
  unless info matches .thmInfo _ do throwError "{decl} is not a theorem"
  let body := conclusion info.type
  unless mentions info.type model do
    throwError "{decl} does not mention the registered model {model}"
  match kind with
  | "characterization" =>
    let ok := match body.getAppFnArgs with
      | (``Iff, #[lhs, _]) => match lhs.consumeMData.getAppFnArgs with
        | (``Eq, #[_, l, r]) => isRun l model && r.getAppFn.isConstOf ``Except.ok
        | _ => false
      | _ => false
    unless ok do
      throwError "characterization {decl} must conclude `(model …).run w = .ok … ↔ …`"
  | "refusal" =>
    let ok := match body.getAppFnArgs with
      | (``Eq, #[_, l, r]) => isRun l model && r.getAppFn.isConstOf ``Except.error
      | _ => false
    unless ok do throwError "refusal {decl} must conclude `(model …).run w = .error …`"
  | "effects" =>
    unless body.getAppFn.isConstOf ``Iroha.Prog.Within && mentions body model do
      throwError "effects {decl} must conclude `(model …).Within …`"
  | _ => pure ()

/-- `isi "wire.id" / "variant" where rust := [...]; model := f; kind := [thm, ...] ...` -/
syntax isiFacts := ident " := " "[" ident,* "]"
syntax (name := isiCmd) "isi " str (" / " str)? " where"
  ppLine &"rust" " := " "[" str,* "]"
  ppLine &"model" " := " ident
  (ppLine isiFacts)* : command

@[command_elab isiCmd] def elabIsi : CommandElab := fun stx => do
  let env ← getEnv
  let some wire := stx[1].isStrLit? | throwUnsupportedSyntax
  let variant := (stx[2][1].isStrLit?).getD ""
  let rust := stx[7].getSepArgs.filterMap (·.isStrLit?)
  let model := stx[11]
  let modelName ← liftCoreM <| realizeGlobalConstNoOverloadWithInfo model
  let some modelInfo := env.find? modelName | throwError "unknown model {modelName}"
  unless (conclusion modelInfo.type).getAppFn.isConstOf ``Iroha.Prog do
    throwErrorAt model "model {modelName} must be a function into `Prog`"
  if rust.isEmpty then throwError "name at least one Rust handler"
  let mut out : Array Fact := #[]
  for f in stx[12].getArgs do
    let kind := f[0].getId.toString
    unless kinds.contains kind do
      throwErrorAt f[0] "unknown fact kind {kind}; use one of {kinds}"
    for d in f[3].getSepArgs do
      let name ← liftCoreM <| realizeGlobalConstNoOverloadWithInfo d
      checkFact modelName kind name
      out := out.push { kind, decl := name }
  unless out.any (fun f => f.kind == "characterization" || f.kind == "refusal") do
    throwError "every instruction needs a characterization or a refusal theorem"
  unless out.any (fun f => f.kind == "effects") do
    throwError "every instruction needs an effects theorem"
  if (entries.getState env).any (fun e => e.wire == wire && e.variant == variant) then
    throwError "{wire}/{variant} is already registered"
  modifyEnv fun env => entries.addEntry env
    { wire, variant, model := modelName, rust, facts := out, module := env.mainModule }

end Iroha.Catalog
