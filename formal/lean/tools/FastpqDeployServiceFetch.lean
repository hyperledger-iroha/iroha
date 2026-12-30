import FastpqDeployServiceMap

/-! Recheck the deployed instruction reads in the resident process.
The four instruction bytes require execute permission, while each
indirect branch reads all eight bytes of its data slot. -/
namespace Fastpq.Security.DeployService
open DeployMach (image endVM)
open IteratorMapping (Process readX)
open PlatformProcess (bytes allow)
open ScalarMachine (Caller)
open ImportMemory (Memory)
set_option maxRecDepth 24000
set_option maxHeartbeats 650000

variable {a : Caller} {s cache : Nat} {b d : Memory} {m : Process}

theorem fetched (h : Resident a s cache b m d) {pc w : Nat}
    (r : DeployFile.fetch (bytes m) s pc = some w) : IteratorMapping.fetch m pc = some w := by
  rw [DeployFile.fetch] at r
  split at r
  case isFalse => contradiction
  rename_i ok
  obtain ⟨_,aligned,lo,hi,fit⟩ := ok
  have last : image.text.vm+image.text.size = image.dataConst.vm := rfl
  have limit : image.dataConst.vm ≤ endVM := by decide
  have code (p : Nat) (start : pc ≤ p) (stop : p < pc+4) :
      readX m p = some (bytes m p).toNat := by
    have cell := h.image p ⟨by omega,by omega⟩
    rw [PlatformProcess.bytes_at cell,readX,cell,perm,DeployStrictExit.selected (by omega)]
    simp only [Option.bind_eq_bind,Option.bind_some,
      show IteratorMapping.executable image.text.initProt = true by decide,↓reduceIte]
  rw [IteratorMapping.fetch,DeployStrictExit.selected ⟨aligned,fit⟩,
    code pc (by omega) (by omega),code (pc+1) (by omega) (by omega),
    code (pc+2) (by omega) (by omega),code (pc+3) (by omega) (by omega)]
  exact r

private theorem readSlot (h : Resident a s cache b m d) (l : Locations s cache)
    (p : Nat) (lo : image.dataConst.vm ≤ p) (hi : p+8 ≤ image.linkEdit.vm) :
    allow m false (s+p) 8 = true := by
  have top : image.linkEdit.vm ≤ endVM := by decide
  have low : image.text.vm ≤ image.dataConst.vm := by decide
  have fit := l.fit
  apply PlatformProcess.allowed (by omega)
  intro i small
  refine ⟨_,h.image (s+p+i) ⟨by omega,by omega⟩,?_⟩
  unfold perm
  split
  · omega
  split
  · change IteratorMapping.readable image.dataConst.initProt = true
    decide
  split
  · change IteratorMapping.readable image.data.initProt = true
    decide
  · omega

theorem readable (h : Resident a s cache b m d) (l : Locations s cache) :
    allow m false (s+0x117e8c288) 8 = true ∧
    allow m false (s+0x117e8c4f0) 8 = true ∧
    allow m false (s+0x117e88b88) 8 = true :=
  ⟨readSlot h l _ (by decide) (by decide),readSlot h l _ (by decide) (by decide),
   readSlot h l _ (by decide) (by decide)⟩

#print axioms fetched
#print axioms readable
end Fastpq.Security.DeployService
