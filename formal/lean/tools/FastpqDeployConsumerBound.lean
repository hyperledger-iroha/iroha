import FastpqDeployConsumerDispatch

/-! Project the 488-word constructor interval to its checked arithmetic
schedule. Follow the fetched epilogue, vector copy and argument moves to
the next linked entry. This result ends before the callee executes. -/
namespace Fastpq.Security.DeployConsumer
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch instructions)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployPhysical (otherwise)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m t disk : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig msg : Bytes}

open AuthenticatedExecution (Evidence)
open DeployMach (fileSize endVM)
open SignatureInput (Point decodePoint)

def toVerifier (m : Stack) (sp slide : Nat) (r : Bank) (v w : Volatile)
    (slots : KeySchedule.Slots) (tmp : Stack) (regs : Bank) := do
  let a ← run m sp slide r v w
  if a.pc = pc slide 45 ∧ a.sp = sp+992 then
    let b ← constructor slide a slots tmp regs
    let c ← DeployConsumerPop.run slide b
    dispatch slide c
  else none

def Delivered (k sig msg : Bytes) (disk m : Stack) (sp slide : Nat) (r : Bank) : Prop :=
  ∃ q, decodePoint k = some q ∧ ∀ v w slots tmp regs, ∃ b,
    toVerifier m sp slide r v w slots tmp regs = some b ∧ AtVerifier k sig msg sp slide r q b ∧
    Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide

theorem delivered (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    (yes : Allowed k sig) : Delivered k sig msg disk m sp slide r := by
  obtain ⟨q,valid⟩ := yes.1
  refine ⟨q,valid,?_⟩
  intro v w slots tmp regs
  obtain ⟨a,p,runEq,out,args,img,point,_⟩ := coordinates h input yes v w
  rw [valid] at point
  cases point
  obtain ⟨c,construct,post⟩ := exposed img out valid slots tmp regs
  obtain ⟨d,pop,pre,argD,imgD⟩ := restored img args out post
  obtain ⟨b,last,result⟩ := dispatched imgD argD pre
  refine ⟨b,?_,result⟩
  simp only [toVerifier,runEq,bind,Option.bind_some,out.position,out.stack,and_self,↓reduceIte,
    construct,pop,last]

structure Bound (raw : Bytes) (d : Evidence) : Prop where
  control : Session raw d
  any : ∀ disk m sp slide r k sig msg, Image disk m sp slide → Args k sig msg m sp slide r →
    Allowed k sig → Delivered k sig msg disk m sp slide r
  signed : ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    ∀ disk, check fileSize disk = true → ∀ slide, slide % 16384 = 0 → slide+endVM ≤ 2^64 →
      let msg := (SignatureRoute.message d).toList
      (∃ m sp r, Image disk m sp slide ∧ Args e.key e.signature msg m sp slide r) ∧
      ∀ m sp r, Image disk m sp slide → Args e.key e.signature msg m sp slide r →
        Delivered e.key e.signature msg disk m sp slide r

theorem bound {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Bound raw d := by
  have early := session h
  obtain ⟨e,wire,p,sig,k,auth,pass⟩ := early.submitted
  refine ⟨early,fun _ _ _ _ _ _ _ _ => delivered,e,wire,p,sig,k,auth,?_⟩
  intro disk ok slide page fits
  obtain ⟨existsCall,allCalls⟩ := pass disk ok slide page fits
  refine ⟨existsCall,?_⟩
  intro m sp r img input
  apply delivered img input
  let v : Volatile := ⟨Array.ofFn (fun _ : Fin 32 => 0),by simp,false,false⟩
  obtain ⟨b,eq,out⟩ := allCalls m sp r img input v v
  obtain ⟨c,step,_,_,_,iff⟩ := decision img input v v
  rw [eq] at step
  cases step
  exact iff.mp out

#print axioms delivered
#print axioms bound
end Fastpq.Security.DeployConsumer
