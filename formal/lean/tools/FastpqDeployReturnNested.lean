import FastpqDeployWideWrite
import FastpqReturnSave

/-! The four nested pair saves descend from verifier SP and the four
reloads ascend from SP−64. Each instruction checks its entire extent
in the current process. The saved values and the nested link are arbitrary. -/
namespace Fastpq.Security.DeployReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (get sp)
open ReturnSave (Inner load store pop push)
open PlatformProcess (allow bytes)
open DeployPadReturn (Access patch patch_allow)
open DeployWide (pair patch_bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 16000
set_option maxHeartbeats 750000

/-- V245–248. Each STP decrements SP by 16 before writing the pair. -/
def saveInner (a : Caller) (m : Process) (i : Inner) : Option Process := do
  guard (64 ≤ sp a)
  let m ← pair m (sp a-16) i.x19_20.1 i.x19_20.2
  let m ← pair m (sp a-32) i.x21_22.1 i.x21_22.2
  let m ← pair m (sp a-48) i.x23_24.1 i.x23_24.2
  pair m (sp a-64) i.x25_lr.1 i.x25_lr.2

private def readPair (m : Process) (p : Nat) : Option ReturnSave.Row := do
  guard (allow m false p 16)
  return load (bytes m) p

/-- V2578–2581. The preceding ADD has returned SP to the lowest saved pair. -/
def loadInner (a : Caller) (m : Process) : Option Inner := do
  guard (64 ≤ sp a)
  let p := sp a-64
  let x25_lr ← readPair m p
  let x23_24 ← readPair m (p+16)
  let x21_22 ← readPair m (p+32)
  let x19_20 ← readPair m (p+48)
  return ⟨x25_lr,x23_24,x21_22,x19_20⟩

variable {a : Caller} {m : Process}

private theorem savedPair (acc : Access a m) (p : Nat) (r : ReturnSave.Row)
    (lo : sp a-1696 ≤ p) (hi : p+16 ≤ sp a) :
    ∃ out, pair m p r.1 r.2 = some out ∧ bytes out = store (bytes m) p r ∧
      allow out = allow m := by
  let l := writeLE 8 r.1.toNat
  let h := writeLE 8 r.2.toNat
  let t := patch m p l
  have wr := acc true p 16 lo (by omega)
  have perm : allow t = allow m := patch_allow m _ _
  have wr₁ := acc true p l.length lo (by rw [show l.length = 8 from CompactFields.width ..]; omega)
  have wr₂ := (acc.same perm) true (p+8) h.length (by omega)
    (by rw [show h.length = 8 from CompactFields.width ..]; omega)
  refine ⟨patch t (p+8) h,?_,?_,(patch_allow t _ _).trans perm⟩
  · simp only [pair,wr,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]
    rfl
  · rw [patch_bytes wr₂]
    unfold t
    rw [patch_bytes wr₁]
    rfl

theorem savedInner (acc : Access a m) (deep : 2560 ≤ a.sp) (i : Inner) :
    ∃ out, saveInner a m i = some out ∧ bytes out = push (bytes m) (sp a-64) i ∧
      allow out = allow m ∧ Access a out ∧
      ∀ p n, p+n ≤ sp a-64 ∨ sp a ≤ p → get (bytes out) p n = get (bytes m) p n := by
  have room : 64 ≤ sp a := by unfold sp; omega
  obtain ⟨u,s₁,b₁,p₁⟩ := savedPair acc (sp a-16) i.x19_20 (by omega) (by omega)
  obtain ⟨v,s₂,b₂,p₂⟩ := savedPair (acc.same p₁) (sp a-32) i.x21_22 (by omega) (by omega)
  obtain ⟨w,s₃,b₃,p₃⟩ := savedPair (acc.same (p₂.trans p₁)) (sp a-48) i.x23_24 (by omega) (by omega)
  have pw := p₃.trans (p₂.trans p₁)
  obtain ⟨out,s₄,b₄,p₄⟩ := savedPair (acc.same pw) (sp a-64) i.x25_lr (by omega) (by omega)
  have saved : bytes out = push (bytes m) (sp a-64) i := by
    rw [b₄,b₃,b₂,b₁,push,show sp a-64+48 = sp a-16 by omega,
      show sp a-64+32 = sp a-32 by omega,show sp a-64+16 = sp a-48 by omega]
  refine ⟨out,?_,saved,p₄.trans pw,acc.same (p₄.trans pw),?_⟩
  · simp only [saveInner,guard,room,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some,s₁,s₂,s₃,s₄]
  · intro p n apart
    rw [saved,ReturnSave.pushedApart _ _ _ _ _ (by omega)]

theorem loadedInner (acc : Access a m) (deep : 2560 ≤ a.sp) :
    loadInner a m = some (pop (bytes m) (sp a-64)) := by
  have room : 64 ≤ sp a := by unfold sp; omega
  have r₁ := acc false (sp a-64) 16 (by omega) (by omega)
  have r₂ := acc false (sp a-64+16) 16 (by omega) (by omega)
  have r₃ := acc false (sp a-64+32) 16 (by omega) (by omega)
  have r₄ := acc false (sp a-64+48) 16 (by omega) (by omega)
  simp only [loadInner,readPair,pop,guard,room,r₁,r₂,r₃,r₄,↓reduceIte,Option.pure_def,
    Option.bind_eq_bind,Option.bind_some]

theorem restoredInner (acc : Access a m) (deep : 2560 ≤ a.sp) (i : Inner) :
    (saveInner a m i).bind (loadInner a) = some i := by
  obtain ⟨out,done,saved,_,live,_⟩ := savedInner acc deep i
  rw [done,Option.bind_some,loadedInner live deep,saved,ReturnSave.innerRoundtrip]

#print axioms savedInner
#print axioms loadedInner
#print axioms restoredInner
end Fastpq.Security.DeployReturn
