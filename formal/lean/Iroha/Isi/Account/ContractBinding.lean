import Iroha.Core.Catalog

/-! Validated lookup shared by the three direct contract ownership operations.
Addresses and digest values are interned; zero represents the all-zero digest. -/
namespace Iroha.Isi.Account.Contract

inductive Owner where
  | account (id : AccountId)
  | parliament
  deriving DecidableEq, Repr

inductive Origin where
  | direct (deployer : AccountId)
  | parliament (proposer : AccountId) (proposal attempt : Nat)
  deriving DecidableEq, Repr

structure Hold where
  incident : Nat
  proposal : Nat
  attempt : Nat
  reason : String
  imposed : Nat
  expires : Nat
  deriving DecidableEq, Repr

/-- Rust `char::is_whitespace` uses the Unicode White_Space property. -/
def blankChar (c : Char) : Bool :=
  let n := c.toNat
  (9 ≤ n && n ≤ 13) || (0x2000 ≤ n && n ≤ 0x200a) ||
    [32, 0x85, 0xa0, 0x1680, 0x2028, 0x2029, 0x202f, 0x205f, 0x3000].contains n

def Hold.valid (h : Hold) : Bool :=
  h.incident != 0 && h.proposal != 0 && h.attempt != 0 && !h.reason.toList.all blankChar &&
    h.imposed != 0 && h.imposed < h.expires && h.expires - h.imposed ≤ 3600

structure Lifecycle where
  version : Nat
  origin : Origin
  owner : Owner
  pending : Option Owner
  delegated : Bool
  active : Option Nat
  retained : Option Nat
  revision : Nat
  hold : Option Hold
  deriving DecidableEq, Repr

def Lifecycle.valid (l : Lifecycle) : Bool :=
  l.version == 1 && l.revision != 0 && (l.active.isNone || l.active == l.retained) &&
    l.pending != some l.owner && (l.owner != .parliament || !l.delegated) &&
    (match l.origin with
     | .direct _ => true
     | .parliament _ proposal attempt => proposal != 0 && attempt != 0) &&
    l.hold.all Hold.valid

structure Binding where
  subject : AccountId
  lifecycle : Lifecycle
  deriving DecidableEq, Repr

structure State where
  bindings : Nat → Option Binding
  instances : Nat → Option Nat
  /-- `ContractAddress::subject_id` derives the protocol account from the address literal. -/
  subjectId : Nat → AccountId

def checked (addr revision : Nat) : Prog State Binding := do
  let w ← view
  let b ← expect (w.fam.bindings addr) .notFound
  require (b.subject == w.fam.subjectId addr) .policy
  require b.lifecycle.valid .policy
  require (w.ledger.account b.subject) .notFound
  require (b.lifecycle.active == w.fam.instances addr) .policy
  require (b.lifecycle.revision == revision) .policy
  pure b

def Checks (w : World State) (addr revision : Nat) (b : Binding) : Prop :=
  w.fam.bindings addr = some b ∧ b.subject = w.fam.subjectId addr ∧ b.lifecycle.valid = true ∧
  w.ledger.account b.subject = true ∧ b.lifecycle.active = w.fam.instances addr ∧
  b.lifecycle.revision = revision

theorem checked_ok (addr rev : Nat) (b : Binding) (w w' : World State) :
    (checked addr rev).run w = .ok (b,w') ↔ Checks w addr rev b ∧ w' = w := by
  isi_ok [checked, Checks]
  constructor
  · rintro ⟨b', he, hs, hv, ha, hi, hr, rfl, rfl⟩
    exact ⟨he, hs, hv, ha, hi, hr, rfl⟩
  · rintro ⟨he, hs, hv, ha, hi, hr, rfl⟩
    exact ⟨b, he, hs, hv, ha, hi, hr, rfl, rfl⟩

theorem checked_within {c : Effects} (addr rev : Nat) : (checked addr rev).Within c := by
  unfold checked
  effects

def write (s : State) (addr : Nat) (b : Binding) : State :=
  {s with bindings := fun k => if k = addr then some b else s.bindings k}

end Iroha.Isi.Account.Contract
