import FastpqPlatformLink

/-! The caller's stack reservation, executable loader and import
dispatches preserve the platform code in the same process. -/
namespace Fastpq.Security.PlatformKeep

open IteratorMapping (Cell Process Completion writable)
open ScalarMachine (Caller)
open PlatformLink (install Mapped)
open ImportDispatch (Separate Bound)
open ImportLoader (Valid platform dyld)
set_option maxRecDepth 16384
set_option maxHeartbeats 220000
noncomputable section

variable {m : Process} {cache slide sp : Nat}

private theorem ordered (cache : Nat) : dyld cache ≤ platform cache := by
  change cache+0x18045f000 ≤ cache+0x1855e7000
  omega

private theorem away (sep : Separate slide cache) {p : Nat}
    (lo : platform cache ≤ p) (hi : p < platform cache+0x9554) :
    p < slide+ScalarLink.base ∨ slide+0x101de4000 ≤ p := by
  have := ordered cache
  unfold Separate at sep
  omega

private theorem loadOutside (rest : Completion) (prior : Process) {p : Nat}
    (v : ScalarLink.Valid slide)
    (h : p < slide+ScalarLink.base ∨ slide+0x101de4000 ≤ p) :
    GuardDalekLink.load rest prior slide p = prior p := by
  have align := v.1
  have pages : ¬ ((slide+ScalarLink.base)/16384 ≤ p/16384 ∧
      p/16384 < (slide+ScalarLink.base)/16384+ScalarLink.span/16384) := by
    unfold ScalarLink.base ScalarLink.span at *
    omega
  simp only [GuardDalekLink.load,GuardLink.load,BorrowedLink.load,GroupLink.load,
    ImportLink.load,ContextLink.load,ChallengeLink.load,AffineLink.load,WideLink.load,
    ScalarLink.load,ScalarLink.layout,pages,↓reduceIte]

theorem placed (s : WideStack.Stack) (prior : Process) (rest : Completion)
    {a : Caller} {slide cache : Nat} (v : Valid slide cache) (sep : Separate slide cache)
    (apart : ImportFrames.Apart a cache) :
    Mapped (ImportFrames.place a s (install prior cache) rest slide) cache := by
  apply PlatformLink.preserved (PlatformLink.mapped prior v)
  intro p lo hi
  have outside : ¬ (a.sp-2560 ≤ p ∧ p < a.sp) := by
    intro inside
    have := ImportFrames.isolated apart inside
    have := ordered cache
    omega
  rw [ImportFrames.place,loadOutside _ _ v.exec (away sep lo hi)]
  simp only [ImportFrames.reserve,outside,↓reduceIte]

theorem view (h : Mapped m cache) (sep : Separate slide cache)
    (rest : Completion) (b : Bound) :
    Mapped (ImportDispatch.view m slide cache rest b) cache := by
  apply PlatformLink.preserved h
  intro p lo hi
  have gap := away sep lo hi
  unfold ScalarLink.base at gap
  exact ImportGot.framed m slide rest _ rest _ (by omega)

private theorem separateStore {start p : Nat} (can : IteratorProcess.CanStore m start)
    {c : Cell} (hit : m p = some c) (ro : writable c.perm = false) :
    p < start ∨ start+8 ≤ p := by
  by_cases inside : start ≤ p ∧ p < start+8
  · obtain ⟨_,found,wr,_⟩ := can (p-start) (by omega)
    rw [Nat.add_sub_of_le inside.1,hit] at found
    cases found
    simp [ro] at wr
  · omega

theorem after (h : Mapped m cache) (a : ImportStack.Stack m slide sp)
    (b : Bound) (site : ImportCalls.Site) :
    Mapped (ImportDispatch.after m slide sp b site) cache := by
  unfold ImportDispatch.after
  split
  · exact h
  apply PlatformLink.retained h
  intro p c _ _ hit ro
  have low := separateStore a.low hit ro
  have high := separateStore a.high hit ro
  exact ImportBinder.outside _ _ _ _ (by omega)

end
end Fastpq.Security.PlatformKeep
