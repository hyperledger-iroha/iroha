import FastpqDeployGroupThrough
import FastpqDeploySigRoute

/-! Run the observed caller inside the return machine. The continuation
uses the process that ran the calls to supply the compressor input,
the group instructions, both generator table reads and the comparison.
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

def compute (s : Nat) (a : Caller) (lr : UInt64) (t : Pending) :=
  DeployGroup.calculate s a lr t.mem t.cpu

def calculate (s cache : Nat) (a : Caller) (b : Stack)
    (reg : Nat → ImportBinder.Bank) (prior : Process) (u : Work) :=
  let sig := WideStack.get b (a.reg 1).toNat 64
  let m := DeployService.place s cache a b (DeployPadReturn.extra a b (DeploySig.extra a b prior))
  DeploySig.route s a b u.temp u.link m
    (fun mid => (execute s a mid reg (scratch a b sig reg)).bind (compute s a u.link))

private theorem compose {α β γ : Type} {x : Option α} {y : Option β} {f : α → Option β}
    (g : β → Option γ) (eq : y = x.bind f) :
    y.bind g = x.bind (fun v => (f v).bind g) := by
  rw [eq]
  cases x <;> rfl

private theorem post {lr : UInt64} {out : Pending} {other proc : Process}
    (through : (compute s a lr out).map DeployGroup.Output.point = (DeployWide.run s a out.mem out.cpu).bind (SignatureExit.group proc s))
    (agree : DeployWide.run s a out.mem out.cpu =
      (DeployPost.entered s a other).bind (DeployWide.projected proc s a b
        (WideStack.get b (a.reg 1).toNat 64) (SignatureExit.coordinates a b))) :
    (compute s a lr out).map DeployGroup.Output.point = DeployPost.compute proc s a b other :=
  through.trans (compose (SignatureExit.group proc s) agree)

