import FastpqDeployDalekCallerSaved

/-! Model the path from the canonical check to the validator epilogue.
An even result goes directly to word 63. Only the odd path calls the
small-order routine and consumes W0 at word 55. -/
namespace Fastpq.Security.DeployDalekCaller
open DeployDalekMachine (State Mem size bytes write load read)
open DeployDalekMemory (Ready written writeSize bytesWrite)
open DeployDalekCalls (top tag payload decompressed start finish compareXY conclude)
open DeployDalekCopy (site keyEntry pointEntry tagged afterTag afterCanonical entered Bounded)
open DeployDalekFlow (Match)
open DeployDalekReturn (other sized changed)
open DeployDiagnosticFrame (Layout Loaded)
open GuardSave (CPU Bank)
open WideStack (Stack get)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 500000
variable {s t u : State} {k p : Bytes} {sp slide : Nat} {m : Stack} {r : Bank}
open DeployDiagnosticBody (pc imm Exit done)
variable {a b : CPU}

def emit (slide : Nat) (a : CPU) (s : State) (x : UInt64) : CPU :=
  done slide ⟨a.sp,a.pc,fun i => if i = 29 then a.reg 29 else (s.x i).toUInt64,overlay a s⟩ x

theorem emitted (h : Saved a s) (slide : Nat) (x : UInt64) : Exit slide a (emit slide a s x) x := by
  refine ⟨rfl,rfl,rfl,?_,?_⟩
  · intro i lo hi
    simp only [emit,done,GuardSave.set,show i ≠ 0 by omega,↓reduceIte]
    split
    · subst i;rfl
    · exact h i lo (by omega)
  · intro i hi
    change overlay a s i = _
    have sep : ¬(a.sp-top ≤ i ∧ i < a.sp+368) := by unfold top;omega
    simp only [overlay,sep,↓reduceIte]

def smallCode (w : UInt32) := if w = 0 then imm 56 + 1 else imm 56

def post (slide : Nat) (a b : CPU) (v : Volatile) : Option CPU :=
  let s := resume b v
  if b.pc = pc slide 52 then
    if afterCanonical s = some (site 63) then some (emit slide a s (imm 63))
    else if afterCanonical s = some (site 53) then
      some (emit slide a (inspect (pointEntry s)) (smallCode (orderBit s)))
    else none
  else none

def verdict (k p : Bytes) :=
  if !GuardCanonical.run k then imm 63 else smallCode (DeployDalekProjection.order p)

theorem returned (call : Canonical slide k p a b) (v : Volatile) :
    afterCanonical (resume b v) = some (if GuardCanonical.run k then site 53 else site 63) := by
  rw [DeployDalekCopy.canonicalRoute,(resumed b v).2,call.output]
  cases GuardCanonical.run k <;> rfl

theorem finished (call : Canonical slide k p a b) (low : top ≤ a.sp)
    (r : ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i) (v : Volatile) :
    ∃ c, post slide a b v = some c ∧ Exit slide a c (verdict k p) := by
  have ret := returned call v
  have saved := reentered v r
  rw [post]
  simp only [call.back,ret,↓reduceIte]
  cases h : GuardCanonical.run k with
  | false =>
    simp only [Bool.false_eq_true,↓reduceIte,verdict,h,Bool.not_false]
    exact ⟨_,rfl,emitted saved _ _⟩
  | true =>
    have test := tested b v (call.stack.symm ▸ low)
    have bit := test.result.trans (congrArg DeployDalekProjection.order call.point)
    have keep := saved.inspected (resumed b v).1 test
    simp only [↓reduceIte,show some (site 53) ≠ some (site 63) by decide,bit,verdict,h,
      Bool.not_true,Bool.false_eq_true]
    exact ⟨_,rfl,emitted keep _ _⟩

#print axioms emitted
#print axioms returned
#print axioms finished
end Fastpq.Security.DeployDalekCaller
