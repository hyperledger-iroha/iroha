import Iroha.Isi.Registry.PermissionPolicy

/-! Dispatch audit of the Initial executor. Each frozen name has one canonical typed example
paired with the authority rule determined by its Rust arm. Additional examples exercise all
three alias-scope constructors and selected data-model extensions. -/
namespace Iroha.Isi.Registry.Permissions
namespace Coverage

def part0 : List (Perm × Rule) :=
  [
    (⟨"CanManagePeers",[]⟩, .genesisOnly),
    (⟨"CanRegisterDomain",[]⟩, .genesisOnly),
    (⟨"CanUnregisterDomain",[7]⟩, .domain 7),
    (⟨"CanModifyDomainMetadata",[7]⟩, .domain 7),
    (⟨"CanUnregisterAssetDefinition",[7]⟩, .definition 7),
    (⟨"CanModifyAssetDefinitionMetadata",[7]⟩, .definition 7),
    (⟨"CanManageAssetDefinitionConfidentialPolicy",[7]⟩, .definition 7),
    (⟨"CanManageKagemushaWallet",[7]⟩, .definition 7),
    (⟨"CanRegisterAccount",[7]⟩, .domain 7),
    (⟨"CanUnregisterAccount",[5]⟩, .subject 5 true),
    (⟨"CanModifyAccountMetadata",[5]⟩, .subject 5 true),
    (⟨"CanReplaceAccountController",[5]⟩, .subject 5 true)]

def part1 : List (Perm × Rule) :=
  [
    (⟨"CanManageAccountAlias",[0,7]⟩, .alias true 7 false),
    (⟨"CanManageAssetDefinitionAlias",[0,7]⟩, .assetNamespace true 7),
    (⟨"CanDelegateAccountAliasResolution",[0,7]⟩, .alias true 7 false),
    (⟨"CanResolveAccountAlias",[0,7]⟩, .alias true 7 true),
    (⟨"CanReadAllLedgerData",[]⟩, .genesisOnly),
    (⟨"CanReadCertifiedOriginals",[]⟩, .wider (unitToken "CanReadAllLedgerData") false),
    (⟨"CanReadAccountData",[5]⟩, .subject 5 false),
    (⟨"CanReadRestrictedDataspace",[9]⟩, .restrictedRead),
    (⟨"CanMintAssetWithDefinition",[7]⟩, .definition 7),
    (⟨"CanBurnAssetWithDefinition",[7]⟩, .definition 7),
    (⟨"CanTransferAssetWithDefinition",[7]⟩, .definition 7),
    (⟨"CanMintAssetToAccount",[7,5]⟩, .definition 7)]

def part2 : List (Perm × Rule) :=
  [
    (⟨"CanBurnAsset",[5,7,0]⟩, .balance 5 7),
    (⟨"CanTransferAsset",[5,7,0]⟩, .subject 5 true),
    (⟨"CanModifyAssetMetadataWithDefinition",[7]⟩, .definition 7),
    (⟨"CanModifyAssetMetadata",[5,7,0]⟩, .balance 5 7),
    (⟨"CanSetAssetTransferAvailability",[5,7]⟩, .definition 7),
    (⟨"CanSetAssetTransferDailyLimit",[7,13,17]⟩, .definition 7),
    (⟨"CanSetAssetHoldingLimit",[5,7]⟩, .definition 7),
    (⟨"CanRegisterNft",[7]⟩, .domain 7),
    (⟨"CanUnregisterNft",[17,7]⟩, .nftDomain 7),
    (⟨"CanTransferNft",[17,7]⟩, .nftTransfer 17 7),
    (⟨"CanModifyNftMetadata",[17,7]⟩, .nftDomain 7),
    (⟨"CanRegisterTrigger",[5]⟩, .subject 5 true)]

def part3 : List (Perm × Rule) :=
  [
    (⟨"CanUnregisterTrigger",[19]⟩, .trigger 19),
    (⟨"CanModifyTrigger",[19]⟩, .trigger 19),
    (⟨"CanExecuteTrigger",[19]⟩, .trigger 19),
    (⟨"CanModifyTriggerMetadata",[19]⟩, .trigger 19),
    (⟨"CanSetParameters",[]⟩, .onlyHolder),
    (⟨"CanSetHijiriParameters",[]⟩, .onlyHolder),
    (⟨"CanManageVerifyingKeys",[]⟩, .onlyHolder),
    (⟨"CanManageConsensusKeys",[]⟩, .onlyHolder),
    (⟨"CanManageConfidentialParams",[]⟩, .onlyHolder),
    (⟨"CanProposeSccpRouteGovernance",[]⟩, .genesisOnly),
    (⟨"CanManageRoles",[]⟩, .genesisOnly),
    (⟨"CanUpgradeExecutor",[]⟩, .genesisOnly)]

