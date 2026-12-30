import FastpqDeployDalekEqual

/-! Compare two executions with unrelated input registers. Zero means
unknown, one denotes equal data, and n+2 denotes the same constant n.
Track vector equality, the two conditions read by the code and the
memory bytes on which both runs agree. Only constants can be addresses.
This calculation concerns values. The ABI proof separately establishes
initialization, successful execution and restoration of the saved bank. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekDecode (Op decode reg)
open DeployDalekMachine (State size half page sext)
open DeployDalekAbstract (mask field patch unit)
open DeployDalekWords
open DeployDalekCalls (top)
open DeployWords (blackBox blackBoxEntry step1 step1Entry decompress decompressEntry
  smallOrder smallOrderEntry)
set_option maxRecDepth 35000
set_option maxHeartbeats 3000000

structure T where
  g : Nat := 0
  q : Nat := 0
  flags : Bool := false
  bits : Nat := 0
  cells : Nat := 0
  deriving Repr

def label (clean : Bool) := clean.toNat
def T.raw (a : T) (i : Nat) := DeployDalekAbstract.slot a.g i
def T.x (a : T) (i : Nat) := if i = 31 then 2 else a.raw i
def T.r (a : T) (i : Nat) := a.x i != 0
def T.v (a : T) (i : Nat) := DeployDalekAbstract.slot a.q i != 0
def T.set (a : T) (i x : Nat) := {a with g := patch a.g i 1 x}
def T.put (a : T) (i x : Nat) := if i = 31 then a else a.set i x
def T.vec (a : T) (i : Nat) (clean : Bool) := {a with q := patch a.q i 1 (label clean)}
def T.data (a : T) (i : Nat) (clean : Bool) := a.put i (label clean)
def T.shift (a : T) (i n : Nat) (f : Nat → Nat) :=
  let u := a.raw n
  a.set i (if 2 ≤ u then f (u-2)%size + 2 else u)
def T.adds (a : T) (i : Nat) (clean : Bool) := {(a.data i clean) with flags := clean}

def sameBytes (a : T) (p n : Nat) :=
  if 2560 ≤ p then true else field a.bits p n == 2^n-1

def token (a : T) (p n i : Nat) :=
  if n = 8 ∧ p%8 = 0 ∧ 2 ≤ a.x i then a.x i else 0
def spilled (a : T) (p n i : Nat) :=
  patch a.cells (p/8) (DeployDalekAbstract.span p n) (token a p n i)

def access (a : T) (ld : Bool) (p n i : Nat) : Option T :=
  if ld then
    let b := sameBytes a p n
    if n = 16 then some (a.vec i b)
    else if p < 2560 ∧ n = 8 ∧ p%8 = 0 ∧ DeployDalekAbstract.slot a.cells (p/8) ≠ 0 then
      some (a.put i (DeployDalekAbstract.slot a.cells (p/8)))
    else some (a.data i b)
  else if p+n ≤ 2560 then
    some {a with cells := spilled a p n i, bits := mark a.bits p n (if n = 16 then a.v i else a.r i)}
  else none

def single (a : T) (w width : Nat) (unscaled : Bool) : Option T :=
  let off := if unscaled then sext ((w >>> 12)%512) 9 else (w >>> 10)%4096 * width
  let base := a.raw (reg w 5)
  if 2 ≤ base then access a (w.testBit 22) ((base-2+off)%size) width (reg w 0) else none

def double (a : T) (w width : Nat) : Option T := do
  let rn := reg w 5
  let mode := (w >>> 23)%4
  let base := a.raw rn
  guard (2 ≤ base)
  let endp := (base-2 + sext ((w >>> 15)%128) 7 * width)%size
  let p := if mode = 1 then base-2 else endp
  let t ← access a (w.testBit 22) p width (reg w 0)
  let u ← access t (w.testBit 22) (p+width) width (reg w 10)
  return if mode = 2 then u else u.set rn (endp+2)

