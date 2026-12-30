import Iroha.Isi.Registry.PermissionFee
import Iroha.Isi.Registry.PermissionGateway
import Iroha.Isi.Registry.PermissionBuiltins
import Iroha.Isi.Registry.PermissionTables
import Iroha.Isi.Registry.PermissionReads
import Iroha.Isi.Registry.PermissionNames
import Iroha.Isi.Registry.MetadataCommon

/-!
# Initial executor rules for a fragment of permission payloads

`classify` is the domain of this fragment. Its `none` result is a modelling boundary, not a
Rust rejection. A covered scoped token has its decoded IDs in `Perm.scope`. The current fragment
covers the ownership, possession, parent-token and genesis-only cases listed below. The model starts at instruction-specific Initial admission on an admitted root. It checks the
deployed contract context and the release-selected permission rules.
-/

namespace Iroha.Isi.Registry.Permissions
open Iroha.Isi.Registry.Metadata (Guards checks checks_ok checks_within)

structure State extends Tables where
  special : Special
  names : Names
  reads : Reads
  gateway : Gateway.Store
  fee : Fee.WorldView
  height : Nat
  committedHashes : Nat
  domainOwner : Nat → Option AccountId
  definitionOwner : AssetDefId → Option AccountId
  nftOwner : Nat → Option AccountId
  aliasOwner : Nat → Option AccountId
  roleName : RoleId → String
  /-- Compiled services-profile descriptor. The inner option is its SoraFS service entry. -/
  sorafsProfile : Option (Option Nat)
  sorafsClosure : Nat
  /-- SoraCloud deployment lookup by service name. -/
  serviceExists : Nat → Bool
  /-- Names declared by the installed executor data model. -/
  declared : String → Bool

def State.genesis (s : State) : Bool := s.height == 1 && s.committedHashes == 0

def protectedName (p : Perm) : Bool :=
  ["CanCompleteSorafsReplicationOrder", "CanSetSorafsReservePolicy",
   "CanUpsertSorafsProviderCredit"].contains p.name

/-- When the protected name matches, only a supported profile without the service permits
ordinary mutation. Missing descriptors and mismatched reference closures fail closed as well. -/
def serviceGuard (s : State) (isProtected : Bool) : Guards :=
  if !isProtected then [] else
  match s.sorafsProfile with
  | none => [(false, .policy)]
  | some none => []
  | some (some hash) => [(hash == s.sorafsClosure, .policy), (false, .policy)]

def roleGuard (w : World State) (r : RoleId) : Guards :=
  serviceGuard w.fam (w.fam.roleName r == "sorafs_gateway_compliance_operator" ||
    ((w.authz.rolePerms r).getD []).any protectedName)

inductive Rule where
  | genesisOnly
  | onlyHolder
  | subject (id : Nat) (holderDelegable : Bool)
  | domain (id : Nat)
  | definition (id : Nat)
  | balance (account definition : Nat)
  | nftDomain (domain : Nat)
  | nftTransfer (id domain : Nat)
  | wider (p : Perm) (holderDelegable : Bool)
  | alias (domain : Bool) (id : Nat) (resolution : Bool)
  | enrollmentDomain (id : Nat)
  | dpnUser
  | assetNamespace (domain : Bool) (id : Nat)
  | assetAlias (name space : Nat)
  | directAdmin
  | aliasSpace (id : Nat) (resolution : Bool)
  | stateRead
  | amx
  | gateway (id : Nat)
  | restrictedRead
  | contentPublishing
  | serviceOperation
  | feeEnrollment (sponsor : Nat)
  | trigger (id : Nat)
  | instanceRole
  | lifecycleHook
  deriving DecidableEq

def unitToken (name : String) : Perm := ⟨name, []⟩

