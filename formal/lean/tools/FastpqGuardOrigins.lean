import FastpqGuardControl
import FastpqGuardConstants
import FastpqGuardInlineOps
import FastpqGuardCompare

/-! Recover field dependencies from the arm64 strict-key routine.
Each limb names its producing instruction or literal and lane. Address
zero is SP after the prologue. The borrowed input has a disjoint name.
TODO: refine the ABI and aligned cells to native bytes. -/
namespace Fastpq.Security.GuardOrigins
open GuardText
set_option maxRecDepth 16384
set_option maxHeartbeats 2000000

inductive Cell where
  | lost
  | addr (p : Nat)
  | imm (n : Nat)
  | input (i : Nat)
  | field (producer lane : Nat)
  | packed (producer lane : Nat)
  | flag (producer : Nat)
  | low (producer : Nat)
  | canonical
  | verdict
  | bias
  | carry (producer : Nat)
  | split (producer lane : Nat)
  deriving BEq, Repr

inductive Action where
  | canonical
  | read (dst : Nat)
  | square (dst src : Nat)
  | delta (dst src : Nat)
  | incr (dst src : Nat)
  | offset (dst src : Nat)
  | mul (dst a b : Nat)
  | requireNe (x y : Nat)
  | probe (dst src : Nat)
  | twiceU (dst src : Nat)
  | plusU (dst x y : Nat)
  | quad (dst src : Nat)
  | minusU (dst x y : Nat)
  | twiceRoot (dst src : Nat)
  | finish (up wp e : Nat)
  deriving BEq, Repr, DecidableEq

abbrev Bank := Nat → Cell
structure State where
  x : Bank
  q : Bank
  mem : Bank
  pending : Option (Nat × Nat) := none
  compared : Option (Nat × Nat) := none
  actions : List Action := []

def keyBase := 65536

def init (fp : Nat) : State where
  x := fun r => if r == 0 then .addr keyBase else if r == 29 then .addr fp else .lost
  q := fun _ => .lost
  mem := fun p =>
    if keyBase ≤ p ∧ p < keyBase+32 then .input ((p-keyBase)/8)
    else if negativeEntry ≤ p ∧ p < negativeEntry+32 then .field negativeEntry ((p-negativeEntry)/8)
    else .lost

def put (b : Bank) (i : Nat) (v : Cell) : Bank := fun j => if j == i then v else b j
def reg (s : State) (r : Nat) (v : Cell) := {s with x := put s.x r v}
def store (s : State) (p : Nat) (v : Cell) := {s with mem := put s.mem p v}
def emit (s : State) (a : Action) := {s with actions := a :: s.actions}
def clear (s : State) : State :=
  {s with x := fun r => if 19 ≤ r ∧ r ≤ 29 then s.x r else .lost
          q := fun _ => .lost, compared := none}

def base (s : State) (r : Nat) : Option Nat := do
  if r = 31 then return 0
  let .addr p := s.x r | none
  return p

def field (s : State) (p id : Nat) : State :=
  {s with mem := fun j =>
    if p ≤ j ∧ j < p+40 then .field id ((j-p)/8) else s.mem j}

def packed (s : State) (p id : Nat) : State :=
  {s with mem := fun j =>
    if p ≤ j ∧ j < p+32 then .packed id ((j-p)/8) else s.mem j}

def five (a b c d e : Cell) : Option Nat := do
  let .field id 0 := a | none
  guard (b == .field id 1 && c == .field id 2 && d == .field id 3 && e == .field id 4)
  return id

def atField (s : State) (p : Nat) : Option Nat := do
  if [curveEntry,zeroEntry,differenceEntry,coefficientEntry].contains p then return p
  guard (p%8 == 0 && p+40 ≤ 496)
  let last := s.mem (p+32)
  if s.mem p == .field negativeEntry 0 && last == .imm GuardConstants.finalWord then
    return ← five (s.mem p) (s.mem (p+8)) (s.mem (p+16)) (s.mem (p+24)) (.field negativeEntry 4)
  five (s.mem p) (s.mem (p+8)) (s.mem (p+16)) (s.mem (p+24)) last

def inputAt (s : State) (p : Nat) :=
  s.mem p == .input 0 && s.mem (p+8) == .input 1 &&
  s.mem (p+16) == .input 2 && s.mem (p+24) == .input 3

def canWrite (p len : Nat) := p%8 == 0 && p+len ≤ 496

/-- Resolve BL before selecting the calling convention. The root
returns a tag and five limbs starting at X0. The product and
from_bytes functions use the indirect result register X8. -/
def call (s : State) (i w : Nat) : Option State := do
  let dst := GuardControl.target (strictEntry+4*i) w
  let a ← base s 0
  let t := clear s
  if dst = canonicalEntry then
    guard (inputAt s a)
    return reg t 0 .canonical
  if dst = fromBytesEntry then
    let r ← base s 8
    guard (inputAt s a && canWrite r 40)
    return emit (field t r i) (.read i)
  let b ← base s 1
  let y ← atField s b
  if dst = squareNEntry then
    guard (s.x 2 == .imm 1 && canWrite a 40 && canWrite b 40)
    return emit (field (field t b i) a i) (.square i y)
  if dst = toBytesEntry then
    guard (canWrite a 32)
    return packed t a y
  if dst = rootEntry then
    guard (canWrite a 48 && s.pending.isNone)
    let u := store (field t (a+8) i) a (.flag i)
    return {u with pending := some (i,y)}
  let x ← atField s a
  if dst = productEntry then
    let r ← base s 8
    guard (canWrite r 40)
    return emit (field t r i) (.mul i x y)
  if dst = preimageEntry then
    let z ← atField s (← base s 2)
    return emit (reg t 0 .verdict) (.finish x y z)
  none

