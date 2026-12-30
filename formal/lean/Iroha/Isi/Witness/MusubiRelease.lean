import Iroha.Isi.Witness.MusubiArchive

/-! Success witnesses of publishing the first release of package `⟨1, none, 5⟩` (which claims it), and
of the instructions on a published release: yank, package metadata, alias and digest assertion. -/

namespace Iroha.Isi.Witness.Musubi
open Iroha Iroha.Isi.Musubi Iroha.Isi.Nexus

def manifest : Manifest := ⟨relId, 1, 1, 1, [], 21, 11, 1, 1⟩

/-- A resolution snapshot at height 8, anchored at the checkpoint of index 1; no dependencies. -/
def publishMsg : PublishMsg :=
  ⟨nsName, manifest, ⟨8, 18, 1⟩, [], [], 1, none, none⟩

theorem publish_succeeds : (Publish.exec pubCrypto me publishMsg).succeeds w4 = true := by
  decide +kernel
witness "iroha.musubi.v1.release.publish" := publish_succeeds

def w5 : World State := after (Publish.exec pubCrypto me publishMsg) w4

theorem assert_succeeds : (Assert.exec me relId 777).succeeds w5 = true := by decide +kernel
witness "iroha.musubi.v1.release_digest.assert" := assert_succeeds

theorem alias_succeeds : (RegisterAlias.exec feeKernel crypto me ⟨77, pkgId, 1⟩).succeeds w5 = true := by
  decide +kernel
witness "iroha.musubi.v1.alias.register" := alias_succeeds

theorem metadata_succeeds : (SetMetadata.exec crypto me pkgId 2 1).succeeds w5 = true := by
  decide +kernel
witness "iroha.musubi.v1.package_metadata.set" := metadata_succeeds

theorem yank_succeeds : (SetYank.exec crypto me ⟨relId, true, 1, true, 1⟩).succeeds w5 = true := by
  decide +kernel
witness "iroha.musubi.v1.release_yank.set" := yank_succeeds

end Iroha.Isi.Witness.Musubi
