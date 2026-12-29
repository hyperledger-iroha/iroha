import FastpqPlatformKeep

/-! Location of live caller bytes in the process that resolves the
platform functions. The stack reservation takes precedence over the
prior map. Import publication and lazy binding leave unrelated cells
unchanged, including their permissions and file offsets. -/
namespace Fastpq.Security.PlatformResident
open IteratorMapping (Process Completion)
open ScalarMachine (Caller)
open ImportDispatch (Bound)
open ImportLoader (Valid platform)
open ImportFrames (Space)
open PlatformLink (install)
set_option maxRecDepth 16384
set_option maxHeartbeats 200000
noncomputable section

theorem view (m : Process) (slide cache : Nat) (rest : Completion) (b : Bound)
    {p : Nat} (away : p < slide+ScalarLink.base ∨ slide+0x101de4000 ≤ p) :
    ImportDispatch.view m slide cache rest b p = m p := by
  unfold ScalarLink.base at away
  exact ImportGot.framed m slide rest _ rest _ (by omega)

theorem after (m : Process) (slide sp : Nat) (b : Bound) (site : ImportCalls.Site)
    (room : 16 ≤ sp) {p : Nat} (away : p < sp-16 ∨ sp ≤ p) :
    ImportDispatch.after m slide sp b site p = m p := by
  unfold ImportDispatch.after
  split
  · rfl
  exact ImportBinder.outside _ _ _ _ (by omega)

theorem placed (s : WideStack.Stack) (prior : Process) (rest : Completion)
    {a : Caller} {slide cache p : Nat} (v : Valid slide cache) (space : Space a slide)
    (inside : WideStack.sp a ≤ p ∧ p < a.sp) :
    ImportFrames.place a s (install prior cache) rest slide p = some ⟨s p,3,none⟩ := by
  unfold WideStack.sp at inside
  exact ImportFrames.stackByte s _ rest v.exec space (by omega)

theorem outside (s : WideStack.Stack) (prior : Process) (rest : Completion)
    {a : Caller} {slide cache p : Nat} (v : Valid slide cache)
    (stack : p < a.sp-2560 ∨ a.sp ≤ p)
    (image : p < slide+ScalarLink.base ∨ slide+0x101de4000 ≤ p)
    (lib : p < platform cache ∨ platform cache+0x9554 ≤ p) :
    ImportFrames.place a s (install prior cache) rest slide p = prior p := by
  have align := v.exec.1
  have pages : ¬ ((slide+ScalarLink.base)/16384 ≤ p/16384 ∧
      p/16384 < (slide+ScalarLink.base)/16384+ScalarLink.span/16384) := by
    unfold ScalarLink.base ScalarLink.span at *
    omega
  have gap : ¬ (a.sp-2560 ≤ p ∧ p < a.sp) := by omega
  simp only [ImportFrames.place,GuardDalekLink.load,GuardLink.load,BorrowedLink.load,
    GroupLink.load,ImportLink.load,ContextLink.load,ChallengeLink.load,AffineLink.load,
    WideLink.load,ScalarLink.load,ScalarLink.layout,pages,↓reduceIte,ImportFrames.reserve,
    gap,PlatformLink.outside _ _ _ lib]

end
end Fastpq.Security.PlatformResident
