import Iroha.Isi.Account.AliasRent

/-! Registration pricing, prior absence, active reservations and the fresh SNS row. -/
namespace Iroha.Isi.Account.Alias

structure Acquisition where
  years : Nat
  hint : Option Nat

namespace Acquire

def reserved (p : Policy) (sel : Selector) (owner : AccountId) (now : Nat) : Check Unit := do
  let stem := if sel.suffix = ds then sel.label else
    (sel.label.splitOn (if sel.suffix = acct then "@" else ".")).headD sel.label
  let row := p.reservations.find? fun r =>
    r.ends.all (fun release => now < release) && (r.label == sel.label || r.label == stem)
  if let some r := row then check (r.assigned == some owner)

def pick (p : Policy) (sel : Selector) (hint : Option Nat) : Check Tier := do
  if let some id := hint then return ← Rent.tierById p sel id
  for tier in p.pricing do
    if (← need tier.regex .malformed).matches sel.label then return tier
  throw .policy

def quote (w : Rent.State) (target : Target) (owner : AccountId) (acq : Acquisition) :
    Check (Tier × Rent.Quote) := do
  let d := w.leases.directory
  let sel ← Rent.canonicalMutable w (← d.selector target)
  let p ← Policy.read w.leases sel.suffix
  check p.active
  reserved p sel owner d.now
  check ((← d.record sel).isNone) .alreadyExists
  let tier ← pick p sel acq.hint
  return (tier,← Rent.makeQuote w.leases sel p tier acq.years d.now)

def row (d : Directory) (t : Target) (owner : AccountId) (controller : Nat)
    (tier : Tier) (q : Rent.Quote) : Record :=
  { selector := q.selector
    nameHash := d.hash q.selector
    owner := owner
    controllers := [controller]
    generation := 1
    status := .active
    tier := q.tier
    registered := d.now
    expiry := q.expiry
    grace := q.grace
    redemption := q.redemption
    spaceMeta := if t.kind = .dataspace then some (some t.id) else none
    otherMetadata := []
    auction := if tier.dutch then some ⟨d.now,satTime d.now (3*86400000),
      (tier.floor.getD (tier.paymentAsset,tier.price)).1,(tier.floor.getD (tier.paymentAsset,tier.price)).2,none,none⟩ else none }

/-- Re-read the paid tier and write the registration. The native payment was built with
equal gross and net amounts from the quote and the single controller has account shape. -/
def persist (s : Rent.State) (target : Target) (owner : AccountId) (controller : Nat)
    (acq : Acquisition) (paid : Rent.Quote) : Check Rent.State := do
  let d := s.leases.directory
  let sel ← Rent.canonicalMutable s paid.selector
  let p ← Policy.read s.leases sel.suffix
  check p.active
  reserved p sel owner d.now
  check ((d.rows.find? (·.1 == d.key sel)).isNone) .alreadyExists
  let t ← pick p sel (some paid.tier)
  let q ← Rent.makeQuote s.leases sel p t acq.years d.now
  check (q.asset == paid.asset && q.amount ≤ paid.amount)
  let next := Rent.storeRecord d (row d target owner controller t q)
  return {s with leases := {s.leases with directory := next}}

end Acquire
end Iroha.Isi.Account.Alias
