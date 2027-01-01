import FastpqDeployGroupField

/-! Re-storing a field read from a writable span preserves the entire
process, including every cell's permissions and backing file offset. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open PlatformProcess (allow bytes)
open WideStack (get)
open ChallengeStack (word)
open DecoderRefinement (writeLE)
open DeployPadReturn (patch)

private theorem patch_get (m : Process) (p n : Nat) :
    patch m p (get (bytes m) p n) = m := by
  funext i
  unfold patch
  split
  · next h =>
    have hi : i-p < (get (bytes m) p n).length := by omega
    simp only [WideStack.put,h.1,↓reduceIte,List.getElem?_eq_getElem hi]
    simp only [WideStack.get,List.getElem_map,List.getElem_range,Nat.add_sub_of_le h.1,Option.getD_some]
    unfold bytes
    cases m i <;> rfl
  · rfl

private theorem patch_word (m : Process) (p : Nat) :
    patch m p (writeLE 8 (word (bytes m) p).toNat) = m := by
  have h := CompactFields.write_little (get (bytes m) p 8)
  rw [show (get (bytes m) p 8).length = 8 by simp [WideStack.get]] at h
  rw [word,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h.2,h.1,patch_get]

private theorem pair_same {m : Process} {p : Nat} (wr : allow m true p 16 = true) :
    DeployWide.pair m p (word (bytes m) p) (word (bytes m) (p+8)) = some m := by
  simp only [DeployWide.pair,guard,wr,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some,patch_word]

theorem putField_same {m : Process} {p : Nat} {f : GroupScan.Field}
    (wr : allow m true p 32 = true) (read : getField m p = some f) :
    putField m p f = some m := by
  obtain ⟨fit,ok⟩ := PlatformProcess.allow_iff.mp wr
  have lo : allow m true p 16 = true :=
    PlatformProcess.allowed (by omega) (fun i hi => ok i (by omega))
  have hi : allow m true (p+16) 16 = true := by
    apply PlatformProcess.allowed (by omega)
    intro i h
    rw [Nat.add_assoc]
    exact ok (16+i) (by omega)
  cases x : allow m false p 16 <;> cases y : allow m false (p+16) 16 <;>
    simp only [getField,guard,x,y,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some] at read <;> try contradiction
  rw [← Option.some.inj read]
  simp only [putField,DeployReturn.storeRegs,Nat.toUInt64,UInt64.ofNat_toNat,pair_same lo,
    Option.bind_eq_bind,Option.bind_some]
  exact pair_same hi

#print axioms putField_same
end Fastpq.Security.DeployGroup
