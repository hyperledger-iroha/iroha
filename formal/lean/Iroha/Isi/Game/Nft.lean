import Iroha.Isi.Game.Money

/-! Shared native NFT custody (`prepare_nft_reservations_v1`, `prepare_nft_releases_v1` and their
infallible applications). Every NFT of a set is preflighted before any write; cumulative owner and
domain reference counts are checked on the complete set. Owner-change events are not state. -/

namespace Iroha.Isi.Game
variable {A : Type}

/-- `moved`: ownership and the owner index change together. -/
def NftTables.move (t : NftTables) (n : NftId) (item : NftItem) (dst : AccountId) : NftTables :=
  { t with
    items := put t.items n (some { item with owner := dst })
    byOwner := fun a i => if i = n ∧ a = dst then true
      else if i = n ∧ a = item.owner then false else t.byOwner a i }

/-- One record of a prepared reservation set. -/
def reservation (ctx : Ctx A) (rid : Nat) (p : NftPurpose) (owner : AccountId)
    (x : NftId × Nat) : NftRecord :=
  ⟨1, ctx.network, rid, p, x.1, ctx.crypto.nftCustody ctx.network rid p x.1, owner, x.2, none⟩

def reserveGuards (ctx : Ctx A) (l : Ledger) (t : NftTables) (owner : AccountId) (rid : Nat)
    (p : NftPurpose) (xs : List (NftId × Nat)) : Guards :=
  [ (decide (xs.length ≤ 160), .policy),
    (l.account owner, .notFound),
    ((t.records owner).isNone, .policy),
    (decide (xs.map (·.1)).Nodup, .policy),
    (xs.all (fun x => (t.byNft x.1).isNone && (t.items x.1).any (fun i =>
      i.owner == owner && ctx.crypto.metadataHash i.content == x.2)), .policy),
    (xs.all (fun x => let c := ctx.crypto.nftCustody ctx.network rid p x.1
      (t.records c).isNone && !l.account c), .alreadyExists),
    (decide (t.ownerRefs owner + xs.length ≤ u32Max), .arithmetic),
    (xs.all (fun x => decide (t.domainRefs x.1.domain +
      (xs.filter fun y => y.1.domain == x.1.domain).length ≤ u32Max)), .arithmetic) ]

/-- Apply one reservation record. -/
def NftTables.reserve (t : NftTables) (r : NftRecord) : NftTables :=
  match t.items r.nft with
  | none => t
  | some i =>
    { t.move r.nft i r.custody with
      records := put t.records r.custody (some r)
      byNft := put t.byNft r.nft (some r.custody)
      ownerRefs := put t.ownerRefs r.owner (t.ownerRefs r.owner + 1)
      domainRefs := put t.domainRefs r.nft.domain (t.domainRefs r.nft.domain + 1) }

def NftTables.reserveAll (t : NftTables) (rs : List NftRecord) : NftTables :=
  rs.foldl NftTables.reserve t

/-- The custody accounts a reservation set creates. -/
def custodyAccounts (rs : List NftRecord) : List LedgerEvent :=
  rs.map fun r => .account r.custody true

/-- One requested release. -/
structure Release where
  purpose : NftPurpose
  nft : NftId
  dst : AccountId
  deriving DecidableEq

/-- The record and item a release binds, when both are stored. -/
def NftTables.held (t : NftTables) (n : NftId) : Option (AccountId × NftRecord × NftItem) :=
  (t.byNft n).bind fun c => (t.records c).bind fun r => (t.items n).map fun i => (c, r, i)

def releaseOk (ctx : Ctx A) (l : Ledger) (t : NftTables) (rid : Nat) (x : Release) : Bool :=
  l.account x.dst && (t.records x.dst).isNone &&
  (t.held x.nft).any fun ⟨c, r, i⟩ =>
    r.version == 1 && r.network == ctx.network && r.reservation == rid && r.purpose == x.purpose &&
    r.nft == x.nft && r.released.isNone && r.custody == c && i.owner == c &&
    ctx.crypto.metadataHash i.content == r.metadata

def releaseOwner (t : NftTables) (x : Release) : Option AccountId :=
  (t.held x.nft).map fun h => h.2.1.owner

def releaseGuards (ctx : Ctx A) (l : Ledger) (t : NftTables) (rid : Nat) (xs : List Release) :
    Guards :=
  [ (decide (xs.length ≤ 160), .policy),
    (decide (xs.map (·.nft)).Nodup, .policy),
    (xs.all (releaseOk ctx l t rid), .policy),
    (xs.all (fun x => (releaseOwner t x).all fun o =>
      decide ((xs.filter fun y => releaseOwner t y == some o).length ≤ t.ownerRefs o)), .arithmetic),
    (xs.all (fun x => decide ((xs.filter fun y => y.nft.domain == x.nft.domain).length ≤
      t.domainRefs x.nft.domain)), .arithmetic) ]

/-- Apply one release. -/
def NftTables.release (t : NftTables) (x : Release) : NftTables :=
  match t.held x.nft with
  | none => t
  | some (_, r, i) =>
    { t.move x.nft i x.dst with
      byNft := put t.byNft x.nft none
      ownerRefs := put t.ownerRefs r.owner (t.ownerRefs r.owner - 1)
      domainRefs := put t.domainRefs x.nft.domain (t.domainRefs x.nft.domain - 1)
      records := put t.records r.custody (some { r with released := some x.dst }) }

def NftTables.releaseAll (t : NftTables) (xs : List Release) : NftTables :=
  xs.foldl NftTables.release t

/-! Facts used by the family. -/

theorem reserve_items_other {t : NftTables} {r : NftRecord} {n : NftId} (h : n ≠ r.nft) :
    (t.reserve r).items n = t.items n ∧ (t.reserve r).byNft n = t.byNft n := by
  unfold NftTables.reserve
  split
  · exact ⟨rfl, rfl⟩
  · exact ⟨by simp [NftTables.move, put_other _ _ h], by simp [put_other _ _ h]⟩

/-- A reserved NFT is owned by its custody account and indexed there. -/
theorem reserve_holds {t : NftTables} {r : NftRecord} {i : NftItem} (h : t.items r.nft = some i) :
    (t.reserve r).items r.nft = some { i with owner := r.custody } ∧
    (t.reserve r).byNft r.nft = some r.custody ∧
    (t.reserve r).records r.custody = some r ∧
    (t.reserve r).byOwner r.custody r.nft = true := by
  unfold NftTables.reserve
  simp [h, NftTables.move]

/-- A released NFT belongs to its recipient and is no longer reserved; its record is closed. -/
theorem release_holds {t : NftTables} {x : Release} {c : AccountId} {r : NftRecord} {i : NftItem}
    (h : t.held x.nft = some (c, r, i)) :
    (t.release x).items x.nft = some { i with owner := x.dst } ∧
    (t.release x).byNft x.nft = none ∧
    (t.release x).records r.custody = some { r with released := some x.dst } := by
  unfold NftTables.release
  simp [h, NftTables.move]

/-- A closed custody record can never be released again. -/
theorem release_once {ctx : Ctx A} {l : Ledger} {t : NftTables} {rid : Nat} {x y : Release}
    {c : AccountId} {r : NftRecord} {i : NftItem} (h : t.held x.nft = some (c, r, i))
    (hy : y.nft = x.nft) : releaseOk ctx l (t.release x) rid y = false := by
  have := (release_holds h).2.1
  unfold releaseOk NftTables.held
  rw [hy, this]
  simp

end Iroha.Isi.Game
