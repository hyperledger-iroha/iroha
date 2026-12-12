import Conformance.RegistryMetadataCases

/-! Ordinary metadata and protected native account state. Retail enrollment checks the primary
alias domain and its issuer independently of ordinary metadata authorization. A caller holding
both permissions reaches the fee-policy check. -/
namespace Iroha.Conformance.AccountMetadata
open Iroha RegistryMetadataCases

def labelled (domain : Option Nat) (space : Nat) (issuerDomain : Nat) (role : Bool := false) : Setup :=
  let metadata : Perm := ⟨"CanModifyAccountMetadata", [1]⟩
  let issuer : Perm := ⟨"CanRegisterAccount", [issuerDomain]⟩
  { base with
    dailyAliases := [⟨1, domain, space, none, none, none, 100⟩]
    grants := if role then [⟨2, metadata⟩] else [⟨2, metadata⟩, ⟨2, issuer⟩]
    roles := if role then [⟨4, [issuer], [2]⟩] else [] }

def cases : List Case := both "account-metadata" .account 1 1 "CanModifyAccountMetadata" base ++
  (["contract_deploy_nonce", "asset_transfer_controls", "multisig/spec", "iroha:multisig_home_domain",
    "multisig/proposals/test"].flatMap fun k => [
      ⟨"account-metadata/protected-set-" ++ k, 1, base, .registryMeta ⟨.account, 1, k, some "1"⟩⟩,
      ⟨"account-metadata/protected-remove-" ++ k, 1, base, .registryMeta ⟨.account, 1, k, none⟩⟩]) ++ [
    ⟨"account-metadata/enrollment-false", 1, base, .registryMeta ⟨.account, 1, "retail_fee_enrollment", some "false"⟩⟩,
    ⟨"account-metadata/enrollment-self", 1, base, .registryMeta ⟨.account, 1, "retail_fee_enrollment", some "true"⟩⟩,
    ⟨"account-metadata/enrollment-grantee-no-alias", 2,
      {base with grants := [⟨2, ⟨"CanModifyAccountMetadata", [1]⟩⟩]},
      .registryMeta ⟨.account, 1, "retail_fee_enrollment", some "true"⟩⟩,
    ⟨"account-metadata/enrollment-grantee-missing-subject", 2,
      {base with grants := [⟨2, ⟨"CanModifyAccountMetadata", [77]⟩⟩]},
      .registryMeta ⟨.account, 77, "retail_fee_enrollment", some "true"⟩⟩,
    ⟨"account-metadata/enrollment-issuer-only", 2, {base with grants := [⟨2, ⟨"CanRegisterAccount", [0]⟩⟩]},
      .registryMeta ⟨.account, 1, "retail_fee_enrollment", some "true"⟩⟩,
    ⟨"account-metadata/enrollment-root-label", 2, labelled none 0 0,
      .registryMeta ⟨.account, 1, "retail_fee_enrollment", some "true"⟩⟩,
    ⟨"account-metadata/enrollment-unresolved-space", 2, labelled (some 0) 9 0,
      .registryMeta ⟨.account, 1, "retail_fee_enrollment", some "true"⟩⟩,
    ⟨"account-metadata/enrollment-wrong-issuer", 2, labelled (some 0) 0 1,
      .registryMeta ⟨.account, 1, "retail_fee_enrollment", some "true"⟩⟩,
    ⟨"account-metadata/enrollment-issuer-without-fee-policy", 2, labelled (some 0) 0 0,
      .registryMeta ⟨.account, 1, "retail_fee_enrollment", some "true"⟩⟩,
    ⟨"account-metadata/enrollment-role-issuer-without-fee-policy", 2, labelled (some 0) 0 0 true,
      .registryMeta ⟨.account, 1, "retail_fee_enrollment", some "true"⟩⟩,
    ⟨"account-metadata/enrollment-remove", 1, base, .registryMeta ⟨.account, 1, "retail_fee_enrollment", none⟩⟩]

end Iroha.Conformance.AccountMetadata
