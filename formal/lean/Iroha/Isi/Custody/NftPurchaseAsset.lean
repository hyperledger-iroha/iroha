import Iroha.Isi.Custody.NftBacking
import Iroha.Isi.Custody.Joined

/-! BuyNftV1 calls the same ordinary transfer as Transfer<Asset, Quantity, Account>. This
composition retains its complete asset-model successor and then applies the prepared release.
It inherits the numeric model's prepared/live balance alignment and decoded-state assumptions. -/
namespace Iroha.Isi.Custody.Nft.Market
open Joined (localLens assetLens sub merge)
abbrev Full := Joined.State Nft.State

def exec (ctx : Context) (buyer : AccountId) (terms : Terms) : Prog Full Unit := do
  let w ← view
  let r ← expect (w.fam.localTables.offers terms.id) .notFound
  require (canBuy ctx buyer terms r) .policy
  let p ← (prepareRelease ctx terms.id terms.nft buyer).lift localLens
  (Asset.Numeric.Transfer.exec buyer ⟨buyer,terms.payment,.global⟩ terms.seller terms.price).lift assetLens
  modifyFam fun s => {s with localTables := close s.localTables r.terms.id r p buyer (.purchased buyer) ctx.height}

def Purchase (ctx : Context) (a : AccountId) (t : Terms) (w v : World Full) : Prop :=
  ∃ r, w.fam.localTables.offers t.id = some r ∧ canBuy ctx a t r = true ∧
    ∃ p, CanRelease ctx t.id t.nft a (sub localLens w) p ∧
    ∃ n, Asset.Numeric.Transfer.Transition a ⟨a,t.payment,.global⟩ t.seller t.price (sub assetLens w) n ∧
      v = ⟨n.ledger,n.authz,⟨close w.fam.localTables r.terms.id r p a (.purchased a) ctx.height,n.fam⟩⟩

theorem ok (ctx a t w v) : (exec ctx a t).run w = .ok ((),v) ↔ Purchase ctx a t w v := by
  isi_ok [exec, Purchase, Joined.lift_ok, prepareRelease_ok, Asset.Numeric.Transfer.ok,
    sub,merge,localLens,assetLens]
  constructor
  · rintro ⟨r,hr,hc,p,hp,⟨⟩,m,⟨n,hn,rfl⟩,rfl⟩
    exact ⟨r,hr,hc,p,hp,n,(Asset.Numeric.Transfer.ok ..).1 hn,rfl⟩
  · rintro ⟨r,hr,hc,p,hp,n,hn,rfl⟩
    exact ⟨r,hr,hc,p,hp,(),_,⟨n,(Asset.Numeric.Transfer.ok ..).2 hn,rfl⟩,rfl⟩

theorem within (ctx a t) : (exec ctx a t).Within Asset.Numeric.transferClass := by
  unfold exec
  effects [Prog.Within.lift localLens prepareRelease_within, Prog.Within.lift assetLens (Asset.Numeric.Transfer.within ..)]

theorem authority {ctx a t w v} (h : (exec ctx a t).run w = .ok ((),v)) :
    t.seller ≠ a ∧ (∀ chosen, t.buyer = some chosen → chosen = a) ∧
    ∃ r, w.fam.localTables.offers t.id = some r ∧ r.status = .listed ∧ r.terms = t := by
  obtain ⟨r,hr,hg,_⟩ := (ok ..).1 h
  simp [canBuy] at hg
  exact ⟨Ne.symm hg.1.2,fun x hx => by simpa [hx] using hg.2, r,hr,hg.1.1.1.1.1.1,hg.1.1.1.1.1.2⟩

/-- The entire asset overlay, including any admission fee and maintenance, commits with the NFT. -/
theorem payment_delivery {ctx a t w v} (h : (exec ctx a t).run w = .ok ((),v)) :
    ∃ n, (Asset.Numeric.Transfer.exec a ⟨a,t.payment,.global⟩ t.seller t.price).run (sub assetLens w) =
      .ok ((),n) ∧ v.ledger = n.ledger ∧ v.fam.numeric = n.fam ∧
      (∃ i, v.fam.localTables.items t.nft = some i ∧ i.owner = a) ∧
      (∃ row, v.fam.localTables.offers t.id = some row ∧ row.status = .purchased a) := by
  obtain ⟨r,_,hg,p,⟨_,_,c,res,i,_,_,_,hr,_,_,rfl⟩,n,ht,rfl⟩ := (ok ..).1 h
  simp [releaseFields] at hr
  have hn : res.nft = t.nft := by grind
  simp [canBuy] at hg
  have he : r.terms = t := hg.1.1.1.1.1.2
  refine ⟨n,(Asset.Numeric.Transfer.ok ..).2 ht,rfl,rfl,
     ⟨{i with owner := a},by simp [close,release,moved,hn],rfl⟩,⟨{r with status := .purchased a, closed := some ctx.height},?_,rfl⟩⟩
  simp [close,he]

theorem conservation {ctx a t w v} (h : (exec ctx a t).run w = .ok ((),v)) (d : AssetDefId) :
    let pay := Asset.Numeric.Transfer.exec a ⟨a,t.payment,.global⟩ t.seller t.price
    v.ledger.supply d + burnedBy d (pay.trace (sub assetLens w)) = w.ledger.supply d := by
  obtain ⟨n,hn,hl,_,_⟩ := payment_delivery h
  rw [hl]; exact Asset.Numeric.Transfer.conservation _ _ _ _ _ _ hn d

theorem atomic {ctx a t w e} (h : (exec ctx a t).run w = .error e) :
    Tx.apply [exec ctx a t] w = w := Tx.fail_anywhere (pre := []) (post := []) rfl h

end Iroha.Isi.Custody.Nft.Market
