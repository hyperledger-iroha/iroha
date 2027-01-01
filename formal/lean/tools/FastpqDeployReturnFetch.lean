import FastpqDeployGroupFetch

/-! Fetch the verifier prologue and the two six-word group frame
sequences directly from the deployed process. None of their words
overlaps an address operand changed by the linker. -/
namespace Fastpq.Security.DeployReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open ContextLink (words)
open DeployReloc (entry body bodyFixes)
open DeployService (Resident)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

private theorem unchanged {s : Nat} (page : s%16384 = 0) (i n : Nat)
    (gap : (bodyFixes.map Prod.fst).all (fun p => decide (p < i ∨ i+n ≤ p)) = true) :
    (body.drop i).take n = (GroupLink.body.drop i).take n := by
  apply List.ext_getElem?
  intro j
  rw [List.getElem?_take,List.getElem?_take]
  split
  · rw [List.getElem?_drop,List.getElem?_drop]
    apply (DeployReloc.resolved page).1.untouched
    intro mem
    have := of_decide_eq_true (List.all_eq_true.mp gap _ mem)
    omega
  · rfl

private def prefixCode :=
  ScalarLink.linked ++ AffineLink.saved ++ ChallengeLink.text ++ WideLink.text ++ AffineLink.text

private theorem frame (off : Nat) (fit : off+6 ≤ 5546) :
    (GroupLink.body.drop (245+off)).take 6 = (GroupText.text.drop off).take 6 := by
  have n := GroupReloc.sizes.1
  change (((prefixCode ++ GroupText.text) ++ GroupText.exitCode).drop (245+off)).take 6 = _
  rw [List.append_assoc,← List.drop_drop,List.drop_left' (show prefixCode.length = 245 by rfl),
    List.drop_append_of_le_length (by omega),
    List.take_append_of_le_length (by rw [List.length_drop]; omega)]

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)

include img ok h

theorem start : words m (s+entry+4*0) 7 = some (ScalarLink.linked.take 7) := by
  rw [DeployWide.span img ok h 0 7 (by rw [DeployReloc.sizes.1]; decide),
    unchanged img.layout.page 0 7 (by decide)]
  rfl

theorem push : words m (s+entry+4*245) 6 = some (GroupText.text.take 6) := by
  rw [DeployWide.span img ok h 245 6 (by rw [DeployReloc.sizes.1]; decide),
    unchanged img.layout.page 245 6 (by decide)]
  exact congrArg some (frame 0 (by decide))

theorem pop : words m (s+entry+4*2577) 6 = some ((GroupText.text.drop 2332).take 6) := by
  rw [DeployWide.span img ok h 2577 6 (by rw [DeployReloc.sizes.1]; decide),
    unchanged img.layout.page 2577 6 (by decide)]
  exact congrArg some (frame 2332 (by decide))

#print axioms start
#print axioms push
#print axioms pop
end Fastpq.Security.DeployReturn
