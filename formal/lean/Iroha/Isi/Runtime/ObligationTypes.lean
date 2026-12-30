import Iroha.Isi.Runtime.Common

/-! Tables of the obligation registry and of permanent retirement, and the two pure walks over
published definitions: the completion closure and the definitions a selection still needs.
Walks take explicit fuel; the Rust loops stop because each definition is visited once. -/

namespace Iroha.Isi.Runtime.Obligation

inductive Level | deprecated | closed | completionOnly | disabled deriving DecidableEq

structure Restriction where
  level : Level
  start : Nat
  deriving DecidableEq

inductive DefKind
  | interface (wire : Nat) | implementation (native : Bool) | hostProfile | other
  deriving DecidableEq

/-- A published descriptor with its typed dependencies. -/
structure Def where
  kind : DefKind
  deps : List Nat
  deriving DecidableEq

structure Binding where
  wire : Nat
  interface : Nat
  implementation : Nat
  deriving DecidableEq

structure Selection where
  kernel : Nat
  commitment : Nat
  services : Nat
  storage : List Nat
  active : List Nat
  bindings : List Binding
  restrictions : List (Nat × Restriction)
  deriving DecidableEq

structure Capture where
  kernel : Nat
  commitment : Nat
  services : Nat
  hostProfiles : List Nat
  terminal : List Binding
  default_ : Option Nat
  nested : List Binding
  deriving DecidableEq

inductive Kind | escrow | pendingConsent | scheduledTrigger | migrationCursor | amx deriving DecidableEq

structure Effect where
  envelope : Nat
  wire : Nat
  performed : Bool
  deriving DecidableEq

structure Record where
  owner : AccountId
  contract : Option Nat
  kind : Kind
  createdAt : Nat
  expiresMs : Nat
  capture : Capture
  effects : List Effect
  deriving DecidableEq

/-- `ContractSubjectBinding`; `valid` is `validate_for` of its own address. -/
structure Lifecycle where
  subject : AccountId
  /-- The controlling account, or Parliament. -/
  owner : Option AccountId
  activeHash : Option Nat
  valid : Bool

structure Receipt where
  definition : Nat
  historyStarted : Nat
  lastRequired : Option Nat
  excludedAt : Nat
  floor : Nat
  receiptHeight : Nat
  deriving DecidableEq

/-- `RuntimeRetirementStateV1`. -/
structure Row where
  historyStarted : Nat
  lastRequired : Option Nat
  governedExcludedAt : Option Nat
  receipt : Option Receipt
  deriving DecidableEq

structure State where
  height : Nat
  nowMs : Nat
  /-- `runtime_selection.canonical()` and the selection the transaction executes under. -/
  canonical : Selection
  executing : Selection
  defs : Nat → Option Def
  records : AccountId → Option Record
  lifecycles : Nat → Option Lifecycle
  instances : Nat → Option Nat
  /-- `contract_subject_addresses`, pending lifecycle hooks and manifests by (contract, code hash). -/
  subjects : AccountId → Option Nat
  pendingHook : Nat → Bool
  manifests : Nat × Nat → Option (Option Nat × Option Nat)
  /-- The retirement producer service is selected, with its two storages installed. -/
  retirementService : Bool
  retirementStorage : Bool
  rows : Nat → Option Row
  /-- Definitions required by live native custody. The projection fails if an owner
  cannot be resolved, including a live economic facility without its service or storage. -/
  custody : Option (List Nat)
  /-- Startup floors in height order: height and effective time. -/
  floors : List (Nat × Nat)

/-- Static knowledge of the release and of canonical encodings. -/
structure Env where
  fuel : Nat
  /-- Host profiles this release implements under a name. -/
  named : Nat → Bool
  /-- The wire identifier of `RegisterContractRuntimeObligationV1` and the lifecycle host ABI. -/
  contractWire : Nat
  lifecycleAbi : Nat
  /-- The exact subject account of a contract address. -/
  subjectOf : Nat → AccountId
  maxDefinitions : Nat
  /-- `execution_selection` and `broken_by` of a new capture against its own selection. -/
  retained : (Nat → Option Def) → Selection → Capture → Bool

def restrictionOf (s : Selection) (d : Nat) : Option Restriction :=
  (s.restrictions.find? (fun r => r.1 == d)).map Prod.snd

/-- `blocking`: the restriction stops new work at `height`. -/
def blocking (s : Selection) (d height : Nat) : Bool :=
  (restrictionOf s d).any fun r => r.level != .deprecated && decide (r.start ≤ height)

def disabled (s : Selection) (d : Nat) : Bool :=
  s.restrictions.any fun r => r.1 == d && r.2.level == .disabled

def excluded (s : Selection) (d : Nat) : Bool := !s.active.contains d || disabled s d

