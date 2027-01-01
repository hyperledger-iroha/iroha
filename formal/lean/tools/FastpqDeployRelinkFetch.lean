import FastpqDeployObjectEntry
import FastpqDeployRelinkRows
import FastpqDeployRelinkText
import FastpqDeployRelinkSlide
import FastpqDeployCallerRoute

/-! Adapter instruction 567 supplies the verifier PC. Connect the raw
object to the instruction bytes visible at that PC in the same mapped
process used for the challenge. Early returns never enter that block. -/
namespace Fastpq.Security.DeployRelink
open IteratorMapping (Process)
open WideStack (Stack)
open GuardSave (CPU)
open DeployVerify (Work caller)
open DeployConsumer (Allowed Args Image adapterRegs toVerifier AtVerifier)
open DeployService (Locations Space place)
open DeployMach (fileSize)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
set_option maxRecDepth 36000
set_option maxHeartbeats 1800000
noncomputable section

def atSlide (s : Nat) :=
  linkAt (s+DeployReloc.entry) (fun i => (resolve i).map (s+·)) object records

/-- Use the same stack and public buffers that calculate installs. -/
def mapped (s cache : Nat) (t : CPU) (al : t.sp % 16 = 0)
    (deep : 2560 ≤ t.sp) (fit : t.sp < 2^64) (prior : Process) :=
  let a := caller t al deep fit
  place s cache a t.mem (DeployPadReturn.extra a t.mem (DeploySig.extra a t.mem prior))

/-- The two links take identical, contiguous object slices and identical
relocation rows. The target proofs decode both results. The process read
checks execute permission at every PC. The bytes agree with the same
input file across the complete executable segment. -/
structure Linked (disk : Stack) (s : Nat) (t : CPU) (proc : Process) : Prop where
  instruction : DeployFile.fetch t.mem s (DeployConsumer.pc s 567) = some DeployConsumer.words[567]!
  target : GuardControl.target (DeployConsumer.pc s 567) DeployConsumer.words[567]! = t.pc
  back : (t.reg 30).toNat = DeployConsumer.pc s 568
  data : DeployVerify.present t.mem s = true
  extent : object.length = 5822 ∧ records.length = 19
  referenceLink : linkAt ScalarLink.entry reference object records = some GroupLink.body
  deployment : link object records = some DeployReloc.body
  shifted : atSlide s = link object records
  fetched : ContextLink.words proc t.pc 5822 = atSlide s
  origin : DeployObject.Connected s t.pc (ContextLink.words proc t.pc 5822)
  referenceTargets : Targets ScalarLink.entry reference records GroupLink.body
  targets : Targets (s + DeployReloc.entry) (shift s resolve) records DeployReloc.body
  executable : Protected disk s proc
  stable : ∀ i, i ∉ [871,870,442,441,119,111,81,77,73,67,66,65,64,62,61,60,59,14,13] →
    DeployReloc.body[i]? = object[i]?

variable {disk m : Stack} {s cache p : Nat} {k sig : Bytes} {msg : Hash}
  {t out : CPU} {u : Work} {reg : Nat → ImportBinder.Bank} {prior : Process}

theorem fetched (ok : DeployBind.check fileSize disk = true)
    (l : Locations s cache) (gap : Space p s cache)
    (img : Image disk m (p+4096) s)
    (args : Args k sig msg.toList m (p+4096) s (adapterRegs p))
    {q : SignatureInput.Point}
    (point : SignatureInput.decodePoint k = some q)
    (go : toVerifier m (p+4096) s (adapterRegs p) u.first u.second u.slots u.scratch u.regs = some t)
    (atCall : AtVerifier k sig msg.toList (p+4096) s (adapterRegs p) q t)
    (inputs : Args k sig msg.toList t.mem (p+4096) s (adapterRegs p))
    (here : Image disk t.mem (p+4096) s) (prior : Process) :
    ∃ al deep fit, Linked disk s t (mapped s cache t al deep fit prior) := by
  have ptr := DeployVerify.pointers img args go
  obtain ⟨al,deep,fit,_⟩ := DeployVerify.borrowed here inputs atCall point ptr
  have clear := DeployService.clear gap atCall.stack atCall.buffer ptr.1 ptr.2 al deep fit
  let a := caller t al deep fit
  have r := DeployService.placed l clear t.mem
    (DeployPadReturn.extra a t.mem (DeploySig.extra a t.mem prior))
  have rd := DeployWide.span here ok r 0 5822 (by rw [DeployReloc.sizes.1]; decide)
  rw [Nat.mul_zero,Nat.add_zero,List.drop_zero,
    List.take_of_length_le (Nat.le_of_eq DeployReloc.sizes.1)] at rd
  have dest : t.pc = s+DeployReloc.entry := atCall.address
  have body : atSlide s = some DeployReloc.body := slid l.page l.fit
  have check := (DeployHash.recovered here (DeployBind.accepted ok).1).1
  obtain ⟨_,_,_,_,_,_,_,_,n,f⟩ := extent
  refine ⟨al,deep,fit,here.word 567 (by decide),(DeployConsumer.callee s).trans atCall.address.symm,
    atCall.back,(DeployVerify.readData here check).1,⟨n,f⟩,original,linked,body.trans linked.symm,?_,?_,
    decoded original,decoded (entry := s + DeployReloc.entry) (targets := shift s resolve)
      (ws := object) (rows := records) body,protectedText here.text r,?_⟩
  · rw [body,dest]
    exact rd
  · apply DeployObject.connected l.page l.fit dest
    rw [dest]
    exact rd
  · intro i skip
    rw [← sites] at skip
    exact untouched (entry:=DeployReloc.entry) (targets:=resolve) linked skip

/-- This execution reached the directly linked routine. Its return goes
to the very output being tested by the adapter verdict. -/
def Entered (disk m : Stack) (p s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (k sig : Bytes) (msg : Hash) (out : CPU) : Prop :=
  ∃ q t, SignatureInput.decodePoint k = some q ∧
    toVerifier m (p+4096) s (adapterRegs p) u.first u.second u.slots u.scratch u.regs = some t ∧
    AtVerifier k sig msg.toList (p+4096) s (adapterRegs p) q t ∧
    (∃ al deep fit, Linked disk s t (mapped s cache t al deep fit prior)) ∧
    DeployCaller.finish s cache u reg prior t = some out

theorem entered_iff (ok : DeployBind.check fileSize disk = true)
    (l : Locations s cache) (gap : Space p s cache)
    (img : Image disk m (p+4096) s)
    (args : Args k sig msg.toList m (p+4096) s (adapterRegs p))
    (ran : DeployCaller.executeAdapter m p s cache u reg prior = some out) :
    Entered disk m p s cache u reg prior k sig msg out ↔ Allowed k sig := by
  constructor
  · rintro ⟨_,_,_,go,_⟩
    exact DeployConsumer.passed img args go
  intro yes
  obtain ⟨q,point,calls⟩ := DeployConsumer.delivered img args yes
  obtain ⟨t,e,atCall,inputs,here⟩ := calls u.first u.second u.slots u.scratch u.regs
  unfold DeployCaller.executeAdapter at ran
  rw [DeployPost.continued e] at ran
  exact ⟨q,t,point,e,atCall,fetched ok l gap img args point e atCall inputs here prior,ran⟩

#print axioms fetched
#print axioms entered_iff
end
end Fastpq.Security.DeployRelink
