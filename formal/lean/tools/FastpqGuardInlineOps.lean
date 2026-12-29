import FastpqGuardCarry
import FastpqGuardText

/-! Straight-line register and limb-memory programs for the inlined
field arithmetic. X31 in an address denotes SP, the origin for frame
offsets. Pair offsets count eight-byte words, with a sign bit at bit 6.
The unscaled loads and stores in these slices use negative offsets. -/
namespace Fastpq.Security.GuardInlineOps
open GuardCarry (plus minus twice umadd top half)
open StrictField (B Limbs)
set_option maxRecDepth 24576
set_option maxHeartbeats 2400000

inductive Op where
  | ldp (x y n i : Nat)
  | stp (x y n i : Nat)
  | ldr (d n i : Nat)
  | str (d n i : Nat)
  | ldur (d n i : Nat)
  | stur (d n i : Nat)
  | negImm (d k : Nat)
  | movk (d : Nat)
  | mov19 (d : Nat)
  | movTop (d : Nat)
  | movLow (d : Nat)
  | add (d n m : Nat)
  | inc (d n : Nat)
  | sub (d n m : Nat)
  | mvn (d n : Nat)
  | bic (d n m : Nat)
  | lsl (d n : Nat)
  | lsr (d n k : Nat)
  | left (d n m : Nat)
  | right (d n m k : Nat)
  | mask (d n : Nat)
  | even (d n : Nat)
  | umaddl (d n m a : Nat)
  | ubfiz (d n k : Nat)
  | ubfx (d n : Nat)
  | bfi (d n : Nat)

def rn (op d n : Nat) := op+d+32*n
def reg (op d n m : Nat) := rn op d n + m*65536
def pair (op x y n i : Nat) := rn op x n + y*1024 + i*32768

def encode : Op → Nat
  | .ldp x y n i => pair 0xa9400000 x y n i
  | .stp x y n i => pair 0xa9000000 x y n i
  | .ldr d n i => rn 0xf9400000 d n + i/8*1024
  | .str d n i => rn 0xf9000000 d n + i/8*1024
  | .ldur d n i => rn 0xf8400000 d n + (512-i)*4096
  | .stur d n i => rn 0xf8000000 d n + (512-i)*4096
  | .negImm d k => rn 0x92800000 d (k-1)
  | .movk d => rn 0xf2e00000 d 15
  | .mov19 d => rn 0x52800000 d 19
  | .movTop d => 0xb27fcbe0+d
  | .movLow d => 0x92ffff00+d
  | .add d n m => reg 0x8b000000 d n m
  | .inc d n => rn 0x91000400 d n
  | .sub d n m => reg 0xcb000000 d n m
  | .mvn d n => reg 0xaa200000 d 31 n
  | .bic d n m => reg 0x8a200000 d n m
  | .lsl d n => rn 0xd37ff800 d n
  | .lsr d n k => reg 0xd340fc00 d n k
  | .left d n m => reg 0x8b000400 d n m
  | .right d n m k => reg 0x8b400000 d n m + k*1024
  | .mask d n => rn 0x9240c800 d n
  | .even d n => rn 0x927fc400 d n
  | .umaddl d n m a => reg 0x9ba00000 d n m + a*1024
  | .ubfiz d n k => rn 0xd37f0000 d n + (k-1)*1024
  | .ubfx d n => rn 0xd372c800 d n
  | .bfi d n => rn 0xb37fc400 d n

structure State where
  r : Nat → Nat
  mem : Nat → Nat

def put (s : State) (i v : Nat) := {s with r := fun j => if j = i then v else s.r j}
def store (s : State) (i v : Nat) := {s with mem := fun j => if j = i then v else s.mem j}
def addr (s : State) (n : Nat) := if n = 31 then 0 else s.r n

def atPair (s : State) (n i : Nat) :=
  if i < 64 then addr s n + i*8 else addr s n + i*8-1024

def insert (x y : Nat) := x/B*B + (y%2^50)*2 + x%2

