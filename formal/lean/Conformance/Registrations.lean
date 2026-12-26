import Conformance.Vector
import Iroha.Isi.Registry.LifecycleDefinitionCatalog

/-! Registration and retirement of accounts, domains, NFTs and domain-owned asset definitions.
Account 0 owns the domain, account 1 owns its two definitions, and account 2 holds one balance
and one NFT. Unrelated balances, NFTs, metadata and permissions make cleanup observable. -/
namespace Iroha.Conformance.Registrations
open Iroha Iroha.Conformance

def base : Setup where
  accounts := [0, 1, 2, 4]
  definitions := [{ id := 10, owner := 1 }, { id := 11, owner := 1 }]
  balances := [⟨2,10,5 * whole⟩, ⟨4,11,3 * whole⟩]
  metadata := [⟨2,10,"memo","7"⟩, ⟨4,11,"frame","true"⟩]
  nfts := [⟨5,2⟩, ⟨6,4⟩]
  nftContent := [(5,"note","3"), (6,"frame","true")]
  registry := {entries := [⟨.domain,0,"region","7"⟩, ⟨.account,2,"tier","5"⟩,
    ⟨.account,4,"frame","true"⟩, ⟨.definition,10,"description","3"⟩,
    ⟨.definition,11,"frame","true"⟩]}
  grants := [⟨4,⟨"CanSetParameters",[]⟩⟩]

def one (name : String) (signer : Nat) (s : Setup) (call : Registry.Call) : Case :=
  ⟨name, signer, s, .lifecycle call⟩

def granted (p : Perm) : Setup := {base with grants := ⟨4,p⟩ :: base.grants}
def inherited (p : Perm) : Setup := {base with roles := [⟨8,[p],[4]⟩]}
def small : Setup := {base with registry := {base.registry with limit := some 4}}

def accountCases : List Case :=
  let reg := Registry.Call.registerAccount
  let del := Registry.Call.unregisterAccount
  let permit : Perm := ⟨"CanUnregisterAccount",[2]⟩
  [one "account/register-unrelated-signer" 4 base (reg {metadata := [("tier","2")]}),
   one "account/register-self" 3 base (reg {}),
   one "account/register-uaid-and-opaque" 1 base (reg {uaid := some 27, opaqueIds := [5,6]}),
   one "account/register-duplicate" 4 base (reg {account := 1}),
   one "account/register-reserved-controls" 0 base (reg {metadata := [("asset_transfer_controls","{}")]}),
   one "account/register-reserved-nonce-before-duplicate" 1 base (reg {account := 1, metadata := [("contract_deploy_nonce","2")]}),
   one "account/register-reserved-enrollment" 1 base (reg {metadata := [("retail_fee_enrollment","true")]}),
   one "account/register-oversize" 1 small (reg {metadata := [("memo","12345")]}),
   one "account/register-opaque-without-uaid" 1 base (reg {opaqueIds := [5]}),
   one "account/register-duplicate-opaque" 1 base (reg {uaid := some 27, opaqueIds := [5,5]}),
   one "account/register-label-without-alias-authority" 1 base (reg {label := some "shop"}),
   one "account/remove-self-owned-assets-and-nft" 2 base (del 2),
   one "account/remove-by-delegate" 4 (granted permit) (del 2),
   one "account/remove-by-role" 4 (inherited permit) (del 2),
   one "account/remove-wrong-account-grant" 4 (granted ⟨"CanUnregisterAccount",[1]⟩) (del 2),
   one "account/remove-reserved-control-metadata" 2
     {base with registry := {entries := [⟨.account,2,"asset_transfer_controls","{}"⟩]}} (del 2),
   one "account/remove-retained-deploy-nonce" 2
     {base with registry := {entries := [⟨.account,2,"contract_deploy_nonce","1"⟩]}} (del 2),
   one "account/remove-without-authority" 0 base (del 2),
   one "account/remove-unknown-self" 3 base (del 3),
   one "account/remove-missing-signer" 3 base (del 2),
   one "account/remove-retained-domain-owner" 0 base (del 0),
   one "account/remove-retained-definition-owner" 1 base (del 1)]

