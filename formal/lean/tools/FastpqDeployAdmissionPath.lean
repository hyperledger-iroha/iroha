import FastpqDeployAdmissionRun
import FastpqDeployAdmissionPack
import FastpqDeployAdmissionKey

/-! Carry the dispatcher state from the beginning of the inlined
constructor to the branch after the verifier return. All public bytes
are read before the constructor. The two scratch intervals, the
packed key, the image and the two borrowed inputs share one memory. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU Bank)
open WideStack (Stack get)
open DeployMach (fileSize)
open DeployNative (Frame)
open DeployConsumer (Image)
open DeployService (Locations)
open SignatureInput (Point decodePoint verifyEd)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open DeployVerify (Work)
open IteratorMapping (Process)
set_option maxHeartbeats 1600000
set_option maxRecDepth 27000
noncomputable section

structure Buffers (s cache : Nat) (a : CPU) (k sig : Bytes) (msg : Hash) : Prop where
  frame : Frame a.sp s cache (target s a).reg
  x26 : a.reg 26 = (a.sp+123).toUInt64
  keyFits : (a.reg 23).toNat+32 ≤ 2^64
  keyApart : (a.reg 23).toNat+32 ≤ a.sp-2576 ∨ a.sp+528 ≤ (a.reg 23).toNat
  key : get a.mem (a.reg 23).toNat 32 = k
  signature : get a.mem (a.reg 22).toNat 64 = sig
  message : get a.mem (a.reg 25).toNat 32 = msg.toList
  length : (a.reg 24).toNat = 32

variable {disk : Stack} {s cache : Nat} {a b c : CPU} {k sig : Bytes} {msg : Hash} {q : Point}

/-- Only X1 and X2 affect the frame's external memory requirements. -/
theorem reframe {r t : Bank} {sp : Nat} (f : Frame sp s cache r)
    (sigPtr : t 1 = r 1) (msgPtr : t 2 = r 2) : Frame sp s cache t := by
  refine ⟨f.deep,f.room,f.aligned,f.stack,?_,?_,?_,?_,?_,?_,?_,?_⟩
  · rw [sigPtr]; exact f.nonzero
  · rw [sigPtr]; exact f.sigFits
  · rw [msgPtr]; exact f.msgFits
  · rw [sigPtr]; exact f.signature
  · rw [msgPtr]; exact f.message
  · rw [sigPtr]; exact f.sigApart
  · rw [msgPtr]; exact f.msgApart
  · rw [sigPtr,msgPtr]; exact f.distinct

def Preserved (a b : CPU) : Prop :=
  ∀ i, i < a.sp-2576 ∨ a.sp+528 ≤ i → b.mem i = a.mem i

theorem copied {ptr n : Nat} (same : Preserved a b)
    (apart : ptr+n ≤ a.sp-2576 ∨ a.sp+528 ≤ ptr) :
    get b.mem ptr n = get a.mem ptr n := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact same _ (by omega)

theorem preserved (ok : check fileSize disk = true) (l : Locations s cache)
    (ready : Ready disk a.mem s cache) (f : Frame a.sp s cache (target s a).reg)
    (same : Preserved a b) :
    Ready disk b.mem s cache ∧
      (Image disk a.mem (a.sp-1216) s → Image disk b.mem (a.sp-1216) s) := by
  have deep := f.deep
  have dis : a.sp-2576+3104 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp-2576 := f.stack.1
  have eq : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → b.mem i = a.mem i :=
    fun i lo hi => same i (by omega)
  exact ⟨DeployBind.moved (base ok) l.page l.fit ready eq,
    fun img => ⟨img.accepted,img.layout,img.text.afterReturn eq⟩⟩

theorem kept (buf : Buffers s cache a k sig msg) (stk : b.sp = a.sp)
    (regs : ∀ i, 22 ≤ i → i ≤ 26 → b.reg i = a.reg i)
    (same : Preserved a b) : Buffers s cache b k sig msg := by
  have sPtr : (a.reg 22).toNat+64 ≤ a.sp-2576 ∨ a.sp+528 ≤ (a.reg 22).toNat := buf.frame.sigApart
  have mPtr : (a.reg 25).toNat+32 ≤ a.sp-2576 ∨ a.sp+528 ≤ (a.reg 25).toNat := buf.frame.msgApart
  have kPtr := regs 23 (by decide) (by decide)
  refine ⟨?_,?_,?_,?_,?_,?_,?_,?_⟩
  · rw [stk]
    exact reframe buf.frame (regs 22 (by decide) (by decide)) (regs 25 (by decide) (by decide))
  · rw [stk,regs 26 (by decide) (by decide),buf.x26]
  · rw [kPtr]; exact buf.keyFits
  · rw [kPtr,stk]; exact buf.keyApart
  · rw [kPtr,copied same buf.keyApart,buf.key]
  · rw [regs 22 (by decide) (by decide),copied same sPtr,buf.signature]
  · rw [regs 25 (by decide) (by decide),copied same mPtr,buf.message]
  · rw [regs 24 (by decide) (by decide),buf.length]

def Path (disk : Stack) (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (k sig : Bytes) (msg : Hash) (q : Point) (a t out z : CPU) : Prop :=
  ∃ b c, construct s a u.slots u.scratch u.regs = some b ∧ Built s a b q ∧
    pack s b = some c ∧ Packed disk s b c q k ∧
    Run disk s cache u reg prior k sig msg q c t out z

theorem path (ok : check fileSize disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-1216) s) (ready : Ready disk a.mem s cache)
    (buf : Buffers s cache a k sig msg) (pos : a.pc = pc s 315)
    (point : decodePoint k = some q) (nz : sig.take 32 ≠ DecoderRefinement.writeLE 32 1)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ t out z, Path disk s cache u reg prior k sig msg q a t out z := by
  obtain ⟨b,init,built⟩ := constructed img ok pos buf.frame.deep buf.frame.room buf.key point
    buf.keyApart u.slots u.scratch u.regs
  have ab : Preserved a b := fun i hi => built.outside i (by omega)
  have bb := kept buf built.stack (fun i lo hi => built.regs i (by omega) (by omega)) ab
  obtain ⟨rb,ib⟩ := preserved ok l ready buf.frame ab
  have imgB : Image disk b.mem (b.sp-1216) s := by rw [built.stack]; exact ib img
  obtain ⟨c,move,copy⟩ := packed imgB ok built.position bb.x26 bb.keyFits
    (by have := bb.keyApart; omega) built.memory bb.key
  have bc : Preserved b c := fun i hi => copy.outside i (by omega)
  have cb := kept bb copy.stack (fun i _ _ => congrFun copy.regs i) bc
  have rc := (preserved ok l rb bb.frame bc).1
  have imgC : Image disk c.mem (c.sp-1216) s := by rw [copy.stack]; exact copy.image
  obtain ⟨out,z,ran⟩ := run ok l imgC rc cb.frame copy.position copy.key cb.signature
    cb.message cb.length point nz u reg prior
  exact ⟨target s c,out,z,b,c,init,built,move,copy,ran⟩

#print axioms reframe
#print axioms copied
#print axioms preserved
#print axioms kept
#print axioms path
end
end Fastpq.Security.DeployAdmission
