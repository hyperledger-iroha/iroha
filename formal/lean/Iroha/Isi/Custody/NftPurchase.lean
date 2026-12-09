import Iroha.Isi.Custody.NftMarket
import Iroha.Isi.Custody.Movement

/-! Buyer admission and release on the successful payment overlay. This version uses the
balance projection in Movement. Its purchase is not registered as a complete Rust payment. -/

namespace Iroha.Isi.Custody.Nft

def canBuy (ctx : Context) (buyer : AccountId) (terms : Terms) (r : Record) : Bool :=
  r.status == .listed && r.terms == terms && r.offerHash == ctx.commitment terms &&
    terms.network == ctx.network && ctx.height ≤ terms.expires && buyer != terms.seller &&
    terms.buyer.all (· == buyer)

def buy (k : Kernel) (ctx : Context) (buyer : AccountId) (terms : Terms) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.offers terms.id) .notFound
  require (canBuy ctx buyer terms r) .policy
  let p ← prepareRelease ctx terms.id terms.nft buyer
  kernelMove k "user" terms.payment buyer terms.seller terms.price
  modifyFam fun s => close s r.terms.id r p buyer (.purchased buyer) ctx.height

def Payment (k : Kernel) (terms : Terms) (buyer : AccountId) (l l' : Ledger) : Prop :=
  terms.price ≠ 0 ∧ ∃ a b, k.route terms.payment buyer terms.seller = some (a,b) ∧
    k.admits "user" ⟨buyer,terms.payment,a⟩ ⟨terms.seller,terms.payment,b⟩ terms.price = true ∧
    l.move ⟨buyer,terms.payment,a⟩ ⟨terms.seller,terms.payment,b⟩ terms.price = .ok l'

theorem buy_ok (k ctx buyer terms) (w w' : World State) :
    (buy k ctx buyer terms).run w = .ok ((),w') ↔
      ∃ r, w.fam.offers terms.id = some r ∧ canBuy ctx buyer terms r = true ∧
        ∃ p l, CanRelease ctx terms.id terms.nft buyer w p ∧ Payment k terms buyer w.ledger l ∧
          w' = {w with ledger := l, fam := close w.fam r.terms.id r p buyer (.purchased buyer) ctx.height} := by
  isi_ok [buy, prepareRelease_ok, kernelMove_ok_iff, Payment]
  grind

theorem buy_within (k ctx buyer terms) : (buy k ctx buyer terms).Within Effects.transfers := by
  unfold buy; effects [prepareRelease_within, kernelMove_within rfl]

theorem buy_authority {k ctx buyer terms w w'} (h : (buy k ctx buyer terms).run w = .ok ((),w')) :
    buyer ≠ terms.seller ∧ ∀ a, terms.buyer = some a → a = buyer := by
  obtain ⟨_,_,hg,_⟩ := (buy_ok ..).1 h
  simp [canBuy] at hg
  exact ⟨hg.1.2,fun a ha => by simpa [ha] using hg.2⟩

theorem buy_delivers_and_pays {k ctx buyer terms w w'} (h : (buy k ctx buyer terms).run w = .ok ((),w')) :
    (∃ i, w'.fam.items terms.nft = some i ∧ i.owner = buyer) ∧
    ∃ a b, k.route terms.payment buyer terms.seller = some (a,b) ∧
      let src : AssetKey := ⟨buyer,terms.payment,a⟩
      let dst : AssetKey := ⟨terms.seller,terms.payment,b⟩
      w'.ledger.amount src + terms.price = w.ledger.amount src ∧
      w'.ledger.amount dst = w.ledger.amount dst + terms.price := by
  have hne := (buy_authority h).1
  obtain ⟨r,_,_,p,l,⟨_,_,c,res,item,_,_,_,hr,_,_,rfl⟩,⟨_,a,b,hab,_,hm⟩,rfl⟩ := (buy_ok ..).1 h
  simp [releaseFields] at hr
  have hn : res.nft = terms.nft := by grind
  constructor
  · exact ⟨{item with owner := buyer}, by simp [close, release, moved, hn], rfl⟩
  · obtain ⟨_,hle,_,_,_,_,_,_,ham⟩ := Ledger.move_ok hm
    refine ⟨a,b,hab,?_,?_⟩
    · simp [ham, hne]; omega
    · simp [ham, hne, Ne.symm hne]

inductive Step : World State → World State → Prop where
  | offer (h : (listOffer ctx a o).run w = .ok ((),v)) : Step w v
  | purchase (h : (buy k ctx a terms).run w = .ok ((),v)) : Step w v
  | withdraw (h : (cancel ctx a offerId digest).run w = .ok ((),v)) : Step w v

theorem terminal_step {w v : World State} {id r} (hr : w.fam.offers id = some r)
    (ht : r.status ≠ .listed) (hs : Step w v) : v.fam.offers id = some r := by
  cases hs with
  | offer h =>
    obtain ⟨i,⟨hn,_,_,_,_,_⟩,rfl⟩ := (list_ok ..).1 h
    simp [afterList, listed, put]; grind
  | purchase h =>
    obtain ⟨s,ho,hg,p,l,_,_,rfl⟩ := (buy_ok ..).1 h
    simp [canBuy] at hg
    simp [close, put]; grind
  | withdraw h =>
    obtain ⟨s,ho,hg,p,_,rfl⟩ := (cancel_ok ..).1 h
    simp [canCancel] at hg
    simp [close, put]; grind

inductive Reach (w : World State) : World State → Prop where
  | refl : Reach w w
  | next : Reach w v → Step v t → Reach w t

/-- Once an offer is terminal its entire row is immutable, including its closing height. -/
theorem terminal_reachable {w v : World State} {id r} (hr : w.fam.offers id = some r)
    (ht : r.status ≠ .listed) (h : Reach w v) : v.fam.offers id = some r := by
  induction h with
  | refl => exact hr
  | next _ s ih => exact terminal_step ih ht s

end Iroha.Isi.Custody.Nft