def step (s : State) : Op → State
  | .ldp x y n i =>
    let p := atPair s n i
    put (put s x (s.mem p)) y (s.mem (p+8))
  | .stp x y n i =>
    let p := atPair s n i
    store (store s p (s.r x)) (p+8) (s.r y)
  | .ldr d n i => put s d (s.mem (addr s n+i))
  | .str d n i => store s (addr s n+i) (s.r d)
  | .ldur d n i => put s d (s.mem (addr s n-i))
  | .stur d n i => store s (addr s n-i) (s.r d)
  | .negImm d k => put s d (2^64-k)
  | .movk d => put s d (s.r d%2^48 + 15*2^48)
  | .mov19 d => put s d 19
  | .movTop d => put s d top
  | .movLow d => put s d (B-1)
  | .add d n m => put s d (plus (s.r n) (s.r m))
  | .inc d n => put s d (plus (s.r n) 1)
  | .sub d n m => put s d (minus (s.r n) (s.r m))
  | .mvn d n => put s d (2^64-1-s.r n)
  | .bic d n m => put s d (s.r n &&& (2^64-1-s.r m))
  | .lsl d n => put s d (twice (s.r n))
  | .lsr d n k => put s d (s.r n/2^k)
  | .left d n m => put s d (plus (s.r n) (twice (s.r m)))
  | .right d n m k => put s d (plus (s.r n) (s.r m/2^k))
  | .mask d n => put s d (s.r n%B)
  | .even d n => put s d (half (s.r n))
  | .umaddl d n m a => put s d (umadd (s.r n) (s.r m) (s.r a))
  | .ubfiz d n k => put s d (s.r n%2^k*2)
  | .ubfx d n => put s d (s.r n/2^50%2)
  | .bfi d n => put s d (insert (s.r d) (s.r n))

def run (s : State) (ops : List Op) := ops.foldl step s

def load (s : State) (i : Nat) : Limbs :=
  ⟨s.mem i,s.mem (i+8),s.mem (i+16),s.mem (i+24),s.mem (i+32)⟩

def balance : List Op := [
  .negImm 20 37,.movk 20]

def delta : List Op := [
  .ldp 8 9 31 12,.ldp 10 11 31 14,.ldr 12 31 128,.sub 8 20 8,
  .lsr 13 8 51,.movTop 14,.sub 9 13 9,.add 9 9 14,
  .lsr 13 9 51,.sub 10 13 10,.add 10 10 14,.lsr 13 10 51,
  .sub 11 13 11,.add 11 11 14,.lsr 13 11 51,.sub 12 13 12,
  .add 12 12 14,.mask 8 8,.lsr 13 12 51,.mov19 19,
  .umaddl 8 13 19 8,.mask 9 9,.right 9 9 8 51,.mask 8 8,
  .mask 13 9,.mask 10 10,.right 9 10 9 51,.mask 10 11,
  .stp 8 13 31 17,.mask 8 12,.stp 9 10 31 19,.str 8 31 168]

def unit : List Op := [
  .ldp 8 9 31 38,.inc 8 8,.ldp 10 11 31 40,.ldr 12 31 336,
  .right 9 9 8 51,.right 10 10 9 51,.right 11 11 10 51,.right 12 12 11 51,
  .mask 8 8,.lsr 13 12 51,.umaddl 8 13 19 8,.mask 9 9,
  .right 9 9 8 51,.mask 8 8,.mask 13 9,.mask 10 10,
  .right 9 10 9 51,.mask 10 11,.stp 8 13 31 22,.mask 8 12,
  .stp 9 10 31 24,.str 8 31 208]

def offset : List Op := [
  .ldp 8 9 31 7,.ldp 10 11 31 9,.ldr 12 31 88,.sub 8 20 8,
  .lsr 13 8 51,.movTop 14,.sub 9 13 9,.add 9 9 14,
  .lsr 13 9 51,.sub 10 13 10,.add 10 10 14,.lsr 13 10 51,
  .sub 11 13 11,.add 11 11 14,.lsr 13 11 51,.sub 12 13 12,
  .add 12 12 14,.mask 8 8,.lsr 13 12 51,.mov19 14,
  .umaddl 23 13 14 8,.mask 8 9,.right 22 8 23 51,.mask 19 23,
  .mask 26 22,.mask 8 10,.right 27 8 22 51,.mask 28 11,
  .stp 19 26 31 27,.mask 24 12,.stp 27 28 31 29,.str 24 31 248]

