import FastpqDeployVerifyLink
import FastpqDeployVerifyReturn
import FastpqDeployVerifyWitness

/-! Follow a single fixed-width call from the validator to the caller's
indirect result. A failed key or identity R returns without entering
the verifier. All other calls use the checked code correspondence. -/
namespace Fastpq.Security.DeployVerify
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
open DeployDalekCaller (Volatile)
open DeployDalekTotal (status)

structure Work where
  first : Volatile
  second : Volatile
  slots : KeySchedule.Slots
  scratch : Stack
  regs : Bank
  other : Completion
  prior : Process
  temp : Stack
  link : UInt64
  volatile : Bank

def finish (slide : Nat) (u : Work) (b : CPU) : Option CPU :=
  let proc := GroupLink.load u.other u.prior slide
  if connect proc slide b then
    (project proc slide b u.temp u.link u.volatile).bind (complete slide)
  else none

def execute (m : Stack) (sp slide : Nat) (r : Bank) (u : Work) : Option CPU := do
  let a ← run m sp slide r u.first u.second
  if a.pc = pc slide 45 ∧ a.sp = sp+992 then
    let t ← constructor slide a u.slots u.scratch u.regs
    let v ← DeployConsumerPop.run slide t
    let c ← dispatch slide v
    finish slide u c
  else some a

structure Verdict (disk : Stack) (sp slide : Nat) (r : Bank) (k sig : Bytes) (msg : Hash)
    (out : CPU) : Prop where
  stack : out.sp = sp+1696
  link : out.pc = (r 30).toNat
  saved : ∀ i, 19 ≤ i → i ≤ 30 → out.reg i = r i
  image : Image disk out.mem sp slide
  args : Args k sig msg.toList out.mem sp slide r
  accepts_iff : accepts out.mem r ↔ verifyEd k msg sig = true
  refusal : ¬ accepts out.mem r →
    Fields out.mem (r 8).toNat (if GuardDecision.proceeds (status k) then 10 else 5) (status k)

private theorem continuation (u : Work)
    (e : toVerifier m sp slide r u.first u.second u.slots u.scratch u.regs = some b) :
    execute m sp slide r u = finish slide u b := by
  unfold execute
  unfold toVerifier at e
  cases step : run m sp slide r u.first u.second <;>
    simp only [step,bind,Option.bind_some,Option.bind_none] at e ⊢
  · cases e
  split at e <;> rename_i test
  · rw [DeployStrictExit.selected test]
    have eq := congrArg (fun v => Option.bind v (finish slide u)) e
    simp only [Option.bind_assoc,Option.bind_some] at eq
    exact eq
  · cases e

theorem fromCall (h : Image disk m sp slide) (ok : check fileSize disk = true)
    (args : Args k sig msg.toList m sp slide r) (yes : Allowed k sig) (u : Work) :
    ∃ out, execute m sp slide r u = some out ∧ Verdict disk sp slide r k sig msg out := by
  obtain ⟨q,point,calls⟩ := delivered h args yes
  obtain ⟨b,e,atCall,inputs,img⟩ := calls u.first u.second u.slots u.scratch u.regs
  obtain ⟨mapped,link⟩ := connected img ok atCall.address u.other u.prior
  obtain ⟨c,step,post⟩ := returned mapped link.valid img inputs atCall point
    (pointers h args e) yes.2 u.temp u.link u.volatile
  obtain ⟨out,last,done,bad,kept,final⟩ := resumed h args e post.normal post.image post.args
  have pass := (DeployDalekTotal.decision k args.keyWidth).mpr yes.1
  refine ⟨out,?_,done.stack,done.link,done.registers,final,kept,done.accepted.trans post.verdict,?_⟩
  · rw [continuation u e,finish,DeployStrictExit.selected link.checked,step,Option.bind_some,last]
  · rw [DeployStrictExit.selected pass];exact bad

private theorem stopped (h : Image disk b.mem sp slide) (args : Args k sig msg.toList b.mem sp slide r)
    (u : Work) (e : run m sp slide r u.first u.second = some b)
    (no : ¬ Allowed k sig)
    (stop : Rejected m sp r b (if GuardDecision.proceeds (status k) then 10 else 5) (status k)) :
    execute m sp slide r u = some b ∧ Verdict disk sp slide r k sig msg b := by
  have invalid : ¬ verifyEd k msg sig = true := by
    intro verified
    obtain ⟨p,key,_,nz,_⟩ := SignatureInput.terms.mp verified
    exact no ⟨⟨p,key⟩,nz⟩
  have reject : ¬ accepts b.mem r := by
    unfold accepts
    rw [stop.fields.first]
    split <;> decide
  refine ⟨?_,stop.stack,stop.link,stop.regs,h,args,iff_of_false reject invalid,fun _ => stop.fields⟩
  have ne : b.sp ≠ sp+992 := by have := stop.stack;omega
  simp only [execute,e,bind,Option.bind_some,ne,and_false,↓reduceIte]

theorem executed (h : Image disk m sp slide) (ok : check fileSize disk = true)
    (args : Args k sig msg.toList m sp slide r) (u : Work) :
    ∃ out, execute m sp slide r u = some out ∧ Verdict disk sp slide r k sig msg out := by
  by_cases yes : Allowed k sig
  · exact fromCall h ok args yes u
  obtain ⟨b,e,o,inputs,img,iff⟩ := decision h args u.first u.second
  refine ⟨b,stopped img inputs u e yes ?_⟩
  unfold Outcome at o
  split at o <;> rename_i pass
  · rw [DeployStrictExit.selected pass]
    split at o
    · exact o
    · exact (yes (iff.mp o)).elim
  · rw [DeployPhysical.otherwise pass];exact o

#print axioms fromCall
#print axioms executed
end Fastpq.Security.DeployVerify
