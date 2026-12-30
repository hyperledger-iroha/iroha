import FastpqDeployConsumerVerify
import FastpqDeployConsumerPack

/-! The code after the status test moves 96 bytes through unaligned
temporary buffers. The last BL receives this object, the original
signature pointer and the original message pointer and length. -/
namespace Fastpq.Security.DeployConsumer
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch instructions)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployPhysical (otherwise)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m t disk : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig msg : Bytes}

open SignatureInput (Point)
variable {q : Point}

def dispatch (slide : Nat) (a : CPU) :=
  if a.pc = pc slide 534 ∧ (a.reg 27).toNat = a.sp+112 then
    (DeployConsumerPack.run slide a.sp (a.reg 25).toNat a.mem).bind fun t =>
      send slide {a with mem := t,pc := a.pc+4*29}
  else none

theorem dispatched (h : Image disk a.mem sp slide) (input : Args k sig msg a.mem sp slide r)
    (pre : ForCopy sp slide r q a) :
    ∃ b, dispatch slide a = some b ∧ AtVerifier k sig msg sp slide r q b ∧
      Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide := by
  have stk := pre.stack
  have room := h.layout.room
  have len := input.keyWidth
  have cap := input.key.fits
  have sep := input.key.apart
  obtain ⟨t,run,bytes,out⟩ := DeployConsumerPack.executed (ptr:=(a.reg 25).toNat)
    (h.block 534 29 (by decide)) (by omega) (by rw [pre.key];omega)
    (by rw [pre.key];omega) pre.point (key:=k) (by rw [pre.key,← len];exact input.key.value)
  have same : Outside sp a.mem t := fun i hi => out i (by omega)
  have img := h.kept same
  have args := input.kept (t:=t) (fun i hi _ => same i hi)
  let u : CPU := {a with mem := t,pc := a.pc+4*29}
  let b : CPU := {moved slide u with
    pc := slide+verifier
    reg := set (moved slide u).reg 30 (pc slide 568).toUInt64}
  have pos : u.pc = pc slide 563 := by change a.pc+4*29 = _;rw [pre.pc_eq];rfl
  have ptr : (b.reg 0).toNat = a.sp+112 := GuardPowerBytes.repr (show a.sp+112 < 2^64 by omega)
  have lr : pc slide 568 < 2^64 := by have := h.layout.fits;unfold pc entry;omega
  refine ⟨b,?_,⟨rfl,GuardPowerBytes.repr lr,stk,pre.result,ptr,?_,?_,?_,?_⟩,args,img⟩
  · rw [dispatch,selected (show a.pc = pc slide 534 ∧ (a.reg 27).toNat = a.sp+112 from
        ⟨pre.pc_eq,pre.target⟩),run,Option.bind_some]
    exact sent (a:=u) img pos
  · rw [ptr];exact bytes
  · change get t (a.reg 24).toNat 64 = sig
    rw [pre.sig,← input.sigWidth];exact args.signature.value
  · change get t (a.reg 23).toNat msg.length = msg
    rw [pre.msg];exact args.message.value
  · change (a.reg 22).toNat = msg.length
    rw [pre.len];exact input.length

#print axioms dispatched
end Fastpq.Security.DeployConsumer
