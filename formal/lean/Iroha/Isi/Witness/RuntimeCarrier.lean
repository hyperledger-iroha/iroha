import Iroha.Core.Witness
import Iroha.Isi.Runtime.Carrier

/-! Success witness of staging a runtime carrier artifact: three bytes under their content identity in
data space 5, on the canonical selection with the release's binding and storage. -/

namespace Iroha.Isi.Witness.RuntimeCarrier
open Iroha.Isi.Runtime Iroha.Isi.Runtime.Carrier
abbrev Selection := Iroha.Isi.Runtime.Obligation.Selection

def selection : Selection := ⟨0, 1, 2, [12], [10, 11], [⟨1, 10, 11⟩], []⟩
def release : Release := ⟨1, 10, 11, 12⟩
def code : List UInt8 := [1, 2, 3]
def crypto : Crypto := ⟨fun _ => 77, fun _ => true⟩

/-- Account 1 exists; no artifact is stored. -/
def world : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun a => a == ⟨1⟩⟩, ⟨fun _ => [], fun _ => [], fun _ => none⟩,
    ⟨10, selection, selection, fun _ => true, some .global, some 5, some 5, fun _ => none⟩⟩

theorem stage_succeeds : (stage crypto release ⟨1⟩ ⟨5, 77⟩ code).succeeds world = true := by
  decide +kernel

witness "iroha.runtime.generic_carrier.stage_artifact.v1" := stage_succeeds

end Iroha.Isi.Witness.RuntimeCarrier
