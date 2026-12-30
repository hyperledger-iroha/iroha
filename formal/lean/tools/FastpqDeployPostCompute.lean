import FastpqDeployPostBlock

/-! Resume the verifier from the compression result computed in the
post-call process. The verifier frame still supplies the full signature
and the public key's two affine coordinates. The downstream instructions
use the same separate verifier projection as the daemon return model. -/
namespace Fastpq.Security.DeployPost
open WideStack (Stack get)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open IteratorMapping (Process)
open DeployService (Resident Receipt)
open ImportBinder (Bank)
open DeployVerify (Work caller registers memory)
open GuardSave (CPU)
set_option maxRecDepth 24000
set_option maxHeartbeats 850000
noncomputable section

def compute (proc : Process) (s : Nat) (a : Caller) (b : Stack) (t : Process) := do
  let sig := get b (a.reg 1).toNat 64
  let (block,state) ← entered s a t
  let mem := ChallengeStack.compressed a b sig block state
  let again := ChallengeStack.recover a b sig block state
  let u ← AffineMachine.execute proc s a mem sig again (SignatureExit.coordinates a b)
  SignatureExit.group proc s u

variable {disk : Stack} {sp s cache : Nat} {sig k msg : Bytes} {t : Process}

theorem compute_eq {a : Caller} {b : Stack} (img : DeployConsumer.Image disk b sp s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (h : Resident a s cache b t (PlatformBorrow.output a b)) (proc : Process) :
    compute proc s a b t = DeployHash.compute proc s a b := by
  simp only [compute,DeployHash.compute,entered_eq img ok borrow h]

/-- Reload the borrowed arguments, run the deployed calls and continue
from their resulting process. All three steps are inside the thunk
supplied to the return machine. -/
def calculate (proc : Process) (s cache : Nat) (a : Caller) (b : Stack)
    (reg : Nat → Bank) (prior : Process) :=
  let (sig,k,msg) := ChallengeInputs.load a b
  let m := DeployService.place s cache a b prior
  (DeployService.execute s a m reg (ChallengeStack.view a b sig) (sig.take 32) k msg).bind
    (compute proc s a b)

variable {reg : Nat → Bank} {prior : Process}

theorem calculate_eq {a : Caller} {b : Stack} (img : DeployConsumer.Image disk b sp s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (done : Receipt disk b a s cache sig k msg reg prior t) (proc : Process) :
    calculate proc s cache a b reg prior = DeployHash.compute proc s a b := by
  simp only [calculate,ChallengeInputs.loaded borrow,done.executed,Option.bind_some,
    compute_eq img ok borrow done.retained proc]

def project (proc : Process) (s : Nat) (b : CPU) (u : Work)
    (cache : Nat) (reg : Nat → Bank) (prior : Process) : Option CPU :=
  if al : b.sp % 16 = 0 then
    if deep : 2560 ≤ b.sp then
      if fit : b.sp < 2^64 then
        let a := caller b al deep fit
        (ReturnMachine.execute proc s a b.mem u.temp u.link
          (ReturnFrame.readBack a b.mem u.temp u.link)
          (fun _ => calculate proc s cache a b.mem reg prior)).map fun x =>
          ⟨x.sp,x.pc.toNat,registers x u.volatile,memory a b.mem u.temp u.link⟩
      else none
    else none
  else none

variable {b : CPU} (img : DeployConsumer.Image disk b.mem sp s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (al : b.sp % 16 = 0) (deep : 2560 ≤ b.sp) (fit : b.sp < 2^64)
    (borrow : ChallengeInputs.Borrow (caller b al deep fit) b.mem sig k msg)
    (done : Receipt disk b.mem (caller b al deep fit) s cache sig k msg reg prior t)

include img ok borrow done in
theorem project_eq (proc : Process) (u : Work) :
    project proc s b u cache reg prior = DeployHash.project proc s b u := by
  simp only [project,DeployHash.project,al,deep,fit,↓reduceDIte,
    calculate_eq img ok borrow done proc]

include img in
private theorem slideValid : ScalarLink.Valid s := by
  have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have valid : ScalarLink.Valid s := by
    refine ⟨img.layout.page,?_⟩
    unfold ScalarLink.base ScalarLink.span
    omega
  exact valid

include img ok borrow done in
theorem normalized (u : Work) :
    let proc := GroupLink.load u.other u.prior s
    project proc s b u cache reg prior = DeployVerify.project proc s b u.temp u.link u.volatile := by
  have valid := slideValid img
  exact (project_eq img ok al deep fit borrow done _ u).trans
    (DeployHash.project_eq img (DeployBind.accepted ok).1
      (GroupLink.mapped u.other u.prior valid) valid u)

include img borrow in
/-- On a noncanonical scalar the return machine needs no library
receipt, image placement for the cache, or successful service call. -/
theorem refused (safe : ReturnFrame.SignatureSafe (caller b al deep fit))
    (bad : ¬ DecoderRefinement.little (sig.drop 32) < SignatureInput.order) (u : Work)
    (cache : Nat) (reg : Nat → Bank) (prior : Process) :
    let a := caller b al deep fit
    let x := ReturnFrame.returnTo a 5
    project (GroupLink.load u.other u.prior s) s b u cache reg prior =
      some ⟨x.sp,x.pc.toNat,registers x u.volatile,memory a b.mem u.temp u.link⟩ := by
  have valid := slideValid img
  have linked := GroupLink.mapped u.other u.prior valid
  have n : sig.length = 64 := by rw [← borrow.signature]; simp [WideStack.get]
  have depth : 2560 ≤ (caller b al deep fit).sp := deep
  simp only [project,al,deep,fit,↓reduceDIte,ReturnMachine.readBack borrow depth safe,
    ReturnMachine.refused linked valid _ _ _ _ sig n bad,Option.map_some]

#print axioms compute_eq
#print axioms calculate_eq
#print axioms project_eq
#print axioms normalized
#print axioms refused
end
end Fastpq.Security.DeployPost
