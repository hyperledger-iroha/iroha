import FastpqPayloadMiddleCode

/-! The counter is updated modulo 2^64 by the actual ADD. A successful
memcpy must preserve caller memory outside its destination and the
executable image, while leaving its own lower stack unconstrained. -/
namespace Fastpq.Security.PayloadNative.Middle
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open DeployFlow.Digest (load)
set_option maxHeartbeats 700000
set_option maxRecDepth 24000

def used (b : CPU) := (b.mem (b.sp+200)).toNat

def value (b : CPU) : UInt64 := load b.mem (b.sp+64) + (used b).toUInt64

def zeroed (m : Stack) (p : Nat) :=
  let z := List.replicate 32 (0 : UInt8)
  let t := put (put m (p+208) z) (p+240) z
  put (put t (p+272) z) (p+304) z

def staged (b : CPU) : Stack :=
  zeroed (put b.mem (b.sp+64) (writeLE 8 (value b).toNat)) b.sp

structure Issued (s : Nat) (b call : CPU) : Prop where
  pc : call.pc = s+0x10f820a4c
  sp : call.sp = b.sp
  x0 : (call.reg 0).toNat = b.sp+208
  x1 : (call.reg 1).toNat = b.sp+72
  x2 : (call.reg 2).toNat = used b
  regs : ∀ i, 19 ≤ i → i ≤ 29 → call.reg i = b.reg i
  link : call.reg 30 = (s+0x107d9db00).toUInt64
  memory : call.mem = staged b

structure Reply (call ret : CPU) : Prop where
  pc : ret.pc = (call.reg 30).toNat
  sp : ret.sp = call.sp
  regs : ∀ i, 19 ≤ i → i ≤ 29 → ret.reg i = call.reg i
  copied : get ret.mem (call.reg 0).toNat (call.reg 2).toNat =
    get call.mem (call.reg 1).toNat (call.reg 2).toNat
  outside : ∀ i, call.sp ≤ i →
    i < (call.reg 0).toNat ∨ (call.reg 0).toNat+(call.reg 2).toNat ≤ i → ret.mem i = call.mem i
  code : ∀ i, call.pc-0x10f820a4c+0x100000000 ≤ i →
    i < call.pc-0x10f820a4c+0x118d08000 → ret.mem i = call.mem i

structure Called (s : Nat) (b c : CPU) : Prop where
  pc : c.pc = s+0x100071048
  sp : c.sp = b.sp
  x0 : (c.reg 0).toNat = b.sp
  x1 : (c.reg 1).toNat = b.sp+208
  x2 : c.reg 2 = 0xffffffffffffffff
  x3 : c.reg 3 = 0
  link : c.reg 30 = (s+0x107d9db18).toUInt64
  regs : ∀ i, 19 ≤ i → i ≤ 29 → c.reg i = b.reg i
  chain : get c.mem b.sp 64 = get b.mem b.sp 64
  counter : load c.mem (b.sp+64) = load b.mem (b.sp+64) + (used b).toUInt64
  cleared : c.mem (b.sp+200) = 0
  block : get c.mem (b.sp+208) 128 =
    get b.mem (b.sp+72) (used b) ++ List.replicate (128-used b) 0
  outside : ∀ i, b.sp+336 ≤ i → c.mem i = b.mem i
  code : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → c.mem i = b.mem i

private theorem zeroAt (m : Stack) (p n i : Nat) (lo : p ≤ i) (hi : i < p+n) :
    put m p (List.replicate n 0) i = 0 := by
  have lt : i-p < (List.replicate n (0 : UInt8)).length := by rw [List.length_replicate];omega
  simp only [put,lo,↓reduceIte,List.getElem?_eq_getElem lt,List.getElem_replicate,Option.getD_some]

private theorem adjacent (m : Stack) (p n k : Nat) :
    put (put m p (List.replicate n 0)) (p+n) (List.replicate k 0) =
      put m p (List.replicate (n+k) 0) := by
  funext i
  by_cases between : p ≤ i ∧ i < p+n+k
  · rw [zeroAt m p (n+k) i between.1 (by omega)]
    by_cases high : p+n ≤ i
    · exact zeroAt _ _ _ _ high between.2
    · rw [WideStack.outside _ _ _ _ (Or.inl (by omega)),zeroAt _ _ _ _ between.1 (by omega)]
  · simp (disch := simp only [List.length_replicate];omega) only [WideStack.outside]

theorem zeroed_eq (m : Stack) (p : Nat) :
    zeroed m p = put m (p+208) (List.replicate 128 0) := by
  unfold zeroed
  dsimp only
  rw [adjacent m (p+208) 32 32,adjacent m (p+208) 64 32,adjacent m (p+208) 96 32]

theorem kept (b : CPU) (i : Nat)
    (sep : i < b.sp+64 ∨ (b.sp+72 ≤ i ∧ i < b.sp+208) ∨ b.sp+336 ≤ i) :
    staged b i = b.mem i := by
  rw [staged,zeroed_eq,WideStack.outside _ _ _ i (by rw [List.length_replicate];omega),
    WideStack.outside _ _ _ i (by rw [CompactFields.width];omega)]

theorem counter (b : CPU) : load (staged b) (b.sp+64) = value b := by
  have size : (writeLE 8 (value b).toNat).length = 8 := CompactFields.width ..
  unfold load
  rw [staged,zeroed_eq,AffineFrame.apart _ _ _ _ _ (by rw [List.length_replicate];omega),
    AffineFrame.read _ _ _ _ size,CompactFields.little_write _ _
      (show (value b).toNat < 256^8 from (value b).toNat_lt)]
  simp

theorem blanked (b : CPU) (i : Nat) (lo : b.sp+208 ≤ i) (hi : i < b.sp+336) :
    staged b i = 0 := by
  rw [staged,zeroed_eq]
  exact zeroAt _ _ _ _ lo hi

#print axioms zeroed_eq
#print axioms kept
#print axioms counter
#print axioms blanked
end Fastpq.Security.PayloadNative.Middle
