import Iroha.Core.Witness
import Iroha.Isi.Runtime.ParameterReach
import Iroha.Isi.Runtime.ParameterCatalog
import Iroha.Isi.Runtime.ParameterCommittee

/-! Success witnesses of `SetParameter`: the five native families and a stored custom parameter, the
three catalog commands (lane lifecycle, catalog transition, data space retirement) and the three
validator-committee commands. After genesis, account 1 holds `CanSetParameters`. -/

namespace Iroha.Isi.Witness.RuntimeParameter
open Iroha.Isi.Runtime

def ledger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩
def authz : Authz := ⟨fun a => if a = ⟨1⟩ then [Parameters.canSet] else [], fun _ => [], fun _ => none⟩

section Native
open Parameters

/-- Height ten executes NPoS epoch three. Tokens normally encode the selecting epoch.
The exceptions exercise foreign networks, decode failure and unsupported algorithms. -/
def voting : VotingInputs where
  network := 7
  ready := fun h => if h = 10 then some ⟨7, 3, true, .bls⟩ else none
  decode := fun p => match p with
    | 5 => some ⟨8, 4, .bls, .mlDsa⟩
    | 6 => none
    | 7 => some ⟨8, 1, .bls, .mlDsa⟩
    | 8 => some ⟨7, 4, .bls, .other⟩
    | 9 => some ⟨7, 4, .mlDsa, .bls⟩
    | _ => some ⟨7, p, .bls, .mlDsa⟩
  pqV1 := 1

def env : Env :=
  ⟨fun _ => true, fun _ => true, fun _ _ => true, fun _ _ => true, fun _ => none, fun _ => none,
    fun _ => none, fun _ => none, fun p => if p = 5 then some ⟨1, 7⟩ else none,
    fun p => if p = 5 then some (⟨6⟩, ⟨7⟩) else none, fun p => if p = 5 then some ⟨8⟩ else none,
    fun p => if p = 5 then some [⟨8⟩] else if p = 6 then some [] else if p = 7 then some [⟨8⟩, ⟨8⟩] else none,
    fun p => if p = 5 then some (⟨2⟩, ⟨8⟩, ⟨9⟩) else none,
    fun _ _ => true, fun _ _ => true, fun _ _ _ _ => true,
    fun _ p => p, voting, fun _ => none⟩

def state : State :=
  { height := 10, noHistory := false, authenticatedGlobalInput := false, sumeragi := ⟨0, 4000, 1000, 1, 1, 1048576, 100, 10, 1000⟩,
    block := ⟨1, 1, ⟨0, 1, 1⟩, 0⟩, transaction := fun _ => 1, contract := fun _ => 1, executor := fun _ => 1,
    custom := fun _ => none, sccp := false, layoutMax := 8388608, pipelineTriggers := 0, timeTriggers := 0,
    locksFit := fun _ => true, uploads := [], feeScope := none, childFounded := false, genesisChild := none,
    lifecycleInstalled := false, recognized := [], candidate := none, callback := false,
    beneficial := fun _ _ => true, poolReserve := fun _ => some false }

def world : World State := ⟨ledger, authz, state⟩

def qualifiedEnv (bound hold : Nat) : Env :=
  { env with qualified := fun _ => some ⟨bound, hold, fun _ => 12⟩ }

def sccpWorld : World State := { world with fam := { state with sccp := true } }

/-- A qualified service can install an explicit default over absence. A different policy or
an uncovered or invalid latency must fail, even when all other successor checks succeed. -/
theorem qualified_policy_admission :
    let write := fun e p => setCustom e ⟨1⟩ "parliament_ballot_v1" p
    (write (qualifiedEnv 10 10) 12).succeeds sccpWorld = true ∧
    (write (qualifiedEnv 10 10) 13).succeeds sccpWorld = false ∧
    (write (qualifiedEnv 11 10) 12).succeeds sccpWorld = false ∧
    (write (qualifiedEnv 0 10) 12).succeeds sccpWorld = false ∧
    (write (qualifiedEnv u64Max u64Max) 12).succeeds sccpWorld = false ∧
    (write env 13).succeeds sccpWorld = true ∧
    (write (qualifiedEnv 10 10) 13).succeeds world = true ∧
    (write (qualifiedEnv 10 10) 13).succeeds
      { sccpWorld with fam := { sccpWorld.fam with height := 1 } } = true := by
  decide +kernel

