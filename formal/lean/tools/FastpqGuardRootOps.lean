import FastpqGuardControl
import FastpqGuardWiring
import FastpqGuardField

/-! Data flow in the linked square-root helper. Each eight-byte cell names
its source and position. A field read requires all five limbs of the same
expression in order. A packed comparison requires all four word pairs.
The field-call ABI uses disjoint names for the input, result and frame.
TODO: relate the named regions and call effects to the concrete byte stack. -/
namespace Fastpq.Security.GuardRootOps
open GuardText (rootEntry correctionEntry pow58Entry productEntry squareNEntry toBytesEntry)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

/-- The only arithmetic operations in this routine. -/
inductive Field where
  | input
  | correction
  | power (x : Field)
  | product (x y : Field)
  | square (x : Field) (n : Nat)
  | neg (x : Field)
  deriving DecidableEq, Repr

inductive Cell where
  | ptr (p : Nat)
  | saved (r : Nat)
  | imm (n : Nat)
  | limb (x : Field) (i : Nat)
  | packed (x : Field) (i : Nat)
  deriving DecidableEq

/-- SP is the origin. Two names outside this frame distinguish the
borrowed input and the caller's option buffer. -/
def input := 1024
def output := 512

structure Pair where
  lo : Cell
  hi : Cell

structure Comparison where
  left : Field
  right : Field
  count : Nat

structure State where
  reg : Nat → Option Cell
  vec : Nat → Option Pair
  mem : Nat → Option Cell
  flags : Option Comparison

def put (s : State) (r : Nat) (x : Cell) : State :=
  {s with reg := fun k => if k = r then some x else s.reg k}

def putQ (s : State) (r : Nat) (x : Pair) : State :=
  {s with vec := fun k => if k = r then some x else s.vec k}

def store (s : State) (p : Nat) (x : Cell) : State :=
  {s with mem := fun k => if k = p then some x else s.mem k}

def field (s : State) (p : Nat) (x : Field) : State :=
  {s with mem := fun k =>
    if p ≤ k ∧ k < p+40 then some (.limb x ((k-p)/8)) else s.mem k}

def pack (s : State) (p : Nat) (x : Field) : State :=
  {s with mem := fun k =>
    if p ≤ k ∧ k < p+32 then some (.packed x ((k-p)/8)) else s.mem k}

def writable (p n : Nat) : Bool :=
  p%8 == 0 && (p+n ≤ 224 || (output ≤ p && p+n ≤ output+48))

def readField (s : State) (p : Nat) : Option Field :=
  match s.mem p with
  | some (.limb x 0) =>
    if p%8 = 0 ∧ s.mem (p+8) = some (.limb x 1) ∧ s.mem (p+16) = some (.limb x 2) ∧
        s.mem (p+24) = some (.limb x 3) ∧ s.mem (p+32) = some (.limb x 4) then some x else none
  | _ => none

def initial : State :=
  let s : State := ⟨fun i =>
      if i = 0 then some (.ptr output) else if i = 1 then some (.ptr input)
      else if i = 31 then some (.ptr 224) else if 19 ≤ i ∧ i ≤ 30 then some (.saved i)
      else none,fun _ => none,fun _ => none,none⟩
  field (field s input .input) correctionEntry .correction

def address (s : State) (r : Nat) : Option Nat := do
  let .ptr p ← s.reg r | none
  return p

def loadQ (s : State) (p : Nat) : Option Pair := do
  guard (p%8 == 0)
  return ⟨← s.mem p,← s.mem (p+8)⟩

def storeQ (s : State) (p : Nat) (x : Pair) :=
  store (store s p x.lo) (p+8) x.hi

/-- Signed scaled offsets in LDP and STP. -/
def pairAddress (s : State) (r imm scale : Nat) : Option Nat := do
  let p ← address s r
  if imm < 64 then return p+imm*scale
  guard ((128-imm)*scale ≤ p)
  return p-(128-imm)*scale

def pairOp (s : State) (load vector : Bool) (x y r imm : Nat) : Option State := do
  let p ← pairAddress s r imm (if vector then 16 else 8)
  if vector then
    if load then return putQ (putQ s x (← loadQ s p)) y (← loadQ s (p+16))
    guard (writable p 32)
    return storeQ (storeQ s p (← s.vec x)) (p+16) (← s.vec y)
  if load then
    let q ← loadQ s p
    return put (put s x q.lo) y q.hi
  guard (writable p 16)
  return storeQ s p ⟨← s.reg x,← s.reg y⟩

/-- Calls invalidate the volatile registers. Only the result slots and
the callee-saved pointers are needed after BL. -/
def after (s : State) : State :=
  { s with
    reg := fun i => if i < 19 ∨ i = 30 then none else s.reg i
    vec := fun _ => none
    flags := none }

