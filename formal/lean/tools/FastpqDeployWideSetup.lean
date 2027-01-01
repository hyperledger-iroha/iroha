import FastpqDeployWideWrite

/-! Decode V120–132 on the return path from SHA compression. The two
vector loads precede all three stores. Each REV64 reverses the bytes of
two independent 64-bit lanes. The next instructions use X0, X2 and W1. -/
namespace Fastpq.Security.DeployWide
open IteratorMapping (Process)
open ScalarMachine (Caller)
open SignatureInput.Sha (State)
open NoritoProof (Bytes)
open WideStack (Stack sp put rev)
open PlatformProcess (allow bytes)
open DeployService (Resident)
open DeployPadReturn (Space Access patch patch_live patch_allow)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

structure Setup where
  proc : Process
  x0 : Nat
  x2 : Nat
  w1 : Nat

private structure Offsets where
  load : Nat
  clear : Nat
  low : Nat
  high : Nat
  dst : Nat
  src : Nat
  count : Nat
  deriving DecidableEq

/-- Offset-mode LDP/STP of two Q registers using SP. The nonnegative
half of the signed imm7 field is scaled in units of 16 bytes. -/
private def offsetQ (w opcode d e : Nat) : Option Nat := do
  guard (w &&& 0xffc00000 = opcode ∧ w/32%32 = 31 ∧ w%32 = d ∧ w/1024%32 = e)
  let imm := w/32768%128
  guard (imm < 64)
  return 16*imm

private def inPlace (w q : Nat) : Prop :=
  w &&& 0xfffffc00 = 0x4e200800 ∧ w/32%32 = q ∧ w%32 = q
  deriving Decidable

/-- The second LDP must read the adjacent half for the combined reload.
Check the register wiring of the four REV64s and MOVI Q4, then decode
the three store addresses and both ADD and MOVZ immediate fields. -/
private def decodeSetup (ws : List Nat) : Option Offsets := do
  let [l,r0,r1,u,r2,r3,z,c,f,g,x0,x2,w1] := ws.take 13 | none
  guard ((ws.take 13).all fun w => decide (w < 2^32))
  let load ← offsetQ l 0xad400000 0 1
  let second ← offsetQ u 0xad400000 2 3
  guard (second = load+32 ∧ inPlace r0 0 ∧ inPlace r1 1 ∧ inPlace r2 2 ∧ inPlace r3 3)
  guard (z = 0x6f00e404)
  let clear ← offsetQ c 0xad000000 4 4
  let low ← offsetQ f 0xad000000 0 1
  let high ← offsetQ g 0xad000000 2 3
  guard (x0 &&& 0xffc003ff = 0x910003e0 ∧ x2 &&& 0xffc003ff = 0x910003e2)
  guard (w1 &&& 0xffe0001f = 0x52800001)
  return ⟨load,clear,low,high,x0/1024%4096,x2/1024%4096,w1/32%65536⟩

private theorem offsets :
    decodeSetup WideLink.text = some ⟨304,304,512,544,304,512,8⟩ := by decide +kernel

private def storeQ (m : Process) (p : Nat) (v : Bytes) : Option Process := do
  guard (v.length = 32)
  guard (allow m true p 32)
  return patch m p v

/-- V121–122 operate only on Q0/Q1, so V123 can read Q2/Q3 together
with V120. V127 overwrites the low half only after both reads. -/
def setup (m : Process) (base : Nat) (ws : List Nat) : Option Setup := do
  let op ← decodeSetup ws
  let t ← reload m (base+op.load)
  let q01 := rev t.a t.b ++ rev t.c t.d
  let q23 := rev t.e t.f ++ rev t.g t.h
  let m ← storeQ m (base+op.clear) (List.replicate 32 0)
  let m ← storeQ m (base+op.low) q01
  let m ← storeQ m (base+op.high) q23
  guard (base+op.dst < 2^64 ∧ base+op.src < 2^64)
  return ⟨m,base+op.dst,base+op.src,op.count⟩

variable {a : Caller} {s cache : Nat} {b d : Stack} {m : Process}

private theorem storedQ (room : Space a s cache) (acc : Access a m)
    (h : Resident a s cache b m d) (p : Nat) (v : Bytes) (size : v.length = 32)
    (lo : sp a-1696 ≤ p) (hi : p+32 ≤ sp a+641) :
    ∃ out, storeQ m p v = some out ∧ Resident a s cache b out (put d p v) ∧
      Access a out ∧ bytes out = put (bytes m) p v := by
  have wr := acc true p 32 lo hi
  refine ⟨_,?_,patch_live room h p v lo (by omega),acc.same (patch_allow ..),
    patch_bytes (by rwa [size])⟩
  simp only [storeQ,size,wr,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

private theorem adjacent (d : Stack) (p : Nat) (v w : Bytes) (size : v.length = 32) :
    put (put d (p+512) v) (p+544) w = put d (p+512) (v ++ w) := by
  funext i
  by_cases high : p+544 ≤ i
  · rw [put,DeployStrictExit.selected high,WideStack.outside _ _ v _ (.inr (by omega)),
      put,DeployStrictExit.selected (by omega),List.getElem?_append_right (by omega),
      show i-(p+512)-v.length = i-(p+544) by omega]
  · rw [WideStack.outside _ _ _ _ (.inl (by omega))]
    unfold put
    split
    · rw [List.getElem?_append_left (by omega)]
    · rfl

theorem setup_eq {ws : List Nat} {t : State} (room : Space a s cache) (acc : Access a m)
    (h : Resident a s cache b m d) (code : ws = WideLink.text)
    (read : reload m (sp a+304) = some t) :
    ∃ out, setup m (sp a) ws = some ⟨out,sp a+304,sp a+512,8⟩ ∧
      Resident a s cache b out (WideStack.write a d t) ∧ Access a out ∧
      bytes out = WideStack.write a (bytes m) t := by
  let low := rev t.a t.b ++ rev t.c t.d
  let high := rev t.e t.f ++ rev t.g t.h
  have len : low.length = 32 := by simp [low,rev,CompactFields.width]
  have len' : high.length = 32 := by simp [high,rev,CompactFields.width]
  obtain ⟨u,e1,h1,a1,b1⟩ := storedQ room acc h (sp a+304) (List.replicate 32 0)
    (by simp) (by omega) (by omega)
  obtain ⟨v,e2,h2,a2,b2⟩ := storedQ room a1 h1 (sp a+512) low len (by omega) (by omega)
  obtain ⟨out,e3,h3,a3,b3⟩ := storedQ room a2 h2 (sp a+544) high len' (by omega) (by omega)
  have fit : sp a+304 < 2^64 ∧ sp a+512 < 2^64 := by have := room.room; omega
  rw [adjacent _ _ low high len] at h3
  refine ⟨out,?_,h3,a3,?_⟩
  · dsimp only [low] at e2
    dsimp only [high] at e3
    simp only [setup,code,offsets,Option.bind_eq_bind,Option.bind_some,read,e1,e2,e3,
      fit,and_true,guard,↓reduceIte,Option.pure_def]
  · rw [b3,b2,b1,adjacent _ _ low high len]
    rfl

#print axioms setup_eq
end Fastpq.Security.DeployWide
