import FastpqDeployNormalWrapper

/-! Follow one accepted ordinary call from the wrapper's BL through
screening, verifier inputs, the result pointer and the dispatcher RET.
The wrapper uses its own SP as the result address. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU)
open WideStack (Stack)
open DeployService (Locations)
open DeployAdmission
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (Point verifyEd)
open SignedWire (Envelope)
open DeployWire (Reads signedMessage)
open IteratorMapping (Process)
open DeployVerify (Work)
open ReturnPath (recorded)
set_option maxHeartbeats 1800000
set_option maxRecDepth 32000
noncomputable section

structure Observation (raw : Bytes) (e : Envelope) (disk : Stack) (s cache : Nat)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) (b x t v z y fin : CPU) : Prop where
  checkKey : screen s u b = some x
  sent : prepare s u x = some t
  reads : Reads raw e.payload.length t
  actual : ∃ q, Inputs t e.key e.signature (signedMessage raw e.payload.length) q ∧
    ∀ owner, Mir t e.key e.signature (signedMessage raw e.payload.length) q owner
  issued : ReturnPath.project s t u cache reg prior = some v
  pair : (v.reg 27,v.reg 28) = (t.reg 27,t.reg 28)
  saved : t.reg 27 = b.reg 8
  resume : decideReturn s v = some z
  address : z.reg 8 = b.reg 8
  target : (z.reg 8).toNat = b.sp
  store : result s true z = some y
  written : Written s true z y
  dispatch : side s cache u reg prior x = some y
  release : DeployPreserve.release s y = some fin
  returned : invoke s cache u reg prior b = some fin
  final : Returned disk s b fin (ReturnPath.tag e.key e.signature (signedMessage raw e.payload.length))

variable {s cache : Nat} {disk : Stack} {a b x : CPU} {kp sigp : UInt64}
    {raw : Bytes} {e : Envelope}

private theorem prepared {u : Work} {reg : Nat → ImportBinder.Bank} {prior : Process}
    {q : Point} {k sig : Bytes} {msg : Hash} {t v z : CPU}
    (p : Path disk s cache u reg prior k sig msg q x t v z) :
    prepare s u x = some t := by
  obtain ⟨_,_,init,_,move,_,ran⟩ := p
  simp only [prepare,init,move,ran.call,Option.bind_eq_bind,Option.bind_some]

theorem observed (ok : check disk = true) (l : Locations s cache)
    (form : DeployWire.Layout raw e)
    (yes : verifyEd e.key (signedMessage raw e.payload.length) e.signature = true)
    (inputs : Entered disk s cache a b kp sigp e.key e.signature (signedMessage raw e.payload.length))
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ x t v z y fin, Observation raw e disk s cache u reg prior b x t v z y fin := by
  obtain ⟨q,pt,_,nz,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨x,key,r⟩ := screened (base ok) l inputs.image inputs.ready inputs.pos inputs.input u
  have at315 := (enters r).mpr ⟨⟨q,pt⟩,nz⟩
  obtain ⟨t,_,_,p⟩ := path (base ok) l r.image r.ready r.buffers at315 pt nz u reg prior
  have corr := ReturnPath.atPath (base ok) l r p
  obtain ⟨t',v,z,p'⟩ := path (base ok) l r.image r.ready r.buffers at315 pt nz (recorded t u) reg prior
  have same : prepare s (recorded t u) x = prepare s u x := rfl
  have eq := Option.some.inj ((prepared p').symm.trans (same.trans (prepared p)))
  subst t'
  have post := DeployPreserve.effect (base ok) l r.image r.ready r.buffers p'
  obtain ⟨_,_,_,_,_,_,ran⟩ := p'
  have step := corr.same.trans ran.run
  have regs := corr.allExits v step
  have save := post.before.trans r.pointer
  have ptr : z.reg 8 = b.reg 8 :=
    post.after.trans ((show v.reg 27 = t.reg 27 from congrArg Prod.fst regs).trans save)
  have room : Output s (z.reg 8) := by rw [ptr]; exact inputs.output
  have branch := ran.branch
  rw [yes] at branch
  have pcZ : z.pc = pc s 877 := branch
  obtain ⟨y,store,w⟩ := result_eq post.image (base ok) true pcZ room.1 room.2
  have sideEq : side s cache u reg prior x = some y := by
    simp only [side,at315,↓reduceIte,prepared p,step,ran.resume,pcZ,decide_true,store,
      Option.bind_eq_bind,Option.bind_some]
  obtain ⟨fin,go,o⟩ := invoked ok l inputs.image inputs.ready inputs.pos inputs.input
    inputs.x8 inputs.output u reg prior
  have rel := go
  simp only [invoke,key,sideEq,Option.bind_eq_bind,Option.bind_some] at rel
  exact ⟨x,t,v,z,y,fin,key,prepared p,DeployAdmission.reads form ran.inputs,
    ⟨q,ran.inputs,ran.mir⟩,step,regs,save,ran.resume,ptr,
    (congrArg UInt64.toNat ptr).trans inputs.x8,store,w,sideEq,rel,go,o⟩

#print axioms observed
end
end Fastpq.Security.DeployFlow.Normal
