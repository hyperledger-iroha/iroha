import FastpqGuardText
import FastpqInvCode
import FastpqFiatPoint

/-! The 105 words of the arm64 field serializer. The first stores
emit bytes 1–5. Byte zero follows the carry into X12. Four BFI
instructions handle the bytes that cross limb boundaries. -/
namespace Fastpq.Security.GuardPackOps
open NoritoProof (Bytes)
open StrictField (B Limbs)
set_option maxRecDepth 32768
set_option maxHeartbeats 1800000

inductive Op where
  | mov19
  | movk (d imm : Nat)
  | movSub
  | movNeg
  | ldp (d e off : Nat)
  | ldr (d off : Nat)
  | add (d n m : Nat)
  | mask (d n : Nat)
  | bits (d n m : Nat)
  | neg (d n : Nat)
  | sub (d n m : Nat)
  | sign (d n : Nat)
  | lsr (d n k : Nat)
  | strb (d off : Nat)
  | shifted (d n m : Nat)
  | bfi (d n k : Nat)
  | last
  | ret

def encode : Op → Nat
  | .mov19 => InvCode.movz 8 19 0
  | .movk d imm => 0xf2e00000+32*imm+d
  | .movSub => 0xb24d37ea
  | .movNeg => 0x92800000+32*18+10
  | .ldp d e off => InvCode.ldp d e 1 off
  | .ldr d off => InvCode.imm 0xf9400000 d 1 (off/8)
  | .add d n m => InvCode.add d n m
  | .mask d n => InvCode.mask 0x92400000 d n 0 51
  | .bits d n m => InvCode.bits d n m
  | .neg d n => InvCode.shift 0xcb400000 d 31 n 51
  | .sub d n m => InvCode.reg 0xcb200000 d n m
  | .sign d n => InvCode.sbfx d n 51 8
  | .lsr d n k => InvCode.shift 0xd3400000 d n k 63
  | .strb d off => InvCode.imm 0x39000000 d 0 off
  | .shifted d n m => InvCode.shift 0x8b400000 d n m 51
  | .bfi d n k => InvCode.mask 0x33000000 d n (32-k) (32-k)
  | .last => InvCode.shift 0xd3400000 8 8 44 50
  | .ret => 0xd65f03c0

def code : List Op := [
  .mov19,.movk 8 65528,.ldp 9 10 0,.add 8 9 8,.mask 9 8,
  .neg 8 8,.sub 8 10 8,.movSub,.add 8 8 10,.neg 11 8,
  .ldp 12 13 16,.sub 11 12 11,.mask 8 8,.add 11 11 10,.neg 12 11,
  .mask 14 11,.sub 11 13 12,.add 11 11 10,.mask 13 11,.neg 11 11,
  .ldr 12 32,.sub 11 12 11,.add 15 11 10,.sign 16 15,.movNeg,
  .movk 10 7,.bits 10 16 10,.add 11 10 9,.mask 9 16,.add 12 9 8,
  .add 10 9 14,.add 9 9 13,.add 8 16 15,.lsr 13 11 8,.strb 13 1,
  .lsr 13 11 16,.strb 13 2,.lsr 13 11 24,.strb 13 3,.lsr 13 11 32,
  .strb 13 4,.lsr 13 11 40,.strb 13 5,.shifted 12 12 11,.strb 11 0,
  .lsr 11 11 48,.bfi 11 12 3,.strb 11 6,.lsr 11 12 5,.strb 11 7,
  .lsr 11 12 13,.strb 11 8,.lsr 11 12 21,.strb 11 9,.lsr 11 12 29,
  .strb 11 10,.lsr 11 12 37,.strb 11 11,.shifted 10 10 12,.lsr 11 12 45,
  .bfi 11 10 6,.strb 11 12,.lsr 11 10 2,.strb 11 13,.lsr 11 10 10,
  .strb 11 14,.lsr 11 10 18,.strb 11 15,.lsr 11 10 26,.strb 11 16,
  .lsr 11 10 34,.strb 11 17,.lsr 11 10 42,.strb 11 18,.shifted 9 9 10,
  .lsr 10 10 50,.bfi 10 9 1,.strb 10 19,.lsr 10 9 7,.strb 10 20,
  .lsr 10 9 15,.strb 10 21,.lsr 10 9 23,.strb 10 22,.lsr 10 9 31,
  .strb 10 23,.lsr 10 9 39,.strb 10 24,.shifted 8 8 9,.lsr 9 9 47,
  .bfi 9 8 4,.strb 9 25,.lsr 9 8 4,.strb 9 26,.lsr 9 8 12,
  .strb 9 27,.lsr 9 8 20,.strb 9 28,.lsr 9 8 28,.strb 9 29,
  .lsr 9 8 36,.strb 9 30,.last,.strb 8 31,.ret]

def Linked : Prop :=
  GuardText.toBytes = code.map encode ∧ code.length = 105 ∧
  (code.filterMap fun op => match op with | .strb _ p => some p | _ => none) =
    [1,2,3,4,5,0] ++ (List.range 26).map (6+·)

