import Iroha.Isi.Witness.PrivacySubmissionBase
import Iroha.Isi.Privacy.PgcPayment

/-! Success witness of an anonymous PGC payment: a pool of sixteen accounts bootstrapped at epoch 1 is
advanced to epoch 2 by a direct signed submission whose verifier returns fresh ciphertexts. -/

namespace Iroha.Isi.Witness.PrivacyPgcPayment
open Iroha.Isi.Privacy Iroha.Isi.Privacy.PgcPayment Iroha.Isi.Privacy.PgcSnapshot Iroha.Isi.Witness.Privacy

def group : RootGroup := ⟨.pgc, .pool 1, .pgc⟩

def hashes : PgcSnapshot.Hashes := ⟨fun _ e _ _ => some (100 + e), fun _ _ => some 5, fun _ => true⟩

def bootstrapOrigin : Origin := .bootstrap 3 4 9
def accounts : List (Pgc.Account × Nat × Origin) :=
  (List.range 16).map fun i => (⟨i + 1, 100, 200⟩, 1, bootstrapOrigin)

def entry : Entry := ⟨1, 101, .bootstrap 3 4 9⟩

def tables : Tables :=
  ⟨fun _ => some ⟨5, 101, 3, 4⟩, fun _ => [entry], fun _ => some ⟨entry, none, 1⟩, fun _ => accounts⟩

def statement : Statement :=
  ⟨1, 101, 1, 102, 2, (List.range 16).map (· + 1), (List.range 16).map fun _ => (7, 8), 2⟩

def native : Native :=
  ⟨submissionCrypto, hashes, fun _ _ _ as => some (as.map fun _ => (7, 8))⟩

theorem payment_succeeds :
    (exec native gov (envelope .pgc statement)).succeeds
      ⟨emptyLedger, govAuthz, ⟨submissionState, tables⟩⟩ = true := by decide +kernel
witness "iroha.privacy.submit_proof.v1" / "AnonymousPgcPayment" := payment_succeeds

end Iroha.Isi.Witness.PrivacyPgcPayment
