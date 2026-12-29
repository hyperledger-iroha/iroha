import FastpqKeyText
import FastpqInvCode
import FastpqGroupLinear
import FastpqGroupRecode

/-! Last two tests in the linked Ed25519 key decoder. The same 56
operations generate the checked instruction words and update registers,
the Z and carry flags, the four stack slots and the X19 destination.
Only Z is live after CMP and CCMP, and only C after SUBS and SBCS. -/
namespace Fastpq.Security.KeySignOps
open GroupScan (Field)
open WideLimbs (sbcs)
set_option maxRecDepth 32768
set_option maxHeartbeats 3000000

inductive Op where
  | ldp (a b p : Nat)
  | stp (a b p : Nat)
  | out (a b p : Nat)
  | clearBit (d n : Nat)
  | lowBit (d n : Nat)
  | flipLow63 (d n : Nat)
  | orr (d n m : Nat)
  | eor (d n m : Nat)
  | add (d n k : Nat)
  | cmp (n : Nat)
  | ccmp (n : Nat)
  | cset (d : Nat)
  | csel (d n m : Nat)
  | movn (d k shift : Nat)
  | subs (d n m : Nat)
  | sbcs (d n m : Nat)
  | sbc (d n m : Nat)
  | mov (d n : Nat)

def encode : Op → Nat
  | .ldp a b p => InvCode.ldp a b 31 p
  | .stp a b p => InvCode.stp a b 31 p
  | .out a b p => InvCode.stp a b 19 p
  | .clearBit d n => InvCode.mask 0x92400000 d n 63 63
  | .lowBit d n => InvCode.mask 0x92400000 d n 0 1
  | .flipLow63 d n => InvCode.mask 0xd2400000 d n 0 63
  | .orr d n m => InvCode.reg 0xaa000000 d n m
  | .eor d n m => InvCode.eor d n m
  | .add d n k => InvCode.imm 0x91000000 d n k
  | .cmp n => InvCode.reg 0xeb000000 31 n 31
  | .ccmp n => InvCode.cond 0xfa400000 4 n 31 1
  | .cset d => InvCode.cond 0x9a800400 d 31 31 0
  | .csel d n m => InvCode.csel d n m 0
  | .movn d k s => 0x92800000 + d + 32*k + (s/16)*2^21
  | .subs d n m => InvCode.reg 0xeb000000 d n m
  | .sbcs d n m => InvCode.reg 0xfa000000 d n m
  | .sbc d n m => InvCode.reg 0xda000000 d n m
  | .mov d n => InvCode.mov d n

def tests : List Op := [
  .ldp 0 1 128,.ldp 2 3 144,.clearBit 4 0,.orr 4 4 1,.orr 5 2 3,.orr 4 4 5,
  .add 0 0 20,.add 1 1 1,.orr 0 0 1,.add 2 2 1,.flipLow63 3 3,.orr 2 2 3,.orr 0 0 2,
  .cmp 4,.ldp 10 11 32,.ldp 14 15 64,.csel 10 10 14,.csel 11 11 15,
  .ldp 12 13 48,.ldp 16 17 80,.csel 12 12 16,.csel 13 13 17,
  .stp 10 11 32,.stp 12 13 48,.ccmp 0,.cset 0,.orr 21 21 0]

def adjust : List Op := [
  .ldp 0 1 32,.ldp 2 3 48,.movn 4 18 0,.subs 4 4 0,.movn 6 0 0,.sbcs 5 6 1,
  .sbcs 6 6 2,.movn 7 32768 48,.sbc 7 7 3,.lowBit 9 0,.eor 20 9 20,
  .orr 8 0 1,.orr 9 2 3,.orr 8 8 9,.orr 10 21 20,.cmp 8,.csel 21 10 21,.ccmp 20,
  .csel 0 0 4,.csel 1 1 5,.csel 2 2 6,.csel 3 3 7,.ldp 8 9 0,.ldp 10 11 16,
  .out 0 1 0,.out 2 3 16,.out 8 9 32,.out 10 11 48,.mov 0 21]

def code := tests ++ adjust

def Linked : Prop :=
  (KeyText.text.drop 261).take 56 = code.map encode ∧ code.length = 56

theorem sites : Linked := ⟨rfl,rfl⟩

abbrev Bank := Nat → Nat

structure CPU where
  r : Bank
  sp : Bank
  dst : Bank
  carry : Nat
  z : Bool