theorem qualified_native_admission :
    let change := setSumeragi (qualifiedEnv 10 10) ⟨43,4000⟩ ⟨1⟩
    (change .maxBlockBytes 1048576).succeeds sccpWorld = true ∧
    (change .maxBlockBytes 1048577).succeeds sccpWorld = false ∧
    (change .dueLag 4001).succeeds sccpWorld = false ∧
    (change .apply 2).succeeds sccpWorld = true := by
  decide +kernel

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

/-- A staking policy is stored when both accounts can take part in a slash. An unregistered or
unenrolled slash sink refuses it after genesis and not during genesis, an undecodable payload always. -/
theorem staking_custody_admission :
    let set := fun (p : Nat) (w : World State) => (setCustom env ⟨1⟩ stakingId p).succeeds w
    let genesis := fun (w : World State) => { w with fam := { w.fam with height := 1, noHistory := true } }
    let absent := { world with ledger := { ledger with account := fun a => a != ⟨9⟩ } }
    let disabled := { world with fam := { state with beneficial := fun _ a => a != ⟨9⟩ } }
    set 5 world = true ∧ set 6 world = false ∧ set 5 absent = false ∧ set 5 disabled = false ∧
      set 5 (genesis absent) = true ∧ set 5 (genesis disabled) = true ∧ set 6 (genesis world) = false := by
  decide +kernel

/-- Neither account of a fee or staking policy may be the reserve of a private pool, in genesis and
after it, and an unreadable reserve index admits none. Other parameters stay open. -/
theorem pool_reserve_admission :
    let pools := fun (b : AccountId → Option Bool) (w : World State) =>
      { w with fam := { w.fam with poolReserve := b, feeScope := some 1 } }
    let genesis := fun (w : World State) => { w with fam := { w.fam with height := 1, noHistory := true } }
    let set := fun (id : String) (b : AccountId → Option Bool) =>
      ((setCustom env ⟨1⟩ id 5).succeeds (pools b (genesis world)),
        (setCustom env ⟨1⟩ id 5).succeeds (pools b world))
    [6, 7].map (fun x => set feesId (fun a => some (a == ⟨x⟩))) = [(false, false), (false, false)] ∧
      [8, 9].map (fun x => set stakingId (fun a => some (a == ⟨x⟩))) = [(false, false), (false, false)] ∧
      [feesId, stakingId].map (fun id => set id (fun _ => none)) = [(false, false), (false, false)] ∧
      set feesId (fun a => some (a == ⟨9⟩)) = (true, true) ∧
      set stakingId (fun a => some (a == ⟨7⟩)) = (true, true) ∧
      set "demo_parameter" (fun _ => none) = (true, true) := by
  decide +kernel

def operatorGenesis : World State :=
  { world with fam := { state with height := 1, noHistory := true, authenticatedGlobalInput := true } }

/-- The decoder accepts token 5. Authorization alone cannot install it at a later height. -/
theorem xmss_roster_genesis_admission :
    let write := setCustom { env with policyOk := fun _ p => p == 5 } ⟨1⟩
    (write xmssId 5).succeeds operatorGenesis = true ∧
    (write xmssId 6).succeeds operatorGenesis = false ∧
    (write xmssId 5).succeeds world = false ∧
    (write "demo_parameter" 6).succeeds world = true := by
  decide +kernel

theorem pq_beacon_genesis_admission :
    (setCustom env ⟨1⟩ pqBeaconId 1).succeeds operatorGenesis = true ∧
    (setCustom env ⟨1⟩ pqBeaconId 2).succeeds operatorGenesis = false ∧
    (setCustom env ⟨1⟩ pqBeaconId 1).succeeds world = false := by
  decide +kernel