def packA : List Op := [
  .lsr 8 19 50,.lsr 9 26 50,.lsr 10 27 50,.left 10 10 28,
  .str 10 31 8,.lsr 10 10 51,.left 19 10 24,.ubfiz 10 23 50,
  .lsr 11 19 51,.mov19 12,.umaddl 23 11 12 10,.mov19 14,
  .bfi 8 22,.right 22 8 23 51,.bfi 9 27,.right 8 9 22 51,
  .str 8 31 0]

def twiceU : List Op := [
  .ldp 8 9 29 111,.ldp 10 11 29 113,.ldur 12 29 104,.lsl 8 8,
  .lsl 9 9,.right 9 9 8 51,.lsr 13 9 51,.left 10 13 10,
  .lsr 13 10 51,.left 11 13 11,.lsr 13 11 51,.left 12 13 12,
  .even 8 8,.lsr 13 12 51,.umaddl 8 13 14 8,.mask 9 9,
  .right 9 9 8 51,.mask 24 8,.str 25 31 16,.mask 25 9,
  .mask 8 10,.right 26 8 9 51,.mask 27 11,.mask 28 12]

def plusU : List Op := [
  .ldp 8 9 31 38,.add 8 8 24,.add 9 25 9,.ldp 10 11 31 40,
  .add 10 26 10,.add 11 11 27,.ldr 12 31 336,.add 12 12 28,
  .right 9 9 8 51,.right 10 10 9 51,.right 11 11 10 51,.right 12 12 11 51,
  .mask 8 8,.lsr 13 12 51,.mov19 14,.umaddl 8 13 14 8,
  .mask 9 9,.right 21 9 8 51,.mask 24 8,.mask 25 21,
  .mask 26 10,.mask 27 11,.mask 28 12]

def packB : List Op := [
  .ldp 15 8 31 0,.ubfiz 8 8 51,.ubfiz 9 19 51,.ubfx 10 23,
  .ubfx 11 22,.right 8 8 15 50,.right 9 9 8 51,.ubfiz 12 23 50,
  .lsr 13 9 51,.umaddl 12 13 14 12,.mov19 19,.bfi 10 22,
  .right 10 10 12 51,.mask 12 12,.mask 13 10,.bfi 11 15,
  .right 10 11 10 51,.mask 8 8,.stp 12 13 31 38,.mask 9 9,
  .stp 10 8 31 40,.str 9 31 336]

def subtract : List Op := [
  .ldp 8 9 29 106,.mvn 10 8,.add 11 20 24,.add 10 10 11,
  .sub 9 25 9,.right 9 9 10 51,.ldp 10 12 29 108,.sub 12 27 12,
  .movTop 13,.add 9 9 13,.right 14 26 21 51,.sub 10 14 10,
  .right 10 10 9 51,.add 10 10 13,.right 12 12 10 51,.ldur 14 29 144,
  .sub 14 28 14,.add 12 12 13,.right 14 14 12 51,.add 13 14 13,
  .movLow 14,.sub 8 8 11,.bic 8 14 8,.lsr 11 13 51,
  .umaddl 8 11 19 8,.mask 9 9,.right 9 9 8 51,.mask 8 8,
  .mask 11 9,.mask 10 10,.right 9 10 9 51,.mask 10 12,
  .mask 12 13,.stp 8 11 29 101,.stp 9 10 29 103,.stur 12 29 184]

def twiceRoot : List Op := [
  .ldp 9 8 31 3,.lsl 8 8,.lsl 9 9,.right 9 9 8 51,
  .lsr 10 9 51,.ldp 11 12 31 5,.left 10 10 11,.lsr 11 10 51,
  .left 11 11 12,.lsr 12 11 51,.ldr 13 31 16,.left 12 12 13,
  .even 8 8,.lsr 13 12 51,.umaddl 8 13 19 8,.mask 9 9,
  .right 9 9 8 51,.mask 8 8,.mask 13 9,.mask 10 10,
  .right 9 10 9 51,.mask 10 11,.stp 8 13 31 38,.mask 8 12,
  .stp 9 10 31 40,.str 8 31 336]

