import Iroha.Core.Witness
import Iroha.Isi.Runtime.ParameterReach
import Iroha.Isi.Runtime.ParameterCatalog
import Iroha.Isi.Runtime.ParameterCommittee

/-! Success witnesses of `SetParameter`: the five native families and a stored custom parameter, the
three catalog commands (lane lifecycle, catalog transition, data-space retirement) and the two
validator-committee commands. After genesis, account 1 holds `CanSetParameters`. -/

namespace Iroha.Isi.Witness.RuntimeParameter
open Iroha.Isi.Runtime

def ledger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩
def authz : Authz := ⟨fun a => if a = ⟨1⟩ then [Parameters.canSet] else [], fun _ => [], fun _ => none⟩

section Native
open Parameters

def env : Env :=
  ⟨fun _ => true, fun _ => true, fun _ _ => true, fun _ _ => true, fun _ => none, fun _ => none,
    fun _ => none, fun _ => none, fun _ => none, fun p => if p = 5 then some ⟨8⟩ else none,
    fun _ _ => true, fun _ _ => true, fun _ _ _ _ => true,
    fun _ p => p⟩

def state : State :=
  { height := 10, noHistory := false, authenticatedGlobalInput := false, sumeragi := ⟨0, 4000, 1000, 1, 1, 1048576, 100, 10, 1000⟩,
    block := ⟨1, 1, ⟨0, 1, 1⟩, 0⟩, transaction := fun _ => 1, contract := fun _ => 1, executor := fun _ => 1,
    custom := fun _ => none, sccp := false, layoutMax := 8388608, pipelineTriggers := 0, timeTriggers := 0,
    locksFit := fun _ => true, uploads := [], feeScope := none, childFounded := false, genesisChild := none,
    lifecycleInstalled := false, recognized := [], candidate := none, callback := false }

def world : World State := ⟨ledger, authz, state⟩

/-- The execution cap of a block application changes from 1 to 2; clock and chain stay coherent. -/
theorem sumeragi_succeeds : (setSumeragi env ⟨43, 4000⟩ ⟨1⟩ .apply 2).succeeds world = true := by
  decide +kernel
witness "iroha.set_parameter" / "Sumeragi" := sumeragi_succeeds

theorem block_succeeds : (setBlock env ⟨1⟩ (.maxTransactions 5)).succeeds world = true := by decide +kernel
witness "iroha.set_parameter" / "Block" := block_succeeds

theorem transaction_succeeds : (setTransaction env ⟨1⟩ .signatures 5).succeeds world = true := by
  decide +kernel
witness "iroha.set_parameter" / "Transaction" := transaction_succeeds

theorem contract_succeeds : (setContract env ⟨1⟩ .fuel 7).succeeds world = true := by decide +kernel
witness "iroha.set_parameter" / "SmartContract" := contract_succeeds

theorem executor_succeeds : (setExecutor env ⟨1⟩ .fuel 7).succeeds world = true := by decide +kernel
witness "iroha.set_parameter" / "Executor" := executor_succeeds

theorem custom_succeeds : (setCustom env ⟨1⟩ "demo_parameter" 5).succeeds world = true := by decide +kernel
witness "iroha.set_parameter" / "Custom" := custom_succeeds

def operatorGenesis : World State :=
  { world with fam := { state with height := 1, noHistory := true, authenticatedGlobalInput := true } }

/-- The original Global genesis input may install account 8 once. The same height without its
signed source, a malformed account and repetition of the original assignment all fail. -/
theorem operator_genesis_admission :
    (setCustom env ⟨1⟩ operatorId 5).succeeds operatorGenesis = true ∧
    (setCustom env ⟨1⟩ operatorId 5).succeeds
      { operatorGenesis with fam := { operatorGenesis.fam with authenticatedGlobalInput := false } } = false ∧
    (setCustom env ⟨1⟩ operatorId 6).succeeds operatorGenesis = false ∧
    (setCustom env ⟨1⟩ operatorId 5).succeeds
      { operatorGenesis with fam := withCustom env operatorId 5 operatorGenesis.fam } = false := by
  decide +kernel

end Native

section CatalogCommands
open Catalog

def cenv : Env :=
  ⟨List.length, fun _ _ => true, fun s _ => (⟨3, 5, false⟩ :: s.lanes, s.dataspaces, s.incarnations + 1, s.runtime),
    fun _ => some 5⟩

def cstate : State :=
  ⟨10, false, true, [⟨1, 5, true⟩], [⟨5, "x"⟩], 0, none, false, [], 0, 0, fun _ => some 5,
    fun _ => some (⟨1⟩, 0), [], [], fun _ _ => false, fun _ => false, none⟩

def cworld : World State := ⟨ledger, authz, cstate⟩

def plan : Plan := ⟨1, 1, 0, none, [], true, []⟩

theorem lifecycle_succeeds : (laneLifecycle cenv ⟨1⟩ plan).succeeds cworld = true := by decide +kernel
witness "iroha.set_parameter" / "Custom.LaneLifecycle" := lifecycle_succeeds

theorem transition_succeeds : (catalogTransition cenv ⟨1⟩ plan).succeeds cworld = true := by decide +kernel
witness "iroha.set_parameter" / "Custom.NexusCatalogTransition" := transition_succeeds

/-- The owner of data space 5 retires it with its single restricted lane 1. -/
theorem retire_succeeds :
    (retireDataspace cenv ⟨1⟩ ⟨5, "x", ⟨1⟩, 0, [1], true⟩).succeeds cworld = true := by decide +kernel
witness "iroha.set_parameter" / "Custom.DataSpaceRetirement" := retire_succeeds

end CatalogCommands

section CommitteeCommands
open Committee

def kenv : Env := ⟨fun p => some p, fun _ _ => true, fun _ t => t.credentials.isSome⟩

def kstate : State :=
  ⟨98, some (1, 100), fun i => if i = 7 then some ⟨1, [10, 11], none, [], false⟩ else none,
    [⟨true, 0, ⟨1⟩, 10, 5⟩], fun s => if s = 3 then some false else none⟩

def kworld : World State := ⟨ledger, authz, kstate⟩

theorem prepare_succeeds : (prepareCredentials kenv ⟨1⟩ ⟨7, 1⟩ ⟨3, 0, 0⟩).succeeds kworld = true := by
  decide +kernel
witness "iroha.set_parameter" / "Custom.ValidatorCommittee.PrepareCredentials" := prepare_succeeds

theorem late_credentials_refused :
    (prepareCredentials kenv ⟨1⟩ ⟨7, 1⟩ ⟨3, 0, 0⟩).succeeds
      {kworld with fam := {kstate with height := 99}} = false := by decide +kernel

def kprepared : World State :=
  {kworld with fam := {prepareAfter ⟨7, 1⟩ ⟨3, 0, 0⟩ kstate with height := 99}}

theorem seat_succeeds : (admitSeat kenv ⟨1⟩ ⟨7, 1⟩ 0 9).succeeds kprepared = true := by decide +kernel
witness "iroha.set_parameter" / "Custom.ValidatorCommittee.AdmitSeat" := seat_succeeds

theorem seat_requires_positive_global_custody :
    owns {kstate with validators := [⟨true,1,⟨1⟩,10,5⟩,⟨true,0,⟨1⟩,10,0⟩]} ⟨1⟩ 10 = false := by
  decide +kernel

end CommitteeCommands

end Iroha.Isi.Witness.RuntimeParameter
