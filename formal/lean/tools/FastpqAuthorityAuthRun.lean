import FastpqAuthorityAuthMemory

/-! Register and memory effects at each successor. Evaluate LDUR
addresses and unsigned SUB from the supplied frame registers. RET
reads the actual incoming X30. -/
namespace Fastpq.Security.AuthorityNative.Auth
open GuardSave (CPU Bank set)
open DeployFlow.Digest (load)
open WideStack (get put)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 880000
set_option maxRecDepth 14000

def gated (a : CPU) : CPU := ⟨a.sp,a.pc+24,set a.reg 23 2,scratch a.mem a.sp⟩

def prepared (a : CPU) : CPU :=
  let r := set a.reg 8 (load a.mem (a.sp+296))
  let r := set (set r 8 (a.sp+360).toUInt64) 0 a.sp.toUInt64
  ⟨a.sp,a.pc+32+0x3f1b9ec,set r 30 (a.pc+36).toUInt64,packed a.mem a.sp⟩

def inspected (a : CPU) : CPU := {a with pc := a.pc+12,reg := set a.reg 9 2}

def returned (a : CPU) : CPU :=
  let r := set a.reg 9 (a.mem (a.sp+24)).toUInt64
  let r := set (set r 10 (load a.mem (a.sp+8))) 11 (load a.mem (a.sp+16))
  ⟨a.sp,(a.reg 30).toNat,set r 12 2,produced a.mem a.sp⟩

def tested (a : CPU) : CPU := {a with pc := a.pc+12,reg := set a.reg 8 2}

def chosen (a : CPU) : CPU := {a with pc := a.pc+156,reg := set a.reg 24 (a.sp+360).toUInt64}

def agreed (a : CPU) : CPU := {a with pc := a.pc+8}

def sent (a : CPU) : CPU :=
  let r := set (set a.reg 1 (load a.mem (a.sp+8))) 2 (load a.mem (a.sp+16))
  let r := set (set r 0 (a.mem (a.sp+24)).toUInt64) 8 (a.sp+160).toUInt64
  ⟨a.sp,a.pc+12+0x426d3bc,set r 30 (a.pc+16).toUInt64,a.mem⟩

variable {a : CPU}

private theorem frame (fp : (a.reg 29).toNat = a.sp+480) :
    a.reg 29 - (120 : Nat).toUInt64 = (a.sp+360).toUInt64 := by
  have fit : (a.reg 29).toNat < 2^64 := (a.reg 29).toNat_lt
  apply UInt64.toNat_inj.mp
  rw [UInt64.toNat_sub,fp,GuardPowerBytes.repr (show a.sp+360 < 2^64 by omega)]
  change (2^64-120+(a.sp+480))%2^64 = _
  omega

theorem gate_eq (fp : (a.reg 29).toNat = a.sp+480) (x22 : (a.reg 22).toNat = a.sp+128)
    (ok : load a.mem (a.sp+256) = 2) : execute gateOps a = gated a := by
  simp only [execute,gateOps,List.foldl_cons,List.foldl_nil,step,address,
    GuardSave.set,Nat.reduceEqDiff,↓reduceIte,Nat.add_assoc,Nat.reduceAdd,
    gated,fp,x22,show a.sp+480-224 = a.sp+256 by omega,ok,scratch]
  rfl

theorem pack_eq (fp : (a.reg 29).toNat = a.sp+480) (x23 : a.reg 23 = 2) :
    execute packOps a = prepared a := by
  let x := load a.mem ((a.reg 29).toNat-184)
  let bank := set a.reg 8 x
  let r := set (set bank 8 (a.reg 29-(120 : Nat).toUInt64)) 0 a.sp.toUInt64
  let m := put (put a.mem (a.sp+8) (get a.mem (a.sp+160) 16))
    (a.sp+24) (get a.mem (a.sp+176) 16)
  change CPU.mk a.sp (a.pc+32+0x3f1b9ec) (set r 30 (a.pc+36).toUInt64)
    (put (put m a.sp (writeLE 8 (a.reg 23).toNat)) (a.sp+40) (writeLE 8 x.toNat)) = _
  have hx : x = load a.mem (a.sp+296) := by
    unfold x;rw [fp,show a.sp+480-184 = a.sp+296 by omega]
  unfold r bank
  rw [frame fp,x23,hx]
  rfl

theorem tag_eq (ptr : (a.reg 0).toNat = a.sp) (ok : load a.mem a.sp = 2) :
    execute tagOps a = inspected a := by
  simp only [execute,tagOps,List.foldl_cons,List.foldl_nil,step,address,
    GuardSave.set,Nat.reduceEqDiff,↓reduceIte,Nat.add_assoc,Nat.reduceAdd,Nat.add_zero,
    inspected,ptr,ok]
  rfl

theorem single_eq (ptr : (a.reg 0).toNat = a.sp) (dst : (a.reg 8).toNat = a.sp+360) :
    execute singleOps a = returned a := by
  let p := (a.reg 0).toNat
  let q := (a.reg 8).toNat
  let x := a.mem (p+24)
  let y := load a.mem (p+8)
  let z := load a.mem (p+16)
  let r := set (set (set a.reg 9 x.toUInt64) 10 y) 11 z
  let m := put (put a.mem q (writeLE 8 2)) (q+8) (writeLE 8 y.toNat)
  change CPU.mk a.sp (a.reg 30).toNat (set r 12 2)
    (put (put m (q+16) (writeLE 8 z.toNat)) (q+24) [x.toUInt64.toUInt8]) = _
  have low (v : UInt8) : v.toUInt64.toUInt8 = v := by simp
  rw [low]
  unfold r m x y z p q
  rw [ptr,dst]
  rfl

theorem status_eq (fp : (a.reg 29).toNat = a.sp+480) (ok : load a.mem (a.sp+360) = 2) :
    execute statusOps a = tested a := by
  simp only [execute,statusOps,List.foldl_cons,List.foldl_nil,step,
    GuardSave.set,↓reduceIte,Nat.add_assoc,Nat.reduceAdd,
    tested,fp,show a.sp+480-120 = a.sp+360 by omega,ok]
  rfl

theorem choose_eq (fp : (a.reg 29).toNat = a.sp+480) (x8 : a.reg 8 = 2) :
    execute chooseOps a = chosen a := by
  change CPU.mk a.sp (a.pc+8+(if decide (a.reg 8=(2 : Nat).toUInt64) = true then 148 else 4))
    (set a.reg 24 (a.reg 29-(120 : Nat).toUInt64)) a.mem = _
  rw [x8,frame fp]
  rfl

theorem confirm_eq (x23 : a.reg 23 = 2) : execute confirmOps a = agreed a := by
  change CPU.mk a.sp (a.pc+4+(if decide (a.reg 23=(2 : Nat).toUInt64) = false then 96 else 4))
    a.reg a.mem = _
  rw [x23]
  rfl

theorem send_eq (a : CPU) : execute sendOps a = sent a := by rfl

#print axioms gate_eq
#print axioms pack_eq
#print axioms tag_eq
#print axioms single_eq
#print axioms status_eq
#print axioms choose_eq
#print axioms confirm_eq
#print axioms send_eq
end Fastpq.Security.AuthorityNative.Auth