def bindingOf (s : Selection) (wire : Nat) : Option Binding := s.bindings.find? (fun b => b.wire == wire)

/-- Insert into a list sorted by wire identifier. -/
def addBinding (b : Binding) (l : List Binding) : List Binding :=
  l.filter (fun x => decide (x.wire < b.wire)) ++ b :: l.filter (fun x => decide (b.wire < x.wire))

/-- The bindings the closure walk reaches; `none` when a reached definition is not published. -/
def reach (defs : Nat → Option Def) (s : Selection) :
    Nat → List Nat → List Nat → List Binding → Option (List Binding)
  | 0, [], _, acc => some acc
  | 0, _ :: _, _, _ => none
  | _ + 1, [], _, acc => some acc
  | n + 1, d :: rest, seen, acc =>
    if seen.contains d then reach defs s n rest seen acc else
    match defs d with
    | none => none
    | some f =>
      match f.kind with
      | .interface wire =>
        match bindingOf s wire with
        | some b =>
          if b.interface = d then reach defs s n (f.deps ++ b.implementation :: rest) (d :: seen) (addBinding b acc)
          else reach defs s n (f.deps ++ rest) (d :: seen) acc
        | none => reach defs s n (f.deps ++ rest) (d :: seen) acc
      | _ => reach defs s n (f.deps ++ rest) (d :: seen) acc

/-- The implementation most reached interfaces are bound to; ties go to the smaller identity. -/
def mostBound (l : List Binding) : Option Nat :=
  l.foldl (fun best b => match best with
    | none => some b.implementation
    | some d =>
      let count := fun x => (l.filter (fun y => y.implementation == x)).length
      if count d < count b.implementation ∨ (count d = count b.implementation ∧ b.implementation < d)
      then some b.implementation else best) none

def hostProfiles (defs : Nat → Option Def) (s : Selection) : List Nat :=
  s.active.filter fun d => (defs d).any fun f => f.kind == .hostProfile

/-- Seeds of the closure walk: terminal interfaces, implementations and host profiles. -/
def seeds (defs : Nat → Option Def) (s : Selection) (terminal : List Binding) : List Nat :=
  hostProfiles defs s ++ terminal.flatMap (fun b => [b.implementation, b.interface])

def terminals (s : Selection) (wires : List Nat) : List Binding := wires.filterMap (bindingOf s)

def reached (e : Env) (defs : Nat → Option Def) (s : Selection) (wires : List Nat) : Option (List Binding) :=
  reach defs s e.fuel (seeds defs s (terminals s wires)) []
    ((terminals s wires).foldl (fun acc b => addBinding b acc) [])

def nestedOf (terminal all : List Binding) : List Binding :=
  all.filter fun b => some b.implementation != mostBound all && !terminal.any (fun t => t.wire == b.wire)

/-- `CompletionCaptureV1::capture` once its checks passed. -/
def captureOf (e : Env) (defs : Nat → Option Def) (s : Selection) (wires : List Nat) : Capture :=
  let all := (reached e defs s wires).getD []
  ⟨s.kernel, s.commitment, s.services, hostProfiles defs s, terminals s wires, mostBound all,
   nestedOf (terminals s wires) all⟩

/-- The checks of `CompletionCaptureV1::capture`, in order. -/
def captureGuards (e : Env) (defs : Nat → Option Def) (s : Selection) (wires : List Nat) (height : Nat) : Guards :=
  wires.flatMap (fun w => [((bindingOf s w).isSome, .notFound),
    ((bindingOf s w).all (fun b => !blocking s b.interface height && !blocking s b.implementation height), .policy)]) ++
  [((reached e defs s wires).isSome, .notFound),
   (decide ((captureOf e defs s wires).nested.length ≤ 64), .policy)]

/-- Every definition a walk over typed dependencies reaches. -/
def depClosure (defs : Nat → Option Def) : Nat → List Nat → List Nat → Option (List Nat)
  | 0, [], seen => some seen
  | 0, _ :: _, _ => none
  | _ + 1, [], seen => some seen
  | n + 1, d :: rest, seen =>
    if seen.contains d then depClosure defs n rest seen else
    match defs d with
    | none => none
    | some f => depClosure defs n (f.deps ++ rest) (d :: seen)

/-- `CompletionCaptureV1::closure`. -/
def closure (e : Env) (defs : Nat → Option Def) (c : Capture) : Option (List Nat) :=
  depClosure defs e.fuel ([c.kernel, c.commitment, c.services] ++ c.hostProfiles ++ c.default_.toList ++
    (c.terminal ++ c.nested).flatMap (fun b => [b.interface, b.implementation])) []

/-- `is_live`. -/
def live (r : Record) (now : Nat) : Bool := decide (now < r.expiresMs) && r.effects.any (fun x => !x.performed)

end Iroha.Isi.Runtime.Obligation
