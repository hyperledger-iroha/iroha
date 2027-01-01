import FastpqDeployPointOutput
import FastpqDeployEncodeResult

/-! Compare the compressed encodings of the two group results. The
native projection produces affine coordinates. The signature formula
can represent the same output with a different projective scale. -/
namespace Fastpq.Security.DeployPoint
open SignatureInput
open NoritoProof (Bytes)
open GroupLookup (Stack)
open DeployGroup (Products)
set_option maxRecDepth 24000
set_option maxHeartbeats 1500000

def encode (p : Point) : Option Bytes := DeployEncode.call p.x p.y

theorem encoded {p : Products} (valid : p.Valid) :
    encode p.point = some (compress p.point) := by
  rw [← packed_eq valid]
  exact DeployEncode.result _ _

theorem complete {key : Bytes} {p : Point} (ok : decodePoint key = some p)
    {k t : Nat} (hk : k < order) (ht : t < order)
    (scratch : Stack) (regs : GroupOps.State) :
    ∃ out, DeployGroup.evaluate GroupText.text GroupText.constants GroupText.constants
      scratch regs (opposite p) k t = some out ∧
      out.Valid ∧ encode out.point =
        some (compress (add (scale k (opposite p)) (scale t basePoint))) := by
  have v : ScalarLink.Valid 0 := by constructor <;> decide
  have h := GroupLink.mapped (fun _ => 0) (fun _ => none) v
  obtain ⟨q,ran,same⟩ := GroupEquation.decision h v ok k t hk ht scratch regs
  have eq := (DeployGroup.evaluate_eq h v scratch regs (opposite p) k t).trans ran
  obtain ⟨out,run,point⟩ := Option.map_eq_some_iff.mp eq
  have valid := DeployGroup.evaluate_valid run
  exact ⟨out,run,valid,(encoded valid).trans (congrArg some ((congrArg compress point).trans same))⟩

def compute (code : Option (List Nat)) (table : List Nat) (k : Nat) (p : Point) (t : Nat) :
    Option Point := do
  let ws ← code
  let result ← DeployGroup.evaluate ws table table (fun _ => 0) SignatureExit.scratch p k t
  return result.point

theorem computed {key : Bytes} {p : Point} (ok : decodePoint key = some p)
    {k t : Nat} (hk : k < order) (ht : t < order) :
    ∃ q, compute (some GroupText.text) GroupText.constants k (opposite p) t = some q ∧
      encode q = some (compress (add (scale k (opposite p)) (scale t basePoint))) := by
  obtain ⟨out,run,_,same⟩ := complete ok hk ht (fun _ => 0) SignatureExit.scratch
  refine ⟨out.point,?_,same⟩
  rw [compute,Option.bind_eq_bind,Option.bind_some,run,Option.bind_eq_bind,Option.bind_some]
  rfl

#print axioms encoded
#print axioms complete
#print axioms computed
end Fastpq.Security.DeployPoint