/-- Only token 5 is a canonical list. A malformed list is refused after genesis and in it, while an
application parameter with the same payload is stored. -/
theorem protected_namespaces_admission :
    let write := setCustom { env with policyOk := fun _ p => p == 5 } ⟨1⟩
    (write protectedNamespacesId 5).succeeds world = true ∧
    (write protectedNamespacesId 6).succeeds world = false ∧
    (write protectedNamespacesId 5).succeeds operatorGenesis = true ∧
    (write protectedNamespacesId 6).succeeds operatorGenesis = false ∧
    (write "demo_parameter" 6).succeeds world = true := by
  decide +kernel

/-- Token 5 is a list with account 8, token 6 the empty list and token 7 names one account twice. Genesis
installs a readable list, also the empty one. Later a network without the list cannot get one, and an
installed list is replaced by readable values only. -/
theorem trigger_registrars_admission :
    let write := fun (p : Nat) (w : World State) => (setCustom env ⟨1⟩ registrarsId p).succeeds w
    let installed : World State := { world with fam := withCustom env registrarsId 5 state }
    [5, 6, 7, 8].map (fun p => write p operatorGenesis) = [true, true, false, false] ∧
    [5, 6, 7, 8].map (fun p => write p world) = [false, false, false, false] ∧
    [5, 6, 7, 8].map (fun p => write p installed) = [true, true, false, false] ∧
    (setCustom env ⟨2⟩ registrarsId 6).succeeds installed = false := by
  decide +kernel

/-- What the trigger instructions read from these values. -/
theorem trigger_registrars_read :
    committedRegistrars env state = .absent ∧
    committedRegistrars env (withCustom env registrarsId 5 state) = .listed [⟨8⟩] ∧
    committedRegistrars env (withCustom env registrarsId 6 state) = .listed [] ∧
    committedRegistrars env (withCustom env registrarsId 7 state) = .unreadable ∧
    committedRegistrars env (withCustom env registrarsId 8 state) = .unreadable := by
  decide +kernel

def priorOrder (raw : Nat) : World State :=
  { world with fam := withCustom env votingId raw state }

/-- A new order can be published at E+2. Preparation, invalid geometry, decoding failure and a
different network all block replacement. -/
theorem voting_predecessor_admission :
    (setCustom env ⟨1⟩ votingId 4).succeeds world = true ∧
    (setCustom env ⟨1⟩ votingId 4).succeeds (priorOrder 1) = true ∧
    (setCustom env ⟨1⟩ votingId 4).succeeds (priorOrder 2) = false ∧
    (setCustom env ⟨1⟩ votingId 4).succeeds (priorOrder 0) = false ∧
    (setCustom env ⟨1⟩ votingId 4).succeeds (priorOrder 6) = false ∧
    (setCustom env ⟨1⟩ votingId 4).succeeds (priorOrder 7) = false := by
  decide +kernel

theorem voting_election_window :
    (setCustom env ⟨1⟩ votingId 3).succeeds world = false ∧
    (setCustom env ⟨1⟩ votingId (u64Max - 2)).succeeds world = true ∧
    (setCustom env ⟨1⟩ votingId (u64Max - 1)).succeeds world = false ∧
    (setCustom env ⟨1⟩ votingId 5).succeeds world = false ∧
    (setCustom env ⟨1⟩ votingId 6).succeeds world = false ∧
    (setCustom env ⟨1⟩ votingId 8).succeeds world = false ∧
    (setCustom env ⟨1⟩ votingId 9).succeeds world = false := by
  decide +kernel

def publishAt (epoch : Option VotingEpoch) :=
  setCustom { env with voting := { voting with ready := fun _ => epoch } } ⟨1⟩ votingId 4

theorem voting_executing_epoch :
    (publishAt (some ⟨7, 3, true, .bls⟩)).succeeds operatorGenesis = false ∧
    (publishAt none).succeeds world = false ∧
    (publishAt (some ⟨7, 3, false, .bls⟩)).succeeds world = false ∧
    (publishAt (some ⟨7, 3, true, .mlDsa⟩)).succeeds world = false ∧
    (setCustom { env with voting := { voting with network := 8 } } ⟨1⟩ votingId 4).succeeds world = false := by
  decide +kernel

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

