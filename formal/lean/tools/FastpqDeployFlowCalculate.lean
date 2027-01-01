import FastpqDeployFlowAbsorb
import FastpqDeployEdgesUpdate

/-! Refine the earlier result projection by executing the update
imports, both saved frames, and the resident return path. Reuse the
original driver only as the comparison on results after erasing the
two additionally observed registers. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open WideStack (Stack sp)
open ScalarMachine (Caller)
open DeployService (Source Resident)
open GuardSave (CPU)
open DeployVerify (Work caller)
open NoritoProof (Bytes)
open SignatureInput (Point)
open SourceAdmission (Hash)
open DeployMach (fileSize)
open DeployAdmission (Inputs Ready)
open DeployEdges (Region Closed)
set_option maxHeartbeats 1350000
set_option maxRecDepth 27000
noncomputable section

def start (s cache : Nat) (a : Caller) (b : Stack) (prior : Process) :=
  DeployService.place s cache a b (DeployPadReturn.extra a b (DeploySig.extra a b prior))

def calculate (s cache : Nat) (a : Caller) (b : Stack)
    (reg : Nat → ImportBinder.Bank) (prior : Process) (u : Work) :=
  let sig := WideStack.get b (a.reg 1).toNat 64
  let t := DeployCaller.scratch a b sig reg
  route s a b u.temp u.link (start s cache a b prior) (calls s a u.link reg t u.regs u.volatile)

variable {s cache height : Nat} {disk b : Stack} {sig k msg : Bytes} {a : Caller}

theorem calculate_eq (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) (reg : Nat → ImportBinder.Bank)
    (room : DeployPadReturn.Space a s cache) (space : DeploySig.Space a s cache)
    (deep : 2560 ≤ a.sp) (safe : ReturnFrame.SignatureSafe a)
    (prior proc : Process) (mapped : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s) (u : Work) :
    calculate s cache a b reg prior u =
      (DeployCaller.calculate s cache a b reg prior u).map (fun out => (out,pair a.reg)) := by
  have h := DeployService.placed src.whereAt src.clear b
    (DeployPadReturn.extra a b (DeploySig.extra a b prior))
  obtain ⟨rd,data,keyRead,keyBytes⟩ := DeploySig.mapped space b prior
  let t := DeployCaller.scratch a b sig reg
  obtain ⟨mid,last,d,tmp,first,live,_,branch,sent,frame⟩ := issued src img borrow h room
    (DeployPadReturn.access room b (DeploySig.extra a b prior))
    (space.coordinates keyRead keyBytes) rd data mapped valid reg t
  have go := calls_eq src img borrow room live reg t u.regs u.volatile sent frame
    deep space mapped valid (pair a.reg) u.link
  have old := DeployCaller.calculate_eq src img borrow reg room space deep safe prior proc mapped valid u
  rw [ReturnMachine.readBack borrow deep safe] at old
  unfold calculate
  rw [borrow.signature,old]
  exact route_eq (next:=calls s a u.link reg t u.regs u.volatile)
    (compute:=fun _ => DeployHash.compute proc s a b)
    u.temp u.link img src.ok h live mapped valid borrow first branch go

def realizes (s : Nat) (m : Process) (r : Region) : Prop :=
  ContextLink.words m (s+r.start) r.count = some r.words ∧ Closed s r ∧
  ∀ v w, Local r.words v w → pair w = pair v

theorem regions {m : Process} {d : Stack}
    (img : DeployConsumer.Image disk b height s) (ok : DeployBind.check fileSize disk = true)
    (live : Resident a s cache b m d) (r : Region) : realizes s m r := by
  obtain ⟨read,closed⟩ := DeployEdges.loaded r img ok live
  refine ⟨read,closed,?_⟩
  intro v w trace
  refine carried ?_ trace
  have ok : r.words.all DeployPreserve.protectedPair = true := by
    cases r
    · exact DeployPreserve.body_ok
    · exact DeployPreserve.update_ok
  rw [carry,ok]
  rfl

#print axioms calculate_eq
#print axioms regions
end
end Fastpq.Security.DeployFlow.ReturnPath
