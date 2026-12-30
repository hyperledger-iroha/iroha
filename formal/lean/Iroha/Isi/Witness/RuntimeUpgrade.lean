import Iroha.Core.Witness
import Iroha.Isi.Runtime.UpgradeFacts

/-! Success witness of the executor upgrade: an account holding `CanUpgradeExecutor` (not the genesis
bypass) installs a new executor whose data model declares one parameter and one permission. -/

namespace Iroha.Isi.Witness.RuntimeUpgrade
open Iroha.Isi.Runtime Iroha.Isi.Runtime.Upgrade

def env : Env :=
  ⟨fun _ => true, fun _ _ _ _ => some (some ⟨true, [("limit", 5)], ["CanFoo"], 2⟩), fun _ => true⟩

def world : World State :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩,
    ⟨fun a => if a = ⟨1⟩ then [canUpgrade] else [], fun _ => [], fun _ => none⟩,
    ⟨false, false, 1000, false, [], none, [], [], 1, fun _ => none, false, [], some false, 1, 1⟩⟩

theorem upgrade_succeeds : (upgrade env (fun _ => false) ⟨1⟩ 77).succeeds world = true := by
  decide +kernel

witness "iroha.upgrade" := upgrade_succeeds

end Iroha.Isi.Witness.RuntimeUpgrade
