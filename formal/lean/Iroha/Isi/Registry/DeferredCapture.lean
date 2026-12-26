import Iroha.Isi.Registry.DeferredSelection

/-! Collection and subsequent rechecking of a registered trigger or proposal's authorized
execution closure. Published descriptors have unique content-addressed keys. On each first
visit the traversal removes a descriptor from its finite table. This handles execution cycles
without an artificial depth bound. -/

namespace Iroha.Isi.Registry.DeferredCapture

structure Expectation where
  binds : List Binding
  definitions : List Nat
  services : Nat
  kernel : Nat
  commitment : Nat
  exactBindings : Bool
  deriving DecidableEq

def walk (s : Selection) (remaining : Published) (seen stack : List Nat) (used : List Binding) :
    Option (List Nat × List Binding) := do
  let some next := stack.find? (!seen.contains ·) | return (seen,used)
  match _hrow : remaining.find? (fun e => e.1 == next) with
  | none => none
  | some row => do
    let (stack',used') ← match row.2 with
      | .interface wire _ => do
        let b ← bindFor s wire
        if b.interface != next then none else some (b.implementation :: stack,b :: used)
      | _ => some (stack,used)
    let children := row.2.dependencies.map Prod.snd
    walk s (remaining.erase row) (next :: seen) (children.reverse ++ stack') used'
termination_by remaining.length
decreasing_by
  have hm := List.mem_of_find?_eq_some _hrow
  rw [List.length_erase_of_mem hm]
  have := List.length_pos_of_mem hm
  omega

def capture (s : Selection) (db : Published) (axt : AxtRequirements)
    (wires : List String) (opaqueBody : Bool) :
    Option Expectation := do
  guard (closureOK s db axt)
  let selected ← wires.mapM (bindFor s)
  let roots := [s.kernel,s.commitment,s.services] ++
    selected.flatMap (fun b => [b.interface,b.implementation])
  let roots := if opaqueBody then roots ++
    s.binds.flatMap (fun b => [b.interface,b.implementation]) ++
    s.active.filter (typed db · .host) else roots
  let (ids,binds) ← walk s db [] roots.reverse []
  return ⟨binds.mergeSort (fun a b => a.wire ≤ b.wire), ids.mergeSort,
    s.services,s.kernel,s.commitment,opaqueBody⟩

def captured (e : Expectation) (r : Restriction) : Bool :=
  e.definitions.contains r.id || e.binds.any (fun b => b.interface == r.id || b.implementation == r.id)

def blocked (r : Restriction) (h : UInt64) : Bool :=
  r.mode != .deprecated && h ≥ r.height

def checkAt (e : Expectation) (s : Selection) (height : UInt64) : Bool :=
  e.services == s.services && e.kernel == s.kernel && e.commitment == s.commitment &&
    ordered (e.binds.map Binding.wire) && ordered e.definitions &&
    (!e.exactBindings || e.binds.length == s.binds.length) &&
    e.definitions.all s.retained &&
    e.binds.all (fun b => bindFor s b.wire == some b) &&
    s.restrictions.all (fun r => !(captured e r && blocked r height))

structure Context where
  canonical : Selection
  executing : Selection
  published : Published
  height : UInt64
  /-- Compiled non-services descriptors, unknown profiles and unavailable catalogs have no row. -/
  compiledServices : Nat → Option (List (String × Nat))
  referenceHash : Nat
  axt : AxtRequirements

/-- Unknown profiles and mismatched service closures are errors. An absent service in a supported
profile is a valid disabled selection. -/
def enabled (c : Context) : Option Bool := do
  let services ← c.compiledServices c.canonical.services
  match services.lookup "deferred_consent" with
  | none => some false
  | some hash => if hash = c.referenceHash then some true else none

def prepare (c : Context) (wires : List (Option String)) (opaqueBody : Bool) : Option (Option Expectation) := do
  let active ← enabled c
  if !active then return none
  let ws ← wires.mapM id
  let exp ← capture c.canonical c.published c.axt ws opaqueBody
  if checkAt exp c.canonical c.height && checkAt exp c.executing c.height then return some exp
  else none

theorem no_blocking_restriction {e s h} (ok : checkAt e s h = true) {r : Restriction}
    (member : r ∈ s.restrictions) (inClosure : captured e r = true) : blocked r h = false := by
  unfold checkAt at ok
  have hs := (Bool.and_eq_true_iff.mp ok).2
  simpa [inClosure] using List.all_eq_true.mp hs r member

theorem prepared_checks_both {c ws opaqueBody e} (ok : prepare c ws opaqueBody = some (some e)) :
    checkAt e c.canonical c.height = true ∧ checkAt e c.executing c.height = true := by
  cases hen : enabled c with
  | none => simp [prepare,hen] at ok
  | some active =>
    cases active with
    | false => simp [prepare,hen] at ok
    | true =>
      cases hw : ws.mapM id with
      | none => simp [prepare,hen,hw] at ok
      | some wires =>
        cases hc : capture c.canonical c.published c.axt wires opaqueBody with
        | none => simp [prepare,hen,hw,hc] at ok
        | some exp =>
          cases hk : checkAt exp c.canonical c.height <;> cases hx : checkAt exp c.executing c.height <;>
            simp_all [prepare]

end Iroha.Isi.Registry.DeferredCapture
