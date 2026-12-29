import FastpqGroupFlow
import FastpqReturnPoint
import FastpqChallengeInputs

/-! Execute the two return paths of the linked verification function.
The scalar check branches directly to the error move on a noncanonical
input. The other path receives an arbitrary group result, encodes the
point and compares R. The control and memory projections leave the
arithmetic correspondence of the group kernel as a separate obligation. -/
namespace Fastpq.Security.ReturnMachine
open IteratorMapping (Process)
open ContextLink (words)
open ScalarMachine (Caller exitAt)
open WideStack (Stack)
open NoritoProof (Bytes)
open SignatureInput (Point order compress)
open DecoderRefinement (little)
set_option maxRecDepth 16384
set_option maxHeartbeats 2800000

def exitValue (sig : Bytes) (p : Point) :=
  if compress p = sig.take 32 then 0xffffffff else 5

def value (sig : Bytes) (p : Point) :=
  if little (sig.drop 32) < order then exitValue sig p else 5

theorem fits (sig : Bytes) (p : Point) : exitValue sig p < 2^32 := by
  unfold exitValue
  split <;> decide

theorem pieces :
    GroupText.text.take 6 = ReturnFrame.push ∧
    (GroupText.text.drop 2332).take 6 = ReturnFrame.pop ∧
    GroupText.exitCode.take 23 = ReturnPoint.text ∧
    (GroupText.exitCode.drop 23).take 1 = ReturnFrame.reject ∧
    GroupText.exitCode.drop 24 = ReturnFrame.restore := by decide +kernel

def close (start tail : List Nat) (a : Caller) (s t : Stack) :=
  ReturnFrame.early (start.take 7) ((tail.drop 23).take 1) (tail.drop 24) a s t

def compare (start main tail : List Nat) (a : Caller) (s t : Stack) (lr : UInt64)
    (sig : Bytes) (p : Point) : Option ReturnFrame.Exit := do
  let w ← ReturnPoint.execute (tail.take 23) sig p
  let state ← ReturnFrame.execute (start.take 7) (main.take 6) ((main.drop 2332).take 6)
    (tail.drop 24) a s t lr w
  return state.result

theorem early (a : Caller) (s t : Stack) :
    close ScalarLink.linked GroupText.exitCode a s t = some (ReturnFrame.returnTo a 5) := by
  rw [close,ReturnFrame.encodings.1,pieces.2.2.2.1,pieces.2.2.2.2,ReturnFrame.rejected]

theorem compared (a : Caller) (s t : Stack) (lr : UInt64) (depth : 2560 ≤ a.sp)
    (sig : Bytes) (n : sig.length = 64) (p : Point) :
    compare ScalarLink.linked GroupText.text GroupText.exitCode a s t lr sig p =
      some (ReturnFrame.returnTo a (exitValue sig p)) := by
  obtain ⟨push,pop,body,_,endCode⟩ := pieces
  simp only [compare,body,ReturnPoint.result sig n,bind,Option.bind_some,
    ReturnFrame.encodings.1,push,pop,endCode]
  rw [← show exitValue sig p = (if compress p = sig.take 32 then 0xffffffff else 5) from rfl,
    ReturnFrame.computed a s t lr depth _ (fits sig p)]
  rfl

/-- The successful scalar path calls the computation once. Use the
group entry/output projection only on the taken path. -/
def execute (m : Process) (slide : Nat) (a : Caller) (s t : Stack) (lr : UInt64)
    (sig : Bytes) (compute : Unit → Option Point) : Option ReturnFrame.Exit := do
  let start ← words m (slide+ScalarLink.entry) 52
  let branch ← ScalarMachine.execute m slide a sig
  let tail ← words m (slide+GroupLink.finish) 31
  if branch.1 = 5814 then return ← close start tail a s t
  guard (branch.1 = 52)
  let main ← words m (slide+GroupText.entry) 5546
  let p ← compute ()
  compare start main tail a s t lr sig p

variable {m : Process} {slide : Nat}

theorem prologue (h : GroupLink.Mapped m slide) (v : ScalarLink.Valid slide) :
    words m (slide+ScalarLink.entry) 52 = some ScalarLink.linked :=
  ScalarLink.code h.1.1.1.1.1.1 v

theorem refused (h : GroupLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (sig : Bytes) (n : sig.length = 64)
    (bad : ¬ little (sig.drop 32) < order) (compute : Unit → Option Point) :
    execute m slide a s t lr sig compute = some (ReturnFrame.returnTo a 5) := by
  simp only [execute,prologue h v,ScalarMachine.decision h.1.1.1.1.1.1 v a sig n,
    GroupLink.returned h v,bind,Option.bind_some,bad,decide_false]
  change (close ScalarLink.linked GroupText.exitCode a s t).bind (fun x => some x) = _
  rw [early]
  rfl

theorem decision (h : GroupLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (depth : 2560 ≤ a.sp)
    (sig : Bytes) (n : sig.length = 64) {compute : Unit → Option Point} {p : Point}
    (result : compute () = some p) :
    execute m slide a s t lr sig compute = some (ReturnFrame.returnTo a (value sig p)) := by
  by_cases good : little (sig.drop 32) < order
  · simp only [execute,prologue h v,ScalarMachine.decision h.1.1.1.1.1.1 v a sig n,
      GroupLink.returned h v,bind,Option.bind_some,good,decide_true,GroupLink.group h v,
      value,result,↓reduceIte]
    exact compared a s t lr depth sig n p
  · simp only [value,good,↓reduceIte]
    exact refused h v a s t lr sig n good compute

theorem readBack {a s sig key msg} (inputs : ChallengeInputs.Borrow a s sig key msg)
    (depth : 2560 ≤ a.sp) (safe : ReturnFrame.SignatureSafe a) (t : Stack) (lr : UInt64) :
    ReturnFrame.readBack a s t lr = sig := by
  rw [ReturnFrame.signature a s t lr depth safe,inputs.signature]

end Fastpq.Security.ReturnMachine
