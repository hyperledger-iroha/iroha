import FastpqDeployWideLoop
import FastpqDeployWideSetup
import FastpqDeployWideStore

/-! Commit the compressor output, then fetch the verifier continuation
at the link supplied by the caller. The setup and reduction operate on
the returned process. The taken branch skips the short-count case. -/
namespace Fastpq.Security.DeployWide
open IteratorMapping (Process)
open PlatformProcess (bytes)
open WideStack (Stack sp get put lanes)
open ScalarMachine (Caller)
open SignatureInput
open DeployPadReturn (Space Access)
open DeployService (Resident)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 30000
set_option maxHeartbeats 1100000

structure Result where
  proc : Process
  pc : Nat
  dst : Nat

def reduce (m : Process) (base dst pc : Nat) (t : Sha.State) : Option Result := do
  let out ← write m dst t
  let code ← ContextLink.words out pc 89
  let r ← setup out base code
  let final ← loop r.proc r.x2 r.w1 code
  let last ← store r.proc r.x0 final.output
  return ⟨last,pc+4*final.pc,r.x0⟩

def digest (t : Sha.State) := little (lanes t) % order

def output (a : Caller) (d : Stack) (t : Sha.State) :=
  put (WideStack.write a (ChallengeStack.store d (sp a+304) t) t)
    (sp a+304) (writeLE 32 (digest t))

theorem stable (a : Caller) (d : Stack) (t : Sha.State) :
    get (output a d t) (sp a) 32 = get d (sp a) 32 := by
  unfold output WideStack.write WideStack.src WideStack.dst ChallengeStack.store ChallengeStack.pair
  repeat rw [AffineFrame.apart _ _ _ _ _ (.inl (by omega))]

theorem bindAt {α β : Type} {x : Option α} {f : α → Option β} {out : Option β}
    {v : α} (ok : x = some v) (tail : f v = out) : (x >>= f) = out := by
  rw [ok]
  exact tail

variable {disk b d : Stack} {a : Caller} {m : Process} {height s cache : Nat}

structure Reduced (a : Caller) (s cache : Nat) (b d : Stack) (m out : Process) (t : Sha.State) :
    Prop where
  run : reduce m (sp a) (sp a+304) (s+DeployReloc.entry+4*120) t =
    some ⟨out,s+DeployReloc.entry+4*209,sp a+304⟩
  live : Resident a s cache b out (output a d t)
  acc : Access a out
  all : bytes out = output a (bytes m) t
  keep : get (bytes out) (sp a) 32 = get (bytes m) (sp a) 32
  scalar : readScalar out (sp a+304) = some (digest t)

theorem reduced (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : Space a s cache) (acc : Access a m) (h : Resident a s cache b m d)
    (t : Sha.State) : ∃ out, Reduced a s cache b d m out t := by
  obtain ⟨u,wr,h1,a1,e1,rd⟩ := written room acc h t
  have instructions := wide img ok h1
  obtain ⟨v,prepared,h2,a2,e2⟩ := setup_eq room a1 h1 rfl rd
  have input : get (bytes v) (sp a+512) 64 = lanes t := by
    rw [e2]
    exact (WideStack.ready a _ t).1
  obtain ⟨q,ran,rep⟩ := loop_eq a2 input
  obtain ⟨last,saved,h3,a3,e3,read⟩ := stored room a2 h2 rep
  have memory : bytes last = output a (bytes m) t := by rw [e3,e2,e1]; rfl
  refine ⟨last,?_,h3,a3,memory,?_,read⟩
  · unfold reduce
    refine bindAt wr ?_
    refine bindAt instructions ?_
    refine bindAt prepared ?_
    refine bindAt ran ?_
    refine bindAt saved ?_
    exact congrArg (fun pc => some (Result.mk last pc (sp a+304))) (branch s q)
  · rw [memory,stable]

#print axioms stable
#print axioms reduced
end Fastpq.Security.DeployWide
