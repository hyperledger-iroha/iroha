import FastpqDeployWideWrite

/-! V193–194 store X3/X4 and X5/X6 in consecutive pairs. Read back
the 32 bytes at the destination the verifier passes to the next stage. -/
namespace Fastpq.Security.DeployWide
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack get put sp)
open NoritoProof (Bytes)
open SignatureInput (order)
open DecoderRefinement (little writeLE)
open PlatformProcess (bytes allow)
open DeployPadReturn (Access Space)
open DeployService (Resident)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000

/-- Use precisely the four limbs produced by the two STP instructions. -/
def store (m : Process) (p : Nat) (xs : List Nat) : Option Process := do
  let [x,y,z,w] := xs | none
  guard (x < 2^64 ∧ y < 2^64 ∧ z < 2^64 ∧ w < 2^64)
  let t ← pair m p x.toUInt64 y.toUInt64
  pair t (p+16) z.toUInt64 w.toUInt64

def readScalar (m : Process) (p : Nat) : Option Nat := do
  guard (allow m false p 32)
  return little (get (bytes m) p 32)

/-- Concatenating adjacent writes preserves the rest of the stack. -/
private theorem append (m : Stack) (p q : Nat) (x y : Bytes) (adj : p+x.length = q) :
    put (put m p x) q y = put m p (x++y) := by
  funext i
  by_cases before : i < q
  · rw [WideStack.outside _ q y i (.inl before)]
    by_cases lo : p ≤ i
    · simp only [put,lo,↓reduceIte,List.getElem?_append_left (show i-p < x.length by omega)]
    · simp only [put,lo,↓reduceIte]
  · rw [put,WideStack.outside m p x i (.inr (by omega))]
    have lo : p ≤ i := by omega
    have hi : q ≤ i := by omega
    simp only [put,lo,hi,↓reduceIte,List.getElem?_append_right (show x.length ≤ i-p by omega),
      show i-p-x.length = i-q by omega]

private theorem layout {q : WideCode.Quad} {n : Nat} (rep : WideMachine.Represents q n)
    (d : Stack) (p : Nat) :
    ChallengeStack.pair (ChallengeStack.pair d p q.1.toUInt64 q.2.1.toUInt64)
      (p+16) q.2.2.1.toUInt64 q.2.2.2.toUInt64 =
      put d p (writeLE 32 (n%order)) := by
  have word (x : Nat) (lt : x < 2^64) : x.toUInt64.toNat = x := by
    change x%2^64 = x
    exact Nat.mod_eq_of_lt lt
  rw [← AffineArgs.memory rep,AffineArgs.pairBytes]
  unfold ChallengeStack.pair
  rw [word _ rep.1,word _ rep.2.1,word _ rep.2.2.1,word _ rep.2.2.2.1,
    append d p (p+8) _ _ (by rw [CompactFields.width]),
    append d p (p+16) _ _ (by simp only [List.length_append,CompactFields.width]),
    append d p (p+16+8) _ _ (by simp only [List.length_append,CompactFields.width,Nat.add_assoc])]

theorem stored {a : Caller} {s cache : Nat} {b d : Stack} {m : Process}
    (room : Space a s cache) (acc : Access a m) (h : Resident a s cache b m d)
    {q : WideCode.Quad} {n : Nat} (rep : WideMachine.Represents q n) :
    ∃ out, store m (sp a+304) (WideTrace.store q).output = some out ∧
      Resident a s cache b out (put d (sp a+304) (writeLE 32 (n%order))) ∧
      Access a out ∧ bytes out = put (bytes m) (sp a+304) (writeLE 32 (n%order)) ∧
      readScalar out (sp a+304) = some (n%order) := by
  obtain ⟨u,first,h1,a1,e1⟩ := storedPair room acc h (sp a+304)
    q.1.toUInt64 q.2.1.toUInt64 (by omega) (by omega)
  obtain ⟨out,last,h2,a2,e2⟩ := storedPair room a1 h1 (sp a+304+16)
    q.2.2.1.toUInt64 q.2.2.2.toUInt64 (by omega) (by omega)
  rw [e1,layout rep] at e2
  rw [layout rep] at h2
  refine ⟨out,?_,h2,a2,e2,?_⟩
  · simp only [WideTrace.store,store,rep.1,rep.2.1,rep.2.2.1,rep.2.2.2.1,and_self,guard,
      ↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some,first,last]
  · have rd := a2 false (sp a+304) 32 (by omega) (by omega)
    have bound : n%order < 256^32 := Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < order)) (by decide)
    simp only [readScalar,rd,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some,e2,
      AffineFrame.read _ _ _ _ (CompactFields.width 32 (n%order)),CompactFields.little_write _ _ bound]

#print axioms stored
end Fastpq.Security.DeployWide
