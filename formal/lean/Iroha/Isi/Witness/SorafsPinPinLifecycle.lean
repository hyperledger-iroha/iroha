import Iroha.Isi.Witness.SorafsPinPinRegister

/-! Success witnesses of the pin lifecycle after registration: approval of a council-pending pin,
alias binding, the publication assertion and retirement. The worlds are reached by actually running
`RegisterPinManifest` from the shared base world. -/

namespace Iroha.Isi.Witness.SorafsPin.PinLifecycle
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Pin Iroha.Isi.Witness.SorafsPin.PinBase
  Iroha.Isi.Witness.SorafsPin.PinRegister

/-- The world after a successful registration (the base world if it ever refused). -/
def registered : World Pin.State :=
  match (Register.exec env author manifest (some binding) none 4242 true).run world with
  | .ok (_, w) => w
  | .error _ => world

/-- A council-governed network: registration leaves the pin pending. -/
def councilWorld : World Pin.State :=
  { world with fam := { world.fam with cfg := { cfg with requireCouncil := true } } }

def pending : World Pin.State :=
  match (Register.exec env author manifest (some binding) none 4242 true).run councilWorld with
  | .ok (_, w) => { w with fam := { w.fam with nowMs := 1500000 } }
  | .error _ => councilWorld

/-- The council's signature of key 11 over the manifest digest. -/
def envelope : Envelope := ⟨true, 100, 300, 7, [11], fun _ => true, 5555⟩

theorem approve_succeeds :
    (Approve.exec author 100 (some envelope) none 4243 true).succeeds pending = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::ApprovePinManifest" := approve_succeeds

/-- A second name for the approved manifest, inside its retention window. -/
def binding2 : Binding := ⟨56, true, some ⟨56, 200, 1000, 150000⟩⟩

theorem bind_succeeds :
    (BindAlias.exec author 100 binding2 1000 150000).succeeds registered = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::BindManifestAlias" := bind_succeeds

/-- The author asserts that the automatic order of their pin is published. -/
def assertion : Assertion := ⟨1, 5, 77, 100, autoId 100, 1, 4242, false⟩

theorem publication_succeeds : (Publication.exec author assertion).succeeds registered = true := by
  decide +kernel

witness "iroha.sorafs.v1.publication.assert" := publication_succeeds

theorem retire_succeeds : (Retire.exec env author 100 none).succeeds registered = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::RetirePinManifest" := retire_succeeds

end Iroha.Isi.Witness.SorafsPin.PinLifecycle
