import FastpqDeployDalekStepALU

/-! Entry-relative words 9 through 126 of the pinned decompression
step. Decode loads and register operands, and re-encode the whole list
to check addressing modes, shifts and the two immediate constructions. -/
namespace Fastpq.Security.DeployDalekStep
open DeployWords (step1)
set_option maxRecDepth 32000
set_option maxHeartbeats 700000

inductive Op where
  | load (off : Nat)
  | extract (d off : Nat)
  | constant
  | mul (d n m : Nat)
  | high (d n m : Nat)
  | adds (d n m : Nat)
  | adc (d n m : Nat)
  | dbl (d n m : Nat)
  | split63 (d n m : Nat)
  | split51 (d n m : Nat)
  | shr (d n : Nat)
  | mask (d n : Nat)
  | madd (d n m a : Nat)
  | umadd (d n m a : Nat)
  | shift (d n m : Nat)
  | add (d n m : Nat)
  | low
  | keep
  | upper
  | stp (d e off : Nat)
  | str (d off : Nat)
  deriving DecidableEq, Repr

def reg (op d n m : Nat) := op + m*65536 + n*32 + d

def encode : Op → Nat
  | .load k => GuardDalek.load64 k
  | .extract d k => GuardDalek.extract d k
  | .constant => 0x52800000 + 19*32 + 8
  | .mul d n m => reg 0x9b007c00 d n m
  | .high d n m => reg 0x9bc07c00 d n m
  | .adds d n m => reg 0xab000000 d n m
  | .adc d n m => reg 0x9a000000 d n m
  | .dbl d n m => reg 0xab000400 d n m
  | .split63 d n m => reg (0x93c00000+63*1024) d n m
  | .split51 d n m => reg (0x93c00000+51*1024) d n m
  | .shr d n => reg 0xd373fc00 d n 0
  | .mask d n => reg 0x9240c800 d n 0
  | .madd d n m a => reg 0x9b000000 d n m + a*1024
  | .umadd d n m a => reg 0x9ba00000 d n m + a*1024
  | .shift d n m => reg (0x8b400000+51*1024) d n m
  | .add d n m => reg 0x8b000000 d n m
  | .low => 0x92800000 + 304*32 + 14
  | .keep => 0xf2e00000 + 127*32 + 14
  | .upper => 0xb27ccbee
  | .stp d e k => 0xa9000000 + (k/8)*32768 + e*1024 + 31*32 + d
  | .str d k => 0xf9000000 + (k/8)*1024 + 31*32 + d

/-- Restricted to the forms in these blocks. For example the only
unsigned bit extraction is 51 bits from X8, and the only stores
are unsigned SP-relative. Any different bit pattern is rejected. -/
def decode (w : Nat) : Option Op := do
  let d := w%32
  let n := w/32%32
  let m := w/65536%32
  let a := w/1024%32
  let form := w/2^21
  let o ←
    if w/2^22 = 0xf9400000/2^22 then some (Op.load (8*(w/1024%4096)))
    else if w/2^20 = 0xf8400000/2^20 then some (.load (w/4096%256))
    else if w/1024 = 0x9240c800/1024 then some (.mask d n)
    else if w/1024 = 0xd373fc00/1024 then some (.shr d n)
    else if w/2^22 = 0xd3400000/2^22 ∧ m ≤ 12 then some (.extract d m)
    else if w = 0x52800268 then some .constant
    else if form = 0x9b000000/2^21 then
      if a = 31 then some (.mul d n m) else some (.madd d n m a)
    else if form = 0x9bc00000/2^21 then some (.high d n m)
    else if form = 0x9ba00000/2^21 then some (.umadd d n m a)
    else if form = 0xab000000/2^21 then
      if a = 0 then some (.adds d n m) else some (.dbl d n m)
    else if form = 0x9a000000/2^21 then some (.adc d n m)
    else if form = 0x93c00000/2^21 then
      if a = 31 then some (.split63 d n m) else some (.split51 d n m)
    else if form = 0x8b400000/2^21 then some (.shift d n m)
    else if form = 0x8b000000/2^21 then some (.add d n m)
    else if w = 0x9280260e then some .low
    else if w = 0xf2e00fee then some .keep
    else if w = 0xb27ccbee then some .upper
    else if form = 0xa9000000/2^21 then some (.stp d a (8*(w/32768%64)))
    else if w/2^22 = 0xf9000000/2^22 then some (.str d (8*(w/1024%4096)))
    else none
  if encode o = w then some o else none

