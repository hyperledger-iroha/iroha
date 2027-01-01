import FastpqDeployNormalWrapperScreen

/-! Execute the dispatcher without the previous caller's setup, link
address or slot offset. The ordinary wrapper supplies its current SP
as the result pointer. Project the verifier's own X27 and X28. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU)
open WideStack (Stack get)
open DeployConsumer (Image Allowed)
open DeployService (Locations)
open DeployAdmission
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (Point decodePoint verifyEd)
open DecoderRefinement (writeLE)
open IteratorMapping (Process)
open DeployVerify (Work)
open ReturnPath (tag recorded)
set_option maxHeartbeats 1200000
set_option maxRecDepth 28000

def prepare (s : Nat) (u : Work) (x : CPU) : Option CPU := do
  let c ← construct s x u.slots u.scratch u.regs
  let d ← pack s c
  DeployConsumer.send s d

def side (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (x : CPU) : Option CPU := do
  if x.pc = pc s 315 then
    let t ← prepare s u x
    let out ← ReturnPath.project s t u cache reg prior
    let z ← decideReturn s out
    result s (decide (z.pc = pc s 877)) z
  else ReturnPath.Early.reject s x

noncomputable section
variable {disk : Stack} {s cache : Nat} {b x t out z : CPU} {k sig : Bytes} {msg : Hash}
    {u : Work} {reg : Nat → ImportBinder.Bank} {prior : Process} {q : Point}

structure Stored (disk : Stack) (s : Nat) (b x y : CPU) (code : Nat) : Prop where
  pos : y.pc = pc s 67
  stack : y.sp = x.sp
  mem : ∀ i, x.sp+390 ≤ i → i < b.sp ∨ b.sp+32 ≤ i → y.mem i = x.mem i
  tag : get y.mem b.sp 8 = writeLE 8 code
  image : Image disk y.mem (x.sp-1216) s

private theorem preparedAt (p : Path disk s cache u reg prior k sig msg q x t out z) :
    prepare s u x = some t := by
  obtain ⟨_,_,init,_,move,_,ran⟩ := p
  simp only [prepare,init,move,ran.call,Option.bind_eq_bind,Option.bind_some]

private theorem checkPC {v : Bool} (pos : z.pc = pc s (if v then 877 else 872)) :
    decide (z.pc = pc s 877) = v := by
  rw [pos]
  cases v <;> simp [pc]

private theorem acceptedStore (ok : check disk = true) (l : Locations s cache)
    (r : Screened disk s cache b x k sig msg)
    (ptr : (b.reg 8).toNat = b.sp) (room : Output s (b.reg 8)) (allow : Allowed k sig)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ y, side s cache u reg prior x = some y ∧ Stored disk s b x y (tag k sig msg) := by
  have at315 := (enters r).mpr allow
  obtain ⟨q,pt⟩ := allow.1
  obtain ⟨t,_,_,p⟩ := path (base ok) l r.image r.ready r.buffers at315 pt allow.2 u reg prior
  have corr := ReturnPath.atPath (base ok) l r p
  obtain ⟨t',v,z,p'⟩ := path (base ok) l r.image r.ready r.buffers at315 pt allow.2
    (recorded t u) reg prior
  have entryEq : prepare s (recorded t u) x = prepare s u x := rfl
  have eq := Option.some.inj ((preparedAt p').symm.trans (entryEq.trans (preparedAt p)))
  subst t'
  have post := DeployPreserve.effect (base ok) l r.image r.ready r.buffers p'
  obtain ⟨_,_,_,_,_,_,ran⟩ := p'
  have evaluatedStep := corr.same.trans ran.run
  have regs := congrArg Prod.fst (corr.allExits v evaluatedStep)
  have dest : z.reg 8 = b.reg 8 := post.after.trans
    ((show v.reg 27 = t.reg 27 from regs).trans (post.before.trans r.pointer))
  have good : Output s (z.reg 8) := by rw [dest]; exact room
  obtain ⟨y,writeStep,w⟩ := result_eq post.image (base ok) (verifyEd k msg sig)
    ran.branch good.1 good.2
  have lim : (if verifyEd k msg sig then 8 else 32 : Nat) ≤ 32 := by split <;> decide
  have addr := (congrArg UInt64.toNat dest).trans ptr
  have away := good.2
  refine ⟨y,?_,w.next,w.stack.trans post.stack,?_,?_,
    post.image.accepted,post.image.layout,
    post.image.text.afterReturn (fun i lo hi => w.outside i (by omega))⟩
  · simp only [side,at315,↓reduceIte,preparedAt p,evaluatedStep,ran.resume,checkPC ran.branch,
      writeStep,Option.bind_eq_bind,Option.bind_some]
  · exact fun i lo sep => (w.outside i (by omega)).trans (post.kept i lo)
  · rw [← addr,w.tag,tag,pt]; rfl

theorem stored (ok : check disk = true) (l : Locations s cache)
    (r : Screened disk s cache b x k sig msg)
    (ptr : (b.reg 8).toNat = b.sp) (room : Output s (b.reg 8))
    (x8 : x.pc = pc s 872 → x.reg 8 = b.reg 8)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ y, side s cache u reg prior x = some y ∧ Stored disk s b x y (tag k sig msg) := by
  by_cases allow : Allowed k sig
  · exact acceptedStore ok l r ptr room allow u reg prior
  have ne := mt (enters r).mp allow
  have bad : verifyEd k msg sig = false := by
    apply Bool.eq_false_iff.mpr
    intro yes
    obtain ⟨q,pt,_,nz,_⟩ := SignatureInput.terms.mp yes
    exact allow ⟨⟨q,pt⟩,nz⟩
  have mode : (x.pc = pc s 164 ∨ x.pc = pc s 872) ∧
      (if x.pc = pc s 164 then 5 else 10) = tag k sig msg := by
    rw [r.position] at ne ⊢
    by_cases valid : (decodePoint k).isSome = true
    · have id : sig.take 32 = writeLE 32 1 := by
        apply Classical.byContradiction
        intro away
        exact ne (by simp only [valid,away,↓reduceIte])
      simp [tag,pc,valid,bad,id]
    · simp [valid,tag]
  have good : Output s (x.reg 27) := by rw [r.pointer]; exact room
  obtain ⟨y,go,w⟩ := ReturnPath.Early.rejected r.image (base ok) mode.1
    (fun pos => (x8 pos).trans r.pointer.symm) good
  have away := good.2
  have dest := (congrArg UInt64.toNat r.pointer).trans ptr
  exact ⟨y,by simp only [side,ne,↓reduceIte,go],w.next,w.stack,
    fun i _ sep => w.outside i (by omega),by rw [← dest,w.bytes,mode.2],
    r.image.accepted,r.image.layout,
    r.image.text.afterReturn (fun i lo hi => w.outside i (by omega))⟩

#print axioms stored
end
end Fastpq.Security.DeployFlow.Normal
