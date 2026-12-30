import FastpqDeployWideThrough
import FastpqDeployCallerRun

/-! Run the observed caller inside the return machine. The continuation
uses the compressor output read from the process that ran the calls.
Compare at the adapter boundary for every input of the admitted widths,
including the paths that do not invoke this continuation. -/
namespace Fastpq.Security.DeployCaller
open IteratorMapping (Process)
open WideStack (Stack)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open GuardSave (Bank CPU)
open DeployVerify (Work caller registers memory)
open DeployConsumer (Image Args Allowed adapterRegs)
open DeployService (Source Locations Space)
open DeployMach (fileSize)
set_option maxRecDepth 30000
set_option maxHeartbeats 850000
noncomputable section

variable {s cache height p : Nat} {disk b m : Stack} {sig k msg : Bytes} {a : Caller}

def compute (proc : Process) (s : Nat) (a : Caller) (b : Stack) (t : Pending) := do
  let sig := WideStack.get b (a.reg 1).toNat 64
  let u ← DeployWide.run s a t.mem t.cpu sig (SignatureExit.coordinates a b)
  SignatureExit.group proc s u

def calculate (proc : Process) (s cache : Nat) (a : Caller) (b : Stack)
    (reg : Nat → ImportBinder.Bank) (prior : Process) :=
  let sig := WideStack.get b (a.reg 1).toNat 64
  let m := DeployService.place s cache a b (DeployPadReturn.extra a b prior)
  (execute s a m reg (scratch a b sig reg)).bind
    (compute proc s a b)

private theorem compose {α β γ : Type} {x : Option α} {y : Option β} {f : α → Option β}
    (g : β → Option γ) (eq : y = x.bind f) :
    y.bind g = x.bind (fun v => (f v).bind g) := by
  rw [eq]
  cases x <;> rfl

private theorem post {out : Pending} {other proc : Process}
    (agree : DeployWide.run s a out.mem out.cpu (WideStack.get b (a.reg 1).toNat 64)
        (SignatureExit.coordinates a b) =
      (DeployPost.entered s a other).bind (DeployWide.projected proc s a b
        (WideStack.get b (a.reg 1).toNat 64) (SignatureExit.coordinates a b))) :
    compute proc s a b out = DeployPost.compute proc s a b other :=
  compose (SignatureExit.group proc s) agree

