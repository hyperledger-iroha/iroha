import Iroha.Isi.Custody.EscrowTypes

/-! UID membership and beneficial holdings used on both sides of conditional funding.
Optional inner values represent the result of canonical decoding. Member and index
lists are the corresponding ordered BTreeSet traversals. -/
namespace Iroha.Isi.Custody.Escrow

structure UidBinding where
  definition : AssetDefId
  account : AccountId
  uid : Nat

structure UidPolicy where
  definition : AssetDefId
  uid : Nat
  revision : Nat
  members : List AccountId
  limit : Option Nat

structure UidTables where
  bindings : AssetDefId → AccountId → Option (Option UidBinding)
  policies : AssetDefId → Nat → Option (Option UidPolicy)

def memberPolicy (u : UidTables) (d : AssetDefId) (a : AccountId) : Option (Option UidPolicy) := do
  let some bytes := u.bindings d a | return none
  let b ← bytes
  guard (b.definition == d && b.account == a && b.uid != 0)
  let pp ← u.policies d b.uid
  let p ← pp
  guard (p.uid != 0 && p.revision != 0 && !p.members.isEmpty)
  guard (p.definition == d && p.uid == b.uid)
  guard (p.members.contains a)
  return some p

def holdings (t : Tables) (l : Ledger) (p : UidPolicy) : Option Nat := do
  let mut total := 0
  for a in p.members do
    total ← checkedAdd total (l.amount ⟨a,p.definition,.global⟩)
    for id in t.sellerIndex a do
      let r ← t.rows id
      if r.definition == p.definition && r.remaining != 0 then
        total ← checkedAdd total (l.amount ⟨r.custody,p.definition,.global⟩)
  return total

def ceiling (u : UidTables) (t : Tables) (l : Ledger) (r : Row) : Option (Option Nat) := do
  let some p ← memberPolicy u r.definition r.seller | return none
  let some lim := p.limit | return none
  return some (max lim (← holdings t l p))

def checkOpening (u : UidTables) (t : Tables) (l : Ledger) (r : Row) (c : Option Nat) : Bool :=
  (do
    let some p ← memberPolicy u r.definition r.seller | return ()
    let some lim := c | return ()
    let total ← checkedAdd (← holdings t l p) r.amount
    guard (total ≤ lim) : Option Unit).isSome

end Iroha.Isi.Custody.Escrow
