import Iroha.Isi.Witness.MusubiBase

/-! Success witnesses of the namespace binding, archive, attestation and location instructions. The
worlds chain through the model: bind the namespace, register the archive at height 10, attest the
three providers' completions at 11, add the location at 12 (which makes the archive selectable),
and retire it. -/

namespace Iroha.Isi.Witness.Musubi
open Iroha Iroha.Isi.Musubi Iroha.Isi.Nexus

def binding : Binding := ⟨nsName, 1, none, 1⟩

theorem bind_succeeds : (Bind.exec me binding 1).succeeds w0 = true := by decide +kernel
witness "iroha.musubi.v1.namespace_binding.register" := bind_succeeds

def w1 : World State := after (Bind.exec me binding 1) w0

def archiveMsg : ArchiveMsg := ⟨commitment, receipt, 1⟩

theorem archive_succeeds : (RegisterArchive.exec crypto me archiveMsg).succeeds w1 = true := by
  decide +kernel
witness "iroha.musubi.v1.archive.register" := archive_succeeds

def w2 : World State := tick (after (RegisterArchive.exec crypto me archiveMsg) w1)

theorem attest_succeeds : (RegisterAttestation.exec crypto me ⟨attestation 1, 1⟩).succeeds w2 = true := by
  decide +kernel
witness "iroha.musubi.v1.provider_bundle_attestation.register" := attest_succeeds

def w3 : World State :=
  tick (after (RegisterAttestation.exec crypto me ⟨attestation 3, 1⟩)
    (after (RegisterAttestation.exec crypto me ⟨attestation 2, 1⟩)
      (after (RegisterAttestation.exec crypto me ⟨attestation 1, 1⟩) w2)))

def locMsg : LocMsg := ⟨1, 1, 8, 5, 99, 400, 500, 1⟩

theorem addLocation_succeeds : (AddLocation.exec crypto me locMsg).succeeds w3 = true := by
  decide +kernel
witness "iroha.musubi.v1.archive_location.add" := addLocation_succeeds

def w4 : World State := after (AddLocation.exec crypto me locMsg) w3

/-- The archive's revision is 2 after the location was added. -/
theorem retireLocation_succeeds : (RetireLocation.exec crypto me ⟨1, 1, 2, true⟩).succeeds w4 = true := by
  decide +kernel
witness "iroha.musubi.v1.archive_location.retire" := retireLocation_succeeds

end Iroha.Isi.Witness.Musubi
