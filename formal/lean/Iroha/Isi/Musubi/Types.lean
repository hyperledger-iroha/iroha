import Iroha.Isi.Nexus.Base

/-!
# Musubi package registry: records

Identifiers, digests, versions and texts are numbers that keep their canonical order; a zero digest
is 0. Records carry exactly the fields the handlers of `smartcontracts/isi/musubi.rs` read, write or
compare. Canonical encodings, hashes and signatures are functions of `Crypto`.
-/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

/-- `scope = none` is the data space root. -/
structure PackageId where
  ds : Nat
  scope : Option Nat
  name : Nat
  deriving DecidableEq, Repr

structure ReleaseId where
  package : PackageId
  version : Nat
  deriving DecidableEq, Repr

/-- Namespace text: data space alias and optional domain segment. -/
structure Namespace where
  alias : Nat
  domain : Option Nat
  deriving DecidableEq, Repr

/-- `MusubiNamespaceBindingV1`. -/
structure Binding where
  ns : Namespace
  home : Nat
  scope : Option Nat
  generation : Nat
  deriving DecidableEq, Repr

def Binding.valid (b : Binding) : Bool := b.generation != 0 && b.scope == b.ns.domain

inductive Role where
  | owner
  | maintainer (publish yank metadata locations : Bool)
  deriving DecidableEq, Repr

/-- `validate_role`: a maintainer has at least one permission. -/
def Role.valid : Role → Bool
  | .owner => true
  | .maintainer p y m l => p || y || m || l

inductive Capability where | publish | yank | metadata | locations
  deriving DecidableEq, Repr

def Role.grants : Role → Capability → Bool
  | .owner, _ => true
  | .maintainer p _ _ _, .publish => p
  | .maintainer _ y _ _, .yank => y
  | .maintainer _ _ m _, .metadata => m
  | .maintainer _ _ _ l, .locations => l

structure Member where
  package : PackageId
  account : AccountId
  role : Role
  acceptedAt : Nat
  revision : Nat
  deriving DecidableEq

inductive InviteState where | pending | accepted | revoked | expired
  deriving DecidableEq, Repr

structure Invitation where
  id : Nat
  package : PackageId
  by_ : AccountId
  account : AccountId
  role : Role
  expected : Nat
  expires : Nat
  state : InviteState
  deriving DecidableEq

def Invitation.valid (i : Invitation) : Bool :=
  i.id != 0 && i.expected != 0 && i.expires != 0 && i.role.valid

/-- `MusubiPackageRecordV1`; revisions are governance, metadata and archive locations. -/
structure Package where
  id : PackageId
  ns : Namespace
  binding : Nat
  owners : List AccountId
  members : List AccountId
  claimedAt : Nat
  govRev : Nat
  metaRev : Nat
  locRev : Nat
  deriving DecidableEq

def maxOwners : Nat := 64
def maxMaintainers : Nat := 256
def maxMembers : Nat := 320
def maxPending : Nat := 256

def ascendingIds : List AccountId → Bool
  | a :: b :: t => decide (a.id < b.id) && ascendingIds (b :: t)
  | _ => true

/-- `MusubiPackageRecordV1::validate`. -/
def Package.valid (p : Package) : Bool :=
  p.govRev != 0 && p.metaRev != 0 && p.locRev != 0 && p.binding != 0 && p.id.scope == p.ns.domain &&
  p.claimedAt != 0 && !p.owners.isEmpty && decide (p.owners.length ≤ maxOwners) &&
  ascendingIds p.owners && !p.members.isEmpty && decide (p.members.length ≤ maxMembers) &&
  ascendingIds p.members && p.owners.all (fun a => p.members.contains a)

/-- Sorted insertion without duplicates (`push`, `sort`, `dedup`). -/
def insertId (a : AccountId) : List AccountId → List AccountId
  | [] => [a]
  | b :: t => if a.id < b.id then a :: b :: t else if a = b then b :: t else b :: insertId a t

theorem mem_insertId {a x : AccountId} : ∀ {l : List AccountId}, x ∈ insertId a l ↔ x = a ∨ x ∈ l
  | [] => by simp [insertId]
  | b :: t => by
    unfold insertId
    split
    · simp
    · split
      · rename_i h; subst h; simp
      · simp only [List.mem_cons, mem_insertId (l := t)]
        constructor
        · rintro (h | h | h)
          · exact Or.inr (Or.inl h)
          · exact Or.inl h
          · exact Or.inr (Or.inr h)
        · rintro (h | h | h)
          · exact Or.inr (Or.inl h)
          · exact Or.inl h
          · exact Or.inr (Or.inr h)

theorem insertId_ne_nil (a : AccountId) : ∀ l, insertId a l ≠ []
  | [] => by simp [insertId]
  | b :: t => by unfold insertId; split <;> (try split) <;> simp

/-- `retain(|x| x != a)`. -/
def dropId (a : AccountId) (l : List AccountId) : List AccountId := l.filter (· ≠ a)

theorem mem_dropId {a x : AccountId} {l : List AccountId} : x ∈ dropId a l ↔ x ∈ l ∧ x ≠ a := by
  simp [dropId]

inductive DirEntry where
  | accepted (m : Member)
  | pending (i : Invitation)
  deriving DecidableEq

abbrev DirKey := PackageId × AccountId × Option Nat

/-- Tables of package governance. -/
structure Gov where
  packages : Table PackageId Package
  members : Table (PackageId × AccountId) Member
  invitations : Table Nat Invitation
  directory : Table DirKey DirEntry

/-! ## Registry policy and index records -/

inductive Mode where | open_ | closed | allowlisted
  deriving DecidableEq, Repr

structure Pricing where
  revision : Nat
  len1 : Nat
  len2 : Nat
  len3 : Nat
  len4 : Nat
  len5 : Nat
  deriving DecidableEq

def Pricing.valid (p : Pricing) : Bool :=
  p.revision != 0 && p.len1 != 0 && p.len2 != 0 && p.len3 != 0 && p.len4 != 0 && p.len5 != 0

def Pricing.price (p : Pricing) (length : Nat) : Nat :=
  match length with
  | 1 => p.len1
  | 2 => p.len2
  | 3 => p.len3
  | 4 => p.len4
  | _ => p.len5

structure Policy where
  mode : Mode
  revision : Nat
  allow : List Nat
  pricing : Pricing
  deriving DecidableEq

end Iroha.Isi.Musubi