def keyOps : List Op := [
  .load 0,.mask 20 8,.load 6,.extract 21 3,
  .load 12,.extract 22 6,.load 19,.extract 23 1,
  .load 24,.extract 24 12]

def terms : List Op := [
  .constant,.mul 9 23 8,.mul 10 24 8,.high 11 20 20,
  .mul 12 20 20,.high 13 10 21,.mul 14 10 21,.high 15 9 22,
  .mul 16 9 22,.adds 14 14 16,.adc 13 13 15,.split63 13 13 14,
  .dbl 12 12 14,.adc 11 13 11,.high 13 9 23,.mul 14 9 23,
  .high 15 21 20,.mul 16 21 20,.high 17 10 22,.mul 0 10 22,
  .adds 16 0 16,.adc 15 17 15,.split63 15 15 16,.dbl 14 14 16,
  .adc 13 15 13,.high 15 21 21,.mul 16 21 21,.high 17 22 20,
  .mul 0 22 20,.high 1 24 9,.mul 9 24 9,.adds 9 9 0,
  .adc 17 1 17,.split63 17 17 9,.dbl 9 16 9,.adc 15 17 15,
  .high 16 10 24,.mul 10 10 24,.high 17 23 20,.mul 0 23 20,
  .high 1 22 21,.mul 2 22 21,.adds 0 0 2,.adc 17 17 1,
  .split63 17 17 0,.dbl 10 10 0,.adc 16 16 17,.high 17 22 22,
  .mul 0 22 22,.high 1 24 20,.mul 2 24 20,.high 3 23 21,
  .mul 4 23 21,.adds 2 2 4,.adc 1 1 3,.split63 1 1 2,
  .dbl 0 0 2,.adc 17 1 17]

def chainOps : List Op := [
  .shr 1 11,.split51 11 11 12,.adds 11 14 11,.adc 13 13 1,
  .mask 12 12,.shr 14 13,.split51 13 13 11,.adds 9 9 13,
  .adc 13 15 14,.mask 11 11,.shr 14 13,.split51 13 13 9,
  .adds 10 10 13,.adc 13 16 14,.mask 9 9,.shr 14 13,
  .split51 13 13 10,.adds 13 0 13,.adc 14 17 14,.mask 10 10,
  .split51 14 14 13,.mask 13 13,.madd 12 14 8 12,.shift 11 11 12,
  .mask 12 12,.stp 12 11 0,.stp 9 10 16,.str 13 32]

def subtractOps : List Op := [
  .low,.keep,.add 12 12 14,.upper,
  .add 11 11 14,.add 9 9 14,.add 10 10 14,.add 13 13 14,
  .shr 14 13,.mask 15 12,.mask 16 11,.mask 17 9,
  .mask 0 10,.mask 13 13,.shift 12 16 12,.umadd 8 14 8 15,
  .shift 11 17 11,.shift 9 0 9,.stp 8 12 40,.shift 8 13 10,
  .stp 11 9 56,.str 8 72]

def ops := keyOps ++ terms ++ chainOps ++ subtractOps
def words := (step1.drop 9).take 118
def code := words.mapM decode

theorem linked : words = ops.map encode ∧ ops.length = 118 := ⟨rfl,rfl⟩
theorem decoded : code = some ops := rfl

#print axioms linked
#print axioms decoded
end Fastpq.Security.DeployDalekStep