/-- Semantic tags 0 and 1 in account alias scopes identify a domain and an exact alias. -/
def classify (p : Perm) : Option Rule := Id.run do
  let n := p.name
  if ["CanManagePeers","CanRegisterDomain","CanManageRoles","CanUpgradeExecutor",
      "CanGrantSmartContractCodeManagement","CanReadAllLedgerData","CanManageFxCorridors",
      "CanProposeSccpRouteGovernance"].contains n && p.scope.isEmpty then return some .genesisOnly
  if ["CanReadCertifiedOriginals","CanManageSmartContractCode","CanIssueSoranetVpnQuote"].contains n &&
      p.scope.isEmpty then
    let parent := if n == "CanReadCertifiedOriginals" then "CanReadAllLedgerData"
      else if n == "CanManageSmartContractCode" then "CanGrantSmartContractCodeManagement"
      else "CanManageSoranetVpnQuoteIssuers"
    return some (.wider (unitToken parent) false)
  if n == "CanPublishContentBundle" && p.scope.isEmpty then return some .contentPublishing
  if n == "CanManageSoracloudService" then return some .serviceOperation
  if ["CanReadStateRow","CanReadStateScope"].contains n then return some .stateRead
  if n == "CanPrepareAmx" then return some .amx
  if n == "DpnUser" && p.scope.isEmpty then return some .dpnUser
  if ["DpnAdmin","DpnInori","DpnEprGuard","DpnSettlement"].contains n && p.scope.isEmpty then
    return some .directAdmin
  if ["CanSetParameters","CanSetHijiriParameters","CanManageVerifyingKeys",
      "CanManageConsensusKeys","CanManageConfidentialParams","CanProposeRuntimeChangeSet",
      "CanEnactGovernance","CanManageParliament","CanManageSoracloud","CanBindSorafsAlias",
      "CanDeclareSorafsCapacity","CanSubmitSorafsTelemetry","CanFileSorafsCapacityDispute",
      "CanIssueSorafsReplicationOrder","CanSetSorafsPricing","CanSetSorafsReservePolicy",
      "CanManageSorafsModeration","CanManageSorafsPopRegistry","CanOperateSorafsPopIssuer",
      "CanUpsertSorafsProviderCredit","CanManageSorafsStreamTokenGateway",
      "CanManageSorafsProofOutcomePolicy","CanManageSorafsReputationJournalPolicy",
      "CanRecordSorafsReputationJournal","CanResolveSorafsCapacityDispute",
      "CanManageSoranetVpnQuoteIssuers"].contains n && p.scope.isEmpty then return some .onlyHolder
  if ["CanIngestSoranetPrivacy","CanRegisterOracleFeed","CanProposeOracleChange",
      "CanVoteOracleChangeStage","CanRollbackOracleChange","CanResolveOracleDispute",
      "CanManageTwitterBindings","CanResolveEscrowDispute"].contains n then return some .onlyHolder
  if !builtin.contains n &&
      !["DpnAdmin","DpnInori","DpnEprGuard","DpnSettlement","DpnUser","CanReadStateRow",
        "CanReadStateScope","CanPublishContentBundle"].contains n then return some .onlyHolder
  if n == "CanTransferAsset" then
    if let [acct,_,_] := (Fee.normalizeRoleToken p).scope then return some (.subject acct true)
  match p.scope with
  | [id] =>
    if ["CanOperateSorafsStreamTokenGateway","CanCheckSorafsStreamTokenGateway"].contains n &&
        id != 0 then return some (.gateway id)
    if ["CanUnregisterTrigger","CanModifyTrigger","CanExecuteTrigger","CanModifyTriggerMetadata"].contains n then
      return some (.trigger id)
    if n == "CanReadRestrictedDataspace" then return some .restrictedRead
    if n == "CanGrantDpnUserForAccountDomain" then return some (.enrollmentDomain id)
    if ["CanManageSorafsFinalPromotionCustody","CanOperateSorafsFinalPromotion","CanCheckSorafsFinalPromotion",
        "CanManageSorafsFinalPromotionAccountCustody","CanCheckSorafsFinalPromotionAccountCustody"].contains n then
      return some .onlyHolder
    if n == "CanSetFxCorridorPolicy" then return some (.wider (unitToken "CanManageFxCorridors") false)
    if ["CanProposeContractDeployment","CanSubmitGovernanceBallot","CanSlashGovernanceLock",
        "CanRestituteGovernanceLock"].contains n then return some .onlyHolder
    if ["CanUnregisterDomain","CanModifyDomainMetadata","CanRegisterAccount","CanRegisterNft"].contains n then
      return some (.domain id)
    if ["CanUnregisterAssetDefinition","CanModifyAssetDefinitionMetadata",
        "CanManageAssetDefinitionConfidentialPolicy","CanManageKagemushaWallet",
        "CanMintAssetWithDefinition","CanBurnAssetWithDefinition","CanTransferAssetWithDefinition",
        "CanModifyAssetMetadataWithDefinition"].contains n then
      return some (.definition id)
    if ["CanUnregisterAccount","CanModifyAccountMetadata","CanReplaceAccountController",
        "CanRegisterTrigger","CanReadAccountData","CanManageFeeSponsorProgram"].contains n then
      return some (.subject id (!(n == "CanReadAccountData" || n == "CanManageFeeSponsorProgram")))
    if n == "CanCompleteSorafsReplicationOrder" && id != 0 then return some .onlyHolder
    if ["CanOperateSorafsRepair","CanRecordSorafsProofOutcome","CanManageSorafsStreamTokenCustody",
        "CanPublishSpaceDirectoryManifest"].contains n then return some .onlyHolder
  | [first, second] =>
    if ["CanSetAssetTransferAvailability","CanSetAssetHoldingLimit"].contains n then return some (.definition second)
    if n == "CanManageAssetDefinitionAlias" && first ≤ 1 then return some (.assetNamespace (first == 0) second)
    if n == "CanUseContractPermission" then return some .instanceRole
    if n == "CanEnrollFeeSponsorProgram" then return some (.feeEnrollment first)
    if n == "CanInvokeContractEntrypoint" then return some .lifecycleHook
    if ["CanManageAccountAlias","CanDelegateAccountAliasResolution","CanResolveAccountAlias"].contains n &&
        first == 2 then return some (.aliasSpace second (n == "CanResolveAccountAlias"))
    if n == "CanMintAssetToAccount" then return some (.definition first)
    if ["CanUnregisterNft","CanModifyNftMetadata"].contains n then return some (.nftDomain second)
    if n == "CanTransferNft" then return some (.nftTransfer first second)
    if ["CanManageAccountAlias","CanDelegateAccountAliasResolution","CanResolveAccountAlias"].contains n
        && first ≤ 1 then return some (.alias (first == 0) second (n == "CanResolveAccountAlias"))
    if ["CanPublishSpaceDirectoryManifestForUaid","CanPublishSpaceDirectoryManifestForAccountDomain"].contains n then
      return some (.wider ⟨"CanPublishSpaceDirectoryManifest",[first]⟩ true)
  | [account, definition, _scope] =>
    if n == "CanSetAssetTransferDailyLimit" then return some (.definition account)
    if n == "CanGovernSoracloudFhe" && account == 1 then return some .onlyHolder
    if ["CanBurnAsset","CanModifyAssetMetadata"].contains n then return some (.balance account definition)
  | [2, name, space, _id] =>
    if n == "CanManageAssetDefinitionAlias" then return some (.assetAlias name space)
  | [account, _definition, _scope, _settlement, _intent] =>
    if n == "CanExecuteSettlement" then return some (.subject account false)
  | _ => pure ()
  return none

