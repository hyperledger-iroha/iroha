import FastpqDeployVerifyInputs

/-! The adapter preserves every byte of the slid image up to the
verifier BL. This includes the lazy pointer slots and the binder slot,
even when the constructor uses arbitrary temporary bytes. -/
namespace Fastpq.Security.DeployBind
open DeployConsumer
open GuardSave (CPU Bank)
open WideStack (Stack)
open NoritoProof (Bytes)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000
variable {disk m : Stack} {sp slide : Nat} {r : Bank} {k sig msg : Bytes} {b : CPU}

/-- Packing the 96-byte object writes only inside the outer frame.
The four argument moves and BL preserve the packed memory. -/
private theorem packed {a : CPU} {q : SignatureInput.Point}
    (h : Image disk a.mem sp slide) (args : Args k sig msg a.mem sp slide r)
    (pre : ForCopy sp slide r q a) (call : dispatch slide a = some b) :
    Outside sp a.mem b.mem := by
  have stk := pre.stack
  have room := h.layout.room
  have len := args.keyWidth
  have cap := args.key.fits
  have sep := args.key.apart
  obtain ⟨t,run,_,out⟩ := DeployConsumerPack.executed (ptr:=(a.reg 25).toNat)
    (h.block 534 29 (by decide)) (by omega) (by rw [pre.key];omega)
    (by rw [pre.key];omega) pre.point (key:=k) (by rw [pre.key,← len];exact args.key.value)
  have same : Outside sp a.mem t := fun i hi => out i (by omega)
  let u : CPU := {a with mem := t,pc := a.pc+4*29}
  have pos : u.pc = pc slide 563 := by change a.pc+4*29 = _;rw [pre.pc_eq];rfl
  rw [dispatch,DeployStrictExit.selected (show a.pc = pc slide 534 ∧ (a.reg 27).toNat = a.sp+112 from
      ⟨pre.pc_eq,pre.target⟩),run,Option.bind_some] at call
  change send slide u = some b at call
  rw [sent (a:=u) (h.kept same) pos] at call
  cases call
  exact same

theorem frame {v w : DeployDalekCaller.Volatile} {slots : KeySchedule.Slots}
    {tmp : Stack} {regs : Bank}
    (h : Image disk m sp slide) (args : Args k sig msg m sp slide r)
    (called : toVerifier m sp slide r v w slots tmp regs = some b) :
    ∀ i, slide+0x100000000 ≤ i → i < slide+0x118d08000 → b.mem i = m i := by
  obtain ⟨u,q,e,out,arg,img,point,_⟩ := coordinates h args (passed h args called) v w
  obtain ⟨c,construct,post⟩ := exposed img out point slots tmp regs
  obtain ⟨d,pop,pre,argD,imgD⟩ := restored img arg out post
  simp only [toVerifier,e,bind,Option.bind_some,out.position,out.stack,and_self,↓reduceIte,
    construct,pop] at called
  obtain ⟨a,saved,_,_,beg⟩ := out.source
  have stk := saved.stack
  have gap : slide+0x118d08000 ≤ sp-1360 ∨ sp+1696 ≤ slide+0x100000000 :=
    h.layout.separate
  intro i lo hi
  have away : i < sp-1360 ∨ sp+1696 ≤ i := by omega
  rw [packed imgD argD pre called i away,(popped img out post pop).1,
      post.outside i away,beg.outside i (by omega),saved.outside i away]

#print axioms frame
end Fastpq.Security.DeployBind
