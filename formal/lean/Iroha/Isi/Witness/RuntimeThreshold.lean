import Iroha.Core.Witness
import Iroha.Isi.Runtime.ThresholdCatalog

/-! Success witnesses of the threshold-key lifecycle certificate: finalizing the global beacon key at
genesis bootstrap, installing the first Parliament timelock key session, and retiring an open one.
The frozen roster has four peers; three ascending signatures form the quorum. -/

namespace Iroha.Isi.Witness.RuntimeThreshold
open Iroha.Isi.Runtime Iroha.Isi.Runtime.Threshold

def beacon : Beacon := ⟨5, 6, 1, 0, 0, 0, 5, none, none⟩
def tle : Tle := ⟨5, 6, 1, 4, 4⟩

def crypto : Crypto :=
  ⟨List.length, fun _ _ _ => true, fun _ => some beacon, fun _ => true, fun _ _ => true,
    fun _ => some tle, fun _ => true, 100⟩

def cert (expected : Option Nat) (publicState : List UInt8) : Cert :=
  ⟨true, .retireTle, expected, 10, 1, 4, 4, 3, 5, 6, publicState, [(0, 1), (1, 1), (2, 1)]⟩

def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩
def ledger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩

def base : State :=
  ⟨1, 10, some [1, 2, 3, 4], none, fun _ => none, fun _ => none, none, fun _ => none, fun _ => none,
    fun _ => none, [], none, fun _ => none, 50, 3⟩

def world (s : State) : World State := ⟨ledger, emptyAuthz, s⟩

def bootstrapped : State :=
  { base with authority := some ⟨1, 0, [1, 2, 3, 4], 0, 1, 100, .bootstrap⟩ }

theorem finalize_succeeds :
    (finalizeBeacon crypto ⟨1⟩ (cert none [1])).succeeds (world bootstrapped) = true := by decide +kernel

witness "iroha.consensus.threshold-key-lifecycle.apply.v1" / "FinalizeGlobalBeaconKey" := finalize_succeeds

/-- The identical certificate and roster cannot bootstrap a threshold beacon in a PQ epoch. -/
theorem pq_epoch_refuses_threshold :
    (finalizeBeacon crypto ⟨1⟩ (cert none [1])).succeeds
      (world { base with authority := some ⟨1, 0, [1, 2, 3, 4], 0, 1, 100, .pqV1⟩ }) = false := by
  decide +kernel

theorem install_succeeds :
    (installTle crypto ⟨1⟩ (cert none [1])).succeeds (world base) = true := by decide +kernel

witness "iroha.consensus.threshold-key-lifecycle.apply.v1" / "InstallParliamentTleKey" := install_succeeds

/-- Session 5 is open from height 1 to 100 and recorded in the interval table. -/
def open5 : State :=
  { base with
    tles := fun i => if i = 5 then some tle else none
    lifecycles := fun i => if i = 5 then some ⟨5, 1, 100, 100, none, 0, 3⟩ else none
    intervals := [(1, 100, 5)], activeTle := some 5 }

theorem retire_succeeds :
    (retireTle crypto ⟨1⟩ (cert (some 5) [])).succeeds (world open5) = true := by decide +kernel

witness "iroha.consensus.threshold-key-lifecycle.apply.v1" / "RetireParliamentTleKey" := retire_succeeds

end Iroha.Isi.Witness.RuntimeThreshold
