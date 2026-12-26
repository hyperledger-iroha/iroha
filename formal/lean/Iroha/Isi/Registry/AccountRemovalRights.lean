import Iroha.Isi.Registry.PermissionTables
import Iroha.Isi.Registry.MetadataCommon

/-! Direct and inherited rights in account teardown. Typed decoders return the named fields
of the canonical payload (including the contract subject and both settlement parties). This is
the permission projection after the account's triggers and NFTs have been enumerated. -/
namespace Iroha.Isi.Registry.AccountRemovalRights
open Metadata

structure Decoders where
  /-- Per named permission, decode its target account, sponsor, authority, asset holder or
  contract subject. Malformed payloads fail the typed TryFrom in the Rust helper. -/
  accountField : String → Perm → Option AccountId
  settlement : Perm → Option (AccountId × AccountId)
  trigger : Perm → Option Nat
  nft : Perm → Option Nat

def names := ["CanManageFeeSponsorProgram","CanEnrollFeeSponsorProgram","CanMintAssetToAccount",
  "CanBurnAsset","CanTransferAsset","CanModifyAssetMetadata","CanUnregisterAccount",
  "CanModifyAccountMetadata","CanReplaceAccountController","CanReadAccountData","CanRegisterTrigger",
  "CanRegisterGlobalDataTrigger","CanInvokeContractEntrypoint","CanSetAssetTransferAvailability",
  "CanSetAssetHoldingLimit","CanPrepareAmx"]

def associated (dec : Decoders) (a : AccountId) (p : Perm) : Bool :=
  (names.contains p.name && dec.accountField p.name p == some a) ||
    (p.name == "CanExecuteSettlement" && (dec.settlement p).any (fun (source,owner) => source == a || owner == a))

def objects (dec : Decoders) (triggers nfts : List Nat) (p : Perm) :=
  (["CanUnregisterTrigger","CanModifyTrigger","CanExecuteTrigger","CanModifyTriggerMetadata"].contains p.name &&
    (dec.trigger p).any triggers.contains) ||
  (["CanUnregisterNft","CanTransferNft","CanModifyNftMetadata"].contains p.name && (dec.nft p).any nfts.contains)

/-- Union of sequential deletion predicates. The account's direct row and every role
assignment of that account are separately erased. Role definitions themselves survive. -/
def remove (dec : Decoders) (a : AccountId) (ts ns : List Nat) (z : Authz) : Authz :=
  let keep := fun p => !(associated dec a p || objects dec ts ns p)
  {direct := fun b => if b = a then [] else (z.direct b).filter keep
   roles := fun b => if b = a then [] else z.roles b
   rolePerms := fun r => (z.rolePerms r).map (List.filter keep)}

theorem exact_rights (dec a ts ns z b p) :
    (remove dec a ts ns z).holds b p = true ↔ b ≠ a ∧ z.holds b p = true ∧
      associated dec a p = false ∧ objects dec ts ns p = false := by
  by_cases hb : b = a
  · simp [remove,Authz.holds,hb]
  simp only [remove,Authz.holds,hb,if_false,List.contains_iff_mem,Bool.or_eq_true,
    List.mem_filter,Bool.not_eq_true',Bool.or_eq_false_iff,List.any_eq_true]
  have role (r : RoleId) :
      (match (z.rolePerms r).map (List.filter (fun p => !(associated dec a p || objects dec ts ns p))) with
        | some ps => ps.contains p | none => false) = true ↔
      (match z.rolePerms r with | some ps => ps.contains p | none => false) = true ∧
        associated dec a p = false ∧ objects dec ts ns p = false := by
    cases z.rolePerms r <;> simp
  constructor
  · rintro (⟨hd, hn, ho⟩ | ⟨r,hm,hp⟩)
    · exact ⟨hb,Or.inl hd,hn,ho⟩
    · obtain ⟨hp,hn,ho⟩ := (role r).1 hp
      exact ⟨hb,Or.inr ⟨r,hm,hp⟩,hn,ho⟩
  · rintro ⟨_,hd | ⟨r,hm,hp⟩,hn,ho⟩
    · exact Or.inl ⟨hd,hn,ho⟩
    · exact Or.inr ⟨r,hm,(role r).2 ⟨hp,hn,ho⟩⟩

theorem no_new_rights (dec a ts ns z b p) (h : (remove dec a ts ns z).holds b p = true) :
    z.holds b p = true := ((exact_rights ..).1 h).2.1

theorem role_presence (dec a ts ns z r) :
    ((remove dec a ts ns z).rolePerms r).isSome = (z.rolePerms r).isSome := by simp [remove]

end Iroha.Isi.Registry.AccountRemovalRights
