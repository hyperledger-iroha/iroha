import FastpqDeployCallerFinish

/-! Fetch the argument saves and the three update call sequences in
program order. Both slices use the relocated verifier words and require
execute permission for every instruction byte in the same process. -/
namespace Fastpq.Security.DeployArgs
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open DeployMach (image fileSize)
open DeployReloc (entry body)
open DeployService (Resident)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

def fetch (s : Nat) (m : Process) : Option (List Nat × List Nat) := do
  let saved ← ContextLink.words m (s+entry+4*7) 4
  let calls ← ContextLink.words m (s+entry+4*70) 12
  return (saved,calls)

variable {disk b d : Stack} {sp s cache : Nat} {a : Caller} {m : Process}

private theorem slice (img : DeployConsumer.Image disk b sp s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d)
    (first n : Nat) (fit : first+n ≤ body.length) :
    ContextLink.words m (s+entry+4*first) n = some ((body.drop first).take n) := by
  have good := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  simp only [DeployVerify.check,Bool.and_eq_true] at good
  have code := (img.text.afterReturn h.same).region (.inl rfl) (p:=entry) (b:=DeployFile.encode body)
    (by rw [DeployFile.width,DeployReloc.sizes.1]; decide) (eq_of_beq good.1.1.2)
  have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have page := img.layout.page
  unfold ContextLink.words
  induction n with
  | zero => rfl
  | succ n ih =>
    have cap : first+n < body.length := by omega
    have hi : n < (body.drop first).length := by rw [List.length_drop]; omega
    have word : IteratorMapping.fetch m (s+entry+4*first+4*n) =
        some ((body.drop first)[n]'hi) := by
      rw [List.getElem_drop,show s+entry+4*first+4*n = s+entry+4*(first+n) by omega]
      apply DeployService.fetched h
      have auth : image.text.initProt = 5 ∧ (s+entry+4*(first+n))%4 = 0 ∧
          s+image.text.vm ≤ s+entry+4*(first+n) ∧
          s+entry+4*(first+n)+4 ≤ s+image.text.vm+image.text.size ∧
          s+entry+4*(first+n)+4 ≤ 2^64 := by
        rw [DeployReloc.sizes.1] at cap
        change 5 = 5 ∧ _ ∧ s+0x100000000 ≤ _ ∧ _ ≤ s+0x100000000+0x17980000 ∧ _
        unfold entry
        omega
      rw [DeployFile.fetch,DeployStrictExit.selected auth,
        DeployFile.slice code _ _ (by rw [DeployFile.width]; omega),
        DeployFile.extraction body _ cap,DeployFile.decode _ (DeployReloc.widths.1 _ (List.getElem_mem cap))]
    rw [List.range_succ,List.mapM_append,ih (by omega),List.take_succ_eq_append_getElem hi]
    simp only [List.mapM_cons,List.mapM_nil,word]
    rfl

theorem fetched (img : DeployConsumer.Image disk b sp s) (ok : DeployBind.check fileSize disk = true)
    (h : Resident a s cache b m d) :
    fetch s m = some ((body.drop 7).take 4, (body.drop 70).take 12) := by
  rw [fetch,slice img ok h 7 4 (by rw [DeployReloc.sizes.1]; decide),
    slice img ok h 70 12 (by rw [DeployReloc.sizes.1]; decide)]
  rfl

#print axioms fetched
end Fastpq.Security.DeployArgs
