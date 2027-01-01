import FastpqDeployPointCompute

/-! Resolve the last two calls of the outer MIR together. The input
to the compression wrapper is the point returned by the actual group
model. Only the final 32 bytes have to agree with the equation. -/
namespace Fastpq.Security.DeployPoint
open SignatureInput
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open WideStack (Stack)
open DecoderRefinement (little)
open DeployMir (Library Slice Halves process)
set_option maxRecDepth 26000
set_option maxHeartbeats 1800000

def withCode (ws : Option (List Nat)) (table : List Nat) : Library :=
  {DeployChallenge.services with group := compute ws table, compress := encode}

theorem replaceTail (ops : Library) (group : Nat → Point → Nat → Option Point)
    (pack : Point → Option Bytes) (m : Stack) (r tail : Slice) (key : Bytes)
    (msg : Hash) (p : Point) (d : Bytes) (k t : Nat)
    (sc : ops.scalar (tail.bytes m) = some (if t < order then some t else none))
    (hash : ops.digest (r.bytes m) key msg = some d)
    (red : ops.reduce d = some k) (neg : ops.negate p = some (opposite p))
    (agree : t < order → ∃ q old, group k (opposite p) t = some q ∧
      ops.group k (opposite p) t = some old ∧ pack q = ops.compress old) :
    process {ops with group,compress := pack} m r tail key msg p =
      process ops m r tail key msg p := by
  by_cases small : t < order
  · obtain ⟨q,old,run,other,same⟩ := agree small
    simp only [process,sc,small,↓reduceIte,hash,red,neg,run,other,same]
  · simp only [process,sc,small,↓reduceIte]

theorem evaluated {v : Slice} {m : Stack} (h : Halves m v)
    {key : Bytes} (msg : Hash) {p : Point} (ok : decodePoint key = some p) :
    DeployMir.Machine.evaluate (withCode (some GroupText.text) GroupText.constants)
      m ⟨v,key,msg,p⟩ = some (.ok (DeployMir.verdict (v.bytes m) key msg p)) := by
  rw [← DeployChallenge.evaluated h msg ok,DeployMir.Machine.refines,DeployMir.Machine.refines]
  change some (DeployMir.verify _ m v key msg p) =
    some (DeployMir.verify DeployChallenge.services m v key msg p)
  rw [DeployMir.borrow h,DeployMir.borrow h]
  have sr : ((v.left 32).bytes m).length = 32 := by
    simp [Slice.bytes,Slice.left,WideStack.get]
  have ss : ((v.right 32).bytes m).length = 32 := by
    simp only [Slice.bytes,WideStack.get,List.length_map,List.length_range,h.rightLen]
  let raw := (v.left 32).bytes m ++ key ++ msg.toList
  let d := Sha.digest raw
  let k := little d % order
  let t := little ((v.right 32).bytes m)
  refine congrArg some (replaceTail DeployChallenge.services
    (compute (some GroupText.text) GroupText.constants) encode m (v.left 32) (v.right 32)
    key msg p d k t (DeployScalar.scalar_eq _ ss)
    (DeployDigest.result sr (strict ok).1 msg) (DeployReduce.result d (Sha.digest_width raw))
    (DeployNegate.call_eq ok DeployNegate.inlineNeg (DeployNegate.result ok)) ?_)
  intro small
  have hk : k < order := Nat.mod_lt _ (by decide)
  obtain ⟨q,run,pack⟩ := computed ok hk small
  exact ⟨q,add (scale k (opposite p)) (scale t basePoint),run,rfl,pack⟩

#print axioms replaceTail
#print axioms evaluated
end Fastpq.Security.DeployPoint
