import FastpqDeployNegateService

/-! Operands in the pinned optimized reduction and its AArch64 template.
Displacements are in words relative to the branch. Load/store offsets
are in bytes. The register convention uses 31 for the zero register
in arithmetic and forbids SP as an address base in this template. -/
namespace Fastpq.Security.DeployReduce
open DeployScalar (reg3 imm12 cond19 displacement)

inductive Op where
  | live (i : Nat)
  | dead (i : Nat)
  | fill (dst value len : Nat)
  | wrap (dst src : Nat)
  | field (dst src len : Nat) (w : Bool)
  | borrow (dst src : Nat) (w : Bool)
  | unsize (dst src : Nat) (w : Bool)
  | raw (dst src : Nat) (w : Bool)
  | cast (dst src : Nat) (w : Bool)
  | transfer (dst src : Nat)
  deriving DecidableEq, Repr

inductive End where
  | convert (dst src next : Nat) (unwind : Bool)
  | assembly (dst len src : Nat) (clobbers : List Nat) (next : Nat) (unwind : Bool)
  | done
  deriving DecidableEq, Repr

structure Block where
  body : List Op
  term : End
  deriving DecidableEq, Repr

inductive Insn where
  | cmpImm (n k : Nat)
  | bcc (delta : Int)
  | beq (delta : Int)
  | subImm (d n k : Nat)
  | subsImm (d n k : Nat)
  | lsl (d n k : Nat)
  | lsr (d n k : Nat)
  | add (d n m : Nat)
  | ldp (d e n off : Nat)
  | movz (d k shift : Nat)
  | movk (d k shift : Nat)
  | andImm (d n mask : Nat)
  | mul (d n m : Nat)
  | umulh (d n m : Nat)
  | adds (d n m : Nat)
  | adc (d n m : Nat)
  | subs (d n m : Nat)
  | sbcs (d n m : Nat)
  | cselCC (d n m : Nat)
  | adcs (d n m : Nat)
  | cbz (n : Nat) (delta : Int)
  | cbnz (n : Nat) (delta : Int)
  | extr (d n m k : Nat)
  | subLSR (d n m k : Nat)
  | ldrScaled (d n m : Nat)
  | stp (d e n off : Nat)
  | jump (delta : Int)
  | zero (d : Nat)
  | ldrImm (d n off : Nat)
  deriving DecidableEq, Repr

private def moveWide (base d k shift : Nat) : Option Nat := do
  guard (d < 32 ∧ k < 65536 ∧ shift < 64 ∧ shift % 16 = 0)
  return base + shift/16 * 2097152 + k*32 + d

private def shifted (base d n m k : Nat) : Option Nat := do
  guard (k < 64)
  reg3 (base + k*1024) d n m

/-- A single nonwrapping run of ones in a 64-bit element. N is set,
immr rotates the low run right, and imms is the run length minus one. -/
private def andMask (d n mask : Nat) : Option Nat := do
  guard (d < 31 ∧ 0 < mask ∧ mask < 2^64-1)
  let start := (mask &&& (2^64-mask)).log2
  let width := mask.log2+1-start
  guard (start < 64 ∧ 0 < width ∧ start+width ≤ 64 ∧ mask = (2^width-1)*2^start)
  imm12 0x92400000 d n (((64-start)%64)*64 + (width-1))

def encode : Insn → Option Nat
  | .cmpImm n k => do
    guard (n < 31)
    imm12 0xf1000000 31 n k
  | .bcc delta => cond19 0x54000000 3 delta
  | .beq delta => cond19 0x54000000 0 delta
  | .subImm d n k => do
    guard (d < 31 ∧ n < 31)
    imm12 0xd1000000 d n k
  | .subsImm d n k => do
    guard (n < 31)
    imm12 0xf1000000 d n k
  | .lsl d n k => do
    guard (k < 64)
    imm12 0xd3400000 d n (((64-k)%64)*64 + (63-k))
  | .lsr d n k => do
    guard (k < 64)
    imm12 0xd3400000 d n (k*64+63)
  | .add d n m => reg3 0x8b000000 d n m
  | .ldp d e n off => do
    guard (n < 31 ∧ d ≠ e)
    DeployNegate.pair 0xa9400000 d e n off
  | .movz d k shift => moveWide 0xd2800000 d k shift
  | .movk d k shift => moveWide 0xf2800000 d k shift
  | .andImm d n mask => andMask d n mask
  | .mul d n m => reg3 0x9b007c00 d n m
  | .umulh d n m => reg3 0x9bc07c00 d n m
  | .adds d n m => reg3 0xab000000 d n m
  | .adc d n m => reg3 0x9a000000 d n m
  | .subs d n m => reg3 0xeb000000 d n m
  | .sbcs d n m => reg3 0xfa000000 d n m
  | .cselCC d n m => reg3 0x9a803000 d n m
  | .adcs d n m => reg3 0xba000000 d n m
  | .cbz n delta => cond19 0xb4000000 n delta
  | .cbnz n delta => cond19 0xb5000000 n delta
  | .extr d n m k => shifted 0x93c00000 d n m k
  | .subLSR d n m k => shifted 0xcb400000 d n m k
  | .ldrScaled d n m => do
    guard (n < 31)
    reg3 0xf8607800 d n m
  | .stp d e n off => do
    guard (n < 31)
    DeployNegate.pair 0xa9000000 d e n off
  | .jump delta => (displacement 26 delta).map (0x14000000 + ·)
  | .zero d => reg3 0xaa000000 d 31 31
  | .ldrImm d n off => do
    guard (n < 31 ∧ off % 8 = 0)
    imm12 0xf9400000 d n (off/8)

def assemble (xs : List Insn) : Option (List Nat) := xs.mapM encode

end Fastpq.Security.DeployReduce
