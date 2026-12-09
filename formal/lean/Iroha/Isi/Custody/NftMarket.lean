import Iroha.Isi.Custody.NftTables

/-! Listing and cancellation, including custody account registration, reference counters and the
permanent sale record. The inclusive last purchase height is exclusive for public cancellation. -/

namespace Iroha.Isi.Custody.Nft

def validTerms (ctx : Context) (o : Offer) (seller : AccountId) : Bool :=
  o.price != 0 && ctx.height < o.expires &&
    o.expires.toNat ≤ min (2^64-1) (ctx.height.toNat + 1000000) && o.buyer != some seller

def paymentSpec (w : World State) (o : Offer) : Prog State Unit := do
  let sp ← expect (w.ledger.spec o.payment) .notFound
  require (sp.admits o.price) .spec

def reservation (ctx : Context) (o : Offer) (seller : AccountId) (item : Item) : Reservation :=
  ⟨1,ctx.network,o.id,.sale,o.nft,ctx.custody ctx.network o.id o.nft,seller,
    ctx.hashMetadata item.content,none⟩

def newRecord (ctx : Context) (o : Offer) (r : Reservation) : Record :=
  let terms : Terms := ⟨o,ctx.network,r.owner,r.metadataHash⟩
  ⟨1,terms,ctx.commitment terms,r.custody,.listed,ctx.height,none⟩

def listed (ctx : Context) (o : Offer) (seller : AccountId) (s : State) (item : Item) : State :=
  let r := reservation ctx o seller item
  { (reserve s r item) with offers := put s.offers o.id (some (newRecord ctx o r)) }

def listOffer (ctx : Context) (seller : AccountId) (o : Offer) : Prog State Unit := do
  let w ← view
  expectNone (w.fam.offers o.id) .alreadyExists
  require (validTerms ctx o seller) .policy
  paymentSpec w o
  require (o.buyer.all w.ledger.account) .notFound
  let item ← expect (w.fam.items o.nft) .notFound
  let c := ctx.custody ctx.network o.id o.nft
  reserveChecks w.ledger w.fam o.nft item seller c
  ledger (.account c true)
  setFam (listed ctx o seller w.fam item)

def CanList (ctx : Context) (seller : AccountId) (o : Offer) (w : World State) (item : Item) : Prop :=
  w.fam.offers o.id = none ∧ validTerms ctx o seller = true ∧
    (∃ sp, w.ledger.spec o.payment = some sp ∧ sp.admits o.price = true) ∧
    o.buyer.all w.ledger.account = true ∧ w.fam.items o.nft = some item ∧
    CanReserve w.ledger w.fam o.nft item seller (ctx.custody ctx.network o.id o.nft)

def afterList (ctx : Context) (seller : AccountId) (o : Offer) (w : World State) (i : Item) : World State :=
  let c := ctx.custody ctx.network o.id o.nft
  { w with ledger := { w.ledger with account := fun a => if a = c then true else w.ledger.account a }
           fam := listed ctx o seller w.fam i }

theorem list_ok (ctx seller o) (w w' : World State) :
    (listOffer ctx seller o).run w = .ok ((),w') ↔
      ∃ i, CanList ctx seller o w i ∧ w' = afterList ctx seller o w i := by
  isi_ok [listOffer, paymentSpec, reserveChecks_ok, CanList, afterList, LedgerEvent.apply, Except.ok.injEq]
  grind

theorem list_within (ctx seller o) : (listOffer ctx seller o).Within {fam := true, registers := true} := by
  unfold listOffer paymentSpec
  effects [reserveChecks_within]

theorem list_authority {ctx seller o w w'} (h : (listOffer ctx seller o).run w = .ok ((),w')) :
    ∃ i, w.fam.items o.nft = some i ∧ i.owner = seller := by
  obtain ⟨i,⟨_,_,_,_,hi,_,_,_,ho,_⟩,_⟩ := (list_ok ..).1 h
  exact ⟨i,hi,ho⟩

theorem list_reserved {ctx seller o w w'} (h : (listOffer ctx seller o).run w = .ok ((),w')) :
    ∃ i, w.fam.items o.nft = some i ∧
       w'.fam.items o.nft = some {i with owner := ctx.custody ctx.network o.id o.nft} ∧
       w'.fam.byNft o.nft = some (ctx.custody ctx.network o.id o.nft) := by
  obtain ⟨i,⟨_,_,_,_,hi,_⟩,rfl⟩ := (list_ok ..).1 h
  exact ⟨i,hi, by simp [afterList, listed, reserve, reservation, moved],
    by simp [afterList, listed, reserve, reservation]⟩

