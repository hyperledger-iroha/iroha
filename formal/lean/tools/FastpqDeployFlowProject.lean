import FastpqDeployFlowCalculate

/-! Execute the verifier with the two observed registers in its
output. The older projection can reproduce this run by supplying
its already proved output pair. Only the comparison uses that bank. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open WideStack (Stack)
open ScalarMachine (Caller)
open DeployService (Source Locations)
open GuardSave (CPU)
open DeployVerify (Work caller registers memory)
open NoritoProof (Bytes)
open SignatureInput (Point)
open SourceAdmission (Hash)
open DeployMach (fileSize)
open DeployAdmission (Inputs Ready)
set_option maxHeartbeats 1300000
set_option maxRecDepth 27000
noncomputable section

def cpu (a : Caller) (b : Stack) (u : Work) (out : Exit) : CPU :=
  ⟨out.1.sp,out.1.pc.toNat,registers out.1 (file out.2 u.volatile),memory a b u.temp u.link⟩

def project (s : Nat) (t : CPU) (u : Work) (cache : Nat)
    (reg : Nat → ImportBinder.Bank) (prior : Process) : Option CPU :=
  if al : t.sp % 16 = 0 then
    if deep : 2560 ≤ t.sp then
      if fit : t.sp < 2^64 then
        let a := caller t al deep fit
        (calculate s cache a t.mem reg prior u).map (cpu a t.mem u)
      else none
    else none
  else none

/-- The comparison instance of the older projection, outside the
execution definition. -/
def recorded (t : CPU) (u : Work) : Work :=
  {u with volatile := file (pair t.reg) u.volatile}

variable {s cache : Nat} {disk : Stack} {k sig : Bytes} {msg : Hash} {q : Point} {t : CPU}

structure Corresponds (s cache : Nat) (t : CPU) (u : Work)
    (reg : Nat → ImportBinder.Bank) (prior : Process) : Prop where
  same : project s t u cache reg prior = DeployCaller.project s t (recorded t u) cache reg prior
  allExits : ∀ out, project s t u cache reg prior = some out → pair out.reg = pair t.reg
  code : ∃ al deep fit, ∀ r, realizes s (DeployRelink.mapped s cache t al deep fit prior) r

private theorem bank {x : Option Exit} {y : Option ReturnFrame.Exit}
    (a : Caller) (b : Stack) (u : Work)
    (step : x = y.map (fun e => (e,pair a.reg))) :
    ∀ out, x.map (cpu a b u) = some out → pair out.reg = pair a.reg := by
  intro out hit
  rw [step,Option.map_map] at hit
  obtain ⟨e,_,eq⟩ := Option.map_eq_some_iff.mp hit
  rw [← eq]
  rfl

theorem corresponds (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (img : DeployConsumer.Image disk t.mem (t.sp-1216) s)
    (ready : Ready disk t.mem s cache) (frame : DeployNative.Frame t.sp s cache t.reg)
    (args : Inputs t k sig msg q)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    Corresponds s cache t u reg prior := by
  obtain ⟨al,deep,fit,clear,room,extra,borrow,_,safe⟩ := DeployNative.space frame
    args.key args.signature args.message args.length args.point args.base
  let a := caller t al deep fit
  have src : Source disk t.mem a s cache := ⟨ok,l,clear,ready⟩
  have valid : ScalarLink.Valid s := by
    have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
    refine ⟨l.page,?_⟩
    unfold ScalarLink.base ScalarLink.span
    omega
  have eq := calculate_eq src img borrow reg room extra deep safe prior _
    (GroupLink.mapped u.other u.prior valid) valid u
  have here := DeployService.placed l clear t.mem
    (DeployPadReturn.extra a t.mem (DeploySig.extra a t.mem prior))
  refine ⟨?_,?_,al,deep,fit,regions img ok here⟩
  · unfold a at eq
    simp only [project,DeployCaller.project,al,deep,fit,↓reduceDIte,eq,Option.map_map]
    rfl
  · simp only [project,al,deep,fit,↓reduceDIte]
    exact bank a t.mem u eq

#print axioms corresponds
end
end Fastpq.Security.DeployFlow.ReturnPath
