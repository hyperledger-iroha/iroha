import FastpqImportHistory
import FastpqWideStack

/-! Place the caller's byte stack and the release image in one
address space. The two SHA-512 callees have different stack depths.
Their lazy helpers use the pair immediately below each callee's SP. -/
namespace Fastpq.Security.ImportFrames
open IteratorMapping (Process Completion)
open ScalarMachine (Caller)
open ImportHistory (Call Stacks)
open ImportStack (Stack)
open ImportCalls (Site)
open ImportBinder (Bank)
open ImportLoader (Valid)
open GuardDalekLink (Mapped)
set_option maxRecDepth 16384
set_option maxHeartbeats 150000
noncomputable section

def extra : Site → Nat
  | .first | .next => 192
  | .clear | .trailer => ContextPad.caller

def frame (a : Caller) (site : Site) := WideStack.sp a - extra site

def calls (a : Caller) (regs : Nat → Bank) (sites : List Site) : List Call :=
  sites.zipIdx.map fun (site,i) => ⟨site,frame a site,regs i⟩

def Space (a : Caller) (slide : Nat) : Prop :=
  2560 ≤ a.sp ∧ (a.sp ≤ slide+ScalarLink.base ∨ slide+0x101de4000 ≤ a.sp-2560)

def reserve (a : Caller) (s : WideStack.Stack) (prior : Process) : Process := fun p =>
  if a.sp-2560 ≤ p ∧ p < a.sp then some ⟨s p,3,none⟩ else prior p

def place (a : Caller) (s : WideStack.Stack) (prior : Process)
    (rest : Completion) (slide : Nat) :=
  GuardDalekLink.load rest (reserve a s prior) slide

/-- The caller stack must also avoid the two selected library text regions. -/
def Apart (a : Caller) (cache : Nat) : Prop :=
  a.sp ≤ ImportLoader.dyld cache ∨ ImportLoader.platform cache+0x9554 ≤ a.sp-2560

theorem isolated {a : Caller} {cache p : Nat} (apart : Apart a cache)
    (mem : a.sp-2560 ≤ p ∧ p < a.sp) :
    p < ImportLoader.dyld cache ∨ ImportLoader.platform cache+0x9554 ≤ p := by
  rcases apart with lo | hi
  · exact .inl (Nat.lt_of_lt_of_le mem.2 lo)
  · exact .inr (Nat.le_trans hi mem.1)

theorem executable (a : Caller) (s : WideStack.Stack) (prior : Process) (rest : Completion)
    {slide : Nat} (v : ScalarLink.Valid slide) :
    Mapped (place a s prior rest slide) slide := GuardDalekLink.mapped _ _ v

private theorem outside (rest : Completion) (m : Process) {slide p : Nat}
    (v : ScalarLink.Valid slide)
    (away : p < slide+ScalarLink.base ∨ slide+0x101de4000 ≤ p) :
    ScalarLink.load rest m slide p = m p := by
  have align := v.1
  have sep : ¬ ((slide+ScalarLink.base)/16384 ≤ p/16384 ∧
      p/16384 < (slide+ScalarLink.base)/16384+ScalarLink.span/16384) := by
    unfold ScalarLink.base ScalarLink.span at *
    omega
  simp only [ScalarLink.load,ScalarLink.layout,sep,↓reduceIte]

variable {a : Caller} {slide cache : Nat}

theorem stackByte (s : WideStack.Stack) (prior : Process) (rest : Completion)
    (v : ScalarLink.Valid slide) (space : Space a slide) {p : Nat}
    (inside : a.sp-2560 ≤ p ∧ p < a.sp) :
    place a s prior rest slide p = some ⟨s p,3,none⟩ := by
  have sep := space.2
  unfold place GuardDalekLink.load GuardLink.load BorrowedLink.load GroupLink.load
    ImportLink.load ContextLink.load ChallengeLink.load AffineLink.load WideLink.load
  rw [outside _ _ v (by omega)]
  simp only [reserve,inside,and_self,↓reduceIte]

private theorem bounds (n k : Nat) (lo : 2560 ≤ n) (hi : n < 2^64)
    (aligned : n%16 = 0) (size : k+16 ≤ 2560) (mult : k%16 = 0) :
    16 ≤ n-k ∧ (n-k)%16 = 0 ∧ n-2560 ≤ n-k-16 ∧ n-k ≤ n ∧ n-k < 2^64 := by
  omega

theorem depth (space : Space a slide) (site : Site) :
    let p := frame a site
    16 ≤ p ∧ p%16 = 0 ∧ a.sp-2560 ≤ p-16 ∧ p ≤ a.sp ∧ p < 2^64 := by
  dsimp only [frame,WideStack.sp]
  rw [Nat.sub_sub,Nat.sub_sub]
  apply bounds _ _ space.1 a.high a.aligned
  · cases site <;> decide
  · cases site <;> decide

theorem ready (s : WideStack.Stack) (prior : Process) (rest : Completion)
    (v : ScalarLink.Valid slide) (space : Space a slide) (site : Site) :
    Stack (place a s prior rest slide) slide (frame a site) := by
  obtain ⟨lo,align,base,hi,fit⟩ := depth space site
  have can (p : Nat) (bound : a.sp-2560 ≤ p ∧ p+8 ≤ a.sp) :
      IteratorProcess.CanStore (place a s prior rest slide) p := by
    intro i ii
    exact ⟨_,stackByte s prior rest v space (p := p+i) (by omega),
      by change IteratorMapping.writable 3 = true; decide,
      by change IteratorMapping.readable 3 = true; decide⟩
  exact ⟨lo,align,fit,can _ (by omega),can _ (by omega),by have := space.2; omega⟩

theorem stacks (s : WideStack.Stack) (prior : Process) (rest : Completion)
    (v : ScalarLink.Valid slide) (space : Space a slide) (regs : Nat → Bank) (sites : List Site) :
    Stacks (place a s prior rest slide) slide (calls a regs sites) := by
  intro c hc
  obtain ⟨⟨site,_⟩,_,rfl⟩ := List.mem_map.mp hc
  exact ready s prior rest v space site

theorem reached (s : WideStack.Stack) (prior : Process) (rest : Completion)
    (v : Valid slide cache) (sep : ImportDispatch.Separate slide cache) (space : Space a slide)
    (regs : Nat → Bank) (sites : List Site) :
    ∃ t, ImportHistory.Receipt rest (place a s prior rest slide) slide cache (calls a regs sites) t :=
  ImportHistory.completed (executable a s prior rest v.exec) v sep rest _
    (stacks s prior rest v.exec space regs sites)

structure Checked : Prop where
  history : ImportHistory.Checked
  memory : ∀ {a slide} s prior rest, ScalarLink.Valid slide → Space a slide →
    ∀ p, a.sp-2560 ≤ p ∧ p < a.sp → place a s prior rest slide p = some ⟨s p,3,none⟩
  frames : ∀ {a slide} s prior rest, ScalarLink.Valid slide → Space a slide →
    ∀ regs sites, Stacks (place a s prior rest slide) slide (calls a regs sites)
  trace : ∀ {a slide cache} s prior rest, Valid slide cache → ImportDispatch.Separate slide cache →
    Space a slide → ∀ regs sites,
    ∃ t, ImportHistory.Receipt rest (place a s prior rest slide) slide cache (calls a regs sites) t

theorem checked : Checked :=
  ⟨ImportHistory.checked,fun s m r v a _ h => stackByte s m r v a h,stacks,reached⟩

end
end Fastpq.Security.ImportFrames
