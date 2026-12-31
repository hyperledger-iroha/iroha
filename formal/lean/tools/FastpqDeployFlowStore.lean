import FastpqDeployFlowFront

/-! The verifier's own projected pair determines the destination.
Execute the result store and the full dispatcher epilogue for an
arbitrary scratch bank. No preserved-register premise is required. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open WideStack (Stack)
open DeployService (Locations)
open GuardSave (CPU)
open DeployVerify (Work)
open NoritoProof (Bytes)
open SignatureInput (Point verifyEd)
open SourceAdmission (Hash)
open DeployAdmission
open DeployConsumer (Image Allowed)
open DeployPreserve (Visit ReturnedTo Completed Slot release visit)
set_option maxHeartbeats 1500000
set_option maxRecDepth 30000
noncomputable section

structure Trace where
  entry : CPU
  out : CPU
  branch : CPU
  stored : CPU
  final : CPU

def execute (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (a : CPU) : Option Trace := do
  let t ← enter s u a
  let out ← project s t u cache reg prior
  let z ← decideReturn s out
  let y ← result s (decide (z.pc = pc s 877)) z
  let fin ← release s y
  return ⟨t,out,z,y,fin⟩

structure Wrote (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process)
    (a : CPU) (success : Bool) (r : Trace) : Prop where
  run : execute s cache u reg prior a = some r
  issued : enter s u a = some r.entry
  verified : project s r.entry u cache reg prior = some r.out
  code : (r.out.reg 0).toNat%256 = 255 ↔ success = true
  saved : pair r.out.reg = pair r.entry.reg
  address : r.branch.reg 8 = (a.sp+160).toUInt64
  ready : r.branch.pc = pc s (if success then 877 else 872)
  write : Written s success r.branch r.stored
  finished : ReturnedTo s a success r.final
  codeImage : ∃ al deep fit, ∀ region, realizes s
    (DeployRelink.mapped s cache r.entry al deep fit prior) region

variable {s cache : Nat} {disk : Stack} {k sig : Bytes} {msg : Hash}
  {a b t out z : CPU} {kp sigp : UInt64} {u : Work}
  {reg : Nat → ImportBinder.Bank} {prior : Process}

theorem tracked (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry) (args : Prepared s cache a kp sigp k sig msg)
    (allow : Allowed k sig) (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ b t out z, Visit disk s cache (recorded t u) reg prior k sig msg a b t out z ∧
      enter s u a = some t ∧ Corresponds s cache t u reg prior ∧
      project s t u cache reg prior = some out := by
  obtain ⟨_,t,_,_,first⟩ := visit ok l img ready pos args allow u reg prior
  obtain ⟨sent,corr⟩ := atCall ok l img ready args allow first
  obtain ⟨b,t',out,z,second⟩ := visit ok l img ready pos args allow (recorded t u) reg prior
  have entry := (atCall ok l img ready args allow second).1
  rw [independent,sent] at entry
  have eq := Option.some.inj entry
  subst t'
  refine ⟨b,t,out,z,second,sent,corr,?_⟩
  obtain ⟨_,_,_,⟨_,_,_,_,_,_,_,_,_,ran⟩,_⟩ := second
  exact corr.same.trans ran.run

private theorem decision {success : Bool} (pos : z.pc = pc s (if success then 877 else 872)) :
    decide (z.pc = pc s 877) = success := by
  rw [pos]
  cases success <;> simp [pc]

theorem written (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry) (args : Prepared s cache a kp sigp k sig msg)
    (slot : Slot s a) (allow : Allowed k sig) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) :
    ∃ r, Wrote s cache u reg prior a (verifyEd k msg sig) r ∧
      ∃ q, Inputs r.entry k sig msg q ∧ ∀ owner, Mir r.entry k sig msg q owner := by
  obtain ⟨b,t,out,z,h,entry,corr,checked⟩ := tracked ok l img ready pos args allow u reg prior
  have pair_eq := corr.allExits out checked
  have ptr : out.reg 27 = t.reg 27 := congrArg Prod.fst pair_eq
  obtain ⟨y,fin,done,ret⟩ := DeployPreserve.returned l slot h ptr
  obtain ⟨_,_,_,⟨_,q,_,_,_,_,_,_,_,ran⟩,post,addr,_⟩ := h
  refine ⟨⟨t,out,z,y,fin⟩,⟨?_,entry,checked,ran.returned.verdict,pair_eq,
    post.destination.trans (ptr.trans addr),post.branch,done.written,ret,corr.code⟩,
    q,ran.inputs,ran.mir⟩
  unfold execute
  refine DeployWide.bindAt entry ?_
  refine DeployWide.bindAt checked ?_
  refine DeployWide.bindAt ran.resume ?_
  rw [decision post.branch]
  refine DeployWide.bindAt done.store ?_
  exact DeployWide.bindAt done.exitStep rfl

#print axioms tracked
#print axioms written
end
end Fastpq.Security.DeployFlow.ReturnPath
