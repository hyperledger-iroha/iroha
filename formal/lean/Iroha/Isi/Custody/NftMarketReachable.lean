import Iroha.Isi.Custody.NftPurchaseAsset

/-! Backing, exclusivity and immutable closed rows across all three market handlers, including
purchases that commit the full numeric transfer overlay. -/
namespace Iroha.Isi.Custody.Nft.Market
open Joined (localLens merge sub)

inductive Step : World Full → World Full → Prop where
  | offer (h : ((listOffer ctx seller o).lift localLens).run w = .ok ((),v)) : Step w v
  | purchase (h : (exec ctx a t).run w = .ok ((),v)) : Step w v
  | withdraw (h : ((cancel ctx a offerId commitment).lift localLens).run w = .ok ((),v)) : Step w v

inductive Reach (w : World Full) : World Full → Prop where
  | refl : Reach w w
  | next : Reach w v → Step v t → Reach w t

theorem backed_step {w v} (h : Step w v) (hb : Backed w.fam.localTables) : Backed v.fam.localTables := by
  cases h with
  | offer h =>
    obtain ⟨m,hm,rfl⟩ := Joined.lift_ok.1 h
    exact list_backed hm hb
  | withdraw h =>
    obtain ⟨m,hm,rfl⟩ := Joined.lift_ok.1 h
    exact Nft.step_backed (.withdraw hm) hb
  | purchase h =>
    obtain ⟨r,_,hg,p,hc,n,_,rfl⟩ := (ok ..).1 h
    simp [canBuy] at hg
    have he : r.terms = _ := hg.1.1.1.1.1.2
    dsimp only
    rw [he]
    exact close_backed hc (by intro he; cases he) hb

theorem terminal_step {w v id r} (hr : w.fam.localTables.offers id = some r) (ht : r.status ≠ .listed)
    (h : Step w v) : v.fam.localTables.offers id = some r := by
  cases h with
  | offer h =>
    obtain ⟨m,hm,rfl⟩ := Joined.lift_ok.1 h
    exact Nft.terminal_step hr ht (.offer hm)
  | withdraw h =>
    obtain ⟨m,hm,rfl⟩ := Joined.lift_ok.1 h
    exact Nft.terminal_step hr ht (.withdraw hm)
  | purchase h =>
    obtain ⟨s,hrow,hg,p,_,n,_,rfl⟩ := (ok ..).1 h
    simp [canBuy] at hg
    simp [close,put]; grind

theorem backed_reachable {w v} (h : Reach w v) (hb : Backed w.fam.localTables) : Backed v.fam.localTables := by
  induction h with
  | refl => exact hb
  | next _ hs ih => exact backed_step hs ih

theorem terminal_reachable {w v id r} (hr : w.fam.localTables.offers id = some r) (ht : r.status ≠ .listed)
    (h : Reach w v) : v.fam.localTables.offers id = some r := by
  induction h with
  | refl => exact hr
  | next _ hs ih => exact terminal_step ih ht hs

theorem purchase_backed {ctx a t w v} (h : (exec ctx a t).run w = .ok ((),v))
    (hb : Backed w.fam.localTables) : Backed v.fam.localTables := backed_step (.purchase h) hb

-- This registration inherits the shared Transfer model's decoded-state and balance-alignment
-- assumptions. MaintenanceAlignment states a necessary condition on this representation.
isi "iroha.instruction.v1::nft_market::BuyNftV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/nft_market.rs::impl Execute for BuyNftV1",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn prepare_nft_release_v1(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::impl PreparedNftReleaseV1 {",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn ensure_nft_destination_unreserved(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::fn moved(",
    "crates/iroha_core/src/state.rs::fn replace_nft_owner_index(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for Transfer<Asset, Quantity, Account>"]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation,payment_delivery]
  invariant := [purchase_backed]
  property := [atomic]

end Iroha.Isi.Custody.Nft.Market
