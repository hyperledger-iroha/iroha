import FastpqDeployFlowCopyCode

/-! Recover Prepared from the input structure. The sole write covers
[SP+112,SP+144). Its previous contents are unconstrained. The source
may overlap that destination since both source reads precede the store.
The source hash is a premise. Its computation is outside this slice. -/
namespace Fastpq.Security.DeployFlow.CopyDigest
open GuardSave (CPU set)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DecoderRefinement (writeLE)
open DeployConsumer (Image)
open DeployAdmission (Prepared Ready callerEntry)
set_option maxRecDepth 18000
set_option maxHeartbeats 720000

/-- Keep the incoming descriptors, key and signature of Prepared.
The stack descriptor at SP+80 is automatically outside the store. -/
structure Before (s cache : Nat) (a : CPU) (kp sigp : UInt64)
    (k sig : Bytes) (msg : Hash) : Prop where
  frame : DeployNative.Frame (a.sp-528) s cache (set (set a.reg 1 sigp) 2 (a.sp+112).toUInt64)
  stackFits : a.sp+144 ≤ 2^64
  sigFits : (a.reg 20).toNat+456+16 ≤ 2^64
  sigApart : (a.reg 20).toNat+456+16 ≤ a.sp-96 ∨ a.sp ≤ (a.reg 20).toNat+456
  keyFits : kp.toNat+33 ≤ 2^64
  keyApart : kp.toNat+33 ≤ a.sp-528-2576 ∨ a.sp ≤ kp.toNat
  sigDesc : get a.mem ((a.reg 20).toNat+456) 16 = writeLE 8 sigp.toNat ++ writeLE 8 64
  keyDesc : get a.mem (a.sp+80) 16 = writeLE 8 kp.toNat ++ writeLE 8 33
  tagged : get a.mem kp.toNat 33 = 0 :: k
  signature : get a.mem sigp.toNat 64 = sig
  sourceFits : (a.reg 22).toNat+81 ≤ 2^64
  digest : get a.mem ((a.reg 22).toNat+49) 32 = msg.toList
  descAway : (a.reg 20).toNat+456+16 ≤ a.sp+112 ∨ a.sp+144 ≤ (a.reg 20).toNat+456
  keyAway : kp.toNat+33 ≤ a.sp+112 ∨ a.sp+144 ≤ kp.toNat
  sigAway : sigp.toNat+64 ≤ a.sp+112 ∨ a.sp+144 ≤ sigp.toNat

structure Copied (disk : Stack) (s cache : Nat) (a b : CPU) (kp sigp : UInt64)
    (k sig : Bytes) (msg : Hash) : Prop where
  run : execute s a = some b
  pos : b.pc = s+callerEntry
  stack : b.sp = a.sp
  regs : b.reg = a.reg
  outside : ∀ i, i < a.sp+112 ∨ a.sp+144 ≤ i → b.mem i = a.mem i
  img : Image disk b.mem (b.sp-528-1216) s
  ready : Ready disk b.mem s cache
  prepared : Prepared s cache b kp sigp k sig msg

variable {disk : Stack} {s cache : Nat} {a : CPU} {kp sigp : UInt64}
    {k sig : Bytes} {msg : Hash}

theorem outside (a : CPU) (i : Nat) (away : i < a.sp+112 ∨ a.sp+144 ≤ i) :
    (output a).mem i = a.mem i := by
  unfold output
  apply WideStack.outside
  simpa only [WideStack.get,List.length_map,List.length_range] using away

private theorem unaltered {p n : Nat}
    (safe : p+n ≤ a.sp+112 ∨ a.sp+144 ≤ p) :
    get (output a).mem p n = get a.mem p n := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact outside a _ (by omega)

theorem copied (a : CPU) :
    get (output a).mem (a.sp+112) 32 = get a.mem ((a.reg 22).toNat+49) 32 := by
  have h := WideStack.readBack a.mem (a.sp+112) (get a.mem ((a.reg 22).toNat+49) 32)
  simpa only [output,WideStack.get,List.length_map,List.length_range] using h

theorem prepared (h : Before s cache a kp sigp k sig msg) :
    Prepared s cache (output a) kp sigp k sig msg := by
  refine ⟨h.frame,h.stackFits,h.sigFits,h.sigApart,h.keyFits,h.keyApart,?_,?_,?_,?_,?_⟩
  · exact (unaltered (a:=a) (p:=(a.reg 20).toNat+456) (n:=16) h.descAway).trans h.sigDesc
  · exact (unaltered (a:=a) (p:=a.sp+80) (n:=16) (by omega)).trans h.keyDesc
  · exact (unaltered (a:=a) (p:=kp.toNat) (n:=33) h.keyAway).trans h.tagged
  · exact (unaltered (a:=a) (p:=sigp.toNat) (n:=64) h.sigAway).trans h.signature
  · exact (copied a).trans h.digest

theorem staged (ok : check disk = true) (img : Image disk a.mem (a.sp-528-1216) s)
    (ready : Ready disk a.mem s cache) (pos : a.pc = s+entry)
    (args : Before s cache a kp sigp k sig msg) :
    ∃ b, Copied disk s cache a b kp sigp k sig msg := by
  have top := args.stackFits
  have align : a.sp%16 = 0 := by
    have := args.frame.aligned
    have := args.frame.deep
    omega
  have sep : (a.sp+112).toUInt64.toNat+32 ≤ s+0x100000000 ∨
      s+0x118d08000 ≤ (a.sp+112).toUInt64.toNat := args.frame.message.1
  have round : (a.sp+112).toUInt64.toNat = a.sp+112 := by
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  rw [round] at sep
  have eq : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → (output a).mem i = a.mem i :=
    fun i lo hi => outside a i (by omega)
  have good := DeployAdmission.base (DeployAdmission.callerBase (base ok))
  exact ⟨output a,execute_eq ok img pos align args.sourceFits top,(fetched ok img pos).2.1,
    rfl,rfl,outside a,⟨img.accepted,img.layout,img.text.afterReturn eq⟩,
    DeployBind.moved good img.layout.page img.layout.fits ready eq,prepared args⟩

#print axioms outside
#print axioms copied
#print axioms prepared
#print axioms staged
end Fastpq.Security.DeployFlow.CopyDigest
