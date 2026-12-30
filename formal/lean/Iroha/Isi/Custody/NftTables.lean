import Iroha.Isi.Custody.Checked

/-! The singleton Sale reservation and release paths in nft_custody.rs. NFT owner-change events
are emitted by Rust and do not participate in admission. The owner index is represented by
membership in each owner's set. Metadata is retained unchanged when ownership moves. -/

namespace Iroha.Isi.Custody.Nft

structure Id where
  domain : Nat
  name : Nat
  deriving DecidableEq, Inhabited

structure Item where
  owner : AccountId
  content : Nat
  deriving DecidableEq, Inhabited

inductive Purpose where
  | sale | gameWager | gameResource
  deriving DecidableEq, Inhabited

structure Reservation where
  version : Nat
  network : Nat
  id : Nat
  purpose : Purpose
  nft : Id
  custody : AccountId
  owner : AccountId
  metadataHash : Nat
  released : Option AccountId
  deriving DecidableEq, Inhabited

structure Offer where
  id : Nat
  nft : Id
  payment : AssetDefId
  price : Nat
  expires : UInt64
  buyer : Option AccountId
  deriving DecidableEq, Inhabited

structure Terms extends Offer where
  network : Nat
  seller : AccountId
  metadataHash : Nat
  deriving DecidableEq, Inhabited

inductive Status where
  | listed | purchased (buyer : AccountId) | cancelled
  deriving DecidableEq, Inhabited

structure Record where
  version : Nat
  terms : Terms
  offerHash : Nat
  custody : AccountId
  status : Status
  created : UInt64
  closed : Option UInt64
  deriving DecidableEq, Inhabited

structure State where
  items : Id → Option Item
  byOwner : AccountId → Id → Bool
  reservations : AccountId → Option Reservation
  byNft : Id → Option AccountId
  ownerRefs : AccountId → Option UInt32
  domainRefs : Nat → Option UInt32
  offers : Nat → Option Record

/-- Block context and the three domain-separated cryptographic operations. -/
structure Context where
  height : UInt64
  network : Nat
  custody : Nat → Nat → Id → AccountId
  hashMetadata : Nat → Nat
  commitment : Terms → Nat

def moved (s : State) (n : Id) (item : Item) (dst : AccountId) : State :=
  { s with items := put s.items n (some { item with owner := dst })
           byOwner := fun a i => if i = n ∧ a = dst then true
             else if i = n ∧ a = item.owner then false else s.byOwner a i }

/-- The singleton caller already read the item to construct its expected metadata hash. Re-reading
the same item before any mutation makes duplicate detection and the metadata comparison reflexive. -/
def reserveChecks (l : Ledger) (s : State) (n : Id) (item : Item) (owner custody : AccountId) :
    Prog State Unit := do
  require (l.account owner) .notFound
  expectNone (s.reservations owner) .policy
  expectNone (s.byNft n) .policy
  require (item.owner == owner) .unauthorized
  require ((s.reservations custody).isNone && !l.account custody) .alreadyExists
  require ((s.ownerRefs owner).getD 0 < UInt32.ofNat (2^32-1)) .arithmetic
  require ((s.domainRefs n.domain).getD 0 < UInt32.ofNat (2^32-1)) .arithmetic

def CanReserve (l : Ledger) (s : State) (n : Id) (item : Item) (owner custody : AccountId) : Prop :=
  l.account owner = true ∧ s.reservations owner = none ∧ s.byNft n = none ∧ item.owner = owner ∧
  s.reservations custody = none ∧ l.account custody = false ∧
  (s.ownerRefs owner).getD 0 < UInt32.ofNat (2^32-1) ∧
  (s.domainRefs n.domain).getD 0 < UInt32.ofNat (2^32-1)

theorem reserveChecks_ok {l s n item owner custody} {w w' : World State} {u : Unit} :
    (reserveChecks l s n item owner custody).run w = .ok (u,w') ↔
       CanReserve l s n item owner custody ∧ w' = w := by
  isi_ok [reserveChecks, CanReserve, Option.isNone_iff_eq_none]

theorem reserveChecks_within {c : Effects} {l s n item owner custody} :
    (reserveChecks l s n item owner custody).Within c := by unfold reserveChecks; effects

def reserve (s : State) (r : Reservation) (item : Item) : State :=
  { (moved s r.nft item r.custody) with
      reservations := put s.reservations r.custody (some r)
      byNft := put s.byNft r.nft (some r.custody)
      ownerRefs := put s.ownerRefs r.owner (some ((s.ownerRefs r.owner).getD 0 + 1))
      domainRefs := put s.domainRefs r.nft.domain (some ((s.domainRefs r.nft.domain).getD 0 + 1)) }

structure Release where
  reservation : Reservation
  item : Item

def releaseFields (net id : Nat) (n : Id) (c : AccountId) (item : Item) (r : Reservation)
    (hashMetadata : Nat → Nat) : Bool :=
  r.version == 1 && r.network == net && r.id == id && r.purpose == .sale &&
  r.nft == n && r.released.isNone && r.custody == c && item.owner == c &&
  hashMetadata item.content == r.metadataHash

def prepareRelease (ctx : Context) (id : Nat) (n : Id) (dst : AccountId) :
    Prog State Release := do
  let w ← view
  require (w.ledger.account dst) .notFound
  expectNone (w.fam.reservations dst) .policy
  let c ← expect (w.fam.byNft n) .notFound
  let r ← expect (w.fam.reservations c) .notFound
  let item ← expect (w.fam.items n) .notFound
  require (releaseFields ctx.network id n c item r ctx.hashMetadata) .policy
  require ((w.fam.ownerRefs r.owner).getD 0 > 0) .arithmetic
  require ((w.fam.domainRefs n.domain).getD 0 > 0) .arithmetic
  pure ⟨r,item⟩

def CanRelease (ctx : Context) (id : Nat) (n : Id) (dst : AccountId)
    (w : World State) (p : Release) : Prop :=
  w.ledger.account dst = true ∧ w.fam.reservations dst = none ∧
  ∃ c r item, w.fam.byNft n = some c ∧ w.fam.reservations c = some r ∧
    w.fam.items n = some item ∧ releaseFields ctx.network id n c item r ctx.hashMetadata = true ∧
    0 < (w.fam.ownerRefs r.owner).getD 0 ∧ 0 < (w.fam.domainRefs n.domain).getD 0 ∧ p = ⟨r,item⟩

theorem prepareRelease_ok {ctx id n dst p} {w w' : World State} :
    (prepareRelease ctx id n dst).run w = .ok (p,w') ↔ CanRelease ctx id n dst w p ∧ w' = w := by
  isi_ok [prepareRelease, CanRelease]
  grind

theorem prepareRelease_within {c : Effects} {ctx id n dst} :
    (prepareRelease ctx id n dst).Within c := by unfold prepareRelease; effects

def decRef (v : Option UInt32) : Option UInt32 :=
  let count := v.getD 0 - 1
  if count = 0 then none else some count

def release (s : State) (p : Release) (dst : AccountId) : State :=
  let r := p.reservation
  { (moved s r.nft p.item dst) with
      byNft := put s.byNft r.nft none
      ownerRefs := put s.ownerRefs r.owner (decRef (s.ownerRefs r.owner))
      domainRefs := put s.domainRefs r.nft.domain (decRef (s.domainRefs r.nft.domain))
      reservations := put s.reservations r.custody (some {r with released := some dst}) }

end Iroha.Isi.Custody.Nft
