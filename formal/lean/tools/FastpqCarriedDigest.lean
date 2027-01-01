import FastpqCarriedDigestCode

/-! The status test uses all 64 bits. The later commitment tag tests
only bit zero of the first byte returned at SP+104. -/
namespace Fastpq.Security.CarriedNative.Digest
open GuardSave (CPU set)
open WideStack (Stack)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployFlow.Digest (load)
set_option maxRecDepth 21000
set_option maxHeartbeats 210000

structure Called (s : Nat) (a b : CPU) : Prop where
  sp : b.sp = a.sp
  pc : b.pc = s+0x1098f3cec
  mem : b.mem = a.mem
  regs : ∀ j, 19 ≤ j → j ≤ 29 → b.reg j = a.reg j
  x0 : b.reg 0 = a.reg 19
  x1 : b.reg 1 = a.reg 21
  x2 : b.reg 2 = a.reg 22
  x8 : b.reg 8 = (a.sp+104).toUInt64
  lr : b.reg 30 = (s+0x109e23f80).toUInt64

structure Returned (s : Nat) (a b : CPU) : Prop where
  sp : b.sp = a.sp
  mem : b.mem = a.mem
  regs : ∀ j, 19 ≤ j → j ≤ 29 → b.reg j = a.reg j
  choice : ((a.mem (a.sp+104)).toNat%2 = 0 ∧ b.pc = s+0x109e23fd8) ∨
    ((a.mem (a.sp+104)).toNat%2 ≠ 0 ∧ b.pc = s+0x109e2402c)

def first (a : CPU) (p : Nat) : CPU :=
  {a with pc := p,reg := set a.reg 8 (load a.mem a.sp)}

def callee (a : CPU) (s : Nat) : CPU :=
  let r := set (first a 0).reg 8 (a.sp+104).toUInt64
  let r := set (set (set r 0 (a.reg 19)) 1 (a.reg 21)) 2 (a.reg 22)
  {a with pc := s+0x1098f3cec,reg := set r 30 (s+0x109e23f80).toUInt64}

def tested (a : CPU) (p : Nat) : CPU :=
  {a with pc := p,reg := set a.reg 8 (a.mem (a.sp+104)).toUInt64}

variable {disk : Stack} {s h : Nat} {a : CPU}

private theorem plus (v : AuthorityNative.Gate.Local) :
    ([Op.prev (.cmn 8 2),.prev (.bne 216)].foldl step v).cpu =
      {v.cpu with pc := v.cpu.pc+4+(if v.cpu.reg 8 = 0xfffffffffffffffe then 4 else 216)} := by
  change {v.cpu with pc := v.cpu.pc+4+(if decide (v.cpu.reg 8 + 2 = 0) then 4 else 216)} = _
  simp only [decide_eq_true_eq,AuthorityNative.Gate.code_iff]

private theorem status_eq (code : Code a.mem s) (pc : a.pc = s+0x109e23f60) :
    block s 3 a = some (first a (if load a.mem a.sp = 0xfffffffffffffffe
      then s+0x109e23f6c else s+0x109e24040)) := by
  have rd : instructions a.mem s a.pc 3 = some gate := by rw [pc];exact code.status
  rw [folded rd decoded.1,enter,List.foldl_cons,plus]
  change some (first a (a.pc+8+(if load a.mem a.sp = 0xfffffffffffffffe then 4 else 216))) = _
  apply congrArg (fun p => some (first a p))
  split <;> omega

private theorem call_eq (code : Code a.mem s) :
    block s 5 (first a (s+0x109e23f6c)) = some (callee a s) := by
  have rd : instructions (first a (s+0x109e23f6c)).mem s
      (first a (s+0x109e23f6c)).pc 5 = some call := code.invoke
  rw [folded rd decoded.2.1]
  change some {callee a s with pc := s+0x109e23f6c+16-0x530290} = _
  rw [show s+0x109e23f6c+16-0x530290 = s+0x1098f3cec by omega]
  rfl

private theorem arrived (s : Nat) (a : CPU) (fits : a.sp+800 < 2^64) :
    Called s a (callee a s) := by
  have slot : ((callee a s).reg 8).toNat = a.sp+104 := GuardPowerBytes.repr (by omega)
  refine ⟨rfl,rfl,rfl,?_,rfl,rfl,rfl,?_,rfl⟩
  · intro j lo hi
    simp only [callee,first,GuardSave.set,show j ≠ 30 by omega,show j ≠ 0 by omega,
      show j ≠ 1 by omega,show j ≠ 2 by omega,show j ≠ 8 by omega,↓reduceIte]
  · exact UInt64.toNat_inj.mp (slot.trans (GuardPowerBytes.repr (by omega)).symm)

