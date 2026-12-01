import Iroha.Isi.Witness.PrivacySubmissionBase
import Iroha.Isi.Privacy.Components

/-! Success witnesses of the VeRange and Jindo proof submissions: a signed direct submission of the
exact statement with an accepting verifier consumes the signed intent and charges its 100 bytes. -/

namespace Iroha.Isi.Witness.PrivacyComponents
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Components Iroha.Isi.Witness.Privacy

def world : World Submission.State := ⟨emptyLedger, govAuthz, submissionState⟩

def rangeCrypto : Native RangeStatement := ⟨submissionCrypto, fun _ _ _ => true, fun _ => true⟩

/-- One transparent range statement over one point. -/
def range : RangeStatement := ⟨1, true, 1, [5]⟩

theorem veRange_succeeds :
    (veRange rangeCrypto gov (envelope .veRange range)).succeeds world = true := by decide +kernel
witness "iroha.privacy.submit_proof.v1" / "VeRangeRange" := veRange_succeeds

def jindoCrypto : Native JindoStatement := ⟨submissionCrypto, fun _ _ _ => true, fun _ => true⟩

/-- Four distinct commitments of 3072 coefficients and four evaluations. -/
def jindoStatement : JindoStatement :=
  ⟨([1, 2, 3, 4] : List Int).map fun k => List.replicate 3072 k, 5, [1, 2, 3, 4]⟩

theorem jindo_succeeds :
    (jindo jindoCrypto gov (envelope .jindo jindoStatement)).succeeds world = true := by decide +kernel
witness "iroha.privacy.submit_proof.v1" / "JindoBatchedEvaluation" := jindo_succeeds

end Iroha.Isi.Witness.PrivacyComponents
