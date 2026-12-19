import Iroha.Core.Witness
import Iroha.Isi.Finance.OracleTypes

/-! A small oracle state shared by the oracle witnesses: one registered feed `"px"` with providers
accounts 1 and 2, no history, no change proposals and no bindings. Every permission is held by
every account, so the witnesses are independent of the authority. -/

namespace Iroha.Isi.Witness.Oracle
open Iroha.Isi.Finance.Oracle

def one64 : Pos64 := ⟨1, by decide⟩
def ten64 : Pos64 := ⟨10, by decide⟩

def p1 : AccountId := ⟨1⟩
def p2 : AccountId := ⟨2⟩

def feed : Feed :=
  ⟨"px", 3, [p1, p2], "conn", 1, ten64, .medianMad 3, .mad 3, 1, 2, .low, 4, 64, 100, ten64, ten64⟩

def governance : Governance :=
  ⟨fun _ => 0, one64, one64, one64, fun _ => one64, fun _ => one64⟩

def state : State where
  feeds := fun k => if k = "px" then some feed else none
  history := fun _ => none
  depth := ten64
  now := 100
  height := 50
  governance := governance
  changes := fun _ => none
  bindingConfig := ⟨"px", "pep", 5, 100, 3⟩
  bindings := fun _ => none
  byUaid := fun _ => none
  attestations := fun _ => none

/-- A successor version of the feed: registration requires a strictly newer version. -/
def feed4 : Feed := {feed with version := 4}

def allPerms : Authz :=
  ⟨fun _ => [⟨"CanRegisterOracleFeed", []⟩, ⟨"CanProposeOracleChange", []⟩,
    ⟨"CanRollbackOracleChange", []⟩, ⟨"CanManageTwitterBindings", []⟩,
    ⟨"CanVoteOracleChangeStage", [0]⟩, ⟨"CanVoteOracleChangeStage", [1]⟩], fun _ => [], fun _ => none⟩

def ledger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩

def world : World State := ⟨ledger, allPerms, state⟩

end Iroha.Isi.Witness.Oracle