private theorem invoke_eq {b c : CPU} (gateOk : block s 3 a = some b)
    (next : b.pc = s+0x109e23f6c) (sendOk : block s 5 b = some c) :
    run s a = some c := by
  simp only [run,gateOk,Option.bind_eq_bind,Option.bind_some,next,↓reduceIte,sendOk]

theorem invoked (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x109e23f60) (fits : a.sp+800 < 2^64)
    (status : load a.mem a.sp = 0xfffffffffffffffe) :
    ∃ b, run s a = some b ∧ Called s a b := by
  have go := status_eq (fetched ok img) pc
  rw [DeployStrictExit.selected status] at go
  exact ⟨_,invoke_eq go rfl (call_eq (fetched ok img)),arrived s a fits⟩

private theorem stop_eq {b : CPU} (gateOk : block s 3 a = some b)
    (stop : b.pc ≠ s+0x109e23f6c) : run s a = some b := by
  simp only [run,gateOk,Option.bind_eq_bind,Option.bind_some,stop,↓reduceIte]

theorem refused (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x109e23f60) (failed : load a.mem a.sp ≠ 0xfffffffffffffffe) :
    ∃ b, run s a = some b ∧ b.pc = s+0x109e24040 ∧ b.sp = a.sp ∧ b.mem = a.mem := by
  have go := status_eq (fetched ok img) pc
  split at go
  · contradiction
  have stop : (first a (s+0x109e24040)).pc ≠ s+0x109e23f6c := by
    change s+0x109e24040 ≠ _
    omega
  exact ⟨_,stop_eq go stop,rfl,rfl,rfl⟩

private theorem test_eq (code : Code a.mem s) (pc : a.pc = s+0x109e23f80)
    (fits : a.sp+800 < 2^64) :
    block s 2 a = some (tested a (if (a.mem (a.sp+104)).toNat%2 = 0
      then s+0x109e23fd8 else s+0x109e23f88)) := by
  have rd : instructions a.mem s a.pc 2 = some tag := by rw [pc];exact code.test
  rw [folded rd decoded.2.2.1]
  let state := fun (x : UInt8) (p : Nat) => some {a with pc := p,reg := set a.reg 8 x.toUInt64}
  change state (a.mem (a.sp+104).toUInt64.toNat) (a.pc+4+
    (if (a.mem (a.sp+104).toUInt64.toNat).toUInt64.toNat%2 = 0 then 84 else 4)) = _
  have narrow (x : UInt8) : x.toUInt64.toNat = x.toNat := by simp
  rw [GuardPowerBytes.repr (by omega),narrow]
  apply congrArg (state (a.mem (a.sp+104)))
  split <;> omega

private theorem reject_eq (code : Code a.mem s) :
    block s 1 (tested a (s+0x109e23f88)) = some (tested a (s+0x109e2402c)) := by
  have rd : instructions (tested a (s+0x109e23f88)).mem s
      (tested a (s+0x109e23f88)).pc 1 = some reject := code.fail
  rw [folded rd decoded.2.2.2]
  rfl

private theorem accepted {b : CPU} (go : block s 2 a = some b)
    (stop : b.pc ≠ s+0x109e23f88) : resume s a = some b := by
  simp only [resume,go,Option.bind_eq_bind,Option.bind_some,stop,↓reduceIte]

private theorem rejected {b c : CPU} (go : block s 2 a = some b)
    (next : b.pc = s+0x109e23f88) (jump : block s 1 b = some c) : resume s a = some c := by
  simp only [resume,go,Option.bind_eq_bind,Option.bind_some,next,↓reduceIte,jump]

theorem returned (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x109e23f80) (fits : a.sp+800 < 2^64) :
    ∃ b, resume s a = some b ∧ Returned s a b := by
  have go := test_eq (fetched ok img) pc fits
  have saved (p j : Nat) (lo : 19 ≤ j) (_hi : j ≤ 29) : (tested a p).reg j = a.reg j := by
    simp [tested,GuardSave.set,show j ≠ 8 by omega]
  split at go
  · rename_i even
    have stop : (tested a (s+0x109e23fd8)).pc ≠ s+0x109e23f88 := by
      change s+0x109e23fd8 ≠ _
      omega
    exact ⟨_,accepted go stop,rfl,rfl,saved _,Or.inl ⟨even,rfl⟩⟩
  · rename_i odd
    have next : (tested a (s+0x109e23f88)).pc = s+0x109e23f88 := rfl
    exact ⟨_,rejected go next (reject_eq (fetched ok img)),rfl,rfl,saved _,Or.inr ⟨odd,rfl⟩⟩

#print axioms invoked
#print axioms refused
#print axioms returned
end Fastpq.Security.CarriedNative.Digest