private theorem agreeAt (deep : 2560 ≤ a.sp) (lr : UInt64) {proc other m : Process} {out : Pending} {d : Stack}
    {reg : Nat → ImportBinder.Bank} {t : State}
    (img : Image disk b height s) (ok : DeployBind.check fileSize disk = true)
    (room : DeployPadReturn.Space a s cache)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ WideStack.sp a+641 ≤ (a.reg 1).toNat)
    (h : Outcome a s cache b d sig k msg reg m out t)
    (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (hash : DeployPost.entered s a out.mem = DeployPost.entered s a other) :
    (compute s a lr out).map DeployGroup.Output.point = DeployPost.compute proc s a b other ∧
      DeployGroup.Preserved a s cache b sig lr (compute s a lr out) := by
  let bytes := WideStack.get b (a.reg 1).toNat 64
  have sizeSig : bytes.length = 64 := by simp [bytes,WideStack.get]
  have scalar : WideStack.get (PlatformProcess.bytes out.mem) (WideStack.sp a) 32 = bytes.drop 32 := by
    rw [h.scalar]
    unfold bytes
    rw [borrow.signature]
  have ret := DeployWide.through img ok room h.acc h.live mapped.1.1.1.1 valid sizeSig h.key scalar
    out.cpu h.cpu h.seed h.block
  have same := ret.trans (congrArg (fun z => z.bind (DeployWide.projected proc s a b bytes
    (SignatureExit.coordinates a b))) hash)
  have through := DeployGroup.through deep lr img ok room h.acc h.live mapped valid h.key
    h.scalar h.head sep out.cpu h.cpu h.seed h.block
  exact ⟨post (out:=out) (other:=other) through.1 same,through.2⟩

private theorem proceed {lr : UInt64} {α : Type} {input : Option α} {v : α}
    {f : α → Option DeployGroup.Output} {y : Option SignatureInput.Point}
    (step : input = some v)
    (eq : (f v).map DeployGroup.Output.point = y)
    (kept : DeployGroup.Preserved a s cache b sig lr (f v)) :
    (input.bind f).map DeployGroup.Output.point = y ∧
      DeployGroup.Preserved a s cache b sig lr (input.bind f) := by
  rw [step]
  exact ⟨eq,kept⟩

theorem calculate_eq (src : Source disk b a s cache) (img : Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (reg : Nat → ImportBinder.Bank)
    (room : DeployPadReturn.Space a s cache) (space : DeploySig.Space a s cache)
    (deep : 2560 ≤ a.sp) (safe : ReturnFrame.SignatureSafe a) (prior proc : Process)
    (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s) (u : Work) :
    calculate s cache a b reg prior u =
      ReturnMachine.execute proc s a b u.temp u.link (ReturnFrame.readBack a b u.temp u.link)
        (fun _ => DeployHash.compute proc s a b) := by
  have start := DeployService.placed src.whereAt src.clear b
    (DeployPadReturn.extra a b (DeploySig.extra a b prior))
  obtain ⟨rd,data,keyRead,keyBytes⟩ := DeploySig.mapped space b prior
  obtain ⟨mid,out,final,tmp,first,live,_,branch,h⟩ := executed src img borrow start room
    (DeployPadReturn.access room b (DeploySig.extra a b prior))
    (space.coordinates keyRead keyBytes) rd data mapped valid reg (scratch a b sig reg)
  have len : (sig.take 32).length = 32 := by rw [← borrow.signature];simp [WideStack.get]
  have key : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have size : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  have sched := DeployBind.schedule (ChallengeStack.view a b sig) _ _ _ len key size s
  obtain ⟨other,checked⟩ := DeployService.receipt src img borrow sched reg prior
  obtain ⟨block,_,read,padded,_,_⟩ := checked.consumed
  rw [padded] at read
  have hash := sameCompression img src.ok h.live checked.retained (h.block.trans read.symm)
  have sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨
      WideStack.sp a+641 ≤ (a.reg 1).toNat := by
    have := DeployPadReturn.signatureHelperOutside space borrow
    omega
  have eq := agreeAt deep u.link img src.ok room borrow sep h mapped valid hash
  unfold calculate
  dsimp only
  rw [borrow.signature,ReturnMachine.readBack borrow deep safe]
  refine DeploySig.route_eq _ _ img src.ok start live mapped valid borrow first branch ?_
  exact proceed (f:=compute s a u.link) h.run
    (eq.1.trans (DeployPost.compute_eq img src.ok borrow checked.retained proc)) eq.2

def project (s : Nat) (t : CPU) (u : Work)
    (cache : Nat) (reg : Nat → ImportBinder.Bank) (prior : Process) : Option CPU :=
  if al : t.sp % 16 = 0 then
    if deep : 2560 ≤ t.sp then
      if fit : t.sp < 2^64 then
        let a := caller t al deep fit
        (calculate s cache a t.mem reg prior u).map fun x =>
          ⟨x.sp,x.pc.toNat,registers x u.volatile,memory a t.mem u.temp u.link⟩
      else none
    else none
  else none

theorem projected {t : CPU} (al : t.sp%16 = 0) (deep : 2560 ≤ t.sp) (fit : t.sp < 2^64)
    (src : Source disk t.mem (caller t al deep fit) s cache) (img : Image disk t.mem height s)
    (borrow : ChallengeInputs.Borrow (caller t al deep fit) t.mem sig k msg)
    (room : DeployPadReturn.Space (caller t al deep fit) s cache)
    (space : DeploySig.Space (caller t al deep fit) s cache)
    (safe : ReturnFrame.SignatureSafe (caller t al deep fit))
    (reg : Nat → ImportBinder.Bank) (prior : Process) (u : Work) :
    let proc := GroupLink.load u.other u.prior s
    project s t u cache reg prior = DeployVerify.project proc s t u.temp u.link u.volatile := by
  have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have valid : ScalarLink.Valid s := by
    refine ⟨img.layout.page,?_⟩
    unfold ScalarLink.base ScalarLink.span
    omega
  refine Eq.trans ?_ (DeployHash.project_eq img (DeployBind.accepted src.ok).1
    (GroupLink.mapped u.other u.prior valid) valid u)
  have mapped := GroupLink.mapped u.other u.prior valid
  have eq := calculate_eq src img borrow reg room space deep safe prior _ mapped valid u
  simp only [project,DeployHash.project,al,deep,fit,↓reduceDIte,eq]

def finish (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (t : CPU) : Option CPU :=
  if t.pc == s+DeployReloc.entry && (DeployVerify.recover t.mem s t.pc).isSome then
    (project s t u cache reg prior).bind (DeployConsumer.complete s)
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
    obtain ⟨al,deep,fit,borrow,_,safe⟩ := DeployVerify.borrowed here inputs atCall point ptr
    have moved := DeployBind.moved ok l.page l.fit ready (DeployBind.frame img args e)
    have src : Source disk t.mem (caller t al deep fit) s cache :=
      ⟨ok,l,DeployService.clear gap atCall.stack atCall.buffer ptr.1 ptr.2 al deep fit,moved⟩
    rw [DeployPost.continued e,DeployPost.continued e]
    have same := projected al deep fit src here borrow (DeployPadReturn.space gap atCall.stack)
      (DeploySig.space gap atCall.stack atCall.buffer ptr.1 ptr.2 al deep fit) safe reg prior u
    dsimp only at same
    obtain ⟨_,link⟩ := DeployVerify.connected here (DeployHash.recovered here (DeployBind.accepted ok).1).1 atCall.address
      u.other u.prior
    have pc : t.pc = s+DeployReloc.entry := atCall.address
    have address : (t.pc == s+DeployReloc.entry) = true := by rw [pc,beq_self_eq_true]
    simp only [finish,DeployVerify.finish,link.checked,address,link.matchCode,Option.isSome_some,
      Bool.and_true,↓reduceIte,same]
  · exact DeployPost.stopped img args yes u _ _

#print axioms calculate_eq
#print axioms projected
#print axioms executeAdapter_eq
end
end Fastpq.Security.DeployCaller
