import Iroha.Isi.Asset.StakingCustody

/-! Native UID state. Rows represent canonical decoder outcomes at typed, hashed paths.
Payload identities remain independent of the lookup key and are checked on read. -/

namespace Iroha.Isi.Asset.Uid

inductive Cell (α : Type) where
  | absent
  | malformed
  | stored (value : α)
  deriving DecidableEq

def readRow (row : Cell α) (matchesKey : α → Bool) : Except Err (Option α) :=
  match row with
  | .absent => .ok none
  | .malformed => .error .malformed
  | .stored r => if matchesKey r then .ok (some r) else .error .policy

def put [DecidableEq κ] (table : κ → α) (k : κ) (v : α) : κ → α :=
  fun x => if x = k then v else table x

def ensure (b : Bool) (e : Err := .policy) : Except Err Unit :=
  if b then .ok () else .error e

def liftCheck (r : Except Err α) : Prog σ α :=
  match r with
  | .ok x => pure x
  | .error e => fail e

theorem liftCheck_ok {r : Except Err α} {w w' : World σ} {a : α} :
    (liftCheck r).run w = .ok (a, w') ↔ r = .ok a ∧ w' = w := by
  cases r <;> simp [liftCheck, eq_comm]

theorem liftCheck_within (r : Except Err α) (c : Effects) : (liftCheck (σ := σ) r).Within c := by
  cases r <;> first | exact Prog.Within.pure _ | exact Prog.Within.fail _

inductive Calendar where | utc | jerusalem deriving DecidableEq

/-- The decoded BTreeSet is enumerated once in canonical order. -/
structure Policy where
  definition : AssetDefId
  uid : Nat
  revision : UInt64
  members : List AccountId
  ordered : members.Pairwise (fun a b => a.id < b.id)
  holding : Option Nat
  calendar : Calendar
  spend : Option Nat
  outgoing : Option Nat
  deriving DecidableEq

def Policy.shape (p : Policy) := p.uid != 0 && p.revision != 0 && !p.members.isEmpty

structure Binding where
  definition : AssetDefId
  account : AccountId
  uid : Nat
  deriving DecidableEq

/-- FI and system registrations have the same four observable fields and separate tables. -/
structure Institution where
  definition : AssetDefId
  account : AccountId
  revision : UInt64
  enabled : Bool
  deriving DecidableEq

structure Address where
  /-- Exact canonical contract address identity. -/
  id : Nat
  deriving DecidableEq

structure Reader where
  definition : AssetDefId
  controller : Address
  revision : UInt64
  enabled : Bool
  deriving DecidableEq

structure Enrollment where
  definition : AssetDefId
  height : UInt64
  deriving DecidableEq

structure Escrow where
  definition : AssetDefId
  custody : AccountId
  seller : AccountId
  remaining : Nat

structure State where
  owner : AssetDefId → AccountId
  global : AssetDefId → Bool
  policies : AssetDefId × Nat → Cell Policy
  bindings : AssetDefId × AccountId → Cell Binding
  institutions : AssetDefId × AccountId → Cell Institution
  systems : AssetDefId × AccountId → Cell Institution
  readers : AssetDefId × AccountId → Cell Reader
  enrollments : AssetDefId → Cell Enrollment
  escrows : List Escrow
  staking : StakingCustody
  /-- Keys from the actual ordered asset_entries_by_definition_iter, before its quantity filter. -/
  assetKeys : AssetDefId → List AssetKey
  contractInstances : Address → Bool
  contractSubjects : AccountId → Option Address
  /-- Canonical address-to-subject derivation. -/
  subject : Address → AccountId
  height : UInt64
  encPolicy : Policy → Bool
  encBinding : Binding → Bool
  encSystem : Institution → Bool
  encReader : Reader → Bool
  encEnrollment : Enrollment → Bool

def policy (s : State) (d : AssetDefId) (u : Nat) :=
  readRow (s.policies (d, u)) (fun v => v.shape && v.definition == d && v.uid == u)

def binding (s : State) (d : AssetDefId) (a : AccountId) :=
  readRow (s.bindings (d, a)) (fun v => v.definition == d && v.account == a && v.uid != 0)

def institution (table : AssetDefId × AccountId → Cell Institution) (d : AssetDefId) (a : AccountId) :=
  readRow (table (d, a)) (fun v => v.definition == d && v.account == a && v.revision != 0)

def reader (s : State) (d : AssetDefId) (c : Address) :=
  readRow (s.readers (d, s.subject c))
    (fun v => v.definition == d && v.controller == c && v.revision != 0)

def enrollment (s : State) (d : AssetDefId) :=
  readRow (s.enrollments d) (fun v => v.definition == d && v.height != 0)

def memberPolicy (s : State) (d : AssetDefId) (a : AccountId) : Except Err (Option Policy) := do
  let some b ← binding s d a | return none
  let some p ← policy s d b.uid | throw .policy
  ensure (p.members.contains a)
  return some p

/-- A retained disabled institution counts as a beneficial category in reconciliation. -/
def beneficial (s : State) (d : AssetDefId) (a : AccountId) : Except Err (Option Bool) := do
  let p ← memberPolicy s d a
  let fi ← institution s.institutions d a
  let sys ← institution s.systems d a
  ensure (p.isSome.toNat + fi.isSome.toNat + sys.isSome.toNat ≤ 1)
  return (p.map (fun _ => true)).or ((fi.or sys).map Institution.enabled)

def activeBeneficial (s : State) (k : AssetKey) : Except Err Unit := do
  if (← enrollment s k.definition).isNone then return
  ensure (k.scope == .global)
  ensure ((← beneficial s k.definition k.account) == some true)

def nextRevision (old : Option UInt64) (n : UInt64) : Bool :=
  (old.map UInt64.toNat).getD 0 + 1 == n.toNat

/-- The exact Global definition owner check shared by reader, system and activation. -/
def checkOwner (d : AssetDefId) (a : AccountId) : Prog State Unit := do
  let w ← view
  let _ ← expect (w.ledger.spec d) .notFound
  require (w.fam.owner d == a && w.fam.global d) .unauthorized

theorem checkOwner_ok {d : AssetDefId} {a : AccountId} {w w' : World State} {u : Unit} :
    (checkOwner d a).run w = .ok (u, w') ↔
      (w.ledger.spec d).isSome ∧ w.fam.owner d = a ∧ w.fam.global d ∧ w' = w := by
  cases h : w.ledger.spec d <;> isi_ok [checkOwner, h] <;> simp

theorem checkOwner_within (d : AssetDefId) (a : AccountId) (c : Effects) :
    (checkOwner d a).Within c := by unfold checkOwner; effects

end Iroha.Isi.Asset.Uid
