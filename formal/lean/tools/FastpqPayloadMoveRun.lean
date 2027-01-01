import FastpqPayloadMoveBytes

/-! Decode and issue the 17 instructions ending in the finalizer BL.
The first LDR keeps the last vector in Q2 across the next two loads.
Later paired loads observe memory after each preceding store. -/
namespace Fastpq.Security.PayloadNative.Copy
open GuardSave (CPU set)
open WideStack (Stack get put)
open DeployFile (instructions)
set_option maxHeartbeats 800000
set_option maxRecDepth 24000

private theorem joined (m : Stack) (p : Nat) :
    get m p 16 ++ get m (p+16) 16 = get m p 32 := by
  change _ = get m p (16+16)
  unfold WideStack.get
  rw [List.range_add,List.map_append,List.map_map]
  simp only [Function.comp_def,Nat.add_assoc]

private def afterPair (t : Local) (k : Nat) : Local :=
  let a := t.cpu
  ⟨{a with pc := a.pc+8,mem := piece a.mem a.sp k 32},
   fun j => if j = 0 then get a.mem (a.sp+k) 16
    else if j = 1 then get a.mem (a.sp+k+16) 16 else t.q j⟩

private theorem paired (t : Local) (k : Nat) (small : k ≤ 128)
    (fp : (t.cpu.reg 29).toNat = t.cpu.sp+544) :
    (pair k).foldl step t = afterPair t k := by
  let a := t.cpu
  let m := put a.mem ((a.reg 29).toNat-(240-k))
    (get a.mem (a.sp+k) 16 ++ get a.mem (a.sp+k+16) 16)
  change Local.mk {a with pc := a.pc+8,mem := m} (afterPair t k).q = _
  have addr : (a.reg 29).toNat-(240-k) = a.sp+304+k := by
    dsimp only [a];omega
  have eq : m = piece a.mem a.sp k 32 := by
    unfold m piece
    rw [addr,joined]
  rw [eq]
  rfl

private def afterTop (t : Local) : Local :=
  let a := t.cpu
  let u := piece a.mem a.sp 128 32
  ⟨{a with pc := a.pc+24,mem := high a.mem a.sp},
    fun j => if j = 0 then get u (a.sp+160) 16 else if j = 1 then get u (a.sp+176) 16
    else if j = 0 then get a.mem (a.sp+128) 16 else if j = 1 then get a.mem (a.sp+144) 16
    else if j = 2 then get a.mem (a.sp+192) 16 else t.q j⟩

private theorem first (t : Local) (fp : (t.cpu.reg 29).toNat = t.cpu.sp+544) :
    top.foldl step t = afterTop t := by
  let a := t.cpu
  let p := a.sp
  let f := (a.reg 29).toNat
  let u := put a.mem (f-112) (get a.mem (p+128) 16 ++ get a.mem (p+128+16) 16)
  let v := put u (f-80) (get u (p+160) 16)
  let w := put v (f-64) (get u (p+176) 16 ++ get a.mem (p+192) 16)
  let q := fun j => if j = 0 then get u (p+160) 16 else if j = 1 then get u (p+176) 16
    else if j = 0 then get a.mem (p+128) 16 else if j = 1 then get a.mem (p+144) 16
    else if j = 2 then get a.mem (p+192) 16 else t.q j
  change Local.mk {a with pc := a.pc+24,mem := w} q = _
  have addr : f = p+544 := fp
  have eu : u = piece a.mem p 128 32 := by
    unfold u piece
    rw [show f-112 = p+304+128 by omega,joined]
  have ew : w = high a.mem p := by
    have last : get u (p+176) 16 ++ get a.mem (p+192) 16 = get v (p+176) 32 := by
      have ev : v = piece u p 160 16 := by
        unfold v piece;rw [show f-80 = p+304+160 by omega]
      rw [ev,read _ _ _ _ _ _ (by decide),eu,read _ _ _ _ _ _ (by decide),
        read _ _ _ _ _ _ (by decide)]
      exact joined a.mem (p+176)
    unfold w
    rw [last,show f-64 = p+304+176 by omega]
    unfold v
    rw [show f-80 = p+304+160 by omega,eu]
    rfl
  rw [ew]
  unfold q
  rw [eu]
  rfl

def output (a : CPU) : CPU :=
  let r := set (set a.reg 0 (a.sp+208).toUInt64) 1 (a.sp+304).toUInt64
  ⟨a.sp,a.pc+64+0x2c33e10,set r 30 (a.pc+68).toUInt64,moved a.mem a.sp⟩

private theorem taken (t : Local) (fp : (t.cpu.reg 29).toNat = t.cpu.sp+544)
    (fits : t.cpu.sp+1056 < 2^64) :
    (issue.foldl step t).cpu =
      let a := t.cpu
      let r := set (set a.reg 0 (a.sp+208).toUInt64) 1 (a.sp+304).toUInt64
      ⟨a.sp,a.pc+8+0x2c33e10,set r 30 (a.pc+12).toUInt64,a.mem⟩ := by
  have sub : t.cpu.reg 29 - (240 : Nat).toUInt64 = (t.cpu.sp+304).toUInt64 := by
    apply UInt64.toNat_inj.mp
    rw [GuardPowerBytes.repr (show t.cpu.sp+304 < 2^64 by omega),UInt64.toNat_sub,fp]
    change (2^64 - 240 + (t.cpu.sp+544))%2^64 = _
    omega
  let a := t.cpu
  let r := set (set a.reg 0 (a.sp+208).toUInt64) 1 (t.cpu.reg 29 - (240 : Nat).toUInt64)
  change CPU.mk a.sp (a.pc+8+0x2c33e10) (set r 30 (a.pc+12).toUInt64) a.mem = _
  unfold r
  rw [sub]

theorem invoke_eq {s : Nat} {a : CPU} (rd : instructions a.mem s a.pc 17 = some body)
    (fp : (a.reg 29).toNat = a.sp+544) (fits : a.sp+1056 < 2^64) :
    invoke s a = some (output a) := by
  simp only [invoke,rd,decoded.2,Option.bind_eq_bind,Option.bind_some,Option.pure_def]
  rw [List.foldl_append,List.foldl_append,List.foldl_append,List.foldl_append,List.foldl_append,
    first _ fp,paired _ 64 (by decide) fp,paired _ 96 (by decide) fp,
    paired _ 0 (by decide) fp,paired _ 32 (by decide) fp,taken _ fp fits]
  rfl

#print axioms invoke_eq
end Fastpq.Security.PayloadNative.Copy
