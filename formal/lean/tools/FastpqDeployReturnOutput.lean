import FastpqDeployGroupField

/-! The mapped return buffer holds two consecutive little-endian coordinates.
Check each access to the process that receives it. Storing both preserves
the permissions and every disjoint 32-byte signature head. -/
namespace Fastpq.Security.DeployReturn
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (sp get)
open DecoderRefinement (little writeLE)
open PlatformProcess (allow bytes)
open DeployPadReturn (Access patch patch_allow patch_read patch_away)

def storeXY (a : Caller) (m : Process) (x y : Nat) : Option Process := do
  guard (allow m true (sp a+512) 32)
  let t := patch m (sp a+512) (writeLE 32 x)
  guard (allow t true (sp a+544) 32)
  return patch t (sp a+544) (writeLE 32 y)

def loadXY (a : Caller) (m : Process) : Option (Nat × Nat) := do
  guard (allow m false (sp a+512) 32)
  guard (allow m false (sp a+544) 32)
  return (little (get (bytes m) (sp a+512) 32), little (get (bytes m) (sp a+544) 32))

private theorem stored {m : Process} {p n : Nat} (wr : allow m true p 32 = true) :
    get (bytes (patch m p (writeLE 32 n))) p 32 = writeLE 32 n := by
  have h : allow m true p (writeLE 32 n).length = true := by
    rw [CompactFields.width,wr]
  simpa only [CompactFields.width] using patch_read (v:=writeLE 32 n) h

theorem storedXY {a : Caller} {m : Process} {x y : Nat}
    (acc : Access a m) (hx : x < 2^256) (hy : y < 2^256) :
    ∃ out, storeXY a m x y = some out ∧ loadXY a out = some (x,y) ∧
      Access a out ∧ allow out = allow m ∧
      ∀ ptr, ptr+32 ≤ sp a+512 ∨ sp a+576 ≤ ptr →
        get (bytes out) ptr 32 = get (bytes m) ptr 32 := by
  let t := patch m (sp a+512) (writeLE 32 x)
  let out := patch t (sp a+544) (writeLE 32 y)
  have perm : allow out = allow m := (patch_allow t _ _).trans (patch_allow m _ _)
  have live := acc.same perm
  have wx := acc true (sp a+512) 32 (by omega) (by omega)
  have wy := (acc.same (patch_allow m (sp a+512) (writeLE 32 x))) true
    (sp a+544) 32 (by omega) (by omega)
  refine ⟨out,?_,?_,live,perm,?_⟩
  · simp only [storeXY,guard,wx,wy,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]
    rfl
  · have rx := live false (sp a+512) 32 (by omega) (by omega)
    have ry := live false (sp a+544) 32 (by omega) (by omega)
    have first : get (bytes out) (sp a+512) 32 = writeLE 32 x :=
      (patch_away t (sp a+544) (writeLE 32 y) (sp a+512) 32 (.inl (by omega))).trans
        (stored wx)
    have second : get (bytes out) (sp a+544) 32 = writeLE 32 y := stored wy
    simp only [loadXY,guard,rx,ry,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some,first,second,CompactFields.little_write 32 x hx,
      CompactFields.little_write 32 y hy]
  · intro ptr apart
    refine (patch_away t (sp a+544) (writeLE 32 y) ptr 32 ?_).trans
      (patch_away m (sp a+512) (writeLE 32 x) ptr 32 ?_)
    all_goals rw [CompactFields.width]; omega

#print axioms storedXY
end Fastpq.Security.DeployReturn
