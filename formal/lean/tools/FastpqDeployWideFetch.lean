import FastpqDeployPadReturnFetch

/-! Read an arbitrary interval of the deployed verifier from the current
process. The saved scalar copy, digest reduction and affine setup have
the same operands as their reference slices at every admitted slide. -/
namespace Fastpq.Security.DeployWide
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open DeployMach (image fileSize)
open DeployReloc (entry body)
open DeployService (Resident)
set_option maxRecDepth 32000
set_option maxHeartbeats 1400000

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}
variable (img : DeployConsumer.Image disk b height s)
  (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d)

include img ok h

private theorem word (j : Nat) (hj : j < body.length) :
    IteratorMapping.fetch m (s+entry+4*j) = some body[j] := by
  have good := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  simp only [DeployVerify.check,Bool.and_eq_true] at good
  have code := (img.text.afterReturn h.same).region (.inl rfl) (p:=entry)
    (b:=DeployFile.encode body) (by rw [DeployFile.width,DeployReloc.sizes.1]; decide)
    (eq_of_beq good.1.1.2)
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have page := img.layout.page
  have auth : image.text.initProt = 5 ∧ (s+entry+4*j)%4 = 0 ∧
      s+image.text.vm ≤ s+entry+4*j ∧ s+entry+4*j+4 ≤ s+image.text.vm+image.text.size ∧
      s+entry+4*j+4 ≤ 2^64 := by
    rw [DeployReloc.sizes.1] at hj
    change 5 = 5 ∧ _ ∧ s+0x100000000 ≤ _ ∧ _ ≤ s+0x100000000+0x17980000 ∧ _
    unfold entry
    omega
  apply DeployService.fetched h
  rw [DeployFile.fetch,DeployStrictExit.selected auth,
    DeployFile.slice code _ _ (by rw [DeployFile.width]; omega),DeployFile.extraction body _ hj,
    DeployFile.decode _ (DeployReloc.widths.1 _ (List.getElem_mem hj))]

/-- Permission-checked fetch of n words starting at verifier word i. -/
theorem span (i n : Nat) (bound : i+n ≤ body.length) :
    ContextLink.words m (s+entry+4*i) n = some ((body.drop i).take n) := by
  unfold ContextLink.words
  induction n with
  | zero => rfl
  | succ n ih =>
    have hi : n < (body.drop i).length := by rw [List.length_drop]; omega
    have last : IteratorMapping.fetch m (s+entry+4*i+4*n) = some ((body.drop i)[n]'hi) := by
      rw [List.getElem_drop,show s+entry+4*i+4*n = s+entry+4*(i+n) by omega]
      exact word img ok h _ (by omega)
    rw [List.range_succ,List.mapM_append,ih (by omega),List.take_succ_eq_append_getElem hi]
    simp only [List.mapM_cons,List.mapM_nil,last]
    rfl

theorem saved : ContextLink.words m (s+entry+4*52) 2 = some AffineLink.saved := by
  rw [span img ok h _ _ (by rw [DeployReloc.sizes.1]; decide)]
  decide +kernel

theorem wide : ContextLink.words m (s+entry+4*120) 89 = some WideLink.text := by
  rw [span img ok h _ _ (by rw [DeployReloc.sizes.1]; decide)]
  decide +kernel

theorem affine : ContextLink.words m (s+entry+4*209) 36 = some AffineLink.text := by
  rw [span img ok h _ _ (by rw [DeployReloc.sizes.1]; decide)]
  decide +kernel

#print axioms span
#print axioms saved
#print axioms wide
#print axioms affine
end Fastpq.Security.DeployWide
