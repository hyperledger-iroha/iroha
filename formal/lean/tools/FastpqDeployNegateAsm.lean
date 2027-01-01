import FastpqDeployScalarService

/-! Instruction operands and the block language of EdwardsPoint::negate
in the pinned optimized MIR. Register 31 in arithmetic denotes XZR.
The two memory operands use nonnegative byte offsets. -/
namespace Fastpq.Security.DeployNegate

inductive Op where
  | live (i : Nat)
  | dead (i : Nat)
  | field (dst src len : Nat)
  | borrow (dst src : Nat) (w : Bool)
  | unsize (dst src : Nat) (w asCast : Bool)
  | raw (dst src : Nat) (w : Bool)
  | cast (dst src : Nat) (w : Bool)
  | slice (dst src len : Nat) (w : Bool)
  | castArray (dst src len : Nat)
  | reborrow (dst src : Nat) (w : Bool)
  | ok (dst src : Nat)
  | fill (dst value len : Nat)
  | offset (dst src delta : Nat)
  | copy (dst src : Nat)
  | wrap (dst src : Nat)
  deriving DecidableEq, Repr

inductive End where
  | unwrap (dst src next : Nat) (unwind : Bool)
  | assembly (dst src : Nat) (clobbers : List Nat) (next : Nat) (unwind : Bool)
  | copySlice (unit dst src next : Nat) (unwind : Bool)
  | done
  deriving DecidableEq, Repr

structure Block where
  body : List Op
  term : End
  deriving DecidableEq, Repr

inductive Insn where
  | ldp (d e n off : Nat)
  | mov (d value : Nat)
  | orr (d n m : Nat)
  | subs (d n m : Nat)
  | sbcs (d n m : Nat)
  | sbc (d n m : Nat)
  | cmp (n m : Nat)
  | cselNE (d n m : Nat)
  | stp (d e n off : Nat)
  deriving DecidableEq, Repr

def pair (base d e n off : Nat) : Option Nat := do
  guard (d < 32 ∧ e < 32 ∧ n < 32 ∧ off % 8 = 0 ∧ off / 8 < 64)
  return base + off / 8 * 32768 + e * 1024 + n * 32 + d

/-- The template uses MOVN with the immediate in the low or high halfword. -/
def movn (d value : Nat) : Option Nat := do
  guard (d < 32 ∧ value < 2^64)
  let inv := 2^64-1-value
  if inv < 2^16 then return 0x92800000 + inv*32 + d
  guard (inv % 2^48 = 0)
  return 0x92e00000 + inv / 2^48 * 32 + d

def encode : Insn → Option Nat
  | .ldp d e n off => pair 0xa9400000 d e n off
  | .mov d value => movn d value
  | .orr d n m => DeployScalar.reg3 0xaa000000 d n m
  | .subs d n m => DeployScalar.reg3 0xeb000000 d n m
  | .sbcs d n m => DeployScalar.reg3 0xfa000000 d n m
  | .sbc d n m => DeployScalar.reg3 0xda000000 d n m
  | .cmp n m => DeployScalar.reg3 0xeb000000 31 n m
  | .cselNE d n m => DeployScalar.reg3 0x9a801000 d n m
  | .stp d e n off => pair 0xa9000000 d e n off

def assemble (xs : List Insn) : Option (List Nat) := xs.mapM encode

end Fastpq.Security.DeployNegate