def part4 : List (Perm × Rule) :=
  [
    (⟨"CanManageSmartContractCode",[]⟩, .wider (unitToken "CanGrantSmartContractCodeManagement") false),
    (⟨"CanGrantSmartContractCodeManagement",[]⟩, .genesisOnly),
    (⟨"CanInvokeContractEntrypoint",[10,3]⟩, .lifecycleHook),
    (⟨"CanUseContractPermission",[10,3]⟩, .instanceRole),
    (⟨"CanExecuteSettlement",[5,7,0,17,19]⟩, .subject 5 false),
    (⟨"CanPrepareAmx",[1,2,3,9,17,5,7,9]⟩, .amx),
    (⟨"CanManageFxCorridors",[]⟩, .genesisOnly),
    (⟨"CanSetFxCorridorPolicy",[13]⟩, .wider (unitToken "CanManageFxCorridors") false),
    (⟨"CanGrantDpnUserForAccountDomain",[7]⟩, .enrollmentDomain 7),
    (⟨"CanPublishSpaceDirectoryManifest",[11]⟩, .onlyHolder),
    (⟨"CanPublishSpaceDirectoryManifestForUaid",[9,13]⟩, .wider ⟨"CanPublishSpaceDirectoryManifest",[9]⟩ true),
    (⟨"CanPublishSpaceDirectoryManifestForAccountDomain",[9,13]⟩, .wider ⟨"CanPublishSpaceDirectoryManifest",[9]⟩ true)]

def part5 : List (Perm × Rule) :=
  [
    (⟨"CanManageFeeSponsorProgram",[5]⟩, .subject 5 false),
    (⟨"CanEnrollFeeSponsorProgram",[5,17]⟩, .feeEnrollment 5),
    (⟨"CanProposeContractDeployment",[11]⟩, .onlyHolder),
    (⟨"CanProposeRuntimeChangeSet",[]⟩, .onlyHolder),
    (⟨"CanSubmitGovernanceBallot",[11]⟩, .onlyHolder),
    (⟨"CanEnactGovernance",[]⟩, .onlyHolder),
    (⟨"CanManageParliament",[]⟩, .onlyHolder),
    (⟨"CanSlashGovernanceLock",[11]⟩, .onlyHolder),
    (⟨"CanRestituteGovernanceLock",[11]⟩, .onlyHolder),
    (⟨"CanManageSoracloud",[]⟩, .onlyHolder),
    (⟨"CanGovernSoracloudFhe",[1,19,17]⟩, .onlyHolder),
    (⟨"CanBindSorafsAlias",[]⟩, .onlyHolder)]

def part6 : List (Perm × Rule) :=
  [
    (⟨"CanDeclareSorafsCapacity",[]⟩, .onlyHolder),
    (⟨"CanSubmitSorafsTelemetry",[]⟩, .onlyHolder),
    (⟨"CanFileSorafsCapacityDispute",[]⟩, .onlyHolder),
    (⟨"CanIssueSorafsReplicationOrder",[]⟩, .onlyHolder),
    (⟨"CanCompleteSorafsReplicationOrder",[11]⟩, .onlyHolder),
    (⟨"CanSetSorafsPricing",[]⟩, .onlyHolder),
    (⟨"CanSetSorafsReservePolicy",[]⟩, .onlyHolder),
    (⟨"CanManageSorafsModeration",[]⟩, .onlyHolder),
    (⟨"CanManageSorafsPopRegistry",[]⟩, .onlyHolder),
    (⟨"CanOperateSorafsPopIssuer",[]⟩, .onlyHolder),
    (⟨"CanUpsertSorafsProviderCredit",[]⟩, .onlyHolder),
    (⟨"CanManageSorafsStreamTokenCustody",[11]⟩, .onlyHolder)]

def part7 : List (Perm × Rule) :=
  [
    (⟨"CanManageSorafsStreamTokenGateway",[]⟩, .onlyHolder),
    (⟨"CanOperateSorafsStreamTokenGateway",[11]⟩, .gateway 11),
    (⟨"CanCheckSorafsStreamTokenGateway",[11]⟩, .gateway 11),
    (⟨"CanManageSorafsFinalPromotionCustody",[11]⟩, .onlyHolder),
    (⟨"CanOperateSorafsFinalPromotion",[11]⟩, .onlyHolder),
    (⟨"CanCheckSorafsFinalPromotion",[11]⟩, .onlyHolder),
    (⟨"CanManageSorafsFinalPromotionAccountCustody",[11]⟩, .onlyHolder),
    (⟨"CanCheckSorafsFinalPromotionAccountCustody",[11]⟩, .onlyHolder),
    (⟨"CanOperateSorafsRepair",[11]⟩, .onlyHolder),
    (⟨"CanManageSorafsProofOutcomePolicy",[]⟩, .onlyHolder),
    (⟨"CanRecordSorafsProofOutcome",[11]⟩, .onlyHolder),
    (⟨"CanManageSorafsReputationJournalPolicy",[]⟩, .onlyHolder)]

