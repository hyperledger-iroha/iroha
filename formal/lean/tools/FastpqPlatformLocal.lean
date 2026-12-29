import FastpqPlatformSlices

/-! The challenge frame and the three borrowed slices suffice for the
caller and library memory effects. Neither an initial byte elsewhere nor
a change to one between jobs can affect the result on the live bytes. -/
namespace Fastpq.Security.PlatformLocal
open PlatformSlices (Live Public)
open ScalarMachine (Caller)
open WideStack (sp)
open ImportMemory (Memory loop)
open ImportCalls (Site symbol)
open PlatformExec (Job)
set_option maxRecDepth 16384
set_option maxHeartbeats 300000

structure Local (a : Caller) (f : Memory → Memory) : Prop where
  outside : ∀ (s : Memory) (p : Nat), ¬ Live a p → f s p = s p
  agree : ∀ (s t : Memory), (∀ p, Live a p → s p = t p) → ∀ p, Live a p → f s p = f t p

structure Accessible (a : Caller) (j : Job) : Prop where
  dst : ∀ i, i < j.len → Live a (j.dst+i)
  src : symbol j.site = .copy → ∀ i, i < j.len → Live a (j.src+i)

/-- The move reads [96,304) before overwriting [304,512). The caller
also writes the 16-byte trailer at 32 and the marker at 464. -/
private theorem relocated (a : Caller) :
    Local a (fun s => PlatformSequence.tag (PlatformSequence.relocate s (sp a)) (sp a+368+96)) := by
  constructor
  · intro s p away
    have off : ¬ (sp a ≤ p ∧ p < sp a+512) := fun h => away (.inl h)
    have len : (ContextFrame.suffix 96 0).length = 16 := rfl
    simp only [PlatformSequence.tag,show p ≠ sp a+368+96 by omega,↓reduceIte,
      PlatformSequence.relocate]
    rw [WideStack.outside _ _ _ _ (by omega),ContextFrame.move_at]
    split <;> first | rfl | omega
  · intro s t same p live
    have moved : ContextFrame.move s (sp a+96) (sp a+304) 208 p =
        ContextFrame.move t (sp a+96) (sp a+304) 208 p := by
      rw [ContextFrame.move_at,ContextFrame.move_at]
      split
      · exact same _ (.inl (by omega))
      · exact same p live
    simp only [PlatformSequence.tag,PlatformSequence.relocate,WideStack.put,moved]

theorem prepared (a : Caller) (site : Site) :
    Local a (fun s => PlatformExec.prepare (sp a) s site) := by
  have unchanged : Local a (fun s => s) := ⟨fun _ _ _ => rfl,fun _ _ eq => eq⟩
  cases site with
  | clear => exact relocated a
  | first | next | trailer => exact unchanged

private theorem locality {a : Caller} (d n : Nat) (fetch : Memory → Nat → UInt8)
    (dst : ∀ i, i < n → Live a (d+i))
    (src : ∀ i, i < n → ∀ s t, (∀ p, Live a p → s p = t p) → fetch s i = fetch t i) :
    Local a (fun s => loop s d fetch n) := by
  induction n with
  | zero => exact ⟨fun _ _ _ => rfl,fun _ _ eq => eq⟩
  | succ k ih =>
    have prior := ih (fun i h => dst i (by omega)) (fun i h => src i (by omega))
    constructor
    · intro s p away
      have ne : p ≠ d+k := fun eq => away (eq.symm ▸ dst k (by omega))
      simp only [loop,ne,↓reduceIte]
      exact prior.outside s p away
    · intro s t eq p live
      have same := prior.agree s t eq
      simp only [loop,src k (by omega) _ _ same,same p live]

theorem effect {a : Caller} {j : Job} (h : Accessible a j) :
    Local a (fun s => PlatformExec.effect s j) := by
  cases sym : symbol j.site with
  | zero =>
    simp only [PlatformExec.effect,sym,ImportMemory.zero]
    exact locality _ _ _ h.dst (fun _ _ _ _ _ => rfl)
  | copy =>
    simp only [PlatformExec.effect,sym,ImportMemory.copy]
    exact locality _ _ _ h.dst (fun i hi _ _ same => same _ (h.src sym i hi))

theorem accessible (a : Caller) (reg : Nat → ImportBinder.Bank) :
    ∀ j ∈ PlatformTrace.jobs a reg, Accessible a j := by
  intro j mem
  simp only [PlatformTrace.jobs,List.mem_cons,List.not_mem_nil,or_false] at mem
  rcases mem with rfl|rfl|rfl|rfl|rfl|rfl|rfl <;>
    constructor <;> simp only [PlatformTrace.make,symbol,Live,Public] <;>
      intros <;> first | contradiction | omega

end Fastpq.Security.PlatformLocal
