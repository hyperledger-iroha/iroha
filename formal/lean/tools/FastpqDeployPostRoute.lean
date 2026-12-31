import FastpqDeployPostCompute
import FastpqDeployServiceSigned

/-! Pass the block returned by the library calls to compression and use
its state through the fixed-width adapter. Preserve both early exits. -/
namespace Fastpq.Security.DeployPost
open DeployConsumer
open GuardSave (CPU Bank)
open WideStack (Stack get)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open SignatureInput (Point decodePoint verifyEd)
open ScalarMachine (Caller)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000
variable {disk m : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig : Bytes} {msg : Hash} {q : Point}

open IteratorMapping (Completion Process)
open DeployMach (fileSize)

open DeployVerify (Work Verdict caller)
open DeployService (Locations Space)
noncomputable section
variable {p cache : Nat}

def route (m : Stack) (sp slide : Nat) (r : Bank) (u : Work) (next : CPU → Option CPU) : Option CPU := do
  let a ← run m sp slide r u.first u.second
  if a.pc = pc slide 45 ∧ a.sp = sp+992 then
    let t ← constructor slide a u.slots u.scratch u.regs
    let v ← DeployConsumerPop.run slide t
    let c ← dispatch slide v
    next c
  else some a

theorem continued {u : Work}
    (e : toVerifier m sp slide r u.first u.second u.slots u.scratch u.regs = some b)
    (next : CPU → Option CPU) :
    route m sp slide r u next = next b := by
  unfold route
  unfold toVerifier at e
  cases step : run m sp slide r u.first u.second <;>
    simp only [step,bind,Option.bind_some,Option.bind_none] at e ⊢
  · cases e
  split at e <;> rename_i test
  · rw [DeployStrictExit.selected test]
    have eq := congrArg (fun v => Option.bind v next) e
    simp only [Option.bind_assoc,Option.bind_some] at eq
    exact eq
  · cases e

def finish (slide cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (b : CPU) : Option CPU :=
  let proc := GroupLink.load u.other u.prior slide
  if DeployVerify.connect proc slide b then
    (project proc slide b u cache reg prior).bind (complete slide)
  else none

def execute (m : Stack) (p slide cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) : Option CPU :=
  route m (p+4096) slide (adapterRegs p) u (finish slide cache u reg prior)

theorem stopped (img : Image disk m sp slide) (args : Args k sig msg.toList m sp slide r)
    (no : ¬ Allowed k sig) (u : Work) (f g : CPU → Option CPU) :
    route m sp slide r u f = route m sp slide r u g := by
  obtain ⟨a,e,o,_,_,iff⟩ := DeployConsumer.decision img args u.first u.second
  have ne : a.sp ≠ sp+992 := by
    unfold Outcome at o
    split at o
    · split at o
      · have := o.stack; omega
      · exact (no (iff.mp o)).elim
    · have := o.stack; omega
  simp only [route,e,bind,Option.bind_some,ne,and_false,↓reduceIte]

theorem execute_eq (ok : DeployBind.check fileSize disk = true) (l : Locations slide cache)
    (gap : Space p slide cache) (img : Image disk m (p+4096) slide)
    (args : Args k sig msg.toList m (p+4096) slide (adapterRegs p))
    (ready : DeployBind.Ready disk m slide (ImportLoader.binder cache)
      (ImportLoader.entry cache .zero) (ImportLoader.entry cache .copy))
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    execute m p slide cache u reg prior =
      DeployVerify.execute m (p+4096) slide (adapterRegs p) u := by
  unfold execute
  change _ = route m (p+4096) slide (adapterRegs p) u (DeployVerify.finish slide u)
  by_cases yes : Allowed k sig
  · obtain ⟨q,point,calls⟩ := DeployConsumer.delivered img args yes
    obtain ⟨b,e,atCall,inputs,here⟩ := calls u.first u.second u.slots u.scratch u.regs
    obtain ⟨al,deep,fit,borrow,_,_⟩ := DeployVerify.borrowed here inputs atCall point
      (DeployVerify.pointers img args e)
    obtain ⟨_,c,eq,_,_,_,_,all⟩ := DeployService.atEntry ok l gap img args ready yes u
    rw [e] at eq
    cases Option.some.inj eq
    obtain ⟨t,done⟩ := all reg prior
    rw [continued e,continued e]
    have same := normalized here ok al deep fit borrow done u
    dsimp only at same
    simp only [finish,DeployVerify.finish,same]
  · exact stopped img args yes u _ _

#print axioms continued
#print axioms stopped
#print axioms execute_eq
end
end Fastpq.Security.DeployPost
