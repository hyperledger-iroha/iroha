import FastpqDeployPostSigned

/-! Fetch verifier words 82 through 111 at their slid PCs. Each fetch
checks alignment and execute permission for all four bytes in the
resident process. Compare the words before reversing any relocations. -/
namespace Fastpq.Security.DeployCaller
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open PlatformProcess (bytes)
open DeployMach (image fileSize)
open DeployReloc (entry body)
open DeployService (Resident)
set_option maxRecDepth 24000
set_option maxHeartbeats 800000

def fetch (s : Nat) (m : Process) : Option (List Nat) :=
  ContextLink.words m (s+entry+4*82) 30

private theorem words {m : Process} {pc : Nat} {xs : List Nat}
    (eq : ∀ i, (hi : i < xs.length) → IteratorMapping.fetch m (pc+4*i) = some xs[i])
    (n : Nat) (hn : n ≤ xs.length) :
    ContextLink.words m pc n = some (xs.take n) := by
  unfold ContextLink.words
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [List.range_succ,List.mapM_append,ih (by omega),List.take_succ_eq_append_getElem hn]
    simp only [List.mapM_cons,List.mapM_nil,eq n hn]
    rfl

theorem fetched {disk b d : Stack} {sp s cache : Nat} {a : Caller} {m : Process}
    (img : DeployConsumer.Image disk b sp s) (ok : DeployBind.check fileSize disk = true)
    (h : Resident a s cache b m d) :
    fetch s m = some ((body.drop 82).take 30) := by
  have good := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  simp only [DeployVerify.check,Bool.and_eq_true] at good
  have text := img.text.afterReturn h.same
  have code := text.region (.inl rfl) (p:=entry) (b:=DeployFile.encode body)
    (by rw [DeployFile.width,DeployReloc.sizes.1]; decide) (eq_of_beq good.1.1.2)
  have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have page := img.layout.page
  unfold fetch
  apply words _ 30 (by rw [List.length_drop,DeployReloc.sizes.1]; omega)
  intro i hi
  have cap : 82+i < body.length := by rw [List.length_drop] at hi; omega
  rw [List.getElem_drop,show s+entry+4*82+4*i = s+entry+4*(82+i) by omega]
  apply DeployService.fetched h
  have auth : image.text.initProt = 5 ∧ (s+entry+4*(82+i))%4 = 0 ∧
      s+image.text.vm ≤ s+entry+4*(82+i) ∧
      s+entry+4*(82+i)+4 ≤ s+image.text.vm+image.text.size ∧ s+entry+4*(82+i)+4 ≤ 2^64 := by
    rw [DeployReloc.sizes.1] at cap
    change 5 = 5 ∧ _ ∧ s+0x100000000 ≤ _ ∧ _ ≤ s+0x100000000+0x17980000 ∧ _
    unfold entry
    omega
  rw [DeployFile.fetch,DeployStrictExit.selected auth,
    DeployFile.slice code _ _ (by rw [DeployFile.width]; omega),
    DeployFile.extraction body _ cap,DeployFile.decode _ (DeployReloc.widths.1 _ (List.getElem_mem cap))]

#print axioms fetched
end Fastpq.Security.DeployCaller
