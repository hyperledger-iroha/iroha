import FastpqDeployHashCalls

/-! Fetch the deployed padding and compression prefixes through their
first RET. The code after those exits includes error paths. The fixed
length challenge uses a single block and never calls those tails. -/
namespace Fastpq.Security.DeployHash
open DeployVerify (contents readCode)
open DeployFile (within pos instructions)
open DeployMach (image fileSize)
open WideStack (Stack get)
open DeployReloc (normalize)
set_option maxRecDepth 32000
set_option maxHeartbeats 1200000

def rounds := CompressCode.constants.flatMap (DecoderRefinement.writeLE 8)
def check (n : Nat) (disk : Stack) :=
  DeployVerify.check n disk && contents disk padEntry pad &&
  contents disk compressEntry compress &&
  get disk (pos image.constants table) rounds.length == rounds

def recover (m : Stack) (slide : Nat) : Option (List Nat × List Nat) := do
  let left ← instructions m slide (slide+padEntry) 139
  let right ← instructions m slide (slide+compressEntry) 117
  guard (left == pad && right == compress && get m (slide+table) 640 == rounds)
  return (normalize left padFixes,normalize right compressFixes)

theorem lengths : pad.length = 139 ∧ compress.length = 117 ∧ rounds.length = 640 ∧
    within image.code padEntry (4*pad.length) ∧
    within image.code compressEntry (4*compress.length) ∧
    within image.constants table rounds.length ∧
    (∀ w ∈ pad, w < 2^32) ∧ (∀ w ∈ compress, w < 2^32) := by
  have a : pad.all (fun w => decide (w < 2^32)) = true := by decide +kernel
  have b : compress.all (fun w => decide (w < 2^32)) = true := by decide +kernel
  exact ⟨rfl,rfl,rfl,by decide,by decide,by decide,
    fun w hw => of_decide_eq_true (List.all_eq_true.mp a w hw),
    fun w hw => of_decide_eq_true (List.all_eq_true.mp b w hw)⟩

theorem recovered {disk m : Stack} {sp slide : Nat} (h : DeployConsumer.Image disk m sp slide)
    (ok : check fileSize disk = true) :
    DeployVerify.check fileSize disk = true ∧
    recover m slide = some (ContextPad.text,CompressCode.text) := by
  obtain ⟨plen,clen,size,cp,cc,ct,wp,wc⟩ := lengths
  simp only [check,Bool.and_eq_true,beq_iff_eq] at ok
  obtain ⟨⟨⟨prior,p⟩,c⟩,d⟩ := ok
  have l := readCode h cp (by decide) wp p
  have r := readCode h cc (by decide) wc c
  have t := h.text.region (.inr rfl) ct d
  rw [plen] at l
  rw [clen] at r
  rw [size] at t
  refine ⟨prior,?_⟩
  simp only [recover,l,r,t,bind,Option.bind_some,beq_self_eq_true,Bool.and_true,
    restored.1,restored.2]
  rfl

#print axioms lengths
#print axioms recovered
end Fastpq.Security.DeployHash
