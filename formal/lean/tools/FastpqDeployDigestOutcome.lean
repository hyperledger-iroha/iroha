import FastpqDeployDigestCaller
import FastpqDeployOuterCaller
import FastpqDeployOuterErrorCaller

/-! Follow this caller to its next call on either verifier verdict.
The destination on success is the cleanup routine. The nonzero key
length excludes the direct return. No allocator or error formatter
behavior after those calls is specified here. -/
namespace Fastpq.Security.DeployFlow.Digest
open IteratorMapping (Process)
open GuardSave (CPU)
open DeployVerify (Work)
open DeployService (Locations)
open WideStack (Stack get)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (verifyEd)
open DecoderRefinement (writeLE)
open ReturnPath (tag)
set_option maxHeartbeats 1800000
set_option maxRecDepth 30000

def checked (disk : Stack) := check disk && Outer.check disk && OuterError.check disk

def onward (s : Nat) (z : CPU) : Option CPU :=
  if z.pc = s+Outer.entry then Outer.run s z
  else if z.pc = s+0x1019963e8 then OuterError.untilCall s z
  else none

def through (s cache : Nat) (u : Work) (r : Nat → ImportBinder.Bank) (t : Process) (a : CPU) :=
  ((run s a).bind (Caller.run s cache u r t)).bind (onward s)

structure Success (s : Nat) (c z out : CPU) (kp dst : UInt64) : Prop where
  dispatch : z.pc = s+Outer.entry
  written : out.mem dst.toNat = 255
  saved : get out.mem (c.sp+160) 8 = writeLE 8 0xffffffffffffffff
  target : out.pc = s+0x107c12070
  stack : out.sp = c.sp
  argument : out.reg 0 = kp
  link : (out.reg 30).toNat = s+0x10199645c

def Failure (s value : Nat) (c z out : CPU) : Prop :=
  z.pc = s+0x1019963e8 ∧ get z.mem (c.sp+160) 8 = writeLE 8 value ∧
  ((value = 10 ∧ out.pc = s+0x107c0de88 ∧ out.sp = c.sp ∧ out.reg 8 = c.reg 19 ∧
    (out.reg 0).toNat = c.sp+160 ∧ (out.reg 30).toNat = s+0x101996414 ∧ out.mem (c.sp+160) = 5) ∨
   (value = 5 ∧ out.sp = c.sp-96 ∧ out.reg 19 = OuterError.dst c ∧
    ∃ b, OuterError.run s z = some b ∧
      (if OuterError.secondary z = 0 then OuterError.Zero s z b out
       else OuterError.Nonzero s (OuterError.secondary z) b out)))

variable {disk : Stack} {s cache : Nat} {a c : CPU} {kp sigp tx dst : UInt64}
    {k sig : Bytes} {h : Hash}

def Room (s : Nat) (a : CPU) (dst : UInt64) := Outer.Room s ⟨a.sp+784,0,fun _ => dst,a.mem⟩

theorem errorRoom (x : Input disk s cache a kp sigp tx dst k sig h)
    (p : AtCopy disk s cache a c kp sigp tx dst k sig h) : OuterError.Room s c := by
  have away := x.away
  have room := x.fits
  have sp := p.stack
  have fp := p.regs.2.2.2.2.2
  have eq : (OuterError.dst c).toNat = c.sp+224 := by
    unfold OuterError.dst
    rw [UInt64.toNat_sub]
    change (2^64 - 128 + (c.reg 29).toNat) % 2^64 = _
    omega
  exact ⟨by omega,by omega,by omega⟩

noncomputable section

theorem passed (ok : Outer.check disk = true) (l : Locations s cache)
    (p : AtCopy disk s cache a c kp sigp tx dst k sig h) (room : Room s a dst)
    (yes : verifyEd k (HashWriter.mark h) sig = true)
    (u : Work) (r : Nat → ImportBinder.Bank) (t : Process) :
    ∃ z out, Caller.run s cache u r t c = some z ∧ onward s z = some out ∧
      through s cache u r t a = some out ∧ Success s c z out kp dst := by
  have rc : Outer.Room s c := Outer.Room.kept room p.stack p.regs.1
  obtain ⟨z,out,go,pc,sp,regs,step,y,w,st,_⟩ :=
    Outer.accepted ok l p.image p.ready p.pc p.args p.slot rc yes u r t
  have len : z.reg 23 = 33 := (regs 23 (by decide) (by decide)).trans p.regs.2.2.2.2.1
  obtain ⟨height,target,key,lr,_⟩ := y.cleanup (by rw [len];decide)
  have next : onward s z = some out := by simp only [onward,pc,↓reduceIte,step]
  rw [p.regs.1] at w
  rw [regs 21 (by decide) (by decide),p.regs.2.2.1] at key
  refine ⟨z,out,go,next,?_,pc,w,st,target,height.trans sp,key,lr⟩
  rw [through,p.execution,Option.bind_some,go,Option.bind_some,next]

theorem failed (ok : OuterError.check disk = true) (l : Locations s cache)
    (x : Input disk s cache a kp sigp tx dst k sig h)
    (p : AtCopy disk s cache a c kp sigp tx dst k sig h)
    (no : verifyEd k (HashWriter.mark h) sig = false)
    (u : Work) (r : Nat → ImportBinder.Bank) (t : Process) :
    ∃ z out, Caller.run s cache u r t c = some z ∧ onward s z = some out ∧
      through s cache u r t a = some out ∧ Failure s (tag k sig (HashWriter.mark h)) c z out := by
  obtain ⟨z,out,go,step,route⟩ :=
    OuterError.boundary ok l p.image p.ready p.pc p.args p.slot no (fun _ => errorRoom x p) u r t
  obtain ⟨v,_,run,_,_,pc,st,_⟩ :=
    OuterError.rejected ok l p.image p.ready p.pc p.args p.slot no u r t
  rw [go] at run
  cases Option.some.inj run
  have ne : z.pc ≠ s+Outer.entry := by rw [pc];unfold Outer.entry;omega
  have next : onward s z = some out := by
    unfold onward
    simp only [ne,↓reduceIte]
    simp only [pc,↓reduceIte,step]
  refine ⟨z,out,go,next,?_,pc,st,route⟩
  rw [through,p.execution,Option.bind_some,go,Option.bind_some,next]

theorem evaluated (ok : checked disk = true) (l : Locations s cache)
    (x : Input disk s cache a kp sigp tx dst k sig h) (room : Room s a dst)
    (u : Work) (r : Nat → ImportBinder.Bank) (t : Process) :
    ∃ c z out, AtCopy disk s cache a c kp sigp tx dst k sig h ∧
      Caller.run s cache u r t c = some z ∧ onward s z = some out ∧
      through s cache u r t a = some out ∧
      (if verifyEd k (HashWriter.mark h) sig then Success s c z out kp dst
       else Failure s (tag k sig (HashWriter.mark h)) c z out) := by
  simp only [checked,Bool.and_eq_true_iff] at ok
  have p := attached ok.1.1 x
  cases dec : verifyEd k (HashWriter.mark h) sig with
  | false =>
    obtain ⟨z,out,b⟩ := failed ok.2 l x p dec u r t
    exact ⟨_,z,out,p,b⟩
  | true =>
    obtain ⟨z,out,b⟩ := passed ok.1.2 l p room dec u r t
    exact ⟨_,z,out,p,b⟩

#print axioms errorRoom
#print axioms passed
#print axioms failed
#print axioms evaluated
end
end Fastpq.Security.DeployFlow.Digest
