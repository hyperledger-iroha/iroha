import Iroha.Isi.Witness.SorafsPinPinBase

/-! Success witness of `RegisterPinManifest`: a paying author registers a one-replica manifest with an
alias binding; the fee moves to the treasury and the automatic replication order is placed. -/

namespace Iroha.Isi.Witness.SorafsPin.PinRegister
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Pin Iroha.Isi.Witness.SorafsPin.PinBase

def manifest : Manifest := ⟨100, 200, 7, 300, 1000000, 1, .hot, 200000, true⟩

def binding : Binding := ⟨55, true, some ⟨55, 200, 1000, 200000⟩⟩

theorem register_succeeds :
    (Register.exec env author manifest (some binding) none 4242 true).succeeds world = true := by
  decide +kernel

witness "iroha.instruction.v1::sorafs::RegisterPinManifest" := register_succeeds

end Iroha.Isi.Witness.SorafsPin.PinRegister
