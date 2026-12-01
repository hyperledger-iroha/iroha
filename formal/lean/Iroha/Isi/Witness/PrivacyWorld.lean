import Iroha.Isi.Witness.PrivacyBase
import Iroha.Isi.Privacy.WorldParams
import Iroha.Isi.Privacy.WorldTransitions
import Iroha.Isi.Privacy.WorldProofHistory

/-! Success witnesses of the confidential parameter registries (Pedersen and Poseidon: publish a
proposed row, then activate it) and of the confidential asset policy (register a verifying key, which
turns a transparent asset convertible, then schedule and cancel a transition to shielded). -/

namespace Iroha.Isi.Witness.PrivacyWorld
open Iroha.Isi.Privacy Iroha.Isi.Witness.Privacy

def run {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

/-! ## Proof pruning

`PruneProofs` has no failing path: for every authority, backend selection and world the model runs to
completion. A pruning that actually evicts a row needs two proofs of one backend, whose retention sort
(`List.mergeSort`, well-founded) the kernel cannot evaluate; the permissionless theorem is the witness. -/

witness "iroha.instruction.v1::zk::PruneProofs" := WorldProofs.prune_permissionless

/-! ## Parameter registries -/

section Params
open WorldParams

def manager : AccountId := ⟨1⟩
def params : World State :=
  ⟨emptyLedger, ⟨fun a => if a = manager then [permission] else [], fun _ => [], fun _ => none⟩,
    fun _ _ => none⟩

/-- A proposed parameter row with identifier 7. -/
def row : Record := ⟨7, 1, 2, some "cid-meta", some "cid-params", ⟨.proposed, none, none⟩⟩
def activate : Lifecycle := ⟨.active, some 10, none⟩

theorem pedersen_publish : (PublishPedersenParams.exec manager row).succeeds params = true := by
  decide +kernel
witness "iroha.instruction.v1::confidential::PublishPedersenParams" := pedersen_publish

theorem poseidon_publish : (PublishPoseidonParams.exec manager row).succeeds params = true := by
  decide +kernel
witness "iroha.instruction.v1::confidential::PublishPoseidonParams" := poseidon_publish

theorem pedersen_activate :
    (SetPedersenParamsLifecycle.exec manager 7 activate).succeeds
      (run (PublishPedersenParams.exec manager row) params) = true := by decide +kernel
witness "iroha.instruction.v1::confidential::SetPedersenParamsLifecycle" := pedersen_activate

theorem poseidon_activate :
    (SetPoseidonParamsLifecycle.exec manager 7 activate).succeeds
      (run (PublishPoseidonParams.exec manager row) params) = true := by decide +kernel
witness "iroha.instruction.v1::confidential::SetPoseidonParamsLifecycle" := poseidon_activate

end Params

/-! ## Confidential asset policy -/

section Policy
open WorldChecks WorldKeys WorldAssets

def hashes : Hashes := ⟨emptyRoot, fun _ _ => emptyRoot, fun _ => 0, fun _ _ _ => 0, fun _ => [1, 2, 3, 4]⟩

def keyId : KeyId := ⟨"pipa-r/pasta", "unshield-full"⟩
def keyRecord : WorldKeys.Record :=
  ⟨1, full, none, "ns", .native, "vesta", 1, 5, 4, 100, some "gas", none, none, none, none,
    some ⟨"pipa-r/pasta", [1, 2, 3, 4]⟩, .active⟩

def asset : AssetDefId := ⟨3⟩

/-- Asset 3 exists and is owned by account 1; height 100, notice and delay 5. -/
def world : World State :=
  ⟨⟨fun d => if d = asset then some ⟨none⟩ else none, fun _ => none, fun _ => 0, fun _ => true⟩, govAuthz,
    ⟨100, none, none, 10, 5, 5,
      ⟨fun k => if k = keyId then some keyRecord else none, fun _ => none⟩,
      fun _ => ⟨1⟩, fun _ => ⟨.transparent, none, none, none, none⟩, fun _ => none, fun _ => none,
      fun _ => false, fun _ => none⟩⟩

theorem register_succeeds : (register hashes gov asset (some keyId)).succeeds world = true := by
  decide +kernel
witness "iroha.instruction.v1::zk::RegisterZkAsset" := register_succeeds

def registered : World State := run (register hashes gov asset (some keyId)) world

def args : ScheduleArgs := ⟨asset, .shielded, 200, 77, some 50⟩

theorem schedule_succeeds : (schedule hashes gov args).succeeds registered = true := by decide +kernel
witness "zk::ScheduleConfidentialPolicyTransition" := schedule_succeeds

theorem cancel_succeeds :
    (cancel hashes gov asset 77).succeeds (run (schedule hashes gov args) registered) = true := by
  decide +kernel
witness "zk::CancelConfidentialPolicyTransition" := cancel_succeeds

end Policy

end Iroha.Isi.Witness.PrivacyWorld