def qLoad (s : State) (d p : Nat) :=
  {s with q := put (put s.q (2*d) (s.mem p)) (2*d+1) (s.mem (p+8))}

def qStore (s : State) (d p : Nat) :=
  store (store s p (s.q (2*d))) (p+8) (s.q (2*d+1))

def disp (p k width stride : Nat) :=
  if k < width/2 then p+k*stride else p+k*stride-width*stride

/-- LDUR Q and STP Q can cross a sixteen-byte boundary.
LDR W reads the low half of the tag. -/
def transfer (s : State) (w : Nat) : Option State := do
  let d := w%32
  let y := w/1024%32
  let ptr ← base s (w/32%32)
  let kind := w/2^22
  let k := w/1024%4096
  let off := w/4096%512
  let pair := w/32768%128
  if kind == 0xa9400000/2^22 || kind == 0xa9000000/2^22 then
    let p := disp ptr pair 128 8
    guard (canWrite p 16)
    if kind == 0xa9400000/2^22 then
      return reg (reg s d (s.mem p)) y (s.mem (p+8))
    return store (store s p (s.x d)) (p+8) (s.x y)
  if kind == 0xad400000/2^22 || kind == 0xad000000/2^22 then
    let p := disp ptr pair 128 16
    guard (p%8 == 0)
    if kind == 0xad400000/2^22 then return qLoad (qLoad s d p) y (p+16)
    guard (canWrite p 32)
    return qStore (qStore s d p) y (p+16)
  if kind == 0xf9400000/2^22 then return reg s d (s.mem (ptr+k*8))
  if kind == 0xb9400000/2^22 then
    let .flag id := s.mem (ptr+k*4) | none
    return reg s d (.low id)
  if kind == 0xf9000000/2^22 then
    guard (canWrite (ptr+k*8) 8)
    return store s (ptr+k*8) (s.x d)
  if kind == 0x3dc00000/2^22 then return qLoad s d (ptr+k*16)
  guard (w/1024%4 == 0)
  let p := disp ptr off 512 1
  guard (canWrite p 8)
  if w/2^21 == 0x3cc00000/2^21 then return qLoad s d p
  if w/2^21 == 0xf8000000/2^21 then return store s p (s.x d)
  none

def ordinary (s : State) (i w : Nat) : Option State := do
  let d := w%32
  let n := w/32%32
  let k := w/1024%4096
  if w/2^26 == 37 then return ← call s i w
  if w/2^22 == 0x91000000/2^22 then return reg s d (.addr ((← base s n)+k))
  if w/2^22 == 0xd1000000/2^22 then
    let p ← base s n
    guard (k ≤ p)
    return reg s d (.addr (p-k))
  if w/2^24%32 == 16 && w/2^31 == 1 && w/2^23%2 == 0 then
    let pages := (strictEntry+4*i)/4096 + w/2^29%4 + 4*(w/32%2^19)
    return reg s d (.addr (4096*pages))
  if w == 0xaa0003f3 then return reg s 19 (s.x 0)
  if w/2^21 == 0x52800000/2^21 || w/2^21 == 0xd2800000/2^21 then
    return reg s d (.imm (w/32%65536))
  if w/2^23 == 0xf2800000/2^23 then
    let .imm a := s.x d | none
    let shift := 2^(16*(w/2^21%4))
    let v := a%shift + w/32%65536*shift + a/(65536*shift)*(65536*shift)
    return reg s d (.imm v)
  transfer s w

theorem survives (s : State) (r : Nat) (lo : 19 ≤ r) (hi : r ≤ 29) :
    (clear s).x r = s.x r := by simp [clear,lo,hi]

theorem outside (s : State) (p id q : Nat) (h : q < p ∨ p+40 ≤ q) :
    (field s p id).mem q = s.mem q := by
  simp only [field]
  split <;> first | omega | rfl

theorem ordered (s : State) (p id : Nat) :
    let m := (field s p id).mem
    five (m p) (m (p+8)) (m (p+16)) (m (p+24)) (m (p+32)) = some id := by
  have same (n : Nat) : (Cell.field id n == Cell.field id n) = true := by
    change ((id == id) && (n == n)) = true
    simp
  simp [field,five,same]
  rfl

theorem copied (s : State) (r p q : Nat) :
    let t := qStore (qLoad s r p) r q
    t.mem q = s.mem p ∧ t.mem (q+8) = s.mem (p+8) := by
  simp [qStore,qLoad,store,put]

end Fastpq.Security.GuardOrigins