def aliasIdempotent (p : Perm) : Bool :=
  ["CanManageAccountAlias","CanDelegateAccountAliasResolution","CanResolveAccountAlias"].contains p.name

abbrev Check := Except Err Bool

def holds (w : World State) (a : AccountId) (p : Perm) : Check :=
  if w.ledger.account a then .ok (w.authz.holds a p) else .error .notFound

def owner (row : Option AccountId) (a : AccountId) : Check :=
  match row with
  | none => .error .notFound
  | some o => .ok (o == a)

/-- A canonical service-name and verb pair uses the same four tags as
`Soracloud.ServiceOperation.token`. Other payloads, including a failed round trip,
do not encode such a pair. -/
def serviceIssuable (s : State) (p : Perm) : Bool :=
  !s.special.restrictions.contains s.special.serviceDefinition &&
    s.reads.revokeExecutable s.special &&
    match p.scope with
    | [service, verb] => s.serviceExists service && verb < 4
    | _ => false

/-- Selected service grants require the exact global management token. A parameter
authority may also clean up grants, including restricted or malformed ones. -/
def serviceMutationAllowed (w : World State) (who : AccountId) (p : Perm) (revoke : Bool) : Bool :=
  (revoke && w.authz.holds who (unitToken "CanSetParameters")) ||
  (w.ledger.account who && w.authz.holds who (unitToken "CanManageSoracloud") &&
    (revoke || serviceIssuable w.fam p))

