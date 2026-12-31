import FastpqDeployWideFetch
import FastpqDeployPadReturnAccess

/-! Start at the first scalar instruction after the vector setup. Use
the source and count supplied by the caller. The deployed branch out
of the 138 steps determines the next verifier PC. -/
namespace Fastpq.Security.DeployWide
open PlatformProcess (allow bytes)
open IteratorMapping (Process)
open WideStack (get sp)
open ScalarMachine (Caller)
open SignatureInput
open DeployPadReturn (Access)
open DecoderRefinement (little)
set_option maxRecDepth 22000
set_option maxHeartbeats 900000

def loop (m : Process) (addr count : Nat) (code : List Nat) : Option WideCode.CPU := do
  guard (count = 8)
  guard (allow m false addr (8*count))
  let limbs := ScalarWords.load count (get (bytes m) addr (8*count))
  WideCode.run code limbs {WideCode.start with k := count} 138

private theorem eight (xs : List UInt64) (len : xs.length = 8) :
    ∃ q, WideCode.run WideLink.text xs WideCode.start 138 = some (WideTrace.store q) ∧
      WideMachine.Represents q (ScalarWords.value xs) := by
  obtain _|⟨a,_|⟨b,_|⟨c,_|⟨d,_|⟨e,_|⟨f,_|⟨g,_|⟨h,_|⟨i,t⟩⟩⟩⟩⟩⟩⟩⟩⟩ := xs <;>
    simp only [List.length_cons,List.length_nil] at len
  all_goals try omega
  exact ⟨_,WideTrace.trace ..,WideMachine.full ..⟩

theorem loop_eq {a : Caller} {m : Process} {t : Sha.State}
    (acc : Access a m) (input : get (bytes m) (sp a+512) 64 = WideStack.lanes t) :
    ∃ q, loop m (sp a+512) 8 WideLink.text = some (WideTrace.store q) ∧
      WideMachine.Represents q (little (WideStack.lanes t)) := by
  have rd := acc false (sp a+512) 64 (by omega) (by omega)
  have count := ScalarWords.count 8 (WideStack.lanes t)
  obtain ⟨q,ran,out⟩ := eight _ count
  rw [ScalarWords.read _ _ (WideStack.width t)] at out
  refine ⟨q,?_,out⟩
  simp only [loop,Nat.reduceMul,rd,input,guard,↓reduceIte,Option.pure_def,
    Option.bind_eq_bind,Option.bind_some]
  exact ran

theorem branch (s : Nat) (q : WideCode.Quad) :
    s+DeployReloc.entry+4*120+4*(WideTrace.store q).pc = s+DeployReloc.entry+4*209 := by
  change s+DeployReloc.entry+4*120+4*89 = _
  omega

#print axioms loop_eq
#print axioms branch
end Fastpq.Security.DeployWide
