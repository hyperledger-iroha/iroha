import Iroha.Isi.Governance.Economic
import Iroha.Isi.Witness.AnonParliament

/-! The success witness assumes a qualified production ballot. This release has no qualification
record, so the unqualified case below describes its current refusal. -/

namespace Iroha.Isi.Witness.Anon
open Iroha Iroha.Isi.Governance.Anonymous

def economicInput : Economic.Input where
  selected := true
  protocol := fun _ => false
  framesValid := true
  createAttempt := true
  operation := 1
  requestDigest := 83
  business := 12
  facility := 12
  motionFacility := 12
  mandate := 99
  motionHash := 99
  prior := 3
  revision := fun f => if f = 12 then some 3 else none
  recusals := [m 14]
  qualified := true
  admitted := true
  request := { request with isEconomic := true, risk := 2, pipeline := maximumPolicy.required }
  sequence := 0

def economicWorld : World State :=
  { mk a0 with fam := { st a0 with
      production := true, candidatePolicy := false
      freeze := fun _ => some { policy with required := maximumPolicy.required } } }

theorem economic_succeeds :
    (Economic.exec env (m 14) economicInput).succeeds economicWorld = true := by decide +kernel

witness "iroha.governance.economics.execute.v1" := economic_succeeds

theorem economic_rejections :
    let accepts := fun input => (Economic.exec env (m 14) input).succeeds economicWorld
    accepts { economicInput with createAttempt := false } = false ∧
    accepts { economicInput with operation := 0 } = false ∧
    accepts { economicInput with facility := 0 } = false ∧
    accepts { economicInput with mandate := 0 } = false ∧
    accepts { economicInput with prior := 2 } = false ∧
    accepts { economicInput with motionHash := 100 } = false ∧
    accepts { economicInput with recusals := [] } = false ∧
    accepts { economicInput with qualified := false } = false ∧
    accepts { economicInput with selected := false } = false ∧
    accepts { economicInput with request := { economicInput.request with isEconomic := false } } = false ∧
    accepts { economicInput with request := { economicInput.request with risk := 0 } } = false ∧
    accepts { economicInput with request := { economicInput.request with pipeline := [.rules, .policy] } } = false ∧
    (CreateAttempt.exec env (m 14) economicInput.request 0).succeeds economicWorld = false ∧
    (CreateAttempt.exec env (m 14) economicInput.request 0).succeeds (mk a0) = false := by
  decide +kernel

theorem repeated_operation_refused :
    let w := { economicWorld with fam := { economicWorld.fam with
      economicReceipts := fun k => if k = 1 then some 83 else none } }
    (Economic.exec env (m 14) economicInput).succeeds w = false := by decide +kernel

theorem economic_transitions :
    let a := { a0 with isEconomic := true }
    let s := { st a with economicEligible := fun _ c => c != m 14,
                         findingMatches := fun _ i r => i == 500 && r == 42 }
    candidates s a = [m 11, m 12, m 13, m 15] ∧
    economicTransition s a (.escalateRisk 3) = false ∧
    economicTransition s a .closeQualificationEarly = false ∧
    economicTransition s a (.closePhaseEarly 500 0) = false ∧
    economicTransition s a (.endorsePublicFinding 500 43) = false ∧
    economicTransition s a (.endorsePublicFinding 500 42) = true := by
  decide +kernel

end Iroha.Isi.Witness.Anon