def op (pc w : Nat) (a : T) (kind : Op) : Option T :=
  let d := reg w 0
  let n := reg w 5
  let m := reg w 16
  let off := (w >>> 10)%4096
  let imm := ((w >>> 5)%65536) <<< (16*((w >>> 21)%4))
  let x := a.r n
  let y := a.r m
  let u := a.v n
  let v := a.v m
  match kind with
  | .loadStore k unscaled => single a w k unscaled
  | .pair k => double a w k
  | .addr => some (a.put d (page pc w + 2))
  | .plus => some (a.shift d n (fun t => t + off))
  | .minus => some (a.shift d n (fun t => t + size - off))
  | .literal => some (a.put d (imm%size+2))
  | .insert => some (a.data d (a.r d))
  | .invert | .bias => some (a.data d true)
  | .mask51 | .mask8 | .mask1 | .bitfield | .narrow => some (a.data d x)
  | .bfi => some (a.data d (a.r d && x))
  | .timesAdd | .wide => some (a.data d (x && y && a.r (reg w 10)))
  | .timesHi | .extract | .add | .sub | .andX | .andW | .orW => some (a.data d (x && y))
  | .adds => some (a.adds d (x && y))
  | .adc => some (a.data d (x && y && a.flags))
  | .inc => some (a.data d (x && a.flags))
  | .orX => if n = 31 then some (a.put d (a.x m)) else some (a.data d (x && y))
  | .cmp => some {a with flags := x && y}
  | .testByte => some {a with flags := x}
  | .eq | .ne => some (a.data d a.flags)
  | .low | .high => some (a.data d u)
  | .fromX | .dup => some (a.vec d x)
  | .zero => some (a.vec d true)
  | .zip | .ext | .vsub | .vadd | .vand | .vor => some (a.vec d (u && v))
  | .acc => some (a.vec d (a.v d && u))
  | .sel | .keep | .replace => some (a.vec d (a.v d && u && v))
  | _ => none

abbrev Calls := Nat → T → Option T
def invoke (call : Calls) (pc w : Nat) (a : T) :=
  let frame := if w >>> 26 == 37 then a.put 30 ((pc+4)%size+2) else a
  call (GuardControl.target pc w) frame

def next (call : Calls) (pc w : Nat) (a : T) :=
  match decode w with
  | .bl | .tail => invoke call pc w a
  | .ret => some a
  | kind => op pc w a kind

def block (call : Calls) (pc : Nat) (ws : List Nat) (a : T) :=
  ws.zipIdx.foldlM (fun t (w,i) => next call (pc+4*i) w t) a

def noneLeft : Calls := fun _ _ => none

def need := [9,10,11,12,13,14]
def low := need.foldl (fun k i => patch k i 1 1) 0
def result (a : T) : T :=
  let b : T := {a with g := patch a.g 0 21 low,flags := false}
  b.set 8 (a.raw 8)

def squares (a : T) : Option T := do
  guard (a.r 1)
  let t ← block noneLeft powLastEntry (powLast.take 5) a
  guard (need.all (fun i => t.r i))
  block noneLeft (powLastEntry+340) (powLast.drop 85) (result t)

def leaves : Calls := fun pc a =>
  if pc = blackBoxEntry then block noneLeft pc blackBox a
  else if pc = timesEntry then block noneLeft pc times a
  else if pc = packEntry then block noneLeft pc pack a
  else if pc = twiceEntry then block noneLeft pc twice a
  else if pc = powLastEntry then squares a
  else noneLeft pc a

def fields : Calls := fun pc a =>
  if pc = ctEqEntry then block leaves pc ctEq a
  else if pc = powEntry then block leaves pc pow a
  else leaves pc a

def ratio : Calls := fun pc a =>
  if pc = sqrtRatioEntry then block fields pc sqrtRatio a else fields pc a

def curve : Calls := fun pc a =>
  if pc = step1Entry then block ratio pc step1 a else ratio pc a

def frame (p n : Nat) : T :=
  let a : T := {bits := mask p n}
  (a.set 31 (top+2)).set 0 (p+2)
def key := (frame (top+336) 32).set 8 (top+168+2)
def point := frame top 160
def start := block curve decompressEntry (decompress.take 11) key
def finish (a : T) (ok : Bool) : Option T := do
  let t ← if ok then block curve (decompressEntry+48) ((decompress.drop 12).take 63) a
           else next curve (decompressEntry+304) decompress[76]! a
  block curve (decompressEntry+308) (decompress.drop 77) t
def comparison := block fields smallOrderEntry (smallOrder.take 150) point
def last (t : T) := block fields (smallOrderEntry+600) (smallOrder.drop 150) t

def valid : Bool :=
  (start.map fun a => a.r 8 && [false,true].all fun b =>
    ((finish a b).map (fun t => sameBytes t (top+168) 8 &&
      (!b || sameBytes t (top+176) 160))).getD false).getD false &&
  (comparison.map fun a => a.r 0 && a.r 19 &&
    ((last a).map (fun t => t.r 0)).getD false).getD false

end Fastpq.Security.DeployDalekFlow
