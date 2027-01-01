import Iroha.Core.Witness
import Iroha.Isi.Witness.NumericBase
import Iroha.Isi.Finance.StakingActivation
import Iroha.Isi.Finance.StakingCandidate
import Iroha.Isi.Finance.StakingExit
import Iroha.Isi.Finance.StakingDispatch
import Iroha.Isi.Finance.StakingUnbond

/-! Shared fixture of the public-lane staking witnesses.

Public lane 1 (data space 1, elected, no autoscaling) has the NPoS parameters epoch 10, horizon 10,
lag 1, delay 1, committee 4. At height 20 and time 20000 ms validator `(1, 5)` runs peer 77 and
holds 100 stake units (`Q = 10^19` counts, the precision of the 9-digit staking asset 1): 60 own
and 40 bonded by staker 7 under a 100 nano-XOR limit and a 500 basis point commission.
The stake reserve (escrow account 90) holds all 100. The slash sink is account 91.
A second peer 88 has a live key for registration,
candidate admission and rebinding. The remaining fields are empty. -/

namespace Iroha.Isi.Witness.Staking
open Iroha.Isi.Finance.Staking
open Iroha.Isi.Witness

def fillState : State := by
  repeat' first
    | exact none | exact [] | exact .absent | exact .ok none | exact .ok [] | exact default
    | intro _ | constructor

def Q : Nat := 10 ^ 19
def lane1 : LaneRow := ⟨1, 1, true, "lane", [], none, none, false, none⟩

def cats : Catalogs :=
  {fillState.catalogs with lanes := [lane1], derivedSpace := fun _ => some 1, fault := fun _ => some 1, publicElected := true, restrictedElected := true, autoscale := false, minLane := 0, maxLane := 8, defaultLane := 1, defaultSpace := 1, maxValidators := 4}

def validator5 : Validator := ⟨(1, ⟨5⟩), 77, ⟨5⟩, 100 * Q, 60 * Q, 1, .pending 10, 10, none, none⟩
def money : MoneyPolicy := ⟨10, 8, 4, 0, 5000, ⟨1⟩, ⟨90⟩, ⟨91⟩⟩
def ownKey : ShareKey := (1, ⟨5⟩, ⟨5⟩)
def shareKey : ShareKey := (1, ⟨5⟩, ⟨7⟩)
def stakeAsset : AssetKey := ⟨⟨90⟩, ⟨1⟩, .global⟩

def numeric : Iroha.Isi.Asset.Numeric.State :=
  let n := numericBig 9
  {n with custody := {n.custody with stake := fun a => if a = stakeAsset then some (100 * Q) else none}}

def key5 : ConsensusKey := ⟨(1, 5), 77, none, 0, false, none, false, none⟩
def key6 : ConsensusKey := ⟨(1, 6), 88, none, 0, false, some 5, false, none⟩

def state0 : State :=
  { fillState with
    catalogs := cats
    parentNpos := .ok (some ⟨⟨1⟩, 1, 4, Q, Q, 1, 10, 1, 1, 10⟩)
    cadenceMs := 1000
    epochBlocks := 10
    terms := fun m => .ok (if m == 1 then some ⟨some 100,500⟩ else none)
    commissionOnly := some false
    npos := .ok (some ⟨⟨1⟩, 1, 4, Q, Q, 1, 10, 1, 1, 10⟩)
    height := 20
    nowMs := 20000
    network := 1
    validators := [((1, ⟨5⟩), validator5)]
    shares := [(ownKey, ⟨ownKey, 60 * Q, [], 0, [(10, 60 * Q)]⟩),
               (shareKey, ⟨shareKey, 40 * Q, [], 1, [(10, 40 * Q)]⟩)]
    monetary := ⟨0, some money, none, none, none⟩
    custody := fun k => if k = (1, ⟨5⟩) then some (stakeAsset, 100 * Q) else none
    globalDefinition := fun _ => true
    numeric := numeric
    transferBinding := fun _ _ => some [1]
    unbondHash := fun _ => some 1
    peers := [77, 88]
    signatory := fun _ => some 88
    schedule := { fillState.schedule with
      suite := fun _ => some .bls
      keyBytes := fun _ => 48
      popBytes := fun _ => 96
      verifyPop := fun _ _ => true }
    verifyRegistration := fun _ _ _ _ _ => true
    verifyRebind := fun _ _ _ _ _ _ _ => true
    keyIds := [(1, 6)]
    indexByPk := fun p => if p = 77 then [(1, 5)] else if p = 88 then [(1, 6)] else []
    consensusKeys := fun i => if i = (1, 5) then some key5 else if i = (1, 6) then some key6 else none }

def ledger : Ledger where
  spec _ := some ⟨some 9⟩
  bal k := if k = stakeAsset then some (100 * Q) else if k = ⟨⟨7⟩, ⟨1⟩, .global⟩ then some (50 * Q) else if k = ⟨⟨8⟩, ⟨1⟩, .global⟩ then some (50 * Q) else none
  supply d := if d = ⟨1⟩ then 200 * Q else 0
  account _ := true

def authz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def world (s : State) : World State := ⟨ledger, authz, s⟩

end Iroha.Isi.Witness.Staking