def put (m : Bank) (i x : Nat) : Bank := fun j => if j = i then x else m j
def reg (s : CPU) (i x : Nat) : CPU := { s with r := put s.r i x }
def pair (m : Bank) (p x y : Nat) : Bank := put (put m p x) (p+8) y
def flag (s : CPU) (d : Nat) (v : Nat × Nat) : CPU :=
  { reg s d v.1 with carry := v.2 }

def step (s : CPU) : Op → CPU
  | .ldp a b p => reg (reg s a (s.sp p)) b (s.sp (p+8))
  | .stp a b p => { s with sp := pair s.sp p (s.r a) (s.r b) }
  | .out a b p => { s with dst := pair s.dst p (s.r a) (s.r b) }
  | .clearBit d n => reg s d (s.r n &&& (2^64-2))
  | .lowBit d n => reg s d (s.r n &&& 1)
  | .flipLow63 d n => reg s d (s.r n ^^^ (2^63-1))
  | .orr d n m => reg s d (s.r n ||| s.r m)
  | .eor d n m => reg s d (s.r n ^^^ s.r m)
  | .add d n k => reg s d ((s.r n+k)%2^64)
  | .cmp n => { s with z := decide (s.r n = 0) }
  | .ccmp n => { s with z := if s.z then true else decide (s.r n = 0) }
  | .cset d => reg s d (!s.z).toNat
  | .csel d n m => reg s d (if s.z then s.r n else s.r m)
  | .movn d k shift => reg s d (2^64-1-k*2^shift)
  | .subs d n m => flag s d (sbcs (s.r n) (s.r m) 1)
  | .sbcs d n m => flag s d (sbcs (s.r n) (s.r m) s.carry)
  | .sbc d n m => reg s d (sbcs (s.r n) (s.r m) s.carry).1
  | .mov d n => reg s d (s.r n)

def load (m : Bank) (p : Nat) : Field := ((m p,m (p+8)),(m (p+16),m (p+24)))
def store (m : Bank) (p : Nat) (x : Field) :=
  pair (pair m p x.1.1 x.1.2) (p+16) x.2.1 x.2.2

def start (s : CPU) (bad : Bool) (b : Nat) (t x alt y : Field) : CPU :=
  { s with r := put (put s.r 20 b) 21 bad.toNat
           sp := store (store (store (store s.sp 0 y) 32 x) 64 alt) 128 t }

def run (s : CPU) := code.foldl step s

/-- X0, X and Y after the four final STP instructions and the MOV. -/
def observe (s : CPU) := (s.r 0, load s.dst 0, load s.dst 32)

def unit (t : Field) :=
  decide (((t.1.1 &&& (2^64-2)) ||| t.1.2) ||| (t.2.1 ||| t.2.2) = 0)

def minus (t : Field) :=
  decide ((((t.1.1+20)%2^64) ||| ((t.1.2+1)%2^64)) |||
    (((t.2.1+1)%2^64) ||| (t.2.2 ^^^ (2^63-1))) = 0)

def zero (x : Field) := decide ((x.1.1 ||| x.1.2) ||| (x.2.1 ||| x.2.2) = 0)
def mismatch (x : Field) (b : Nat) := (x.1.1 &&& 1) ^^^ b

def select (z : Bool) (a b : Field) : Field :=
  ((if z then a.1.1 else b.1.1, if z then a.1.2 else b.1.2),
   (if z then a.2.1 else b.2.1, if z then a.2.2 else b.2.2))

def modulus : Field := ((2^64-19,2^64-1),(2^64-1,2^63-1))

def corrected (status b : Nat) (r : Field) : Nat × Field :=
  let delta := mismatch r b
  let z := zero r
  (if z then status ||| delta else status,
    select (if z then true else decide (delta = 0)) r (GroupLinear.diff modulus r).1)

def applySign (bad : Bool) (b : Nat) (t x alt : Field) : Nat × Field :=
  let ok := unit t
  let status := bad.toNat ||| (!(if ok then true else minus t)).toNat
  corrected status b (select ok x alt)

theorem executed (s : CPU) (bad : Bool) (b : Nat) (t x alt y : Field) :
    let r := applySign bad b t x alt
    observe (run (start s bad b t x alt y)) = (r.1,r.2,y) := by
  rfl

end Fastpq.Security.KeySignOps
