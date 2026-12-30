/-! Decode the pointer destinations in the two bind streams of the
pinned arm64 node. Each input is a little-endian byte string with one
extra high byte equal to 1. Ordinary binds share their address cursor.
Each lazy entry starts with fresh state. The symbol and library select a
resolver but cannot affect the address of the pointer it overwrites.

Only the opcodes and operand widths used by this image are accepted.
The resolver and the order in which lazy binds execute are left open. -/

namespace Fastpq.Security.DeployMachFix
set_option maxRecDepth 16384
set_option maxHeartbeats 3500000

/-- Offsets, counts and skips use at most four bytes in these streams. -/
def operand : Nat → Nat → Option (Nat × Nat)
  | 0,_ => none
  | n+1,x => do
    guard (x ≥ 256)
    if x%256 < 128 then
      return (x%256,x/256)
    let (v,t) ← operand n (x/256)
    guard (v ≠ 0)
    return (x%128+128*v,t)

/-- Consume the name and the terminating NUL, retaining the following opcode. -/
def skip : Nat → Nat → Option Nat
  | 0,_ => none
  | n+1,x =>
    if x < 256 then none
    else if x%256 = 0 then some (x/256)
    else skip n (x/256)

def symbol (x : Nat) : Option Nat :=
  if x%256 = 0 then none else skip 64 x

def ordinal (op : Nat) : Bool := 0x11 ≤ op && op ≤ 0x18

def segment (op : Nat) : Option Nat :=
  if op = 0x72 then some 0x117980000
  else if op = 0x73 then some 0x117e8c000
  else none

structure Cursor where
  target : Option Nat := none
  library : Bool := false
  named : Bool := false
  pointer : Bool := false

def advance (x : Nat) (c : Cursor) : Option (Nat × Cursor × List Nat) := do
  guard (x ≥ 256)
  let op := x%256
  let rest := x/256
  if ordinal op then return (rest,{c with library := true},[])
  if op = 0x40 then return (← symbol rest,{c with named := true},[])
  if op = 0x51 then return (rest,{c with pointer := true},[])
  if let some base := segment op then
    let (offset,t) ← operand 4 rest
    return (t,{c with target := some (base+offset)},[])
  let addr ← c.target
  if op = 0x80 then
    let (gap,t) ← operand 4 rest
    return (t,{c with target := some (addr+gap)},[])
  guard (c.pointer && c.library && c.named)
  if op = 0x90 then return (rest,{c with target := some (addr+8)},[addr])
  guard (op = 0xc0)
  let (n,t) ← operand 4 rest
  let (gap,u) ← operand 4 t
  guard (0 < n ∧ n ≤ 124)
  return (u,{c with target := some (addr+n*(8+gap))},
    (List.range n).map fun i => addr+i*(8+gap))

/-- DONE and at most seven trailing zero bytes terminate ordinary binding. -/
def ordinary : Nat → Nat → Cursor → Option (List Nat)
  | 0,_,_ => none
  | n+1,x,c => do
    if x%256 = 0 then
      guard ((List.range 8).any fun i => x == 256^(i+1))
      return []
    let (t,d,w) ← advance x c
    return w ++ (← ordinary n t d)

/-- SET_SEGMENT_AND_OFFSET, SET_DYLIB_ORDINAL, SET_SYMBOL, DO_BIND, DONE.
The byte string for the final entry includes one extra zero of alignment. -/
def delayed (last : Bool) (x : Nat) : Option Nat := do
  let base ← segment (x%256)
  let (offset,t) ← operand 4 (x/256)
  guard (ordinal (t%256) && t/256%256 == 0x40)
  let endBytes ← symbol (t/65536)
  guard (endBytes = if last then 0x1000090 else 0x10090)
  return base+offset

/-- Interpret the records in file order, with no padding between them. -/
def lazyTargets : List Nat → Option (List Nat)
  | [] => some []
  | x::xs => do
    let first ← delayed xs.isEmpty x
    return first :: (← lazyTargets xs)

/-- An address must leave room for
the whole word in the writable, file-backed portion of its segment. -/
def fits (p : Nat) : Prop :=
  (0x117980000 ≤ p ∧ p+8 ≤ 0x117e8c000) ∨ (0x117e8c000 ≤ p ∧ p+8 ≤ 0x117ee0000)

instance (p : Nat) : Decidable (fits p) := by unfold fits;infer_instance

end Fastpq.Security.DeployMachFix