def call (s : State) (pc : Nat) : Option State := do
  let p ← address s 0
  if pc = pow58Entry then
    let dst ← address s 8
    guard (writable dst 40)
    return field (after s) dst (.power (← readField s p))
  let q ← address s 1
  if pc = productEntry then
    let dst ← address s 8
    guard (writable dst 40)
    return field (after s) dst (.product (← readField s p) (← readField s q))
  if pc = squareNEntry then
    let .imm n ← s.reg 2 | none
    guard (0 < n && writable p 40 && writable q 40)
    let v := Field.square (← readField s q) n
    return field (field (after s) q v) p v
  if pc = toBytesEntry then
    guard (writable p 32)
    return pack (after s) p (← readField s q)
  none

/-- Recognize a CMP followed by conditional comparisons in order.
The branch evaluator runs the corresponding four-word chain. -/
def comparison (s : State) (conditional : Bool) (r t : Nat) : Option State := do
  let .packed x i ← s.reg r | none
  let .packed y j ← s.reg t | none
  guard (i == j)
  if conditional then
    let c ← s.flags
    guard (c.left == x && c.right == y && c.count == i)
  else guard (i == 0)
  return {s with flags := some ⟨x,y,i+1⟩}

/-- The 34-word inlined negation reads X20 and writes SP+80. It
uses X8–X14 as temporaries. Its arithmetic is evaluated by GuardRoot. -/
def negated (s : State) : Option State := do
  let x ← readField s (← address s 20)
  let t : State := { s with
    reg := fun i => if 8 ≤ i ∧ i ≤ 14 then none else s.reg i
    flags := none }
  return field t 80 (.neg x)

def step (s : State) (i w : Nat) : Option State := do
  guard (w < 2^32)
  let d := w%32
  let r := w/32%32
  let t := w/65536%32
  let k := w/1024%4096
  if w/2^22 == 0x91000000/2^22 then return put s d (.ptr ((← address s r)+k))
  if w/2^22 == 0xd1000000/2^22 then
    let p ← address s r
    guard (k ≤ p)
    return put s d (.ptr (p-k))
  if w == 0xaa0003e0 + t*65536 + d then return put s d (← s.reg t)
  let hi := w - w%2^22
  if hi == 0xad400000 || hi == 0xad000000 || hi == 0xa9400000 || hi == 0xa9000000 then
    return ← pairOp s (w/2^22%2 == 1) (w/2^26%2 == 1) d (w/1024%32) r (w/32768%128)
  if hi == 0xf9400000 then
    let p := (← address s r)+8*k
    guard (p%8 == 0)
    return put s d (← s.mem p)
  if hi == 0xf9000000 then
    let p := (← address s r)+8*k
    guard (writable p 8)
    return store s p (← s.reg d)
  let off := w/4096%512
  if w == 0x3c800000 + off*4096 + r*32 + d then
    let p ← address s r
    guard (off < 256 && writable (p+off) 16)
    return storeQ s (p+off) (← s.vec d)
  if w/2^21 == 0x52800000/2^21 || w/2^21 == 0xd2800000/2^21 then
    return put s d (.imm (w/32%65536))
  if w == 0xeb00001f + r*32 + t*65536 then return ← comparison s false r t
  if w == 0xfa400000 + r*32 + t*65536 then return ← comparison s true r t
  if w/2^26 == 37 then return ← call s (GuardControl.target (rootEntry+4*i) w)
  if w/2^31 == 1 && w/2^24%32 == 16 && w/2^23%2 == 0 then
    let delta := w/2^29%4 + 4*(w/32%2^19)
    return put s d (.ptr (((rootEntry+4*i)/4096 + delta)*4096))
  none

theorem field_slots (s : State) (p : Nat) (x : Field) :
    readField s p = some x ↔ p%8 = 0 ∧ s.mem p = some (.limb x 0) ∧
    s.mem (p+8) = some (.limb x 1) ∧ s.mem (p+16) = some (.limb x 2) ∧
    s.mem (p+24) = some (.limb x 3) ∧ s.mem (p+32) = some (.limb x 4) := by
  constructor
  · unfold readField
    split
    · rename_i y h
      split
      · rename_i ok
        rintro r
        cases Option.some.inj r
        exact ⟨ok.1,h,ok.2⟩
      · intro h; contradiction
    · intro h; contradiction
  · rintro ⟨a,b,c⟩
    simp only [readField,b,a,c.1,c.2.1,c.2.2.1,c.2.2.2,true_and,↓reduceIte]

theorem stored (s : State) (p : Nat) (x : Field) (a : p%8 = 0) :
    readField (field s p x) p = some x := by
  rw [field_slots]
  simp [field,a]

theorem preserved (s : State) (p q : Nat) (x : Field)
    (sep : p+40 ≤ q ∨ q+40 ≤ p) :
    readField (field s p x) q = readField s q := by
  have safe : ∀ i, q ≤ i → i < q+40 → (field s p x).mem i = s.mem i := by
    intro i l h
    have gap : ¬ (p ≤ i ∧ i < p+40) := by omega
    simp [field,gap]
  unfold readField
  rw [safe q (by omega) (by omega),safe (q+8) (by omega) (by omega),
    safe (q+16) (by omega) (by omega),safe (q+24) (by omega) (by omega),
    safe (q+32) (by omega) (by omega)]

theorem args : readField initial input = some .input ∧
    readField initial correctionEntry = some .correction := ⟨rfl,rfl⟩

end Fastpq.Security.GuardRootOps
