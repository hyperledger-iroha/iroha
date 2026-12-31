import FastpqDeployConsumerCore

/-! Interface of the slot projection at the epilogue. It exposes only
the status, two 32-byte coordinates, SP and the preserved registers.
Scratch and clobbered registers may have arbitrary contents. -/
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

open SignatureInput (Point decodePoint)
open ReturnSave (load scratch)
variable {c : CPU} {q : Point}

def encoding (q : Point) := writeLE 32 q.x ++ writeLE 32 q.y

theorem size (q : Point) : (encoding q).length = 64 := by
  rw [encoding,List.length_append,CompactFields.width,CompactFields.width]

def expose (slide : Nat) (b : CPU) (tmp : Stack) (regs : Bank) (x : Nat × Nat × Nat) : CPU :=
  ⟨b.sp,pc slide 343,set (fun i => if 22 ≤ i ∧ i ≤ 29 then b.reg i else regs i) 0 x.1.toUInt64,
    put (scratch b.mem tmp b.sp (b.sp+192)) (b.reg 19).toNat
      (writeLE 32 x.2.1 ++ writeLE 32 x.2.2)⟩

def constructor (slide : Nat) (b : CPU) (slots : KeySchedule.Slots) (tmp : Stack) (regs : Bank) :=
  (project slide b slots).map (expose slide b tmp regs)

structure Epilogue (b c : CPU) (sp slide : Nat) (q : Point) : Prop where
  stack : c.sp = sp+992
  position : c.pc = pc slide 343
  zero : c.reg 0 = 0
  regs : ∀ i, 22 ≤ i → i ≤ 29 → c.reg i = b.reg i
  memory : get c.mem (sp+1504) 64 = encoding q
  saves : ∀ p, sp+1184 ≤ p → p+16 ≤ sp+1216 → load c.mem p = load b.mem p
  outside : Outside sp b.mem c.mem

theorem exposed (h : Image disk b.mem sp slide) (out : Handoff k sig msg m sp slide r b)
    (valid : decodePoint k = some q) (slots : KeySchedule.Slots) (tmp : Stack) (regs : Bank) :
    ∃ c, constructor slide b slots tmp regs = some c ∧ Epilogue b c sp slide q := by
  have target : (b.reg 19).toNat = sp+1504 := by
    obtain ⟨a,s,_,_,e⟩ := out.source
    have room := h.layout.room
    rw [e.x19,s.stack]
    change (sp+1504) % 2^64 = sp+1504
    exact Nat.mod_eq_of_lt (by omega)
  let t := scratch b.mem tmp (sp+992) (sp+1184)
  let c := expose slide b tmp regs (0,q.x,q.y)
  have mem : c.mem = put t (sp+1504) (encoding q) := by
    change put (scratch b.mem tmp b.sp (b.sp+192)) (b.reg 19).toNat (encoding q) = _
    rw [out.stack,target]
  refine ⟨c,?_,⟨out.stack,rfl,rfl,?_,?_,?_,?_⟩⟩
  · rw [constructor,projected h out valid,Option.map_some]
  · intro i lo hi
    simp only [c,expose,GuardSave.set,show i ≠ 0 by omega,lo,hi,↓reduceIte,and_self]
  · rw [mem]
    exact AffineFrame.read _ _ _ _ (size q)
  · intro p lo hi
    simp (disch := omega) only [mem,load,ChallengeStack.word,AffineFrame.apart,t,ReturnSave.clear]
  · intro i hi
    rw [mem,WideStack.outside _ _ _ _ (by rw [size];omega)]
    exact otherwise (show ¬(sp+992 ≤ i ∧ i < sp+1184) by omega)

#print axioms size
#print axioms exposed
end Fastpq.Security.DeployConsumer
