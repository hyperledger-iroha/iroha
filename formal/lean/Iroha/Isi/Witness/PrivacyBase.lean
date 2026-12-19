import Iroha.Core.Witness
import Iroha.Isi.Privacy.Governance

/-! Shared base of the privacy success witnesses: an empty ledger, an authority (account 1) holding
`CanEnactGovernance` (so the witnesses use the permission, not the initial-genesis bypass), a valid
consensus policy and a budget that admits actions. -/

namespace Iroha.Isi.Witness.Privacy
open Iroha.Isi.Privacy

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩

/-- Account 1 holds `CanEnactGovernance`. -/
def govAuthz : Authz :=
  ⟨fun a => if a = ⟨1⟩ then [canEnactGovernance] else [], fun _ => [], fun _ => none⟩

def gov : AccountId := ⟨1⟩

/-- Height 10 on top of nine committed blocks: not the initial genesis. -/
def ctx : BlockCtx := ⟨10, 9⟩

def limits : Limits := ⟨1, 2, 100000, 200000, 400000, 800000, 500, 8, 8, 16⟩

def policy : Consensus.Policy := ⟨limits, none⟩

def budget : Budget := ⟨limits, 0, 0, 0, 0⟩

/-- Every physical namespace has exactly one installed owner with the expected contract. -/
def storage : StorageSelection :=
  ⟨fun _ => ⟨0, 0, 0, 0⟩, fun _ => [(1, ⟨0, 0, 0, 0⟩)], [1]⟩

end Iroha.Isi.Witness.Privacy
