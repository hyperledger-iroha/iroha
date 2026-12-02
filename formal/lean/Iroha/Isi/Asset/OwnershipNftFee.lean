import Iroha.Isi.Asset.NumericFee
import Iroha.Isi.Asset.OwnershipNft

/-! Specialize NFT admission to the same native account-creation fee as numeric receipts. -/
namespace Iroha.Isi.Asset.Ownership.Nft.Native

abbrev W := World (State Numeric.State)

def charge (actor dst : AccountId) (f : Admission.Fee) : Prog (State Numeric.State) Unit :=
  (Numeric.charge actor dst f).lift feeLens

def exec (id : Id) (actor src dst : AccountId) : Prog (State Numeric.State) Unit :=
  Nft.exec Numeric.admissionLens (charge actor dst) id actor src dst

theorem ok_iff (id actor src dst) (w w' : W) :
    (exec id actor src dst).run w = .ok ((),w') ↔
    Permitted w id actor src ∧
    w.fam.custodyByNft id = false ∧ w.fam.custody dst = false ∧ w.ledger.account src ∧
    ∃ m, admitted Numeric.admissionLens (charge actor dst) w m dst ∧
      (∃ dom, m.fam.domainOwner id.1 = some dom ∧
        (actor = src ∨ dom = actor ∨ m.authz.holds actor (perm id))) ∧
      m.ledger.account actor ∧ m.fam.ownership.owner id = some src ∧
      w' = {m with fam := after m.fam id src dst} := Nft.ok_iff ..

theorem within (id actor src dst) : (exec id actor src dst).Within Admission.effectClass :=
  Nft.within _ _ _ _ _ _ fun f => (Numeric.charge_within Admission.effectClass rfl rfl rfl actor dst f).lift feeLens

theorem authority (id actor src dst) (w w' : W) (h : (exec id actor src dst).run w = .ok ((),w')) :
    ∃ m, admitted Numeric.admissionLens (charge actor dst) w m dst ∧
      (actor = src ∨ m.fam.domainOwner id.1 = some actor ∨ m.authz.holds actor (perm id)) :=
  Nft.authority _ _ _ _ _ _ _ _ h

theorem destination_owns (id actor src dst) (w w' : W) (h : (exec id actor src dst).run w = .ok ((),w')) :
    w'.fam.ownership.owner id = some dst ∧ w'.fam.ownership.index dst id ∧ w'.fam.byDomain id :=
  Nft.destination_owns _ _ _ _ _ _ _ _ h

theorem conservation (id actor src dst) (w w' : W) (h : (exec id actor src dst).run w = .ok ((),w')) (d) :
    w'.ledger.supply d + burnedBy d ((exec id actor src dst).trace w) = w.ledger.supply d :=
  Nft.conservation _ _ _ _ _ _ (fun f => (Numeric.charge_within Admission.effectClass rfl rfl rfl actor dst f).lift feeLens)
    _ _ h d

isi "iroha.transfer" / "Nft" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/nft.rs::impl Execute for Transfer<Account, NftId, Account>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_transfer_nft(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(crate) fn ensure_nft_unreserved(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(crate) fn ensure_nft_destination_unreserved(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(super) fn ensure_receiving_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn replace_nft_owner_index("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [destination_owns]
  conservation := [conservation]

end Iroha.Isi.Asset.Ownership.Nft.Native
