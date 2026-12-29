import FastpqGuardBuffer

/-! The two buffers are disjoint. Resolve the fifteen vector moves to
one address translation so that evaluating a byte does not reconstruct
each of the intermediate stack functions. -/
namespace Fastpq.Security.GuardMove
open WideStack (Stack get)
set_option maxRecDepth 8192
set_option maxHeartbeats 500000

def move (s : Stack) (sp : Nat) : Stack := fun i =>
  if sp ≤ i ∧ i < sp+160 then s (i+176) else s i

theorem exact_move (s : Stack) (sp : Nat) (q : GuardCopy.Bank) :
    move s sp = GuardCopy.copy s sp q := by
  rw [GuardCopy.copied]
  funext i
  by_cases hit : sp ≤ i ∧ i < sp+160
  · have bound : i-sp < (get s (sp+176) 160).length := by rw [KeyStoreOps.width];omega
    simp only [move,hit,WideStack.put,↓reduceIte,and_self,List.getElem?_eq_getElem bound,Option.getD_some]
    simp only [WideStack.get,List.getElem_map,List.getElem_range,
      show sp+176+(i-sp) = i+176 by omega]
  · rw [WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];omega)]
    simp only [move,hit,↓reduceIte]

/-- Materialize the local input before returning the new memory
function. Both the flag and the point depend on this same input. -/
structure Staged where
  bytes : NoritoProof.Bytes
  mem : Stack

@[noinline] def saved (e : GuardBuffer.Effects) (sp ptr : Nat) (s : Stack) : Staged :=
  let t := GuardCopy.stage s sp ptr
  let key := get t (GuardCopy.input sp) 32
  let y := GuardDalekStore.transfer (e.ratio key) t (sp-176-304) (sp-176)
  let flag := y (sp-176+80)
  ⟨key, GuardDalekStore.write (GuardBuffer.localBytes e sp 31 t)
    (GuardCopy.result sp) flag (e.point key)⟩

theorem materialized (e : GuardBuffer.Effects) (sp ptr : Nat) (s : Stack) :
    (saved e sp ptr s).mem = GuardBuffer.unpack e sp ptr s := rfl

end Fastpq.Security.GuardMove
