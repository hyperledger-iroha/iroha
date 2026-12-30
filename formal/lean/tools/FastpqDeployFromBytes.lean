import FastpqGuardRead
import FastpqDeployCalls

/-! The deployed field reader, projected to GuardLoad's integer bank
and output slots. All 55 instruction encodings through RET are checked.
X0 is consumed before its first overwrite. X8 stays live through the
stores. The slots are written once each and cover the entire 40-byte
destination. The four padding words after RET are outside the program. -/
namespace Fastpq.Security.DeployFromBytes
open GuardSave (Bank CPU)
open WideStack (get put)
open GuardLoad (Op code encode)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open DeployWords (fromBytes fromBytesEntry)
set_option maxRecDepth 16384
set_option maxHeartbeats 400000

def target : Op → Nat
  | .byte d _ | .word d _ | .mask d .. | .lsl d .. | .bfi d ..
  | .ubfiz d .. | .orl d .. | .orr d .. => d
  | .stp .. | .str .. | .ret => 0

def safe (op : Op) := decide (target op < 19 ∧ target op ≠ 8)

def slots : Op → List Nat
  | .stp _ _ p => [p,p+8]
  | .str _ p => [p]
  | _ => []

structure Linked : Prop where
  text : fromBytes.take 55 = code.map encode
  ret : code.length = 55
  live : GuardLoad.live true code = true
  dest : code.all safe = true
  stores : code.flatMap slots = [0,8,16,24,32]

theorem sites : Linked := ⟨rfl,rfl,rfl,rfl,rfl⟩

private theorem stays (key : Bytes) (s : GuardLoad.CPU) (op : Op)
    (h : safe op = true) (i : Nat) (hi : i = 8 ∨ 19 ≤ i) :
    (GuardLoad.step key s op).r i = s.r i := by
  have h' : target op < 19 ∧ target op ≠ 8 := of_decide_eq_true h
  have ne : i ≠ target op := by omega
  cases op <;> simp only [target] at ne <;>
    simp only [GuardLoad.step,GuardLoad.reg,GuardLoad.put,ne,↓reduceIte]

private theorem stable (key : Bytes) (ops : List Op) (s : GuardLoad.CPU)
    (h : ops.all safe = true) (i : Nat) (hi : i = 8 ∨ 19 ≤ i) :
    (ops.foldl (GuardLoad.step key) s).r i = s.r i := by
  induction ops generalizing s with
  | nil => rfl
  | cons a l ih =>
    simp only [List.all_cons,Bool.and_eq_true] at h
    rw [List.foldl_cons,ih _ h.2,stays key s a h.1 i hi]

def start (s : CPU) : GuardLoad.CPU :=
  ⟨fun i => (s.reg i).toNat, fun p => (ChallengeStack.word s.mem ((s.reg 8).toNat+p)).toNat⟩

def result (key : Bytes) (s : CPU) : GuardLoad.CPU :=
  code.foldl (GuardLoad.step key) (start s)

def bank (key : Bytes) (s : CPU) : Bank := fun i => ((result key s).r i).toUInt64

theorem preserved (key : Bytes) (s : CPU) (i : Nat) (h : i = 8 ∨ 19 ≤ i) :
    bank key s i = s.reg i := by
  rw [bank,result,stable key code (start s) sites.dest i h]
  simp only [start,Nat.toUInt64,UInt64.ofNat_toNat]

def serialize (l : StrictField.Limbs) : Bytes :=
  writeLE 8 l.a ++ writeLE 8 l.b ++ writeLE 8 l.c ++ writeLE 8 l.d ++ writeLE 8 l.e

def payload (key : Bytes) (s : CPU) : Bytes :=
  serialize (GuardLoad.execute key (start s))

theorem exactBytes (key : Bytes) (w : key.length = 32) (s : CPU) :
    payload key s = GuardPre.bytes (GuardRead.run key w) := by
  have eq : GuardLoad.execute key (start s) = (GuardRead.run key w).raw :=
    (GuardRead.projected key w (start s)).trans (GuardRead.projected key w GuardRead.initial).symm
  rw [payload,eq]
  rfl

def action (s : CPU) (key : Bytes) : CPU :=
  let r := bank key s
  ⟨s.sp,(r 30).toNat,r,put s.mem (r 8).toNat (payload key s)⟩

def run (slide : Nat) (s : CPU) : Option CPU :=
  if s.pc = slide+fromBytesEntry ∧ (s.reg 0).toNat+32 ≤ 2^64 ∧ (s.reg 8).toNat+40 ≤ 2^64 then
    some (action s (get s.mem (s.reg 0).toNat 32))
  else none

theorem executed (slide : Nat) (s : CPU) (key : Bytes) (w : key.length = 32)
    (pc : s.pc = slide+fromBytesEntry) (src : (s.reg 0).toNat+32 ≤ 2^64)
    (dst : (s.reg 8).toNat+40 ≤ 2^64) (input : get s.mem (s.reg 0).toNat 32 = key) :
    run slide s = some ⟨s.sp,(s.reg 30).toNat,bank key s,
      GuardPre.write s.mem (s.reg 8).toNat (GuardRead.run key w)⟩ := by
  simp only [run,pc,src,dst,and_self,↓reduceIte,input,action,
    preserved key s 30 (.inr (by decide)),preserved key s 8 (.inl rfl),
    exactBytes key w s,GuardPre.write]

#print axioms sites
#print axioms stays
#print axioms stable
#print axioms preserved
#print axioms exactBytes
#print axioms executed
end Fastpq.Security.DeployFromBytes
