import Iroha.Isi.Witness.SorafsPinCustodyBase
import Iroha.Isi.SorafsPin.ContentReach

/-! Success witnesses of the content bundle instructions: a two-file archive is published (its two
chunks become referenced) and its creator then retires it (the chunks are released). -/

namespace Iroha.Isi.Witness.SorafsPin.Content
open Iroha Iroha.Isi.SorafsPin Iroha.Isi.SorafsPin.Content Iroha.Isi.Witness.SorafsPin.Custody

def cfg : Config :=
  ⟨1000000, 1024, 16, 64, 100000, 3600, 86400, true, (2, 3), 0⟩

def world0 : World State :=
  ⟨emptyLedger, ⟨fun _ => [], fun _ => [], fun _ => none⟩, ⟨cfg, 500, [], []⟩⟩

def tar : Tar where
  length := 2048
  hash := 900
  headers := [⟨true, 321, 10, true, 55⟩, ⟨true, 322, 12, true, 56⟩]
  indexHash := 910
  chunks := fun _ => [(701, 1024), (702, 1024)]

def author : AccountId := ⟨4⟩

theorem publish_succeeds :
    (Publish.exec author 900 tar none (some 600)).succeeds world0 = true := by decide +kernel

witness "iroha.instruction.v1::content::PublishContentBundle" := publish_succeeds

theorem retire_succeeds :
    (Retire.exec author 900).succeeds (adv (Publish.exec author 900 tar none (some 600)) world0) = true := by
  decide +kernel

witness "iroha.instruction.v1::content::RetireContentBundle" := retire_succeeds

end Iroha.Isi.Witness.SorafsPin.Content
