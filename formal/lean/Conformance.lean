import Conformance.AssetNumeric
import Conformance.AssetMetadata
import Conformance.Nft
import Conformance.TransferControls
import Conformance.OwnershipTransfers
import Conformance.Registrations
import Conformance.DailyLimits
import Conformance.Permissions
import Conformance.Roles
import Conformance.RoleRegistry
import Conformance.ContractPermissions
import Conformance.NftMetadata
import Conformance.AccountMetadata
import Conformance.TriggerMetadata
import Conformance.DomainMetadata
import Conformance.DefinitionMetadata

/-! Conformance vectors: concrete runs of registered instruction models (`Conformance.Vector`). -/

namespace Iroha.Conformance

/-- Every vector file under `formal/lean/vectors/` with its cases, in export order. -/
def files : List (String × List Case) :=
  [("asset_numeric.json", AssetNumeric.cases), ("nft.json", Nft.cases),
    ("asset_metadata.json", AssetMetadata.cases),
    ("transfer_controls.json", TransferControls.cases),
    ("daily_limits.json", DailyLimits.cases),
    ("permissions.json", Permissions.cases), ("roles.json", Roles.cases),
    ("role_lifecycle.json", RoleRegistry.cases),
    ("contract_permissions.json", ContractPermissions.cases),
    ("ownership_transfers.json", OwnershipTransfers.cases),
    ("account_lifecycle.json", Registrations.accountCases),
    ("domain_lifecycle.json", Registrations.domainCases),
    ("nft_lifecycle.json", Registrations.nftCases),
    ("definition_lifecycle.json", Registrations.definitionCases),
    ("account_metadata.json", AccountMetadata.cases),
    ("trigger_metadata.json", TriggerMetadata.cases),
    ("domain_metadata.json", DomainMetadata.cases),
    ("definition_metadata.json", DefinitionMetadata.cases),
    ("nft_metadata.json", NftMetadata.cases)]

end Iroha.Conformance
