import FastpqDeployCallerCommit
import FastpqDeployCallerCalls
import FastpqDeployCallerCompress

/-! Fetch the padding code and the continuation after its return
directly from the resident process. Both reads check execute permission
for every byte and keep the deployed instruction operands. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open DeployMach (image fileSize)
open DeployHash (padEntry pad)
open DeployService (Resident)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

def padWords (s : Nat) (m : Process) (i n : Nat) :=
  ContextLink.words m (s+padEntry+4*i) n

def callerWords (m : Process) (pc : Nat) := ContextLink.words m pc 8

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}

private theorem slice {pc i n : Nat} {xs : List Nat} (bound : i+n ≤ xs.length)
    (word : ∀ j, (hj : j < xs.length) → IteratorMapping.fetch m (pc+4*j) = some xs[j]) :
    ContextLink.words m (pc+4*i) n = some ((xs.drop i).take n) := by
  unfold ContextLink.words
  induction n with
  | zero => rfl
  | succ n ih =>
    have hi : n < (xs.drop i).length := by rw [List.length_drop]; omega
    have last : IteratorMapping.fetch m (pc+4*i+4*n) = some ((xs.drop i)[n]'hi) := by
      rw [List.getElem_drop,show pc+4*i+4*n = pc+4*(i+n) by omega]
      exact word _ (by omega)
    rw [List.range_succ,List.mapM_append,ih (by omega),List.take_succ_eq_append_getElem hi]
    simp only [List.mapM_cons,List.mapM_nil,last]
    rfl

theorem padWords_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d)
    (i n : Nat) (bound : i+n ≤ pad.length) :
    padWords s m i n = some ((pad.drop i).take n) := by
  unfold padWords
  apply slice bound
  intro j hj
  apply DeployService.fetched h
  apply DeployBind.callWord ok (img.text.afterReturn h.same) img.layout.page img.layout.fits (.inr rfl)
  exact List.getElem?_eq_getElem hj

theorem callerWords_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check fileSize disk = true) (h : Resident a s cache b m d) :
    callerWords m (s+DeployReloc.entry+4*112) = some ((DeployReloc.body.drop 112).take 8) := by
  have good := (DeployHash.recovered img (DeployBind.accepted ok).1).1
  simp only [DeployVerify.check,Bool.and_eq_true] at good
  have code := (img.text.afterReturn h.same).region (.inl rfl) (p:=DeployReloc.entry) (b:=DeployFile.encode DeployReloc.body)
    (by rw [DeployFile.width,DeployReloc.sizes.1]; decide) (eq_of_beq good.1.1.2)
  have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have page := img.layout.page
  unfold callerWords
  apply slice (by rw [DeployReloc.sizes.1]; decide)
  intro j hj
  apply DeployService.fetched h
  have auth : image.text.initProt = 5 ∧ (s+DeployReloc.entry+4*j)%4 = 0 ∧
      s+image.text.vm ≤ s+DeployReloc.entry+4*j ∧ s+DeployReloc.entry+4*j+4 ≤ s+image.text.vm+image.text.size ∧
      s+DeployReloc.entry+4*j+4 ≤ 2^64 := by
    rw [DeployReloc.sizes.1] at hj
    change 5 = 5 ∧ _ ∧ s+0x100000000 ≤ _ ∧ _ ≤ s+0x100000000+0x17980000 ∧ _
    unfold DeployReloc.entry
    omega
  rw [DeployFile.fetch,DeployStrictExit.selected auth,
    DeployFile.slice code _ _ (by rw [DeployFile.width]; omega),DeployFile.extraction DeployReloc.body _ hj,
    DeployFile.decode _ (DeployReloc.widths.1 _ (List.getElem_mem hj))]

#print axioms padWords_eq
#print axioms callerWords_eq
end Fastpq.Security.DeployPadReturn
