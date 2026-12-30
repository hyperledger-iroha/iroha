import Iroha.Isi.Registry.LifecycleDomainLabels
import Iroha.Isi.Registry.PermissionTables

/-! Domain permission, endorsement and NFT removal before the quantity loop.
Domain matching uses both qualified name components. The inverse endorsement index and the
full endorsement table scan are unioned. NFT ids come from the physical domain partition.
The NftDeleted data events are omitted from the world projection. -/
namespace Iroha.Isi.Registry.LifecycleDomainObjects
open Metadata (put)
open LifecycleDomainLabels (Domain)
open Permissions (Tables)

structure Nft where
  domain : Domain
  name : String
  deriving DecidableEq

inductive Target where
  | domain (d : Domain)
  | alias (name : Option String) (space : String)
  | dataSpace (id : Nat)
  | defn (d : AssetDefId)
  | asset (k : AssetKey)
  | daily (d : AssetDefId) (domainName : String) (space : Nat)
  | nft (n : Nft)
  | other

abbrev Decode := Perm → Option Target

def nftNames : List String := ["CanUnregisterNft","CanTransferNft","CanModifyNftMetadata"]
def aliasNames : List String := ["CanResolveAccountAlias","CanDelegateAccountAliasResolution",
  "CanManageAccountAlias","CanManageAssetDefinitionAlias"]

def associated (dec : Decode) (domain : Domain) (space : Option Nat) (ds : List AssetDefId)
    (p : Perm) : Bool :=
  match dec p with
  | some (.domain d) =>
    d == domain && (aliasNames ++ ["CanUnregisterDomain","CanModifyDomainMetadata","CanRegisterAccount",
      "CanPublishSpaceDirectoryManifestForAccountDomain","CanRegisterNft"]).contains p.name
  | some (.alias name s) => aliasNames.contains p.name && name == some domain.1 && s == domain.2
  | some (.defn d) => ds.contains d && ["CanUnregisterAssetDefinition","CanModifyAssetDefinitionMetadata",
    "CanManageKagemushaWallet","CanManageAssetDefinitionConfidentialPolicy","CanMintAssetWithDefinition",
    "CanBurnAssetWithDefinition","CanTransferAssetWithDefinition","CanModifyAssetMetadataWithDefinition",
    "CanMintAssetToAccount","CanSetAssetTransferAvailability","CanSetAssetHoldingLimit"].contains p.name
  | some (.daily d name s) => p.name == "CanSetAssetTransferDailyLimit" &&
      (ds.contains d || (space == some s && name == domain.1))
  | some (.asset k) => ds.contains k.definition &&
      ["CanBurnAsset","CanTransferAsset","CanModifyAssetMetadata","CanExecuteSettlement"].contains p.name
  | some (.nft n) => nftNames.contains p.name && n.domain == domain
  | _ => false

def nftAssociated (dec : Decode) (n : Nft) (p : Perm) : Bool :=
  match dec p with | some (.nft m) => nftNames.contains p.name && m == n | _ => false

structure State where
  decode : Decode
  perms : Tables
  space : String → Option Nat
  policies : Domain → Option String
  byDomain : Domain → Option (List Nat)
  endorsements : Nat → Option (Domain × String)
  /-- Keys of the persisted endorsements table, used independently of the reverse index. -/
  endorsementKeys : List Nat
  nfts : Nft → Option (AccountId × String)
  nftKeys : List Nft
  ownerNfts : AccountId → Nft → Bool
  domainNfts : Domain → Nft → Bool

def filtered (z : Authz) (erase : Perm → Bool) : Authz :=
  {z with direct := fun a => (z.direct a).filter (!erase ·),
          rolePerms := fun r => (z.rolePerms r).map (List.filter (!erase ·))}

def pruned (t : Tables) (z : Authz) (erase : Perm → Bool) : Tables :=
  let changed := fun a => (z.direct a).any erase
  let roleChanged := fun r => (z.rolePerms r).any (·.any erase)
  let image := filtered z erase
  let dirty := t.dirty (fun a => changed a || (z.roles a).any roleChanged)
  {dirty with directRow := fun a => t.directRow a && !(changed a && (image.direct a).isEmpty),
              epoch := fun r p => if roleChanged r && !(image.rolePerms r).any (·.contains p)
                then none else t.epoch r p}

def clean (w : World State) (erase : Perm → Bool) : World State :=
  {w with authz := filtered w.authz erase, fam := {w.fam with perms := pruned w.fam.perms w.authz erase}}

