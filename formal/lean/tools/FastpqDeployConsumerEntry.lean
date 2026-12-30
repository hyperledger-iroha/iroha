import FastpqDeployConsumerCall
import FastpqDeployConsumerFrame

/-! A fixed-width native call has three borrowed buffers and a 24-byte
indirect result slot. Addresses are those of the submitted CPU bank.
The validator can use the entire 2,576 bytes below the adapter frame. -/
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

open DeployConsumerFrame (active save enter Intact)
open DeployDalekTotal (status)

def Away (p n q m : Nat) := p+n ≤ q ∨ q+m ≤ p

structure Buffer (sp out p : Nat) (xs : Bytes) (m : Stack) : Prop where
  fits : p+xs.length ≤ 2^64
  apart : p+xs.length ≤ sp-1360 ∨ sp+1696 ≤ p
  result : Away p xs.length out 24
  value : get m p xs.length = xs

structure Args (k sig msg : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) : Prop where
  keyWidth : k.length = 32
  sigWidth : sig.length = 64
  key : Buffer sp (r 8).toNat (r 0).toNat k m
  signature : Buffer sp (r 8).toNat (r 1).toNat sig m
  message : Buffer sp (r 8).toNat (r 2).toNat msg m
  length : (r 3).toNat = msg.length
  fits : (r 8).toNat+24 ≤ 2^64
  align : (r 8).toNat%8 = 0
  apart : (r 8).toNat+24 ≤ sp-1360 ∨ sp+1696 ≤ (r 8).toNat
  separate : (r 8).toNat+24 ≤ slide+0x100000000 ∨ slide+0x118d08000 ≤ (r 8).toNat

theorem Buffer.keep {p z : Nat} {xs : Bytes} (h : Buffer sp z p xs m)
    (eq : ∀ i, (i < sp-1360 ∨ sp+1696 ≤ i) → (i < z ∨ z+24 ≤ i) → t i = m i) :
    Buffer sp z p xs t := by
  refine ⟨h.fits,h.apart,h.result,Eq.trans ?_ h.value⟩
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  have gap := h.result
  unfold Away at gap
  exact eq _ (by have := h.apart;omega) (by omega)

theorem Args.kept (h : Args k sig msg m sp slide r)
    (eq : ∀ i, (i < sp-1360 ∨ sp+1696 ≤ i) → (i < (r 8).toNat ∨ (r 8).toNat+24 ≤ i) →
      t i = m i) : Args k sig msg t sp slide r :=
  ⟨h.keyWidth,h.sigWidth,h.key.keep eq,h.signature.keep eq,h.message.keep eq,
   h.length,h.fits,h.align,h.apart,h.separate⟩

structure Saved (m : Stack) (sp : Nat) (r : Bank) (a : CPU) : Prop where
  stack : a.sp = sp+1216
  result : a.reg 19 = r 8
  len : a.reg 22 = r 3
  message : a.reg 23 = r 2
  signature : a.reg 24 = r 1
  key : a.reg 25 = r 0
  fp : a.reg 29 = (sp+1216+464).toUInt64
  intact : Intact m (sp+1216) r a.mem
  outside : Outside sp m a.mem

def beginCall (m : Stack) (sp slide : Nat) (r : Bank) (v w : Volatile) :=
  ((enter m (sp+1216) slide r).bind (invoke slide v w)).bind (test slide)

theorem checked (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    (v w : Volatile) :
    ∃ b, beginCall m sp slide r v w = some b ∧ Saved m sp r b ∧
      b.reg 0 = status k ∧ b.pc = pc slide (if GuardDecision.proceeds (status k) then 18 else 16) := by
  let base := sp+1216
  let u : CPU := ⟨base,pc slide 13,active r base,save m base r⟩
  obtain ⟨key,res,len,mes,sg,ptr,fp⟩ := DeployConsumerFrame.values r base
  have eq : Outside sp m u.mem :=
    fun i hi => DeployConsumerFrame.outside _ _ _ i (by unfold base;omega)
  have live := input.key.keep (t:=u.mem) (fun i hi _ => eq i hi)
  have arg : DeployMapped.Argument k u.mem sp u.reg := by
    have g := live.apart
    have f := live.fits
    have value := live.value
    rw [input.keyWidth] at g f value
    change DeployMapped.Argument k u.mem sp (active r base)
    exact ⟨by rw [key];exact f,by rw [key];omega,by rw [key];exact value⟩
  obtain ⟨a,exec,pos,stk,code,regs,keep,img⟩ := invoked (h.kept eq) rfl rfl arg v w
  let b := {a with pc := pc slide (if GuardDecision.proceeds (a.reg 0) then 18 else 16)}
  refine ⟨b,?_,⟨stk,(regs 19 (by decide) (by decide)).trans res,
    (regs 22 (by decide) (by decide)).trans len,(regs 23 (by decide) (by decide)).trans mes,
    (regs 24 (by decide) (by decide)).trans sg,(regs 25 (by decide) (by decide)).trans ptr,
    (regs 29 (by decide) (by decide)).trans fp,?_,?_⟩,code,?_⟩
  · rw [beginCall,DeployConsumerFrame.entered (h.block 0 13 (by decide)) r,
      Option.bind_some,show invoke slide v w ⟨_,_,_,_⟩ = some a from exec,
      Option.bind_some,tested img pos]
  · intro i lo _
    exact keep i (by omega)
  · intro i hi
    exact (keep i (by omega)).trans (eq i hi)
  · simp only [b,code]

#print axioms Buffer.keep
#print axioms Args.kept
#print axioms checked
end Fastpq.Security.DeployConsumer
