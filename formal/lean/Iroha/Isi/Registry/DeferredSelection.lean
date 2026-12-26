import Iroha.Isi.Registry.MetadataCommon

/-! Selection validation used by deferred execution consent. The published descriptor fields
below are precisely the projections read by RootSelectionV1::check_closure and
DefinitionDescriptorV1::typed_dependencies. IDs denote content hashes in their storage order. -/

namespace Iroha.Isi.Registry.DeferredCapture

inductive Kind where
  | kernel | commitment | services | storage | implementation | interface | migration
  | event | permission | parameter | host
  deriving DecidableEq, Inhabited

inductive Descriptor where
  | kernel | commitment | event | permission | parameter | host
  /-- Published service entries have strictly increasing names. -/
  | services (entries : List (String × Nat))
  | storage (name : String)
  | interface (wire : String) (events : List Nat)
  | implementation (targets reads writes scans events permissions parameters invokes : List Nat)
      (host : Option Nat) (services : Nat)
  | migration (fromRows toRows : List Nat) (host : Option Nat) (services : Nat)
  deriving DecidableEq, Inhabited

def Descriptor.kind : Descriptor → Kind
  | .kernel => .kernel | .commitment => .commitment | .services _ => .services
  | .event => .event | .permission => .permission | .parameter => .parameter | .host => .host
  | .storage .. => .storage | .interface .. => .interface
  | .implementation .. => .implementation | .migration .. => .migration

def tagged (k : Kind) (ids : List Nat) := ids.map (k, ·)

def Descriptor.dependencies : Descriptor → List (Kind × Nat)
  | .interface _ events => tagged .event events
  | .implementation targets reads writes scans events perms params invokes hostId service =>
    tagged .interface targets ++ tagged .storage (reads ++ writes ++ scans) ++ tagged .event events ++
    tagged .permission perms ++ tagged .parameter params ++ tagged .interface invokes ++
    tagged .host hostId.toList ++ [(.services,service)]
  | .migration fromRows toRows hostId service =>
    tagged .storage (fromRows ++ toRows) ++ tagged .host hostId.toList ++ [(.services,service)]
  | _ => []

structure Binding where
  wire : String
  interface : Nat
  implementation : Nat
  deriving DecidableEq, Inhabited

inductive Mode where
  | deprecated | admissionClosed | completionOnly | disabled
  deriving DecidableEq

structure Restriction where
  id : Nat
  mode : Mode
  height : UInt64

structure Selection where
  kernel : Nat
  commitment : Nat
  services : Nat
  installed : List Nat
  active : List Nat
  binds : List Binding
  restrictions : List Restriction
  completions : List (Nat × List Nat)

abbrev Published := List (Nat × Descriptor)

def Selection.selected (s : Selection) (id : Nat) := s.installed.contains id || s.active.contains id
def Selection.retained (s : Selection) (id : Nat) :=
  s.selected id || [s.kernel,s.commitment,s.services].contains id

def ordered {α} [LT α] [DecidableLT α] (xs : List α) : Bool := decide (xs.Pairwise (· < ·))

def typed (db : Published) (id : Nat) (k : Kind) : Bool := (db.lookup id).any (·.kind == k)

def wireOf (db : Published) (id : Nat) : Option String := do
  let .interface wire _ ← db.lookup id | none
  return wire

def bindFor (s : Selection) (wire : String) := s.binds.find? (·.wire == wire)

def activeOK (s : Selection) (db : Published) (id : Nat) : Bool := Id.run do
  let some d := db.lookup id | return false
  let allowed := match d with
    | .storage _ | .kernel | .commitment | .services _ => false
    | .implementation _ _ _ _ _ _ _ _ _ svc | .migration _ _ _ svc => svc == s.services
    | _ => true
  return allowed && d.dependencies.all (fun (k,i) => typed db i k && s.retained i)

def bindingOK (s : Selection) (db : Published) (b : Binding) : Bool :=
  s.active.contains b.interface && wireOf db b.interface == some b.wire &&
  s.active.contains b.implementation &&
  match db.lookup b.implementation with
  | some (.implementation targets ..) => targets.contains b.interface
  | _ => false

/-- Trusted projections of the release constants. The selected descriptor supplies
neither the expected closure hash nor the IDs of the two keyed commitment profiles. -/
structure AxtRequirements where
  referenceHash : Nat
  keyedState : Nat
  keyedCarrier : Nat

/-- `axt_source_receipts::selected_in` on the typed, published services descriptor.
An absent service is valid and disabled. An unknown closure or a non-keyed commitment
with the service present is a selection error. -/
def receiptSelection (s : Selection) (db : Published) (axt : AxtRequirements) : Option Bool := do
  let .services entries ← db.lookup s.services | none
  match entries.lookup "iroha.runtime.axt.source_receipts.v1" with
  | none => some false
  | some hash =>
    guard (hash == axt.referenceHash)
    guard (s.commitment == axt.keyedState || s.commitment == axt.keyedCarrier)
    return true

def closureOK (s : Selection) (db : Published) (axt : AxtRequirements) : Bool := Id.run do
  let spaces := s.installed.filterMap (fun i => (db.lookup i).bind
    (fun d => match d with | .storage name => some name | _ => none))
  let wires := s.active.filterMap (wireOf db)
  return ordered s.installed && ordered s.active && ordered (s.binds.map Binding.wire) &&
    ordered (s.restrictions.map Restriction.id) && ordered (s.completions.map Prod.fst) &&
    typed db s.kernel .kernel && typed db s.commitment .commitment &&
    (receiptSelection s db axt).isSome &&
    s.installed.all (typed db · .storage) && spaces.Nodup && s.active.all (activeOK s db) &&
    wires.Nodup && s.binds.all (bindingOK s db) && wires.all (fun name => (bindFor s name).isSome) &&
    s.restrictions.all (fun entry => s.selected entry.id) && s.completions.all (fun (_,defs) =>
      ordered defs && defs.all s.retained && defs.all (fun id =>
        !s.restrictions.any (fun r => r.id == id && r.mode == .disabled)))

/-- The receipt service is optional. With the service present, the committed reference
and either keyed profile are required even for a selection with no instruction bindings. -/
theorem receipt_profile_cases :
    let service := "iroha.runtime.axt.source_receipts.v1"
    let accepts := fun (profile : Nat) (descriptor : Descriptor) =>
      closureOK ⟨0, profile, 1, [], [], [], [], []⟩
        [(0, .kernel), (1, descriptor), (profile, .commitment)] ⟨7, 2, 3⟩
    accepts 4 (.services [("other", 8)]) = true ∧
      accepts 2 (.services [(service, 7)]) = true ∧
      accepts 3 (.services [(service, 7)]) = true ∧
      accepts 4 (.services [(service, 7)]) = false ∧
      accepts 2 (.services [(service, 8)]) = false ∧
      accepts 2 .event = false := by decide

end Iroha.Isi.Registry.DeferredCapture