/-- Compute the capability root before checking holder redelegation, preserving failed lookups. -/
def delegated (w : World State) (a : AccountId) (p : Perm) (rule : Rule) (req : Request) : Check := do
  let holder (b : Bool) := holds w a p >>= fun h => pure (h || b)
  match rule with
  | .genesisOnly => return false
  | .onlyHolder => holds w a p
  | .serviceOperation =>
    if w.fam.special.serviceScoped p then
      return serviceMutationAllowed w a p (req.mode == .revoke)
    else holds w a p
  | .subject id canCopy =>
    if canCopy then holder (a.id == id) else return a.id == id
  | .domain id | .nftDomain id => holder (← owner (w.fam.domainOwner id) a)
  | .definition id => holder (← owner (w.fam.definitionOwner ⟨id⟩) a)
  | .balance acct defn =>
    let root ← if a.id == acct then pure true else owner (w.fam.definitionOwner ⟨defn⟩) a
    holder root
  | .nftTransfer id dom =>
    let owns ← owner (w.fam.nftOwner id) a
    let root ← if owns then pure true else owner (w.fam.domainOwner dom) a
    holder root
  | .wider parent canCopy =>
    let root ← holds w a parent
    if canCopy then holder root else return root
  | .alias domain id resolution =>
    let wider ← if resolution then holds w a ⟨"CanDelegateAccountAliasResolution", p.scope⟩ else pure false
    let root ← if wider then pure true else if domain then owner (w.fam.domainOwner id) a
      else pure (w.fam.aliasOwner id == some a)
    if resolution then return root else holder root
  | .aliasSpace id resolution =>
    let wider ← if resolution then holds w a ⟨"CanDelegateAccountAliasResolution", p.scope⟩ else pure false
    let root ← if wider then pure true else
      pure ((← LifecycleNamespace.owner w.fam.special.directory id) == some a)
    if resolution then return root else holder root
  | .gateway id =>
    let canManage := w.ledger.account a && w.authz.holds a (unitToken "CanManageSorafsStreamTokenGateway")
    let root ← if canManage then LifecycleNamespace.someE (Gateway.current w.fam.gateway w.fam.reads.network id) .policy
      else pure false
    holder root
  | .stateRead =>
    if w.fam.reads.enabled w.fam.special p then holds w a (unitToken "CanReadAllLedgerData")
    else holds w a p
  | .amx => w.fam.reads.amx w.fam.special a p
  | .restrictedRead =>
    if w.fam.special.restricted req.mode then restrictedOwner w.fam.special a p else return false
  | .contentPublishing =>
    if !w.fam.special.contentSelected then return ← holds w a p
    if req.mode != .revoke && w.fam.special.restrictions.contains w.fam.special.contentDefinition then
      throw .policy
    let issuer ← holds w a (unitToken "CanSetParameters")
    return issuer || (!w.fam.genesis && req.mode == .revoke && req.destination == some a)
  | .feeEnrollment sponsor =>
    let root ← if a.id == sponsor then pure true else holds w a ⟨"CanManageFeeSponsorProgram",[sponsor]⟩
    holder root
  | .trigger id =>
    let o ← LifecycleNamespace.someE (w.fam.special.triggerOwner id) .unauthorized
    holder (a == o)
  | .instanceRole =>
    contractAuthority w.fam.special w.ledger w.authz w.fam.genesis a p
  | .lifecycleHook =>
    let root ← contractAuthority w.fam.special w.ledger w.authz w.fam.genesis a p
    holder root
  | .enrollmentDomain id =>
    let admin := (w.authz.direct a).contains (unitToken "DpnAdmin")
    if !w.ledger.account a then throw .notFound
    if req.mode == .revoke && admin then return true
    if req.mode != .revoke && !admin then return false
    if !(← owner (w.fam.domainOwner id) a) then return false
    return (← w.fam.names.domainOwner w.fam.special.directory id) == some a
  | .dpnUser =>
    if !w.ledger.account a then throw .notFound
    if (w.authz.direct a).contains (unitToken "DpnAdmin") then return true
    if req.mode == .grant && !w.fam.genesis then
      if let some target := req.destination then
        return ← w.fam.names.canEnroll w.fam.special.directory w.ledger w.authz a target
    return false
  | .assetNamespace domain id =>
    let root ← if domain then owner (w.fam.domainOwner id) a else
      pure ((← LifecycleNamespace.owner w.fam.special.directory id) == some a)
    holder root
  | .assetAlias name space =>
    let s := w.fam
    if !s.names.catalogMatch s.special.directory name space then return false
    if req.mode != .revoke then
      let some id := s.names.assetAliases name | return false
      if ((s.names.assetAliasBindings id).map AliasBinding.name) != some name then return false
      if !(← owner (s.definitionOwner id) a) then return false
    let parent ← LifecycleNamespace.someE (s.names.assetAliasDomain name) .malformed
    let wide := if let some dom := parent then [0,dom] else [1,space]
    if req.mode != .revoke then
      if ← holds w a ⟨"CanManageAssetDefinitionAlias",wide⟩ then return true
    if let some dom := parent then owner (s.domainOwner dom) a else
      return (← LifecycleNamespace.owner s.special.directory space) == some a
  | .directAdmin =>
    if !w.ledger.account a then throw .notFound
    return (w.authz.direct a).contains (unitToken "DpnAdmin")

