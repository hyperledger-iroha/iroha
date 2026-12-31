import FastpqDeployMirRun

/-! AArch64 operands in the optimized Scalar::try_from_le_bytes MIR.
Branch distances count four-byte words from the instruction. The small
assembler fails on an out-of-range operand instead of truncating it. -/
namespace Fastpq.Security.DeployScalar

inductive Insn where
  | zero (d : Nat)
  | subs (d n m : Nat)
  | adds (d n m : Nat)
  | subReg (d n m : Nat)
  | bcc (delta : Int)
  | cbz (n : Nat) (delta : Int)
  | cbnz (n : Nat) (delta : Int)
  | ldr (d n m : Nat)
  | sbcs (d n m : Nat)
  | addImm (d n k : Nat)
  | subImm (d n k : Nat)
  | csetCC (d : Nat)
  | jump (delta : Int)
  deriving DecidableEq, Repr

inductive ScalarOp where
  | live (i : Nat)
  | dead (i : Nat)
  | borrow (dst src : Nat)
  | unsize (dst src : Nat)
  | order (dst : Nat)
  | raw (dst src : Nat)
  | cast (dst src : Nat)
  | ne (dst src k : Nat)
  | wrap (dst src : Nat)
  | someScalar (dst src : Nat)
  | noneScalar (dst : Nat)
  deriving DecidableEq, Repr

inductive ScalarEnd where
  | convert (dst src next : Nat) (unwind : Bool)
  | compare (x0len x1slot x2len x3slot dst next : Nat) (unwind : Bool)
  | branch (slot tag target alt : Nat)
  | go (next : Nat)
  | done
  deriving DecidableEq, Repr

structure ScalarBlock where
  body : List ScalarOp
  term : ScalarEnd
  deriving DecidableEq, Repr

inductive ChunkOp where
  | init (value count width next : Nat)
  | zip (lo hi next : Nat)
  | enter (next : Nat)
  | advance (next : Nat)
  | impossible
  | size (width yes no : Nat)
  | done
  | transmute (limit len next : Nat)
  | store (next : Nat)
  | discr (no absent yes present alt : Nat)
  | copyArray (len next : Nat)
  | fail (next : Nat)
  | unwrap (next : Nat)
  deriving DecidableEq, Repr

def reg3 (base d n m : Nat) : Option Nat := do
  guard (d < 32 ∧ n < 32 ∧ m < 32)
  return base + m*65536 + n*32 + d

def imm12 (base d n k : Nat) : Option Nat := do
  guard (d < 32 ∧ n < 32 ∧ k < 4096)
  return base + k*1024 + n*32 + d

def displacement (bits : Nat) (delta : Int) : Option Nat :=
  if -(2^bits) ≤ 2*delta ∧ 2*delta < 2^bits then some (delta % (2^bits)).toNat else none

def cond19 (base low : Nat) (delta : Int) : Option Nat := do
  guard (low < 32)
  return base + (← displacement 19 delta)*32 + low

def encode : Insn → Option Nat
  | .zero d => reg3 0xaa000000 d 31 31
  | .subs d n m => reg3 0xeb000000 d n m
  | .adds d n m => reg3 0xab000000 d n m
  | .subReg d n m => reg3 0xcb000000 d n m
  | .bcc δ => cond19 0x54000000 3 δ
  | .cbz n δ => cond19 0xb4000000 n δ
  | .cbnz n δ => cond19 0xb5000000 n δ
  | .ldr d n m => reg3 0xf8607800 d n m
  | .sbcs d n m => reg3 0xfa000000 d n m
  | .addImm d n k => imm12 0x91000000 d n k
  | .subImm d n k => imm12 0xd1000000 d n k
  | .csetCC d => reg3 0x9a802400 d 31 31
  | .jump δ => (displacement 26 δ).map (0x14000000 + ·)

def assemble (xs : List Insn) : Option (List Nat) := xs.mapM encode

theorem bounded {bits : Nat} {delta : Int} {w : Nat}
    (h : displacement bits delta = some w) :
    -(2^bits) ≤ 2*delta ∧ 2*delta < 2^bits ∧ w < 2^bits := by
  unfold displacement at h
  split at h
  · rename_i le
    obtain ⟨l,r⟩ := le
    refine ⟨l,r,?_⟩
    cases h
    have hi := Int.emod_lt_of_pos delta (show (0:Int) < 2^bits from Int.pow_pos (by decide))
    have pos : (0:Int) < 2^bits := Int.pow_pos (by decide)
    have eq : (2:Int)^bits = ↑((2:Nat)^bits) := by simp
    omega
  · contradiction

#print axioms bounded
end Fastpq.Security.DeployScalar
