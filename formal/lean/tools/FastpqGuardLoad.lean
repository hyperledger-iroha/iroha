import FastpqGuardText
import FastpqInvCode
import FastpqFiatPoint

/-! Arm64 field input. The same schedule generates words 0–54 of
fiat_25519_from_bytes and threads the integer registers through the
three stores to X8. The unaligned word at byte 22 supplies bits to
both of the final two limbs. -/
namespace Fastpq.Security.GuardLoad
open NoritoProof (Bytes)
open DecoderRefinement (little)
open StrictField (Limbs)
set_option maxRecDepth 24576
set_option maxHeartbeats 2200000

inductive Op where
  | byte (d p : Nat)
  | word (d p : Nat)
  | mask (d n w : Nat)
  | lsl (d n k : Nat)
  | bfi (d n k w : Nat)
  | ubfiz (d n k w : Nat)
  | orl (d n m k : Nat)
  | orr (d n m k : Nat)
  | stp (a b off : Nat)
  | str (a off : Nat)
  | ret

def encode : Op → Nat
  | .byte d p => InvCode.imm 0x39400000 d 0 p
  | .word d p => if p%4 = 0 then InvCode.imm 0xb9400000 d 0 (p/4)
                 else InvCode.rn 0xb8400000 d 0 + 4096*p
  | .mask d n w => InvCode.mask 0x12000000 d n 0 w
  | .lsl d n k => InvCode.mask 0xd3400000 d n (64-k) (64-k)
  | .bfi d n k w => InvCode.mask 0xb3400000 d n (64-k) w
  | .ubfiz d n k w => InvCode.mask 0xd3400000 d n (64-k) w
  | .orl d n m k => InvCode.shift 0xaa000000 d n m k
  | .orr d n m k => InvCode.shift 0xaa400000 d n m k
  | .stp a b off => InvCode.stp a b 8 off
  | .str a off => InvCode.imm 0xf9000000 a 8 (off/8)
  | .ret => 0xd65f03c0

def code : List Op := [
  .byte 9 31,.mask 9 9 7,.lsl 9 9 44,.byte 10 5,.lsl 10 10 40,
  .byte 11 6,.bfi 10 11 48 3,.byte 12 4,.word 13 0,.orl 10 10 13 0,
  .orl 10 10 12 32,.byte 12 12,.ubfiz 13 12 45 6,.byte 14 30,.byte 15 11,
  .orl 13 13 15 37,.byte 15 29,.byte 16 10,.orl 13 13 16 29,.byte 16 28,
  .byte 17 9,.orl 13 13 17 21,.byte 17 27,.byte 1 8,.orl 13 13 1 13,
  .byte 1 26,.byte 2 7,.orl 13 13 2 5,.word 2 22,.byte 3 21,
  .orr 11 13 11 3,.word 13 16,.ubfiz 4 13 26 25,.byte 5 20,.byte 6 15,
  .byte 7 14,.byte 0 13,.orl 4 4 6 18,.orl 4 4 7 10,.orl 0 4 0 2,
  .orr 12 0 12 6,.ubfiz 0 2 23 28,.orl 0 0 3 15,.orl 0 0 5 7,.orr 13 0 13 25,
  .orl 9 9 14 36,.orl 9 9 15 28,.orl 9 9 16 20,.orl 9 9 17 12,.stp 10 11 0,
  .orl 9 9 1 4,.stp 12 13 16,.orr 9 9 2 28,.str 9 32,.ret]

/-- A load may read X0 before replacing W0. No subsequent load may
use the old pointer. The destination register X8 remains live. -/
def live (source : Bool) : List Op → Bool
  | [] => true
  | .byte d p :: t => source && p < 32 && d != 8 && live (d != 0) t
  | .word d p :: t => source && p+4 ≤ 32 && d != 8 && live (d != 0) t
  | .mask d _ _ :: t | .lsl d _ _ :: t | .bfi d _ _ _ :: t | .ubfiz d _ _ _ :: t
  | .orl d _ _ _ :: t | .orr d _ _ _ :: t => d != 8 && live (source && d != 0) t
  | .stp .. :: t | .str .. :: t => live false t
  | .ret :: t => t.isEmpty

def Linked : Prop :=
  GuardText.fromBytes.take 55 = code.map encode ∧ code.length = 55 ∧ live true code = true

theorem sites : Linked := ⟨rfl,rfl,rfl⟩

abbrev Bank := Nat → Nat
structure CPU where
  r : Bank
  out : Bank

def put (r : Bank) (d v : Nat) := fun i => if i = d then v else r i
def reg (s : CPU) (d v : Nat) := {s with r := put s.r d v}
def byte (key : Bytes) (p : Nat) := (key[p]?.getD 0).toNat
def word (key : Bytes) (p : Nat) := little ((key.drop p).take 4)
def low (x w : Nat) := x &&& (2^w-1)
def left (x k : Nat) := (x <<< k)%2^64
def insert (old x k w : Nat) :=
  (old/2^(k+w))*2^(k+w) + left (low x w) k + low old k
def orl (x y k : Nat) := x ||| left y k
def orr (x y k : Nat) := x ||| (y >>> k)

def step (key : Bytes) (s : CPU) : Op → CPU
  | .byte d p => reg s d (byte key p)
  | .word d p => reg s d (word key p)
  | .mask d n w => reg s d (low (s.r n) w)
  | .lsl d n k => reg s d (left (s.r n) k)
  | .bfi d n k w => reg s d (insert (s.r d) (s.r n) k w)
  | .ubfiz d n k w => reg s d (left (low (s.r n) w) k)
  | .orl d n m k => reg s d (orl (s.r n) (s.r m) k)
  | .orr d n m k => reg s d (orr (s.r n) (s.r m) k)
  | .stp a b off => {s with out := put (put s.out off (s.r a)) (off+8) (s.r b)}
  | .str a off => {s with out := put s.out off (s.r a)}
  | .ret => s

def execute (key : Bytes) (s : CPU) : Limbs :=
  let t := (code.foldl (step key) s).out
  ⟨t 0,t 8,t 16,t 24,t 32⟩

def first (w a b c : Nat) := orl (orl (insert (left b 40) c 48 3) w 0) a 32

def second (r a b c d e f : Nat) :=
  let x := orl (left (low f 6) 45) e 37
  orr (orl (orl (orl (orl x d 29) c 21) b 13) a 5) r 3

def third (r a b c w : Nat) :=
  orr (orl (orl (orl (left (low w 25) 26) c 18) b 10) a 2) r 6

def fourth (r a b w : Nat) :=
  orr (orl (orl (left (low w 28) 23) b 15) a 7) r 25

def fifth (r a b c d e f : Nat) :=
  let x := orl (left (low f 7) 44) e 36
  orr (orl (orl (orl (orl x d 28) c 20) b 12) a 4) r 28

def limbs (key : Bytes) : Limbs :=
  let b := byte key
  let w := word key
  ⟨first (w 0) (b 4) (b 5) (b 6),
   second (b 6) (b 7) (b 8) (b 9) (b 10) (b 11) (b 12),
   third (b 12) (b 13) (b 14) (b 15) (w 16),
   fourth (w 16) (b 20) (b 21) (w 22),
   fifth (w 22) (b 26) (b 27) (b 28) (b 29) (b 30) (b 31)⟩

theorem executed (key : Bytes) (s : CPU) : execute key s = limbs key := by
  simp [execute,code,step,reg,put,limbs,first,second,third,fourth,fifth]

end Fastpq.Security.GuardLoad
