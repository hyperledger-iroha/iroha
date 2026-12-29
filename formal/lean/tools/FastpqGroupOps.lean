import FastpqGroupReduce
import FastpqGroupLinear
import FastpqGroupSquare
import FastpqGroupProduct

/-! Straight-line AArch64 field operations in edwards25519_scalarmuldouble.
The two input fields give the contents of the source pairs at LDP. The
output records both STPs. All loads precede both stores. No field macro
changes a base register. Only the carry bit of NZCV is read. -/
namespace Fastpq.Security.GroupOps
open GroupScan (Field unpack)
open WideLimbs (mul umulh adcs sbcs)
set_option maxRecDepth 16384
set_option maxHeartbeats 2200000

structure Address where
  base : Nat
  offset : Nat

structure Args where
  dst : Address
  left : Address
  right : Address

inductive Op where
  | load (d e : Nat) (right high : Bool)
  | store (d e : Nat) (high : Bool)
  | mov (d k : Nat)
  | movk (d k shift : Nat)
  | addsI (d n k : Nat)
  | adds (d n m : Nat)
  | adcs (d n m : Nat)
  | adc (d n m : Nat)
  | subs (d n m : Nat)
  | sbcs (d n m : Nat)
  | sbc (d n m : Nat)
  | mul (d n m : Nat)
  | umulh (d n m : Nat)
  | madd (d n m a : Nat)
  | cmn (n m : Nat)
  | cset (d : Nat)
  | hs (d n m : Nat)
  | lo (d n m : Nat)
  | mask (d n : Nat)
  | top (d n : Nat)

def pair (opcode d e : Nat) (p : Address) (high : Bool) :=
  opcode + (p.offset/8 + (if high then 2 else 0))*32768 + e*1024 + p.base*32 + d

def reg (opcode d n m : Nat) := opcode + m*65536 + n*32 + d

def word (p : Args) : Op → Nat
  | .load d e r h => pair 0xa9400000 d e (if r then p.right else p.left) h
  | .store d e h => pair 0xa9000000 d e p.dst h
  | .mov d k => 0xd2800000 + k*32 + d
  | .movk d k s => 0xf2800000 + s/16*2^21 + k*32 + d
  | .addsI d n k => 0xb1000000 + k*1024 + n*32 + d
  | .adds d n m => reg 0xab000000 d n m
  | .adcs d n m => reg 0xba000000 d n m
  | .adc d n m => reg 0x9a000000 d n m
  | .subs d n m => reg 0xeb000000 d n m
  | .sbcs d n m => reg 0xfa000000 d n m
  | .sbc d n m => reg 0xda000000 d n m
  | .mul d n m => reg 0x9b007c00 d n m
  | .umulh d n m => reg 0x9bc07c00 d n m
  | .madd d n m a => reg 0x9b000000 d n m + 1024*a
  | .cmn n m => reg 0xab000000 31 n m
  | .cset d => 0x9a9f37e0+d
  | .hs d n m => reg 0x9a802000 d n m
  | .lo d n m => reg 0x9a803000 d n m
  | .mask d n => 0x9240f800 + n*32+d
  | .top d n => 0xb2410000 + n*32+d

structure State where
  r : Nat → Nat
  c : Nat
  out : Field

def read (s : State) (n : Nat) := if n = 31 then 0 else s.r n
def put (s : State) (d v : Nat) : State :=
  { s with r := fun i => if i = d then v else s.r i }
def flags (s : State) (d : Nat) (v : Nat × Nat) : State :=
  { put s d v.1 with c := v.2 }

/-- ORR with bit 63 set depends only on the other 63 bits. -/
def setTop (x : Nat) := GroupFold.low63 x ||| 2^63

theorem setTop_eq (x : Nat) (hx : x < 2^64) : setTop x = x ||| 2^63 :=
  GroupReduce.overwrite x hx

/-- Parameterizing limb operations keeps the register-flow proof independent
of the cost of reducing arithmetic on open terms. -/
structure ALU where
  add : Nat → Nat → Nat → Nat × Nat
  sub : Nat → Nat → Nat → Nat × Nat
  mul : Nat → Nat → Nat
  high : Nat → Nat → Nat
  mask : Nat → Nat

def arm : ALU := ⟨adcs,sbcs,mul,umulh,GroupFold.low63⟩

def stepWith (u : ALU) (a b : Field) (s : State) : Op → State
  | .load d e right high =>
    let x := if right then b else a
    let t := if high then x.2 else x.1
    put (put s d t.1) e t.2
  | .store d e high =>
    let t := (read s d,read s e)
    { s with out := if high then (s.out.1,t) else (t,s.out.2) }
  | .mov d k => put s d k
  | .movk d k shift => put s d ((read s d &&& (2^64-1-65535*2^shift)) ||| (k*2^shift))
  | .addsI d n k => flags s d (u.add (read s n) k 0)
  | .adds d n m => flags s d (u.add (read s n) (read s m) 0)
  | .adcs d n m => flags s d (u.add (read s n) (read s m) s.c)
  | .adc d n m => put s d (u.add (read s n) (read s m) s.c).1
  | .subs d n m => flags s d (u.sub (read s n) (read s m) 1)
  | .sbcs d n m => flags s d (u.sub (read s n) (read s m) s.c)
  | .sbc d n m => put s d (u.sub (read s n) (read s m) s.c).1
  | .mul d n m => put s d (u.mul (read s n) (read s m))
  | .umulh d n m => put s d (u.high (read s n) (read s m))
  | .madd d n m k => put s d ((read s n*read s m+read s k)%2^64)
  | .cmn n m => { s with c := (u.add (read s n) (read s m) 0).2 }
  | .cset d => put s d s.c
  | .hs d n m => put s d (if s.c = 0 then read s m else read s n)
  | .lo d n m => put s d (if s.c = 0 then read s n else read s m)
  | .mask d n => put s d (u.mask (read s n))
  | .top d n => put s d (u.mask (read s n) ||| 2^63)

def step := stepWith arm

def run (code : List Op) (s : State) (a b : Field) := (code.foldl (step a b) s).out

end Fastpq.Security.GroupOps