def checkResult (r : Check) (genesis : Bool) : Guards :=
  match r with
  | .error e => [(false,e)]
  | .ok allowed => [(genesis || allowed, .unauthorized)]

def scopePayload (s : State) (p : Perm) : Guards :=
  if ["CanSubmitGovernanceBallot","CanSlashGovernanceLock","CanRestituteGovernanceLock"].contains p.name then
    let text := s.special.text (p.scope.head?.getD 0)
    let head := fun (c : Char) => c.isAlphanum || ['-','_','~'].contains c
    [(text.utf8ByteSize ≤ 128 && text.toList.head?.any head &&
      (text.toList.drop 1).all (fun c => head c || c == '.'), .malformed)]
  else []

def payoutGuards (w : World State) (give : Bool) (dest : Option AccountId) (p : Perm) : Guards :=
  let trigger : Guards := if give &&
      ["CanUnregisterTrigger","CanModifyTrigger","CanExecuteTrigger","CanModifyTriggerMetadata"].contains p.name then
      [(!Metadata.Trigger.pinned w.fam.special.triggerState (p.scope.head?.getD 0), .policy)]
    else []
  trigger ++ (if !["CanUseContractPermission","CanTransferAsset"].contains p.name then [] else
    let required := if p.name == "CanTransferAsset" then Fee.transferOwner w.fam.fee w.ledger p
      else w.fam.special.payoutOwner p
    match required with
    | .error e => [(false,e)]
    | .ok none => []
    | .ok (some owner) => [(if give then dest == some owner else dest != some owner,.policy)])

def deploymentGuard (w : World State) (caller : AccountId) (p : Perm) : Guards :=
  if p.name == "CanGrantSmartContractCodeManagement" then
    [(w.fam.special.codeManagerPayload p,.malformed),(w.fam.genesis,.unauthorized)]
  else if p.name == "CanManageSmartContractCode" then
    [(w.fam.special.codeManagerPayload p,.malformed)] ++
      (if w.fam.genesis then [] else checkResult (holds w caller (unitToken "CanGrantSmartContractCodeManagement")) false)
  else []

def entryGuard (w : World State) (caller : AccountId) (p : Perm) : Guards :=
  if ["CanInvokeContractEntrypoint","CanUseContractPermission"].contains p.name then
    checkResult (contractAuthority w.fam.special w.ledger w.authz w.fam.genesis caller p) false
  else []

def selectedReadGuard (w : World State) (who : AccountId) (mode : Mutation) (p : Perm) : Guards :=
  if !w.fam.genesis && w.fam.special.restricted mode && p.name == "CanReadRestrictedDataspace" then
    checkResult (restrictedOwner w.fam.special who p) false
  else []

def managerGuard (w : World State) (who : AccountId) : Guards :=
  if w.fam.genesis then [] else checkResult (holds w who (unitToken "CanManageRoles")) false

def reservedRole (s : State) (r : RoleId) : Bool :=
  s.roleName r == "MULTISIG_SIGNATORY" || (s.roleName r).startsWith "MULTISIG_SIGNATORY/"

/-- Role normalization excludes AMX, selected governed content publication and
selected SoraCloud service operations even when the data model declares them. -/
def roleKnown (s : State) (p : Perm) : Bool :=
  (s.declared p.name || builtin.contains p.name) &&
  p.name != "CanPrepareAmx" && !(p.name == "CanPublishContentBundle" && s.special.contentSelected) &&
  !s.special.serviceScoped p

def gatewayToken (p : Perm) : Bool :=
  ["CanOperateSorafsStreamTokenGateway","CanCheckSorafsStreamTokenGateway"].contains p.name

def ownerRevoke (w : World State) (give : Bool) (p : Perm) : Bool :=
  !give && p.name == "CanReadRestrictedDataspace" && w.fam.special.restricted .revoke

def delegationGuards (w : World State) (caller : AccountId) (p : Perm)
    (roleToken : Bool) (req : Request) : Guards :=
  let known : Guards := if roleToken then [(roleKnown w.fam p,.unauthorized)] else []
  known ++ scopePayload w.fam p ++ (if roleToken && w.fam.genesis && gatewayToken p then [(false,.unauthorized)] else []) ++ (match classify p with
    | none => [(false,.closed)]
    | some r => if roleToken && w.fam.genesis then []
                else checkResult (delegated w caller p r req) w.fam.genesis)

end Iroha.Isi.Registry.Permissions