def canCancel (ctx : Context) (who : AccountId) (expected : Nat) (r : Record) : Bool :=
  r.status == .listed && r.offerHash == expected && r.terms.network == ctx.network &&
    (who == r.terms.seller || ctx.height > r.terms.expires)

def close (s : State) (id : Nat) (r : Record) (p : Release) (dst : AccountId)
    (st : Status) (height : UInt64) : State :=
  { (release s p dst) with offers := put s.offers id (some {r with status := st, closed := some height}) }

def cancel (ctx : Context) (who : AccountId) (id expected : Nat) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.offers id) .notFound
  require (canCancel ctx who expected r) .policy
  let p ← prepareRelease ctx id r.terms.nft r.terms.seller
  setFam (close w.fam id r p r.terms.seller .cancelled ctx.height)

theorem cancel_ok (ctx who id expected) (w w' : World State) :
    (cancel ctx who id expected).run w = .ok ((),w') ↔
      ∃ r, w.fam.offers id = some r ∧ canCancel ctx who expected r = true ∧
      ∃ p, CanRelease ctx id r.terms.nft r.terms.seller w p ∧
        w' = {w with fam := close w.fam id r p r.terms.seller .cancelled ctx.height} := by
  isi_ok [cancel, prepareRelease_ok]

theorem cancel_within (ctx who id expected) : (cancel ctx who id expected).Within Effects.tables := by
  unfold cancel; effects [prepareRelease_within]

theorem cancel_authority {ctx who id expected w w'} (h : (cancel ctx who id expected).run w = .ok ((),w')) :
    ∃ r, w.fam.offers id = some r ∧ (who = r.terms.seller ∨ r.terms.expires < ctx.height) := by
  obtain ⟨r,hr,hg,_⟩ := (cancel_ok ..).1 h
  exact ⟨r,hr,by simpa [canCancel] using ((Bool.and_eq_true _ _).mp hg).2⟩

theorem cancel_final {ctx who id expected w w'} (h : (cancel ctx who id expected).run w = .ok ((),w')) :
    ∃ r, w'.fam.offers id = some r ∧ r.status = .cancelled := by
  obtain ⟨r,_,_,p,_,rfl⟩ := (cancel_ok ..).1 h
  exact ⟨{ r with status := .cancelled, closed := some ctx.height }, by simp [close], rfl⟩

isi "iroha.instruction.v1::nft_market::OfferNftV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/nft_market.rs::impl Execute for OfferNftV1",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn reserve_nft_v1(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn prepare_nft_reservations_v1(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::impl PreparedNftReservationsV1 {",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn ensure_nft_destination_unreserved(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn ensure_nft_unreserved(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn nft_custody_account_v1(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn moved(",
    "crates/iroha_core/src/state.rs::fn replace_nft_owner_index(",
    "crates/iroha_core/src/state.rs::fn numeric_spec_for(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn assert_numeric_spec_with(",
    "crates/iroha_data_model/src/nft_market.rs::pub fn commitment(&self)"]
  model := listOffer
  characterization := [list_ok]
  effects := [list_within]
  authority := [list_authority]
  invariant := [list_reserved]

isi "iroha.instruction.v1::nft_market::CancelNftOfferV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/nft_market.rs::impl Execute for CancelNftOfferV1",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn prepare_nft_release_v1(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::impl PreparedNftReleaseV1 {",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn ensure_nft_destination_unreserved(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn moved(",
    "crates/iroha_core/src/state.rs::fn replace_nft_owner_index("]
  model := cancel
  characterization := [cancel_ok]
  effects := [cancel_within]
  authority := [cancel_authority]
  invariant := [cancel_final]

end Iroha.Isi.Custody.Nft