/-- The SCCP seats need the signed Global genesis and a vacant slot. The XMSS keys need genesis. -/
theorem founding_seat_admission :
    (setCustom env ⟨1⟩ outboundSeatsId 5).succeeds operatorGenesis = true ∧
    (setCustom env ⟨1⟩ outboundSeatsId 5).succeeds
      { operatorGenesis with fam := { operatorGenesis.fam with authenticatedGlobalInput := false } } = false ∧
    (setCustom env ⟨1⟩ outboundSeatsId 5).succeeds
      { operatorGenesis with fam := withCustom env outboundSeatsId 5 operatorGenesis.fam } = false ∧
    (setCustom env ⟨1⟩ outboundSeatsId 5).succeeds
      { operatorGenesis with fam := { operatorGenesis.fam with height := 2 } } = false ∧
    (setCustom env ⟨1⟩ xmssId 5).succeeds operatorGenesis = true ∧
    (setCustom env ⟨1⟩ xmssId 5).succeeds
      { operatorGenesis with fam := { operatorGenesis.fam with height := 2 } } = false := by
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

def kenv : Env :=
  ⟨fun p => some p, fun _ _ => true, fun _ t => t.credentials.isSome || t.pqReadiness == [(0, 9)]⟩

def frozen : Transition := ⟨1, [10, 11, 12, 13], none, [], [], false⟩

def kstate : State :=
  ⟨98, some ⟨1, 100, .threshold⟩, fun i => if i = 7 then some frozen else none,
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

def pqWorld : World State :=
  { kworld with fam := { kstate with authorization := some ⟨1, 100, .pq⟩, beacons := fun _ => none } }

/-- Last admissible PQ response, without any installed credentials. -/
theorem pq_seat_succeeds : (admitPqSeat kenv ⟨1⟩ ⟨7, 1⟩ 0 9).succeeds pqWorld = true := by
  decide +kernel
witness "iroha.set_parameter" / "Custom.ValidatorCommittee.AdmitPqSeat" := pq_seat_succeeds

theorem pq_seat_deadline_owner_and_proof :
    (admitPqSeat kenv ⟨1⟩ ⟨7, 1⟩ 0 9).succeeds
      {pqWorld with fam := {pqWorld.fam with height := 99}} = false ∧
    (admitPqSeat kenv ⟨2⟩ ⟨7, 1⟩ 0 9).succeeds pqWorld = false ∧
    (admitPqSeat kenv ⟨1⟩ ⟨7, 1⟩ 0 8).succeeds pqWorld = false := by
  decide +kernel

/-- Even permissive verification cannot select a protocol or mix its evidence. -/
theorem signed_protocol_required :
    let env := {kenv with progress := fun _ _ => true}
    let pq := {kworld with fam := {kstate with authorization := some ⟨1, 100, .pq⟩}}
    let mixed := fun (w : World State) (t : Transition) =>
      {w with fam := {w.fam with transitions := put w.fam.transitions 7 (some t)}}
    (prepareCredentials env ⟨1⟩ ⟨7, 1⟩ ⟨3, 0, 0⟩).succeeds pq = false ∧
    (admitSeat env ⟨1⟩ ⟨7, 1⟩ 0 9).succeeds pq = false ∧
    (admitSeat env ⟨1⟩ ⟨7, 1⟩ 0 9).succeeds kworld = false ∧
    (admitPqSeat env ⟨1⟩ ⟨7, 1⟩ 0 9).succeeds kworld = false ∧
    (admitSeat env ⟨1⟩ ⟨7, 1⟩ 0 9).succeeds
      (mixed kworld {frozen with credentials := some ⟨3, 0, 0⟩, pqReadiness := [(1, 7)]}) = false ∧
    (admitPqSeat env ⟨1⟩ ⟨7, 1⟩ 0 9).succeeds (mixed pq {frozen with readiness := [(1, 7)]}) = false ∧
    (admitPqSeat env ⟨1⟩ ⟨7, 1⟩ 0 9).succeeds (mixed pq {frozen with credentials := some ⟨3, 0, 0⟩}) = false := by
  decide +kernel

theorem seat_requires_positive_global_custody :
    owns {kstate with validators := [⟨true,1,⟨1⟩,10,5⟩,⟨true,0,⟨1⟩,10,0⟩]} ⟨1⟩ 10 = false := by
  decide +kernel

end CommitteeCommands

end Iroha.Isi.Witness.RuntimeParameter
