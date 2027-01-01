import FastpqDeployPreservePath
import FastpqDeployPreserveScreen

/-! Compose the dispatcher saves, decision, conditional stores and RET.
The active pointer on which the stores depend and the restored X27
are different values. Only the first depends on the verifier output. -/
namespace Fastpq.Security.DeployPreserve
open DeployAdmission
open GuardSave (CPU)
open WideStack (Stack get)
open DeployMach (fileSize)
open DeployConsumer (Image Allowed)
open DeployService (Locations)
open DeployConsumerFrame (Intact)
open SignatureInput (Point verifyEd)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open DeployVerify (Work)
open IteratorMapping (Process)
set_option maxHeartbeats 1800000
set_option maxRecDepth 29000
noncomputable section
variable {disk : Stack} {s cache : Nat} {a b t out z : CPU}
  {k sig : Bytes} {msg : Hash} {q : Point} {kp sigp : UInt64}
  {u : Work} {reg : Nat → ImportBinder.Bank} {prior : Process}

def Apart (a : CPU) (p : UInt64) : Prop := p.toNat+32 ≤ a.sp-96 ∨ a.sp ≤ p.toNat

structure Completed (s : Nat) (success : Bool) (a z y fin : CPU) : Prop where
  store : result s success z = some y
  written : Written s success z y
  exitStep : release s y = some fin
  restored : Restored a y fin
  tag : get fin.mem (z.reg 8).toNat 8 =
    DecoderRefinement.writeLE 8 (if success then 0xffffffffffffffff else 10)

theorem complete {h : Nat} {success : Bool}
    (ok : check fileSize disk = true) (img : Image disk z.mem h s)
    (pos : z.pc = pc s (if success then 877 else 872))
    (stack : z.sp+528 = a.sp) (save : Intact a.mem (a.sp-480) a.reg z.mem)
    (room : Output s (z.reg 8)) (apart : Apart a (z.reg 8)) :
    ∃ y fin, Completed s success a z y fin := by
  obtain ⟨y,go,w⟩ := result_eq img ok success pos room.1 room.2
  have lim : (if success then 8 else 32 : Nat) ≤ 32 := by cases success <;> decide
  have iy : Image disk y.mem h s := by
    have away := room.2
    exact ⟨img.accepted,img.layout,img.text.afterReturn (fun i lo hi => w.outside i (by omega))⟩
  have good : Intact a.mem (a.sp-480) a.reg y.mem := by
    unfold Apart at apart
    intro i lo hi
    exact (w.outside i (by omega)).trans (save i lo hi)
  obtain ⟨fin,done,r⟩ := released iy ok w.next (by rw [w.stack,stack]) good
  exact ⟨y,fin,go,w,done,r,by rw [r.memory]; exact w.tag⟩

structure After (s : Nat) (success : Bool) (a t out z : CPU) : Prop where
  frame : Intact a.mem (a.sp-480) a.reg z.mem
  argument : t.reg 27 = a.reg 8
  destination : z.reg 8 = out.reg 27
  branch : z.pc = pc s (if success then 877 else 872)
  finish : Output s (out.reg 27) → Apart a (out.reg 27) →
    ∃ y fin, Completed s success a z y fin

theorem after_run (ok : check fileSize disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = pc s 0) (args : Incoming s cache a kp sigp k sig msg)
    (allowed : Allowed k sig) (step : screen s u a = some b)
    (r : Screened disk s cache a b k sig msg)
    (path : Path disk s cache u reg prior k sig msg q b t out z) :
    After s (verifyEd k msg sig) a t out z := by
  have save := screen_frame ok l img ready pos args u step ((enters r).mpr allowed)
  have p := effect ok l r.image r.ready r.buffers path
  have deep := args.frame.deep
  have base := r.stack
  have intact : Intact a.mem (a.sp-480) a.reg z.mem := by
    intro i lo hi
    exact (p.kept i (by omega)).trans (save i lo hi)
  obtain ⟨_,_,_,_,_,_,ran⟩ := path
  refine ⟨intact,p.before.trans r.pointer,p.after,ran.branch,?_⟩
  rw [← p.after]
  exact complete ok p.image ran.branch (by rw [p.stack]; omega) intact

#print axioms complete
#print axioms after_run
end
end Fastpq.Security.DeployPreserve
