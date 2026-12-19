/-! Generated from the scalar RS16 coefficient tables by
`scripts/formal/sumeragi_kernel_refinement.py --write`. -/
namespace Sumeragi.Availability.KernelRules

def xtime (word : BitVec 16) : BitVec 16 :=
  (word <<< 1) ^^^ (if word &&& 0x8000 != 0 then 0x100B else 0)

def previous (value : Nat) : Nat := value &&& (value - 1)
def basisIndex (offset trailing : Nat) : Nat := offset + trailing
def byteLowOffset : Nat := 0
def byteHighOffset : Nat := 8
def nibbleOffset (p : Nat) : Nat := 4 * p
def nibbleHighRow (p : Nat) : Nat := 4 + p

def nibbles (symbol : UInt16) : List Nat :=
  let low := symbol.toUInt8
  let high := (symbol >>> 8).toUInt8
  [(low &&& 0x0F).toNat, (low >>> 4).toNat, (high &&& 0x0F).toNat, (high >>> 4).toNat]

def lowRows : List (Nat × Nat) := [(0, 0), (1, 1), (2, 2), (3, 3)]
def highRows : List (Nat × Nat) := [(4, 0), (5, 1), (6, 2), (7, 3)]

end Sumeragi.Availability.KernelRules