def part8 : List (Perm × Rule) :=
  [
    (⟨"CanRecordSorafsReputationJournal",[]⟩, .onlyHolder),
    (⟨"CanResolveSorafsCapacityDispute",[]⟩, .onlyHolder),
    (⟨"CanManageSoranetVpnQuoteIssuers",[]⟩, .onlyHolder),
    (⟨"CanIssueSoranetVpnQuote",[]⟩, .wider (unitToken "CanManageSoranetVpnQuoteIssuers") false),
    (⟨"CanIngestSoranetPrivacy",[]⟩, .onlyHolder),
    (⟨"CanRegisterOracleFeed",[]⟩, .onlyHolder),
    (⟨"CanProposeOracleChange",[]⟩, .onlyHolder),
    (⟨"CanVoteOracleChangeStage",[11]⟩, .onlyHolder),
    (⟨"CanRollbackOracleChange",[]⟩, .onlyHolder),
    (⟨"CanResolveOracleDispute",[]⟩, .onlyHolder),
    (⟨"CanManageTwitterBindings",[]⟩, .onlyHolder),
    (⟨"CanResolveEscrowDispute",[]⟩, .onlyHolder)]

def frozen : List (Perm × Rule) :=
  part0 ++ part1 ++ part2 ++ part3 ++ part4 ++ part5 ++ part6 ++ part7 ++ part8

def additional : List (Perm × Rule) :=
  [
    (⟨"CanManageAssetDefinitionAlias",[1,9]⟩, .assetNamespace false 9),
    (⟨"CanManageAssetDefinitionAlias",[2,17,9,7]⟩, .assetAlias 17 9),
    (⟨"CanManageAccountAlias",[1,13]⟩, .alias false 13 false),
    (⟨"CanDelegateAccountAliasResolution",[1,13]⟩, .alias false 13 false),
    (⟨"CanResolveAccountAlias",[1,13]⟩, .alias false 13 true),
    (⟨"CanManageAccountAlias",[2,9]⟩, .aliasSpace 9 false),
    (⟨"CanDelegateAccountAliasResolution",[2,9]⟩, .aliasSpace 9 false),
    (⟨"CanResolveAccountAlias",[2,9]⟩, .aliasSpace 9 true),
    (⟨"DpnUser",[]⟩, .dpnUser),
    (⟨"DpnInori",[]⟩, .directAdmin),
    (⟨"DpnAdmin",[]⟩, .directAdmin),
    (⟨"DpnEprGuard",[]⟩, .directAdmin),
    (⟨"DpnSettlement",[]⟩, .directAdmin),
    (⟨"CanPublishContentBundle",[]⟩, .contentPublishing),
    (⟨"CanReadStateRow",[1,2]⟩, .stateRead),
    (⟨"CanReadStateScope",[3]⟩, .stateRead),
    (⟨"CustomIssuerPermission",[4]⟩, .onlyHolder)]

def agrees (v : Perm × Rule) : Bool := classify v.1 == some v.2

theorem all_frozen_names : frozen.map (fun v => v.1.name) = builtin := by decide

theorem part0_agrees : part0.all agrees = true := by decide
theorem part1_agrees : part1.all agrees = true := by decide
theorem part2_agrees : part2.all agrees = true := by decide
theorem part3_agrees : part3.all agrees = true := by decide
theorem part4_agrees : part4.all agrees = true := by decide
theorem part5_agrees : part5.all agrees = true := by decide
theorem part6_agrees : part6.all agrees = true := by decide
theorem part7_agrees : part7.all agrees = true := by decide
theorem part8_agrees : part8.all agrees = true := by decide
theorem additional_agrees : additional.all agrees = true := by decide

theorem all_frozen_rules : frozen.all agrees = true := by
  simp only [frozen, List.all_append, part0_agrees, part1_agrees, part2_agrees, part3_agrees, part4_agrees, part5_agrees, part6_agrees, part7_agrees, part8_agrees, Bool.and_self]

end Coverage
end Iroha.Isi.Registry.Permissions
