import Iroha.Isi.Custody.NftPurchase

/-! In every market-only history, each open sale has its own retained reservation, NFT and owner
index membership. Distinct open sales cannot both be backed by the same NFT. -/
namespace Iroha.Isi.Custody.Nft

structure Held (s : State) (id : Nat) (r : Record) : Prop where
  identity : r.terms.id = id
  reservation : ∃ res, s.reservations r.custody = some res ∧ res.id = id ∧ res.released = none ∧
    res.nft = r.terms.nft ∧ res.custody = r.custody ∧ res.metadataHash = r.terms.metadataHash
  activeIndex : s.byNft r.terms.nft = some r.custody
  owned : ∃ i, s.items r.terms.nft = some i ∧ i.owner = r.custody
  indexed : s.byOwner r.custody r.terms.nft = true

def Backed (s : State) : Prop :=
  ∀ id r, s.offers id = some r → r.status = .listed → Held s id r

private theorem held_new (ctx seller o s i) :
    Held (listed ctx o seller s i) o.id (newRecord ctx o (reservation ctx o seller i)) := by
  constructor
  · rfl
  · exact ⟨_, by simp [listed,reserve,newRecord], rfl,rfl,rfl,rfl,rfl⟩
  · simp [listed,reserve,newRecord,reservation]
  · exact ⟨{i with owner := ctx.custody ctx.network o.id o.nft}, by simp [listed,reserve,moved,newRecord,reservation],rfl⟩
  · simp [listed,reserve,moved,newRecord,reservation]

private theorem held_list_frame {ctx seller o i w id r}
    (g : CanList ctx seller o w i) (h : Held w.fam id r) :
    Held (listed ctx o seller w.fam i) id r := by
  obtain ⟨_,_,_,_,_,_,_,hn,_,hc,_⟩ := g
  have neNft : r.terms.nft ≠ o.nft := by have := h.activeIndex; grind
  obtain ⟨res,hr,hi,hrl,hnt,hcu,hm⟩ := h.reservation
  have neCustody : r.custody ≠ ctx.custody ctx.network o.id o.nft := by grind
  obtain ⟨item,hit,how⟩ := h.owned
  exact ⟨h.identity,⟨res,by simpa [listed,reserve,reservation,neCustody] using hr,hi,hrl,hnt,hcu,hm⟩,
    by simpa [listed,reserve,reservation,neNft] using h.activeIndex,
    ⟨item,by simpa [listed,reserve,moved,reservation,neNft] using hit,how⟩,
    by simpa [listed,reserve,moved,reservation,neNft] using h.indexed⟩

theorem list_backed {ctx seller o w w'} (g : (listOffer ctx seller o).run w = .ok ((),w')) (hb : Backed w.fam) :
    Backed w'.fam := by
  obtain ⟨i,hc,rfl⟩ := (list_ok ..).1 g
  intro id r hr hs
  change put w.fam.offers o.id _ id = some r at hr
  by_cases he : id = o.id
  · subst id; simp only [put_at, Option.some.injEq] at hr; subst r; exact held_new ..
  · rw [put_other _ he] at hr
    exact held_list_frame hc (hb id r hr hs)

theorem close_backed {ctx k n dst w p r status}
    (h : CanRelease ctx k n dst w p) (hne : status ≠ .listed) (hb : Backed w.fam) :
    Backed (close w.fam k r p dst status ctx.height) := by
  obtain ⟨_,_,c,res,item,hc,hr,_,hfields,_,_,rfl⟩ := h
  simp [releaseFields] at hfields
  have h1 : res.id = k := by grind
  have h2 : res.custody = c := by grind
  have h3 : res.nft = n := by grind
  intro id old hold hst
  change put w.fam.offers k _ id = some old at hold
  by_cases he : id = k
  · subst id; rw [put_at, Option.some.injEq] at hold; subst old; contradiction
  rw [put_other _ he] at hold
  have active := hb id old hold hst
  obtain ⟨prior,hpr,hi,hrel,hn,hcu,hm⟩ := active.reservation
  have otherCustody : old.custody ≠ res.custody := by grind
  have otherNft : old.terms.nft ≠ res.nft := by have := active.activeIndex; grind
  obtain ⟨it,hit,how⟩ := active.owned
  exact ⟨active.identity,⟨prior,by simpa [close,release,otherCustody] using hpr,hi,hrel,hn,hcu,hm⟩,
    by simpa [close,release,otherNft] using active.activeIndex,
    ⟨it,by simpa [close,release,moved,otherNft] using hit,how⟩,
    by simpa [close,release,moved,otherNft] using active.indexed⟩

theorem step_backed {w t} (s : Step w t) (hb : Backed w.fam) : Backed t.fam := by
  cases s with
  | offer h => exact list_backed h hb
  | purchase h =>
    obtain ⟨r,_,hg,p,l,hc,_,rfl⟩ := (buy_ok ..).1 h
    simp [canBuy] at hg
    have he : r.terms = _ := hg.1.1.1.1.1.2
    rw [he]
    exact close_backed hc (by intro h; cases h) hb
  | withdraw h =>
    obtain ⟨r,_,_,p,hc,rfl⟩ := (cancel_ok ..).1 h
    exact close_backed hc (by intro h; cases h) hb

theorem reachable_backed {w t} (h : Reach w t) (hb : Backed w.fam) : Backed t.fam := by
  induction h with
  | refl => exact hb
  | next _ step ih => exact step_backed step ih

theorem open_offers_exclusive {s : State} {i j a b} (h : Backed s)
    (ha : s.offers i = some a) (hb : s.offers j = some b) (oa : a.status = .listed) (ob : b.status = .listed)
    (same : a.terms.nft = b.terms.nft) : i = j := by
  have aHeld := h i a ha oa
  have bHeld := h j b hb ob
  have := aHeld.activeIndex
  have := bHeld.activeIndex
  obtain ⟨ra,hra,hai,_⟩ := aHeld.reservation
  obtain ⟨rb,hrb,hbi,_⟩ := bHeld.reservation
  grind

end Iroha.Isi.Custody.Nft
