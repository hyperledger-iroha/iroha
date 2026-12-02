import Conformance.AssetNumeric
import Conformance.AssetMetadata
import Conformance.Nft
import Conformance.TransferControls
import Conformance.Permissions
import Conformance.Roles
import Conformance.NftMetadata

/-! Conformance vectors: concrete runs of registered instruction models (`Conformance.Vector`). -/

namespace Iroha.Conformance

/-- Every vector file under `formal/lean/vectors/` with its cases, in export order. -/
def files : List (String × List Case) :=
  [("asset_numeric.json", AssetNumeric.cases), ("nft.json", Nft.cases),
    ("asset_metadata.json", AssetMetadata.cases),
    ("transfer_controls.json", TransferControls.cases),
    ("permissions.json", Permissions.cases), ("roles.json", Roles.cases),
    ("nft_metadata.json", NftMetadata.cases)]

end Iroha.Conformance
