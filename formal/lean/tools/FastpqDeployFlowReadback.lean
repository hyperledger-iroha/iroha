import FastpqDeployFlowInspect
import FastpqDeployFlowEarly
import FastpqDeployFlowLive

/-! Determine the first caller branch after return on every fixed-width
input. Read the first eight bytes of the result in the returned memory. -/
namespace Fastpq.Security.DeployFlow.ReturnPath
open IteratorMapping (Process)
open WideStack (Stack get)
open DeployService (Locations)
open GuardSave (CPU)
open DeployVerify (Work)
open NoritoProof (Bytes)
open SignatureInput (verifyEd)
open SourceAdmission (Hash)
open DeployAdmission
open DeployConsumer (Image Allowed)
open DeployPreserve (Slot)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1350000
set_option maxRecDepth 30000

def resumeAt (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (a : CPU) : Option CPU :=
  (dispatch s cache u reg prior a).bind (Inspect.run s)

noncomputable section
variable {s cache : Nat} {disk : Stack} {k sig : Bytes} {msg : Hash}
  {a fin : CPU} {kp sigp : UInt64}

theorem text (ok : callerCheck disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry) (args : Prepared s cache a kp sigp k sig msg)
    (slot : Slot s a) {u : Work} {reg : Nat → ImportBinder.Bank} {prior : Process}
    (run : dispatch s cache u reg prior a = some fin) : ∃ h, Image disk fin.mem h s := by
  by_cases allow : Allowed k sig
  · obtain ⟨b,go,c,input⟩ := prepared img ok pos args
    have ib : Image disk b.mem (b.sp-528-1216) s := by rw [c.memory,c.stack]; exact img
    have rb : Ready disk b.mem s cache := by rw [c.memory]; exact ready
    obtain ⟨x,step,r⟩ := screened (callerBase ok) l ib rb c.position input u
    obtain ⟨t,w,kept⟩ := finalImage ok l img ready pos args slot allow u reg prior
    rw [proceeds go step ((enters r).mpr allow),w.run,Option.map_some] at run
    rw [← Option.some.inj run]
    exact kept
  obtain ⟨z,go,_,_,_,_,kept⟩ := denied ok l img ready pos args slot allow u reg prior
  rw [← Option.some.inj (go.symm.trans run)]
  exact kept

theorem readback (ok : Inspect.check disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+callerEntry) (args : Prepared s cache a kp sigp k sig msg)
    (slot : Slot s a) (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ fin z, dispatch s cache u reg prior a = some fin ∧ Inspect.run s fin = some z ∧
      resumeAt s cache u reg prior a = some z ∧ z.mem = fin.mem ∧ z.sp = a.sp ∧
      (∀ i, 19 ≤ i → i ≤ 29 → z.reg i = a.reg i) ∧
      get z.mem (a.sp+160) 8 = writeLE 8 (tag k sig msg) ∧
      (z.reg 8).toNat = tag k sig msg ∧
      z.pc = s+(if verifyEd k msg sig then 0x101996448 else 0x1019963e8) ∧ z.pc < 2^64 := by
  have base := Inspect.base ok
  obtain ⟨fin,go,back,stack,saved,bytes⟩ := dispatched base l img ready pos args slot u reg prior
  obtain ⟨h,live⟩ := text base l img ready pos args slot go
  have bound : tag k sig msg < 2^64 := by unfold tag; split; split <;> decide; decide
  have load := Inspect.taken live ok back (by rw [stack]; have := slot.fits; omega)
    bound (by rw [stack]; exact bytes)
  refine ⟨fin,Inspect.next fin s (tag k sig msg),go,load,DeployWide.bindAt go load,
    rfl,stack,?_,bytes,?_,?_,?_⟩
  · intro i lo hi
    change GuardSave.set fin.reg 8 (tag k sig msg).toUInt64 i = _
    simp only [GuardSave.set,show i ≠ 8 by omega,↓reduceIte]
    exact saved i lo hi
  · change (tag k sig msg).toUInt64.toNat = _
    exact GuardPowerBytes.repr bound
  · simp only [Inspect.next,success]
  · have fit : s+0x118d08000 ≤ 2^64 := l.fit
    unfold Inspect.next
    dsimp only
    split <;> omega

#print axioms text
#print axioms readback
end
end Fastpq.Security.DeployFlow.ReturnPath