def eraseEndorsements (s : State) (d : Domain) : State :=
  let dropped := (s.byDomain d).getD [] ++ s.endorsementKeys.filter
    (fun k => (s.endorsements k).any (·.1 == d))
  {s with policies := put s.policies d none, byDomain := put s.byDomain d none,
          endorsementKeys := s.endorsementKeys.filter (!dropped.contains ·),
          endorsements := fun h => if dropped.contains h then none else s.endorsements h}

def eraseNft (w : World State) (n : Nft) : World State :=
  let w := clean w (nftAssociated w.fam.decode n)
  let s := w.fam
  let owner := (s.nfts n).map Prod.fst
  let image := {s with
    nfts := put s.nfts n none, nftKeys := s.nftKeys.filter (· != n),
    ownerNfts := owner.elim s.ownerNfts (fun o => put s.ownerNfts o (put (s.ownerNfts o) n false)),
    domainNfts := if owner.isSome then put s.domainNfts n.domain (put (s.domainNfts n.domain) n false)
                  else s.domainNfts}
  {w with fam := image}

def after (w : World State) (d : Domain) (ds : List AssetDefId) : World State :=
  let nfts := w.fam.nftKeys.filter (fun n => n.domain == d && (w.fam.nfts n).isSome)
  let w := clean w (associated w.fam.decode d (w.fam.space d.2) ds)
  nfts.foldl eraseNft {w with fam := eraseEndorsements w.fam d}

def phase (d : Domain) (ds : List AssetDefId) : Prog State Unit := do
  let w ← view
  let v := after w d ds
  setAuthz v.authz
  setFam v.fam

theorem fold_frame (ns : List Nft) (w : World State) : (ns.foldl eraseNft w).ledger = w.ledger := by
  induction ns generalizing w with
  | nil => rfl
  | cons n ns ih => exact ih _

theorem phase_ok (d ds) (w v : World State) : (phase d ds).run w = .ok ((),v) ↔ v = after w d ds := by
  have le : (after w d ds).ledger = w.ledger := fold_frame .. 
  isi_ok [phase]
  cases v
  cases h : after w d ds
  simp_all

theorem phase_within (d ds) : (phase d ds).Within {fam := true,authz := true} := by unfold phase; effects

theorem filtered_holds (z : Authz) (erase : Perm → Bool) (a : AccountId) (p : Perm) :
    (filtered z erase).holds a p = true ↔ z.holds a p = true ∧ erase p = false := by
  simp only [Authz.holds, filtered, Bool.or_eq_true, List.contains_iff_mem, List.mem_filter,
    List.any_eq_true, Bool.not_eq_true']
  constructor
  · rintro (⟨hp,h⟩ | ⟨r,hr,hs⟩)
    · exact ⟨Or.inl hp,h⟩
    · cases e : z.rolePerms r with
      | none => simp [e] at hs
      | some ps =>
        simp [e] at hs
        exact ⟨Or.inr ⟨r,hr,by simpa [e] using hs.1⟩, hs.2⟩
  · rintro ⟨hp,h⟩
    rcases hp with acc | ⟨r,hr,hp⟩
    · exact Or.inl ⟨acc,h⟩
    · refine Or.inr ⟨r,hr,?_⟩
      cases e : z.rolePerms r <;> simp_all

theorem fold_holds (ns : List Nft) (w : World State) (a : AccountId) (p : Perm) :
    (ns.foldl eraseNft w).authz.holds a p = true ↔
    w.authz.holds a p = true ∧ ∀ n ∈ ns, nftAssociated w.fam.decode n p = false := by
  induction ns generalizing w with
  | nil => simp
  | cons n ns ih =>
    change ((ns.foldl eraseNft (eraseNft w n)).authz.holds a p = true) ↔ _
    rw [ih]
    change ((filtered w.authz (nftAssociated w.fam.decode n)).holds a p = true ∧ _) ↔ _
    rw [filtered_holds]
    simp [and_assoc,eraseNft,clean]

theorem exact_permissions {w v d ds} (h : (phase d ds).run w = .ok ((),v)) (a : AccountId) (p : Perm) :
    v.authz.holds a p = true ↔
    (w.authz.holds a p = true ∧ associated w.fam.decode d (w.fam.space d.2) ds p = false) ∧
    ∀ n ∈ w.fam.nftKeys, n.domain = d → (w.fam.nfts n).isSome = true → nftAssociated w.fam.decode n p = false := by
  have hv := (phase_ok ..).1 h
  subst v
  unfold after
  rw [fold_holds]
  change ((filtered w.authz _).holds a p = true ∧ _) ↔ _
  rw [filtered_holds]
  simp [eraseEndorsements,clean,List.mem_filter,and_imp]

end Iroha.Isi.Registry.LifecycleDomainObjects
