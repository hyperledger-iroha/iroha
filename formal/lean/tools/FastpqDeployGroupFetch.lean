import FastpqDeployWideFetch

/-! Fetch the complete group routine and return block from the current
verifier image. Only two ADRP/ADD pairs inside the inline routine change
when linked into the daemon. Both point to the same 96-limb table. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open ContextLink (words)
open DeployReloc (Fix relocate normalize body bodyFixes)
open DeployService (Resident)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

def entry := DeployReloc.entry+4*245
def finish := DeployReloc.entry+4*5791
def table := 0x113695c30

/-- V441–442 and V870–871, relative to V245. -/
def fixes : List Fix := [
  (196,0x900037ee,0xb009a20e),(197,0x912601ce,0x9130c1ce),
  (625,0x900037ee,0xb009a20e),(626,0x912601ce,0x9130c1ce)]

def text := relocate GroupText.text fixes

private def localize (lo n : Nat) : List Fix → List Fix
  | [] => []
  | f::fs =>
    if f.1 < lo ∨ n ≤ f.1-lo then localize lo n fs
    else (f.1-lo,f.2)::localize lo n fs

/-- Restrict either relocation direction to a window of instruction
indices. Edits to the left or right disappear. In-window edits retain
their original order, including repeated edits to a single index. -/
private theorem window (select : Nat × Nat → Nat) (lo n : Nat)
    (ws : List Nat) (fs : List Fix) :
    ((fs.foldl (fun xs f => xs.set f.1 (select f.2)) ws).drop lo).take n =
      (localize lo n fs).foldl (fun xs f => xs.set f.1 (select f.2)) ((ws.drop lo).take n) := by
  induction fs generalizing ws with
  | nil => rfl
  | cons f fs ih =>
    rw [List.foldl_cons,ih,localize]
    by_cases early : f.1 < lo
    · simp only [early,true_or,↓reduceIte,List.drop_set_of_lt early]
    rw [List.drop_set]
    simp only [early,false_or,↓reduceIte]
    by_cases late : n ≤ f.1-lo
    · simp only [late,↓reduceIte,List.take_set_of_le late]
    simp only [late,↓reduceIte,List.take_set,List.foldl_cons]

private def prefixCode :=
  ScalarLink.linked ++ AffineLink.saved ++ ChallengeLink.text ++ WideLink.text ++ AffineLink.text

private theorem before : (GroupLink.body.drop 245).take 5546 = GroupText.text := by
  change (((prefixCode ++ GroupText.text) ++ GroupText.exitCode).drop 245).take 5546 = _
  rw [List.append_assoc,List.drop_left' (show prefixCode.length = 245 by rfl),
    List.take_left' GroupReloc.sizes.1]

private theorem after : (GroupLink.body.drop 5791).take 31 = GroupText.exitCode := by
  have n : (prefixCode ++ GroupText.text).length = 5791 := by
    rw [List.length_append,GroupReloc.sizes.1]
    rfl
  change (((prefixCode ++ GroupText.text) ++ GroupText.exitCode).drop 5791).take 31 = _
  rw [List.drop_left' n,List.take_of_length_le (Nat.le_of_eq GroupReloc.sizes.2.1)]

private theorem grouped : (body.drop 245).take 5546 = text := by
  have eq := window Prod.snd 245 5546 GroupLink.body bodyFixes
  rw [before,show localize 245 5546 bodyFixes = fixes by rfl] at eq
  exact eq

private theorem tail : (body.drop 5791).take 31 = GroupText.exitCode := by
  have eq := window Prod.snd 5791 31 GroupLink.body bodyFixes
  rw [after,show localize 5791 31 bodyFixes = [] by rfl] at eq
  exact eq

theorem restored : normalize text fixes = GroupText.text := by
  have eq := window Prod.fst 245 5546 body bodyFixes
  change ((normalize body bodyFixes).drop 245).take 5546 =
    normalize ((body.drop 245).take 5546) (localize 245 5546 bodyFixes) at eq
  rw [DeployReloc.restored.1,before,grouped,show localize 245 5546 bodyFixes = fixes by rfl] at eq
  exact eq.symm

private theorem rebase (s i : Nat) (bound : i+1 < 5546) :
    GuardControl.address s entry text i 1 =
      GuardControl.address s DeployReloc.entry body (245+i) 1 := by
  have word (j : Nat) (lt : j < 5546) : text[j]! = body[245+j]! := by
    rw [← grouped,List.getElem!_eq_getElem?_getD,List.getElem!_eq_getElem?_getD,
      List.getElem?_take]
    simp only [lt,↓reduceIte,List.getElem?_drop]
  have pc : s+entry+4*i = s+DeployReloc.entry+4*(245+i) := by unfold entry; omega
  simp only [GuardControl.address,pc,word i (by omega),word (i+1) bound,
    Nat.add_assoc 245 i 1]

theorem addresses {s : Nat} (page : s % 16384 = 0) :
    GuardControl.address s entry text 196 1 = s+table ∧
    GuardControl.address s entry text 625 1 = s+table := by
  have eq := (DeployReloc.resolved page).1.addresses
  rw [rebase s 196 (by decide),rebase s 625 (by decide)]
  exact ⟨(eq (441,1,GroupText.table,table) (by decide)).2,
    (eq (870,1,GroupText.table,table) (by decide)).2⟩

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}
  (img : DeployConsumer.Image disk b height s)
  (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)

include img ok h in
theorem group : words m (s+DeployReloc.entry+4*245) 5546 = some text := by
  rw [DeployWide.span img ok h 245 5546 (by rw [DeployReloc.sizes.1]; decide),grouped]

include img ok h in
theorem returned : words m (s+DeployReloc.entry+4*5791) 31 = some GroupText.exitCode := by
  rw [DeployWide.span img ok h 5791 31 (by rw [DeployReloc.sizes.1]; decide),tail]

#print axioms restored
#print axioms addresses
#print axioms group
#print axioms returned
end Fastpq.Security.DeployGroup
