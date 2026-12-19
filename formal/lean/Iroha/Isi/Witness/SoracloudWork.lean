import Iroha.Core.Witness
import Iroha.Isi.Soracloud.Witness
import Iroha.Isi.Soracloud.ModelEntry
import Iroha.Isi.Soracloud.TrainingRetry
import Iroha.Isi.Soracloud.HfRenewEntry
import Iroha.Isi.Soracloud.HfLeave
import Iroha.Isi.Soracloud.HfJoinEntry

/-! Success witnesses of the training, model-weight, uploaded-model and shared-lease instructions of
Soracloud, on the base world of `Iroha.Isi.Soracloud.Witness` with a funded ledger: alice holds
`CanManageSoracloud` and 10^6 units of asset 1, whose fee sink is account 99, and service 7
trains and serves models. Each world is the model's own successor of the previous instruction. -/

namespace Iroha.Isi.Witness.SoracloudWork
open Iroha Iroha.Isi.Soracloud Iroha.Isi.Soracloud.Witness

def after {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def usd : AssetDefId := ⟨1⟩
def sink : AccountId := ⟨99⟩

/-- Uploaded bundle 33 is pinned with 120 ciphertext bytes; every payment settles without fees. -/
def workEnv : Env :=
  { env with
    feePolicy := some (usd, sink), transferPlan := fun _ _ _ _ => some []
    maxPlaintextBytes := 1000, maxChunks := 10
    pins := fun m => if m = 33 then some ⟨true, 33, 120⟩ else none }

def workLedger : Ledger :=
  ⟨fun d => if d = usd then some ⟨none⟩ else none,
   fun k => if k = ⟨alice, usd, .global⟩ then some 1000000 else none, fun _ => 1000000, fun _ => true⟩

def work : W := { world with ledger := workLedger, fam := { state with env := workEnv } }

def sig : AccountId → Bool := fun _ => true

/-! ## Training -/

def start (job : Nat) (target : Nat) : Training.Start.Args :=
  ⟨7, 3, job, 2, target, 5, 2, 1, 100, 100, sig, true⟩

theorem start_succeeds : (Training.Start.exec alice (start 20 10)).succeeds work = true := by
  decide +kernel
witness "soracloud::StartSoracloudTrainingJob" := start_succeeds

def started : W := after (Training.Start.exec alice (start 20 10)) work

theorem checkpoint_succeeds : (Training.Checkpoint.exec alice ⟨7, 20, 5, 10, sig, true⟩).succeeds started = true := by
  decide +kernel
witness "soracloud::CheckpointSoracloudTrainingJob" := checkpoint_succeeds

theorem retry_succeeds : (Training.Retry.exec alice ⟨7, 20, 10, sig, true⟩).succeeds started = true := by
  decide +kernel
witness "soracloud::RetrySoracloudTrainingJob" := retry_succeeds

/-! ## Model artifacts and weights -/

/-- Train job `job` to completion in one checkpoint. -/
def trained (job : Nat) (w : W) : W :=
  after (Training.Checkpoint.exec alice ⟨7, job, 5, 10, sig, true⟩)
    (after (Training.Start.exec alice (start job 5)) w)

def hashes : WeightHashes := ⟨1, 2, 3, 4, 5⟩

def artifactArgs (job : Nat) : Model.RegisterArtifact.Args := ⟨7, 3, job, hashes, sig, true⟩

theorem artifact_succeeds : (Model.RegisterArtifact.exec alice (artifactArgs 5)).succeeds (trained 5 work) = true := by
  decide +kernel
witness "soracloud::RegisterSoracloudModelArtifact" := artifact_succeeds

def withArtifact (job : Nat) (w : W) : W :=
  after (Model.RegisterArtifact.exec alice (artifactArgs job)) (trained job w)

def weightArgs (weight job : Nat) (parent : Option Nat) : Model.RegisterWeight.Args :=
  ⟨7, 3, weight, job, parent, hashes, sig, true⟩

theorem weight_succeeds : (Model.RegisterWeight.exec alice (weightArgs 11 5 none)).succeeds
    (withArtifact 5 work) = true := by decide +kernel
witness "soracloud::RegisterSoracloudModelWeight" := weight_succeeds

def weight11 : W := after (Model.RegisterWeight.exec alice (weightArgs 11 5 none)) (withArtifact 5 work)

theorem promote_succeeds : (Model.Promote.exec alice ⟨7, 3, 11, true, sig, true⟩).succeeds weight11 = true := by
  decide +kernel
witness "soracloud::PromoteSoracloudModelWeight" := promote_succeeds

/-- A second weight 12 is promoted, then the registry returns to weight 11. -/
def promoted12 : W :=
  after (Model.Promote.exec alice ⟨7, 3, 12, true, sig, true⟩)
    (after (Model.RegisterWeight.exec alice (weightArgs 12 6 (some 11))) (withArtifact 6
      (after (Model.Promote.exec alice ⟨7, 3, 11, true, sig, true⟩) weight11)))

theorem rollback_succeeds : (Model.Rollback.exec alice ⟨7, 3, 11, 10, sig, true⟩).succeeds promoted12 = true := by
  decide +kernel
witness "soracloud::RollbackSoracloudModelWeight" := rollback_succeeds

/-! ## Uploaded model bundle (priced at 50 units) -/

def upload : Upload := ⟨7, 3, 30, 31, 32, 2, 100, 120, 33, 50⟩

theorem uploadRegister_succeeds : (Uploaded.Register.exec alice ⟨upload, sig, true⟩).succeeds work = true := by
  decide +kernel
witness "soracloud::RegisterSoracloudUploadedModelBundle" := uploadRegister_succeeds

def uploaded : W := after (Uploaded.Register.exec alice ⟨upload, sig, true⟩) work

theorem uploadFinalize_succeeds : (Uploaded.Finalize.exec alice ⟨7, 3, 3, 40, 30, 31, hashes, sig, true⟩).succeeds
    uploaded = true := by decide +kernel
witness "soracloud::FinalizeSoracloudUploadedModelBundle" := uploadFinalize_succeeds

def finalized : W :=
  after (Uploaded.Finalize.exec alice ⟨7, 3, 3, 40, 30, 31, hashes, sig, true⟩) uploaded

theorem upload_requires_approval_and_pin :
    let service := { bundle 1 with training := false, inference := true }
    let inference := { finalized with fam.svc.revisions := fun _ _ => some service }
    let promote := Model.Promote.exec alice ⟨7, 3, 30, true, sig, true⟩
    (Model.Rollback.exec alice ⟨7, 3, 30, 10, sig, true⟩).succeeds inference = false ∧
      (Model.Promote.exec alice ⟨7, 3, 30, false, sig, true⟩).succeeds inference = false ∧
      promote.succeeds {inference with fam.env.pins := fun _ => none} = false ∧
      promote.succeeds inference = true := by
  decide +kernel

/-! ## Shared leases (fee 1000 per window of 100 ms) -/

def hf : Hf.Args := ⟨1, 1, 7, none, 100, usd, 1000, sig, true⟩

theorem hfJoin_succeeds : (Hf.Join.exec alice hf).succeeds work = true := by decide +kernel
witness "soracloud::JoinSoracloudHfSharedLease" := hfJoin_succeeds

def hfJoined : W := after (Hf.Join.exec alice hf) work

theorem hfRenew_succeeds : (Hf.Renew.exec alice hf).succeeds hfJoined = true := by decide +kernel
witness "soracloud::RenewSoracloudHfSharedLease" := hfRenew_succeeds

theorem hfLeave_succeeds : (Hf.Leave.exec alice ⟨1, 1, 100, sig, true⟩).succeeds hfJoined = true := by
  decide +kernel
witness "soracloud::LeaveSoracloudHfSharedLease" := hfLeave_succeeds

end Iroha.Isi.Witness.SoracloudWork
