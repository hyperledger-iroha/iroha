import FastpqDeployChallengeFrame

/-! Instantiate four services of the signature MIR interpreter together.
The short scalar rejection bypasses digest, reduction and negation. -/
namespace Fastpq.Security.DeployChallenge
open WideStack (Stack sp)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (Point order decodePoint)
open DecoderRefinement (little)
open IteratorMapping (Process)
open GuardSave (CPU)
set_option maxRecDepth 24000
set_option maxHeartbeats 1600000

def services : DeployMir.Library := {DeployNegate.services with
  digest := DeployDigest.call, reduce := DeployReduce.call DeployReduce.inlineReduce}

theorem replaceCalls (ops : DeployMir.Library) (digest : Bytes → Bytes → Hash → Option Bytes)
    (reduce : Bytes → Option Nat) (m : Stack) (r tail : DeployMir.Slice) (k : Bytes)
    (msg : Hash) (q : Point) (d : Bytes)
    (hash : digest (r.bytes m) k msg = some d) (plain : ops.digest (r.bytes m) k msg = some d)
    (reduced : reduce d = ops.reduce d) :
    DeployMir.process {ops with digest,reduce} m r tail k msg q =
      DeployMir.process ops m r tail k msg q := by
  simp only [DeployMir.process,hash,plain,reduced]

theorem evaluated {v : DeployMir.Slice} {m : Stack} (h : DeployMir.Halves m v)
    {k : Bytes} (msg : Hash) {q : Point} (point : decodePoint k = some q) :
    DeployMir.Machine.evaluate services m ⟨v,k,msg,q⟩ =
      some (.ok (DeployMir.verdict (v.bytes m) k msg q)) := by
  rw [← DeployNegate.evaluated h msg point,DeployMir.Machine.refines,DeployMir.Machine.refines]
  change some (DeployMir.verify services m v k msg q) =
    some (DeployMir.verify DeployNegate.services m v k msg q)
  let r := (v.left 32).bytes m
  have size : r.length = 32 := by simp [r,DeployMir.Slice.bytes,DeployMir.Slice.left,WideStack.get]
  let d := SignatureInput.Sha.digest (r ++ k ++ msg.toList)
  rw [DeployMir.borrow h,DeployMir.borrow h]
  exact congrArg some (replaceCalls DeployNegate.services DeployDigest.call
    (DeployReduce.call DeployReduce.inlineReduce) m (v.left 32) (v.right 32) k msg q d
    (DeployDigest.result size (SignatureInput.strict point).1 msg) rfl
    (DeployReduce.result d (SignatureInput.Sha.digest_width _)))

noncomputable section
def AtEntry (s cache : Nat) (t : CPU) (prior : Process) (k sig : Bytes) (msg : Hash)
    (q : Point) : Prop :=
  (∀ size lib, DeployObject.certify size lib = true →
    ∃ ws rows, DeployObject.extract size lib = some (ws,rows) ∧
      DeployReduce.assemble DeployReduce.template = some ((ws.drop 133).take 76)) ∧
  ∃ al deep fit mid,
    let a := DeployVerify.caller t al deep fit
    let m := DeployRelink.mapped s cache t al deep fit prior
    DeploySig.stage s a m = some mid ∧
    (little (sig.drop 32) < order →
      DeploySig.gate mid (sp a) (s+DeployReloc.entry+4*13) = some (52,1,0,4) ∧
      ∀ reg, ∃ pending,
        DeployCaller.execute s a mid reg (DeployCaller.scratch a t.mem sig reg) = some pending ∧
        Reached s a pending q (sig.take 32) k msg)

theorem atEntry {s cache : Nat} {t : CPU} {prior : Process} {k sig : Bytes} {msg : Hash}
    {q : Point} (hs : sig.length = 64) (hk : k.length = 32)
    (entry : DeployNegate.AtEntry s cache t prior k sig msg q) :
    AtEntry s cache t prior k sig msg q := by
  obtain ⟨_,al,deep,fit,mid,stage,calls⟩ := entry
  refine ⟨fun _ _ h => DeployReduce.archived h,al,deep,fit,mid,stage,?_⟩
  intro small
  obtain ⟨gate,all⟩ := calls small
  refine ⟨gate,?_⟩
  intro reg
  obtain ⟨pending,run,h⟩ := all reg
  exact ⟨pending,run,reached hs hk h⟩

#print axioms replaceCalls
#print axioms evaluated
#print axioms atEntry
end
end Fastpq.Security.DeployChallenge