private theorem agreeAt {proc other m : Process} {out : Pending} {d : Stack}
    {reg : Nat → ImportBinder.Bank} {t : State}
    (img : Image disk b height s) (ok : DeployBind.check fileSize disk = true)
    (room : DeployPadReturn.Space a s cache)
    (h : Outcome a s cache b d sig k msg reg m out t)
    (mapped : AffineLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (hash : DeployPost.entered s a out.mem = DeployPost.entered s a other) :
    compute proc s a b out = DeployPost.compute proc s a b other := by
  let bytes := WideStack.get b (a.reg 1).toNat 64
  have sizeSig : bytes.length = 64 := by simp [bytes,WideStack.get]
  have ret := DeployWide.through img ok room h.acc h.live mapped valid sizeSig out.cpu h.cpu
    h.seed h.block (SignatureExit.coordinates a b)
  have same := ret.trans (congrArg (fun z => z.bind (DeployWide.projected proc s a b bytes
    (SignatureExit.coordinates a b))) hash)
  exact post (out:=out) (other:=other) same

theorem calculate_eq (src : Source disk b a s cache) (img : Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (reg : Nat → ImportBinder.Bank)
    (room : DeployPadReturn.Space a s cache) (prior proc : Process)
    (mapped : AffineLink.Mapped proc s) (valid : ScalarLink.Valid s) :
    calculate proc s cache a b reg prior = DeployHash.compute proc s a b := by
  have start := DeployService.placed src.whereAt src.clear b (DeployPadReturn.extra a b prior)
  obtain ⟨out,final,h⟩ := executed src img borrow start room (DeployPadReturn.access room b prior) reg (scratch a b sig reg)
  have len : (sig.take 32).length = 32 := by rw [← borrow.signature];simp [WideStack.get]
  have key : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have size : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  have sched := DeployBind.schedule (ChallengeStack.view a b sig) _ _ _ len key size s
  obtain ⟨other,checked⟩ := DeployService.receipt src img borrow sched reg prior
  obtain ⟨block,_,read,padded,_,_⟩ := checked.consumed
  rw [padded] at read
  have hash := sameCompression img src.ok h.live checked.retained (h.block.trans read.symm)
  have eq := agreeAt img src.ok room h mapped valid hash
  unfold calculate
  dsimp only
  rw [borrow.signature]
  refine DeployWide.bindAt h.run ?_
  exact eq.trans (DeployPost.compute_eq img src.ok borrow checked.retained proc)

def project (proc : Process) (s : Nat) (t : CPU) (u : Work)
    (cache : Nat) (reg : Nat → ImportBinder.Bank) (prior : Process) : Option CPU :=
  if al : t.sp % 16 = 0 then
    if deep : 2560 ≤ t.sp then
      if fit : t.sp < 2^64 then
        let a := caller t al deep fit
        (ReturnMachine.execute proc s a t.mem u.temp u.link
          (ReturnFrame.readBack a t.mem u.temp u.link)
          (fun _ => calculate proc s cache a t.mem reg prior)).map fun x =>
          ⟨x.sp,x.pc.toNat,registers x u.volatile,memory a t.mem u.temp u.link⟩
      else none
    else none
  else none

theorem projected {t : CPU} (al : t.sp%16 = 0) (deep : 2560 ≤ t.sp) (fit : t.sp < 2^64)
    (src : Source disk t.mem (caller t al deep fit) s cache) (img : Image disk t.mem height s)
    (borrow : ChallengeInputs.Borrow (caller t al deep fit) t.mem sig k msg)
    (room : DeployPadReturn.Space (caller t al deep fit) s cache)
    (reg : Nat → ImportBinder.Bank) (prior : Process) (u : Work) :
    let proc := GroupLink.load u.other u.prior s
    project proc s t u cache reg prior = DeployVerify.project proc s t u.temp u.link u.volatile := by
  have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have valid : ScalarLink.Valid s := by
    refine ⟨img.layout.page,?_⟩
    unfold ScalarLink.base ScalarLink.span
    omega
  refine Eq.trans ?_ (DeployHash.project_eq img (DeployBind.accepted src.ok).1
    (GroupLink.mapped u.other u.prior valid) valid u)
  have mapped := GroupLink.mapped u.other u.prior valid
  have eq := calculate_eq src img borrow reg room prior _ mapped.1.1.1.1 valid
  simp only [project,DeployHash.project,al,deep,fit,↓reduceDIte,eq]

def finish (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (t : CPU) : Option CPU :=
  let proc := GroupLink.load u.other u.prior s
  if DeployVerify.connect proc s t then
    (project proc s t u cache reg prior).bind (DeployConsumer.complete s)
  else none

def executeAdapter (m : Stack) (p s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) : Option CPU :=
  DeployPost.route m (p+4096) s (adapterRegs p) u (finish s cache u reg prior)

theorem executeAdapter_eq {msg : Hash} (ok : DeployBind.check fileSize disk = true)
    (l : Locations s cache) (gap : Space p s cache) (img : Image disk m (p+4096) s)
    (args : Args k sig msg.toList m (p+4096) s (adapterRegs p))
    (ready : DeployBind.Ready disk m s (ImportLoader.binder cache)
      (ImportLoader.entry cache .zero) (ImportLoader.entry cache .copy))
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    executeAdapter m p s cache u reg prior =
      DeployVerify.execute m (p+4096) s (adapterRegs p) u := by
  unfold executeAdapter
  change _ = DeployPost.route m (p+4096) s (adapterRegs p) u (DeployVerify.finish s u)
  by_cases yes : Allowed k sig
  · obtain ⟨q,point,calls⟩ := DeployConsumer.delivered img args yes
    obtain ⟨t,e,atCall,inputs,here⟩ := calls u.first u.second u.slots u.scratch u.regs
    have ptr := DeployVerify.pointers img args e
    obtain ⟨al,deep,fit,borrow,_,_⟩ := DeployVerify.borrowed here inputs atCall point ptr
    have moved := DeployBind.moved ok l.page l.fit ready (DeployBind.frame img args e)
    have src : Source disk t.mem (caller t al deep fit) s cache :=
      ⟨ok,l,DeployService.clear gap atCall.stack atCall.buffer ptr.1 ptr.2 al deep fit,moved⟩
    rw [DeployPost.continued e,DeployPost.continued e]
    have same := projected al deep fit src here borrow (DeployPadReturn.space gap atCall.stack) reg prior u
    dsimp only at same
    simp only [finish,DeployVerify.finish,same]
  · exact DeployPost.stopped img args yes u _ _

#print axioms calculate_eq
#print axioms projected
#print axioms executeAdapter_eq
end
end Fastpq.Security.DeployCaller
