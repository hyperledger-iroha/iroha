import Iroha.Isi.Witness.PrivacyBase
import Iroha.Isi.Privacy.SettlementRotation
import Iroha.Isi.Privacy.SettlementCarriers

/-! Success witnesses of the private-settlement instructions that need no staged barrier: activating a
pool (a two-leaf initial frontier), rotating its governed policy, and aborting an expired bundle that
has no staged locks. Hashes are small arithmetic functions. -/

namespace Iroha.Isi.Witness.PrivacySettlement
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Settlement Iroha.Isi.Witness.Privacy

def crypto : Crypto :=
  ⟨fun _ => true, true, some 5, fun _ _ v => some (v + 100), 2, fun l a b => a + b + l + 3⟩

def route : Route := ⟨1, 1, 3⟩
def key : PoolKey := ⟨route, 4⟩

def start : State :=
  ⟨ctx, fun _ => none, fun l => if l = 1 then some ⟨1, 3, 1, none⟩ else none, fun _ => none, fun _ => none,
    fun _ => none, [], []⟩

def world (s : State) : World State := ⟨emptyLedger, govAuthz, s⟩

def revision : Revision := ⟨2, 1, 1, 5, none, 9⟩
def governance : Governance := ⟨1, key, 7, revision, []⟩

theorem activate_succeeds : (activate crypto gov governance [10, 20]).succeeds (world start) = true := by
  decide +kernel
witness "iroha.private_settlement.activate_pool.v1" := activate_succeeds

def run (p : Prog State Unit) (w : World State) : World State :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def activated : World State := run (activate crypto gov governance [10, 20]) (world start)

/-- Rotate to revision 2 (new audit, later epoch, activation at the current height). -/
def rotated : Governance := ⟨1, key, 7, ⟨3, 2, 2, 10, none, 12⟩, []⟩

theorem rotate_succeeds : (rotate crypto gov 9 rotated).succeeds activated = true := by decide +kernel
witness "iroha.private_settlement.rotate_pool_policy.v1" := rotate_succeeds

/-! ## Abort -/

def manifest : Manifest :=
  ⟨1, 1, 55, 1, 5, gov, none, ⟨none, [], none⟩, 7, 2, 0,
    [⟨0, ⟨⟨1, 1, 3⟩, 4⟩, 2, 2, 2, 2, 2⟩, ⟨1, ⟨⟨2, 1, 3⟩, 4⟩, 2, 2, 2, 2, 2⟩]⟩

def wire : Wire :=
  ⟨fun _ => some 7, fun _ => some 55, fun _ => some 66, fun _ => none, fun _ => 0, fun _ _ => none,
    fun _ => some .bls, fun _ _ => true, fun _ _ _ => true, fun _ _ _ => true, fun _ _ _ _ => none⟩

def material : Material :=
  ⟨wire, crypto, ⟨fun _ => none, fun _ => none, fun _ => none⟩, fun _ _ => some 77, fun _ _ => none,
    fun _ => none, fun _ _ => none, fun _ => none, fun _ => none, fun _ => 0,
    fun _ _ => none, fun _ _ => 0, fun _ _ => 0, fun _ _ _ => ⟨0⟩⟩

def carrier : CarrierState :=
  ⟨start, 1, none, policy, some ⟨66, 77, 100, 100, true, false⟩, [], fun _ => none, fun _ => none,
    fun _ => none, fun _ => none, fun _ => none, fun _ => [], fun _ => [], fun _ => none,
    fun _ p => p.isNone, fun _ => (0, []), fun _ => none, 0⟩

theorem abort_succeeds :
    (abort material gov manifest .expired).succeeds ⟨emptyLedger, govAuthz, carrier⟩ = true := by
  decide +kernel
witness "iroha.private_settlement.abort_atomic_bundle.v1" := abort_succeeds

end Iroha.Isi.Witness.PrivacySettlement
