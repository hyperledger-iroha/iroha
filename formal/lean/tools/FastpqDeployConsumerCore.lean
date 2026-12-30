import FastpqDeployConsumerSession
import FastpqKeyChain

/-! The inlined constructor and its two local arithmetic routines
occupy one interval. Compare that interval with the checked operand
schedule, excluding the different branch at the end. The slot model
reports coordinates and status. It makes no claim about scratch or
registers outside its result. -/
namespace Fastpq.Security.DeployConsumer
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch instructions)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployPhysical (otherwise)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m t disk : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig msg : Bytes}

open SignatureInput (Point decodePoint)
open KeySchedule (Slots)

def region := (KeyText.text.drop 19).take 488

theorem identical : (words.drop 45).take 488 = region := by decide +kernel

def project (slide : Nat) (a : CPU) (slots : Slots) :=
  (instructions a.mem slide a.pc 488).bind fun code =>
    if code = region then some (KeyChain.decode KeyChain.ops slots (get a.mem (a.reg 1).toNat 32))
    else none

theorem projected (h : Image disk b.mem sp slide) (out : Handoff k sig msg m sp slide r b)
    {q : Point} (valid : decodePoint k = some q) (slots : Slots) :
    project slide b slots = some (0,q.x,q.y) := by
  have fetched : instructions b.mem slide b.pc 488 = some region := by
    rw [out.position,h.block 45 488 (by decide),identical]
  rw [project,fetched,Option.bind_some,selected (Eq.refl region),out.key,
      KeyChain.checked.key slots k q valid]

/-- An arbitrary successful run reads the very same compressed point
as the strict validator. This holds for every initial slot assignment. -/
theorem coordinates (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    (yes : Allowed k sig) (v w : Volatile) :
    ∃ b q, run m sp slide r v w = some b ∧ Handoff k sig msg m sp slide r b ∧
      Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide ∧
      decodePoint k = some q ∧ ∀ slots, project slide b slots = some (0,q.x,q.y) := by
  obtain ⟨b,e,_,args,img,iff⟩ := decision h input v w
  obtain ⟨q,valid⟩ := yes.1
  exact ⟨b,q,e,iff.mpr yes,args,img,valid,projected img (iff.mpr yes) valid⟩

#print axioms identical
#print axioms projected
#print axioms coordinates
end Fastpq.Security.DeployConsumer
