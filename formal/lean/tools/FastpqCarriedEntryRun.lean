import FastpqCarriedEntrySave

/-! Execute both ANDS operations, including the conditional increment
and select. The zero branch on W10 preserves the compare result from
X11 until the following bundle check. -/
namespace Fastpq.Security.CarriedNative.Entry
open GuardSave (CPU set)
open DeployFlow.Digest (load)
set_option maxHeartbeats 860000
set_option maxRecDepth 16000

theorem mask_eq (b : UInt8) (valid : b.toNat / 8 % 4 = 0) :
    masked (3 : Nat).toUInt64 b.toUInt64 3 = 0 := by
  have byte : b.toUInt64.toUInt32.toNat = b.toNat := by simp
  rw [masked,byte,show (3 : Nat).toUInt64.toUInt32.toNat = 2^2-1 by rfl,
    Nat.and_two_pow_sub_one_eq_mod]
  change (b.toNat / 8 % 4).toUInt64 = 0
  rw [valid]
  rfl

def classified (v : State) : State :=
  let a := v.cpu
  let r := set (set a.reg 19 0) 25 2
  let r := set (set r 10 (a.mem ((a.reg 0).toNat+308)).toUInt64) 11 3
  let r := set (set (set r 12 0) 12 1) 12 2
  ⟨{a with pc := a.pc+56,reg := set (set r 10 0) 12 0},false⟩

def agreed (v : State) : State := ⟨{v.cpu with pc := v.cpu.pc+8},true⟩

def loaded (v : State) : State :=
  let a := v.cpu
  let r := set a.reg 21 (load a.mem ((a.reg 0).toNat+432))
  let r := set r 22 (load a.mem ((a.reg 0).toNat+440))
  ⟨{a with pc := a.pc+36,reg := set r 11 0xffffffffffffffff},true⟩

def accepted (v : State) : State := {v with cpu := {v.cpu with pc := v.cpu.pc+12}}

def selected (v : State) : State :=
  let a := v.cpu
  {v with cpu := {a with pc := a.pc+80,reg := set (set a.reg 27 (a.reg 0)) 24 (a.reg 8)}}

def sent (v : State) : State :=
  let a := v.cpu
  let r := set (set a.reg 8 a.sp.toUInt64) 0 (a.reg 19)
  let r := set (set r 1 (a.reg 21)) 2 (a.reg 22)
  {v with cpu := {a with pc := a.pc+16+0xd2d4,reg := set r 30 (a.pc+20).toUInt64}}

variable {v : State}

theorem classify_eq (fits : (v.cpu.reg 0).toNat+472 ≤ 2^64) (h : Single v.cpu) :
    (fields ++ masks).foldl step v = classified v := by
  simp only [fields,masks,List.cons_append,List.nil_append,List.foldl_cons,List.foldl_nil,
    step,GuardSave.set,Nat.reduceEqDiff,↓reduceIte,address fits 417 (by decide),
    address fits 308 (by decide),h.alg,mask_eq _ h.classId,classified]
  rfl

theorem agree_eq (tag : v.cpu.reg 9 = 0) (kind : v.cpu.reg 12 = 0) :
    agree.foldl step v = agreed v := by
  simp only [agree,List.foldl_cons,List.foldl_nil,step,tag,kind,agreed]
  rfl

theorem load_eq (fits : (v.cpu.reg 0).toNat+472 ≤ 2^64)
    (absent : load v.cpu.mem ((v.cpu.reg 0).toNat+392) = 0xffffffffffffffff)
    (kind : v.cpu.reg 10 = 0) : readArgs.foldl step v = loaded v := by
  simp only [readArgs,List.foldl_cons,List.foldl_nil,step,GuardSave.set,Nat.reduceEqDiff,
    ↓reduceIte,address fits 432 (by decide),address fits 440 (by decide),
    address fits 392 (by decide),absent,kind,loaded]
  rfl

theorem missing_eq (zero : v.z = true) : missing.foldl step v = accepted v := by
  simp only [missing,List.foldl_cons,List.foldl_nil,step,zero,accepted,↓reduceIte]

theorem mode_eq (tag : v.cpu.reg 9 = 0) : mode.foldl step v = selected v := by
  simp only [mode,List.foldl_cons,List.foldl_nil,step,GuardSave.step,GuardSave.set,
    Nat.reduceEqDiff,↓reduceIte,tag,selected]
  rfl

theorem send_eq (v : State) : send.foldl step v = sent v := by rfl

#print axioms mask_eq
#print axioms classify_eq
#print axioms agree_eq
#print axioms load_eq
#print axioms missing_eq
#print axioms mode_eq
#print axioms send_eq
end Fastpq.Security.CarriedNative.Entry
