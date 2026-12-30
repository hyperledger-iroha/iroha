import Iroha.Core.Witness
import Iroha.Isi.Identity.SpaceCatalog

/-! Success witnesses of the space directory instructions, over the sample world of
`Iroha.Isi.Identity.Space.sample`: every account may publish for data space 1, data space 1 has a
lane, and UAID 5 has an active manifest there. -/

namespace Iroha.Isi.Witness.IdentitySpace
open Iroha Iroha.Isi.Identity.Space

def alice : AccountId := ⟨1⟩

/-- A new manifest of UAID 7 in data space 1. -/
def newManifest : Manifest := ⟨7, 1, 2, some 100, 33, 0⟩

theorem publish_succeeds : (Publish.exec alice newManifest).succeeds sample = true := by
  decide +kernel
witness "iroha.instruction.v1::space_directory::PublishSpaceDirectoryManifest" := publish_succeeds

/-- The publisher revokes UAID 5's active manifest of data space 1. -/
theorem revoke_succeeds : (Revoke.exec alice 5 1 4 (some 9)).succeeds sample = true := by
  decide +kernel
witness "iroha.instruction.v1::space_directory::RevokeSpaceDirectoryManifest" := revoke_succeeds

/-- The publisher expires UAID 5's active manifest of data space 1. -/
theorem expire_succeeds : (Expire.exec alice 5 1 4).succeeds sample = true := by decide +kernel
witness "iroha.instruction.v1::space_directory::ExpireSpaceDirectoryManifest" := expire_succeeds

end Iroha.Isi.Witness.IdentitySpace
