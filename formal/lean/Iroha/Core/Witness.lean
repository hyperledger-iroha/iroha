import Iroha.Core.Catalog

/-!
# Success witnesses

An exact characterization says when an instruction succeeds, but it would also hold for a model that
refuses everything. `witness` attaches to a catalog entry a theorem that exhibits a concrete
environment, authority, argument list and world in which the registered model succeeds, so that no
characterization is vacuous:

```
witness "iroha.log" := log_succeeds
witness "iroha.mint" / "Asset" := mint_succeeds
```

The theorem must be closed: it may quantify universally over data (for example the authority), but it
has no hypothesis, and it concludes that the registered model runs to `Except.ok`, possibly under
`∃` and in a conjunction. `Prog.succeeds p w = true` is an accepted conclusion; it is a Boolean, so a
concrete witness can usually be proved with `by decide +kernel`, which evaluates the model in Lean's
kernel and rests on no axiom.
-/

open Lean Elab Command Meta

namespace Iroha

/-- The program runs to completion from this world. -/
def Prog.succeeds {σ α : Type} (p : Prog σ α) (w : World σ) : Bool :=
  match p.run w with
  | .ok _ => true
  | .error _ => false

theorem Prog.succeeds_iff {σ α : Type} {p : Prog σ α} {w : World σ} :
    p.succeeds w = true ↔ ∃ a w', p.run w = .ok (a, w') := by
  unfold Prog.succeeds
  cases p.run w with
  | ok r => obtain ⟨a, w'⟩ := r; simp
  | error e => simp

namespace Catalog

/-- A success witness of one entry. -/
structure Witness where
  wire : String
  variant : String
  decl : Name
  deriving Inhabited, Repr

initialize witnesses : SimplePersistentEnvExtension Witness (Array Witness) ←
  registerSimplePersistentEnvExtension {
    addEntryFn := Array.push
    addImportedFn := fun as => as.foldl (· ++ ·) #[]
  }

private def mentions (e : Expr) (n : Name) : Bool := (e.find? (·.isConstOf n)).isSome

/-- Whether a proposition without hypotheses concludes a successful run of the model. -/
private partial def concludesRun (model : Name) (e : Expr) : MetaM Bool := do
  match e.consumeMData with
  | .forallE n d b bi =>
    if ← isProp d then return false
    withLocalDecl n bi d fun x => concludesRun model (b.instantiate1 x)
  | e =>
    match e.getAppFnArgs with
    | (``Exists, #[d, p]) =>
      if ← isProp d then return false
      withLocalDeclD `x d fun x => do concludesRun model (← whnfCore (mkApp p x))
    | (``And, #[l, r]) => return (← concludesRun model l) || (← concludesRun model r)
    | (``Eq, #[_, l, r]) =>
      if l.getAppFn.isConstOf ``Iroha.Prog.run then
        return mentions l model && r.getAppFn.isConstOf ``Except.ok
      if l.getAppFn.isConstOf ``Iroha.Prog.succeeds then
        return mentions l model && r.isConstOf ``Bool.true
      return false
    | _ => return false

/-- `witness "wire.id" / "variant" := theorem` -/
syntax (name := witnessCmd) "witness " str (" / " str)? " := " ident : command

@[command_elab witnessCmd] def elabWitness : CommandElab := fun stx => do
  let env ← getEnv
  let some wire := stx[1].isStrLit? | throwUnsupportedSyntax
  let variant := (stx[2][1].isStrLit?).getD ""
  let decl ← liftCoreM <| realizeGlobalConstNoOverloadWithInfo stx[4]
  let some entry := (entries.getState env).find? (fun e => e.wire == wire && e.variant == variant)
    | throwError "{wire}/{variant} is not a catalog entry"
  let some info := env.find? decl | throwError "unknown theorem {decl}"
  unless info matches .thmInfo _ do throwError "{decl} is not a theorem"
  unless ← liftTermElabM (concludesRun entry.model info.type) do
    throwError "witness {decl} must conclude, without hypotheses, that {entry.model} succeeds"
  if (witnesses.getState env).any (fun w => w.wire == wire && w.variant == variant) then
    throwError "{wire}/{variant} already has a witness"
  modifyEnv fun env => witnesses.addEntry env { wire, variant, decl }

end Catalog
end Iroha
