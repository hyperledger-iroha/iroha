/-! Generated from the native RS16 field table constructor and its three readers by
`scripts/formal/sumeragi_field_refinement.py --write`. -/
namespace Sumeragi.Availability.FieldRules

def order : Nat := 2 ^ 16
def period : Nat := order - 1
def expSize : Nat := period * 2
def initial : BitVec 32 := 1

def next (v : BitVec 32) : BitVec 32 :=
  let shifted := v <<< 1
  let reduced := if shifted &&& 0x10000 != 0 then shifted ^^^ 0x1100B else shifted
  reduced &&& (0x10000 - 1)

def mulZero (a b : UInt16) : Bool := a == 0 || b == 0
def invZero (a : UInt16) : Bool := a == 0
def mulIndex (a b : Nat) : Nat := a + b
def invIndex (a : Nat) : Nat := period - a
def powIndex (i : Nat) : Nat := i % period

end Sumeragi.Availability.FieldRules