theorem sites : Linked := by unfold Linked; decide +kernel

structure ALU where
  add : Nat → Nat → Nat
  neg : Nat → Nat
  sub : Nat → Nat → Nat
  sign : Nat → Nat
  mask : Nat → Nat
  bits : Nat → Nat → Nat
  lsr : Nat → Nat → Nat
  bfi : Nat → Nat → Nat → Nat
  last : Nat → Nat

def arm : ALU :=
  ⟨fun x y => (x+y)%2^64,
   fun x => (2^64-x/B)%2^64,
   fun x y => (x+2^64-y%256)%2^64,
   fun x => let t := x/B%256; if t < 128 then t else 2^64-256+t,
   fun x => x%B,
   fun x y => x &&& y,
   fun x k => x/2^k,
   fun x y k => (x%2^k + y*2^k)%2^32,
   fun x => x/2^44%128⟩

structure CPU where
  r : Nat → Nat
  out : Nat → Nat

def put (s : CPU) (d v : Nat) := {s with r := fun i => if i = d then v else s.r i}
def limb (x : Limbs) : Nat → Nat
  | 0 => x.a
  | 8 => x.b
  | 16 => x.c
  | 24 => x.d
  | _ => x.e

def step (u : ALU) (x : Limbs) (s : CPU) : Op → CPU
  | .mov19 => put s 8 19
  | .movk d imm => put s d (s.r d%2^48+imm*2^48)
  | .movSub => put s 10 (2^64-B+1)
  | .movNeg => put s 10 (2^64-19)
  | .ldp a b off => put (put s a (limb x off)) b (limb x (off+8))
  | .ldr d off => put s d (limb x off)
  | .add d n m => put s d (u.add (s.r n) (s.r m))
  | .mask d n => put s d (u.mask (s.r n))
  | .bits d n m => put s d (u.bits (s.r n) (s.r m))
  | .neg d n => put s d (u.neg (s.r n))
  | .sub d n m => put s d (u.sub (s.r n) (s.r m))
  | .sign d n => put s d (u.sign (s.r n))
  | .lsr d n k => put s d (u.lsr (s.r n) k)
  | .strb d off => {s with out := fun i => if i = off then s.r d else s.out i}
  | .shifted d n m => put s d (u.add (s.r n) (u.lsr (s.r m) 51))
  | .bfi d n k => put s d (u.bfi (s.r d) (s.r n) k)
  | .last => put s 8 (u.last (s.r 8))
  | .ret => s

def execute (u : ALU) (x : Limbs) (s : CPU) := code.foldl (step u x) s

def output (s : CPU) : Bytes := (List.range 32).map fun i => (s.out i).toUInt8

def subA : Nat := 19%2^48+65528*2^48
def maskA : Nat := (2^64-19)%2^48+7*2^48

theorem constants : subA = 2^64-B+19 ∧ maskA = B-19 := by decide

def minus (u : ALU) (x : Limbs) : Limbs :=
  let a := u.add x.a subA
  let b := u.add (u.sub x.b (u.neg a)) (2^64-B+1)
  let c := u.add (u.sub x.c (u.neg b)) (2^64-B+1)
  let d := u.add (u.sub x.d (u.neg c)) (2^64-B+1)
  let e := u.add (u.sub x.e (u.neg d)) (2^64-B+1)
  ⟨u.mask a,u.mask b,u.mask c,u.mask d,e⟩

def restore (u : ALU) (x : Limbs) : Limbs :=
  let sign := u.sign x.e
  let term := u.mask sign
  let a := u.add (u.bits sign maskA) x.a
  let b := u.add (u.add term x.b) (u.lsr a 51)
  let c := u.add (u.add term x.c) (u.lsr b 51)
  let d := u.add (u.add term x.d) (u.lsr c 51)
  let e := u.add (u.add sign x.e) (u.lsr d 51)
  ⟨a,b,c,d,e⟩

def emit (u : ALU) (x : Limbs) : Bytes :=
  let f := u.lsr
  let w := [x.a,f x.a 8,f x.a 16,f x.a 24,f x.a 32,f x.a 40,
    u.bfi (f x.a 48) x.b 3,f x.b 5,f x.b 13,f x.b 21,f x.b 29,f x.b 37,
    u.bfi (f x.b 45) x.c 6,f x.c 2,f x.c 10,f x.c 18,f x.c 26,f x.c 34,f x.c 42,
    u.bfi (f x.c 50) x.d 1,f x.d 7,f x.d 15,f x.d 23,f x.d 31,f x.d 39,
    u.bfi (f x.d 47) x.e 4,f x.e 4,f x.e 12,f x.e 20,f x.e 28,f x.e 36,u.last x.e]
  w.map Nat.toUInt8

theorem executed (u : ALU) (x : Limbs) (s : CPU) :
    output (execute u x s) = emit u (restore u (minus u x)) := by rfl

end Fastpq.Security.GuardPackOps