def negation : List Op := [
  .negImm 8 38,.movk 8,.ldp 9 10 20 0,.sub 8 8 9,
  .ldp 9 11 20 2,.ldr 12 20 32,.lsr 13 8 51,.movTop 14,
  .sub 10 13 10,.add 10 10 14,.lsr 13 10 51,.sub 9 13 9,
  .add 9 9 14,.lsr 13 9 51,.sub 11 13 11,.add 11 11 14,
  .lsr 13 11 51,.sub 12 13 12,.add 12 12 14,.mask 8 8,
  .lsr 13 12 51,.mov19 14,.umaddl 8 13 14 8,.mask 10 10,
  .right 10 10 8 51,.mask 8 8,.mask 13 10,.mask 9 9,
  .right 9 9 10 51,.mask 10 11,.stp 8 13 31 10,.mask 8 12,
  .stp 9 10 31 12,.str 8 31 112]

def twiceE : List Op := [
  .ldp 8 9 2 0,.lsl 8 8,.lsl 9 9,.ldp 10 11 2 2,
  .ldr 12 2 32,.right 9 9 8 51,.lsr 13 9 51,.left 10 13 10,
  .lsr 13 10 51,.left 11 13 11,.lsr 13 11 51,.left 12 13 12,
  .even 8 8,.lsr 13 12 51,.mov19 22,.umaddl 8 13 22 8,
  .mask 9 9,.right 9 9 8 51,.mask 8 8,.mask 13 9,
  .mask 10 10,.right 9 10 9 51,.mask 10 11,.stp 8 13 29 112,
  .mask 8 12,.stp 9 10 29 114,.stur 8 29 96]

def addition : List Op := [
  .ldp 8 9 21 0,.ldp 10 11 31 10,.add 8 10 8,.add 9 11 9,
  .ldp 10 11 21 2,.ldp 12 13 31 12,.add 10 12 10,.add 11 13 11,
  .ldr 12 21 32,.ldr 13 31 112,.add 12 13 12,.right 9 9 8 51,
  .right 10 10 9 51,.right 11 11 10 51,.right 12 12 11 51,.mask 8 8,
  .lsr 13 12 51,.umaddl 8 13 22 8,.mask 9 9,.right 9 9 8 51,
  .mask 8 8,.mask 13 9,.mask 10 10,.right 9 10 9 51,
  .mask 10 11,.stp 8 13 31 15,.mask 8 12,.stp 9 10 31 17,
  .str 8 31 152]

def difference : List Op := [
  .negImm 8 38,.movk 8,.ldp 9 10 31 5,.ldp 11 12 31 10,
  .sub 9 9 11,.add 8 9 8,.sub 9 10 12,.right 9 9 8 51,
  .ldp 10 11 31 7,.ldp 12 13 31 12,.sub 10 10 12,.movTop 12,
  .add 9 9 12,.right 10 10 9 51,.sub 11 11 13,.add 10 10 12,
  .right 11 11 10 51,.ldr 13 31 72,.ldr 14 31 112,.sub 13 13 14,
  .add 11 11 12,.right 13 13 11 51,.add 12 13 12,.mask 8 8,
  .lsr 13 12 51,.umaddl 8 13 22 8,.mask 9 9,.right 9 9 8 51,
  .mask 8 8,.mask 13 9,.mask 10 10,.right 9 10 9 51,
  .mask 10 11,.stp 8 13 31 0,.mask 8 12,.stp 9 10 31 2,
  .str 8 31 32]

def slice (ws : List Nat) (first last : Nat) (ops : List Op) :=
  (ws.drop first).take (last+1-first) = ops.map encode

def Linked : Prop :=
  slice GuardText.strict 12 13 balance ∧
  slice GuardText.strict 28 59 delta ∧
  slice GuardText.strict 65 86 unit ∧
  slice GuardText.strict 119 150 offset ∧
  slice GuardText.strict 190 206 packA ∧
  slice GuardText.strict 207 230 twiceU ∧
  slice GuardText.strict 245 267 plusU ∧
  slice GuardText.strict 268 289 packB ∧
  slice GuardText.strict 294 329 subtract ∧
  slice GuardText.strict 330 355 twiceRoot ∧
  slice GuardText.root 40 73 negation ∧
  slice GuardText.preimage 9 35 twiceE ∧
  slice GuardText.preimage 40 68 addition ∧
  slice GuardText.preimage 82 118 difference

theorem sites : Linked := by unfold Linked slice; decide +kernel

end Fastpq.Security.GuardInlineOps