def nftCases : List Case :=
  let reg := Registry.Call.registerNft
  let del := Registry.Call.unregisterNft
  let create : Perm := ⟨"CanRegisterNft",[0]⟩
  let remove : Perm := ⟨"CanUnregisterNft",[0,5]⟩
  [one "nft/register-domain-owner" 0 base (reg 0 7 (some ("mint","true"))),
   one "nft/register-exact-direct" 4 (granted create) (reg 0 7 none),
   one "nft/register-exact-role" 4 (inherited create) (reg 0 7 none),
   one "nft/register-duplicate" 0 base (reg 0 5 none),
   one "nft/register-without-authority" 2 base (reg 0 7 none),
   one "nft/register-missing-signer" 3 base (reg 0 7 none),
   one "nft/register-missing-domain" 0 base (reg 1 7 none),
   one "nft/register-oversize-before-duplicate" 0 small (reg 0 5 (some ("memo","12345"))),
   one "nft/remove-domain-owner" 0 base (del 0 5),
   one "nft/remove-direct-and-clean-permissions" 4
     {base with grants := [⟨4,remove⟩, ⟨2,⟨"CanTransferNft",[0,5]⟩⟩, ⟨2,⟨"CanTransferNft",[0,6]⟩⟩]} (del 0 5),
   one "nft/remove-role-and-clean-role" 4 (inherited remove) (del 0 5),
   one "nft/remove-holder-without-authority" 2 base (del 0 5),
   one "nft/remove-other-nft-grant" 4 (granted ⟨"CanUnregisterNft",[0,6]⟩) (del 0 5),
   one "nft/remove-unknown" 0 base (del 0 7),
   one "nft/remove-missing-domain" 0 base (del 1 5)]

def definitionCases : List Case :=
  let reg := Registry.Call.registerDefinition
  let del := Registry.Call.unregisterDefinition
  let remove : Perm := ⟨"CanUnregisterAssetDefinition",[10]⟩
  let domainScope := Iroha.Isi.Registry.LifecycleDefinition.aliasPermission
    (1 :: (Iroha.Isi.Registry.LifecycleDefinition.encodeString "conformance" ++
      Iroha.Isi.Registry.LifecycleDefinition.encodeString "universal"))
  [one "definition/register-domain-owner" 0 base (reg {description := some "Copper coin"}),
   one "definition/register-duplicate" 0 base (reg {id := 10}),
   one "definition/register-unrelated" 1 base (reg {}),
   one "definition/register-domainless" 0 base (reg {domainId := none}),
   one "definition/register-missing-domain" 0 base (reg {domainId := some 1}),
   one "definition/register-empty-name" 0 base (reg {name := " "}),
   one "definition/register-reserved-delimiter" 0 base (reg {name := "Copper#tag"}),
   one "definition/register-empty-description" 0 base (reg {description := some " "}),
   one "definition/register-alias-name-mismatch" 0 base (reg {alias := some "silver"}),
   one "definition/register-alias-without-grant" 0 base (reg {alias := some "copper"}),
   one "definition/register-alias-with-domain-grant" 0
     {base with grants := ⟨0,domainScope⟩ :: base.grants} (reg {alias := some "copper"}),
   one "definition/register-alias-with-inherited-domain-grant" 0
     {base with roles := [⟨8,[domainScope],[0]⟩]} (reg {alias := some "copper"}),
   one "definition/remove-owner-with-holdings" 1 base (del 10),
   one "definition/remove-exact-direct" 4 (granted remove) (del 10),
   one "definition/remove-exact-role" 4 (inherited remove) (del 10),
   one "definition/remove-other-grant" 4 (granted ⟨"CanUnregisterAssetDefinition",[11]⟩) (del 10),
   one "definition/remove-domain-owner" 0 base (del 10),
   one "definition/remove-missing-signer" 3 base (del 10),
   one "definition/remove-unknown" 0 base (del 7)]

/-- The signed genesis builder gives its authority these three universal alias capabilities. -/
def signedGenesis : Setup :=
  let capabilities := ["CanDelegateAccountAliasResolution", "CanManageAccountAlias", "CanResolveAccountAlias"]
  {base with grants := (capabilities.map fun name => ⟨0, ⟨name, [0,0]⟩⟩) ++ base.grants}

def domainCases : List Case :=
  let reg := Registry.Call.registerDomain
  let del := Registry.Call.unregisterDomain
  let remove := Iroha.Isi.Registry.LifecycleUnregisterDomain.token (Registry.domain 0)
  [one "domain/register-in-signed-genesis" 0 signedGenesis (reg 1 true),
   one "domain/register-after-genesis" 0 base (reg 1 false),
   one "domain/register-duplicate-after-genesis" 0 base (reg 0 false),
   one "domain/remove-owner-with-assets-and-nfts" 0 base (del 0),
   one "domain/remove-exact-direct" 4 (granted remove) (del 0),
   one "domain/remove-exact-role" 4 (inherited remove) (del 0),
   one "domain/remove-other-grant" 4
     (granted (Iroha.Isi.Registry.LifecycleUnregisterDomain.token (Registry.domain 1))) (del 0),
   one "domain/remove-unrelated" 1 base (del 0),
   one "domain/remove-missing-signer" 3 base (del 0),
   one "domain/remove-unknown" 0 base (del 1)]

end Iroha.Conformance.Registrations
