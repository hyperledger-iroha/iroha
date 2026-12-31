import FastpqDeployHashImage

/-! Only five BL displacements and the two immediates of the
compression table address change. The call targets include the
second padding branch, even though a 96-byte transcript skips it. -/
namespace Fastpq.Security.DeployHash
open DeployReloc (Call Pair checked)
open GuardControl (address)
set_option maxRecDepth 32000
set_option maxHeartbeats 1200000

def padCalls : List Call := [
  (23,ContextStubs.zeroPC,zero),(27,ContextStubs.copyPC,copy),
  (54,0x101146d34,0x107c120b4),(70,ContextStubs.zeroPC,zero),(89,ContextStubs.copyPC,copy)]

def compressPairs : List Pair := [(15,1,CompressCode.table,table)]

/-- The two checks compare BL opcodes, the ADRP mask 0x9f00001f
and the ADD mask 0xffc003ff, with the reference and deployed targets. -/
structure Operands (slide : Nat) : Prop where
  padIndices : padFixes.map Prod.fst = [23,27,54,70,89]
  compressIndices : compressFixes.map Prod.fst = [15,16]
  padFields : checked ContextPad.entry padEntry ContextPad.text pad padFixes [] padCalls = true
  compressFields : checked CompressCode.entry compressEntry CompressCode.text compress
    compressFixes compressPairs [] = true
  padSame : ∀ i, i ∉ [23,27,54,70,89] → pad[i]? = ContextPad.text[i]?
  compressSame : ∀ i, i ∉ [15,16] → compress[i]? = CompressCode.text[i]?
  reference : address slide CompressCode.entry CompressCode.text 15 1 = slide+CompressCode.table
  deployed : address slide compressEntry compress 15 1 = slide+table

theorem operands {slide : Nat} (page : slide % 16384 = 0) : Operands slide := by
  refine ⟨rfl,rfl,by decide +kernel,by decide +kernel,?_,?_,?_,?_⟩
  · intro i outside
    simp only [List.mem_cons,List.not_mem_nil,or_false,not_or] at outside
    simp (disch := omega) only [pad,padFixes,DeployReloc.relocate,List.foldl_cons,
      List.foldl_nil,List.getElem?_set_ne]
  · intro i outside
    simp only [List.mem_cons,List.not_mem_nil,or_false,not_or] at outside
    simp (disch := omega) only [compress,compressFixes,DeployReloc.relocate,List.foldl_cons,
      List.foldl_nil,List.getElem?_set_ne]
  · rw [← show address 0 CompressCode.entry CompressCode.text 15 1 = CompressCode.table by decide]
    simp only [address]
    omega
  · rw [← show address 0 compressEntry compress 15 1 = table by decide]
    simp only [address]
    omega

#print axioms operands
end Fastpq.Security.DeployHash
