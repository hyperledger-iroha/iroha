import FastpqDeployFlowReject

/-! Route the fixed-width caller by the observed screen PC, including
both rejections before verifier entry. All paths run the mapped epilogue. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open WideStack (Stack get)
open DeployService (Locations)
open GuardSave (CPU)
open DeployVerify (Work)
open NoritoProof (Bytes)
open SignatureInput (decodePoint verifyEd)
open SourceAdmission (Hash)
open DeployAdmission
open DeployConsumer (Image Allowed)
open DeployPreserve (Slot release released)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1500000
set_option maxRecDepth 29000

def dispatch (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (a : CPU) : Option CPU := do
  let b ← call s a
  let x ← screen s u b
  if x.pc = pc s 315 then
    let c ← construct s x u.slots u.scratch u.regs
    let d ← pack s c
    let t ← DeployConsumer.send s d
    let out ← project s t u cache reg prior
    let z ← decideReturn s out
    let y ← result s (decide (z.pc = pc s 877)) z
    release s y
  else
    (Early.reject s x).bind (release s)

noncomputable section
def tag (k sig : Bytes) (msg : Hash) : Nat :=
  if (decodePoint k).isSome then (if verifyEd k msg sig then 0xffffffffffffffff else 10) else 5

theorem success (k sig : Bytes) (msg : Hash) :
    tag k sig msg = 0xffffffffffffffff ↔ verifyEd k msg sig = true := by
  cases h : verifyEd k msg sig
  · unfold tag
    rw [h]
    split <;> decide
  · obtain ⟨q,pt,_⟩ := SignatureInput.terms.mp h
    simp [tag,pt,h]

variable {s cache : Nat} {disk : Stack} {k sig : Bytes} {msg : Hash}
  {a b x : CPU} {kp sigp : UInt64} {u : Work}

theorem proceeds (go : call s a = some b) (step : screen s u b = some x)
    (at315 : x.pc = pc s 315) (cache : Nat) (reg : Nat → ImportBinder.Bank)
    (prior : Process) :
    dispatch s cache u reg prior a = (execute s cache u reg prior a).map Trace.final := by
  have unit (t : Option CPU) : t.bind (fun y => some y) = t := by cases t <;> rfl
  simp only [dispatch,execute,enter,go,step,Option.bind_eq_bind,Option.bind_some,at315,guard,
    ↓reduceIte,Option.pure_def,Option.bind_assoc,Option.map_eq_bind,Function.comp_apply,unit]

private theorem refusal (r : Screened disk s cache b x k sig msg) (deny : ¬ Allowed k sig) :
    (x.pc = pc s 164 ∨ x.pc = pc s 872) ∧
      (if x.pc = pc s 164 then 5 else 10) = tag k sig msg := by
  have bad : verifyEd k msg sig = false := by
    apply Bool.eq_false_iff.mpr
    intro yes
    obtain ⟨q,pt,_,nz,_⟩ := SignatureInput.terms.mp yes
    exact deny ⟨⟨q,pt⟩,nz⟩
  have ne := mt (enters r).mp deny
  rw [r.position] at ne ⊢
  unfold tag
  rw [bad]
  by_cases valid : (decodePoint k).isSome = true
  · have id : sig.take 32 = writeLE 32 1 := by
      apply Classical.byContradiction; intro away
      exact ne (by simp only [valid,away,↓reduceIte])
    simp [valid,id,pc]
  · simp [valid]

theorem denied (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry) (args : Prepared s cache a kp sigp k sig msg)
    (slot : Slot s a) (deny : ¬ Allowed k sig) (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ fin, dispatch s cache u reg prior a = some fin ∧ fin.pc = s+0x1019963dc ∧
      fin.sp = a.sp ∧ (∀ i, 19 ≤ i → i ≤ 29 → fin.reg i = a.reg i) ∧
      get fin.mem (a.sp+160) 8 = writeLE 8 (tag k sig msg) ∧
      ∃ h, Image disk fin.mem h s := by
  obtain ⟨b,go,c,input⟩ := prepared img ok pos args
  have ib : Image disk b.mem (b.sp-528-1216) s := by rw [c.memory,c.stack]; exact img
  have rb : Ready disk b.mem s cache := by rw [c.memory]; exact ready
  obtain ⟨x,step,r⟩ := screened (callerBase ok) l ib rb c.position input u
  obtain ⟨path,eq⟩ := refusal r deny
  obtain ⟨save,h8⟩ := Early.frame (callerBase ok) l ib rb c.position input u step
  have room := slot.fits
  have dest : (x.reg 27).toNat = a.sp+160 := by
    rw [r.pointer,c.x8,Nat.toUInt64,UInt64.toNat_ofNat']
    exact Nat.mod_eq_of_lt (by omega)
  have link : (b.reg 30).toNat = s+0x1019963dc := by
    have : s+0x118d08000 ≤ 2^64 := l.fit
    rw [c.lr,Nat.toUInt64,UInt64.toNat_ofNat']
    exact Nat.mod_eq_of_lt (by omega)
  have outOK : Output s (x.reg 27) := by
    have := slot.outside
    unfold Output
    rw [dest]
    omega
  obtain ⟨y,store,w⟩ := Early.rejected r.image (callerBase ok) path
    (fun h => (h8 h).trans r.pointer.symm) outOK
  have iy : Image disk y.mem (x.sp-1216) s := by
    have away := outOK.2
    exact ⟨r.image.accepted,r.image.layout,
      r.image.text.afterReturn (fun i lo hi => w.outside i (by omega))⟩
  have saved : DeployConsumerFrame.Intact b.mem (b.sp-480) b.reg y.mem := by
    intro i lo hi
    have depth := input.frame.deep
    have := c.stack
    exact (w.outside i (by omega)).trans (save i lo hi)
  have stack : y.sp+528 = b.sp := by
    have := input.frame.deep
    rw [w.stack,r.stack]
    omega
  obtain ⟨fin,exitStep,ret⟩ := released iy (callerBase ok) w.next stack saved
  refine ⟨fin,?_,ret.position.trans link,ret.stack.trans c.stack,?_,?_,?_⟩
  · have ne := mt (enters r).mp deny
    simp only [dispatch,go,step,Option.bind_eq_bind,Option.bind_some,ne,↓reduceIte,store,exitStep]
  · exact fun i lo hi => (ret.registers i lo (by omega)).trans (c.regs i lo hi)
  · rw [ret.memory,← dest,w.bytes,eq]
  · rw [ret.memory]; exact ⟨_,iy⟩

theorem dispatched (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry) (args : Prepared s cache a kp sigp k sig msg)
    (slot : Slot s a) (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ fin, dispatch s cache u reg prior a = some fin ∧ fin.pc = s+0x1019963dc ∧
      fin.sp = a.sp ∧ (∀ i, 19 ≤ i → i ≤ 29 → fin.reg i = a.reg i) ∧
      get fin.mem (a.sp+160) 8 = writeLE 8 (tag k sig msg) := by
  obtain ⟨b,go,c,input⟩ := prepared img ok pos args
  have ib : Image disk b.mem (b.sp-528-1216) s := by rw [c.memory,c.stack]; exact img
  have rb : Ready disk b.mem s cache := by rw [c.memory]; exact ready
  obtain ⟨x,step,r⟩ := screened (callerBase ok) l ib rb c.position input u
  by_cases allow : Allowed k sig
  · obtain ⟨t,w,_⟩ := written ok l img ready pos args slot allow u reg prior
    obtain ⟨q,pt⟩ := allow.1
    rw [proceeds go step ((enters r).mpr allow),w.run,Option.map_some]
    refine ⟨t.final,rfl,?_⟩
    unfold tag
    rw [pt]
    exact w.finished
  obtain ⟨fin,exe,next,stack,kept,wr,_⟩ := denied ok l img ready pos args slot allow u reg prior
  exact ⟨fin,exe,next,stack,kept,wr⟩

#print axioms denied
#print axioms success
#print axioms proceeds
#print axioms dispatched
end
end Fastpq.Security.DeployFlow.ReturnPath
