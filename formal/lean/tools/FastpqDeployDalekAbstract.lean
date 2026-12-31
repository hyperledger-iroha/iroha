import FastpqDeployDalekLoop

/-! Track register identities, scalar spills and initialized bytes through
the two linked routines. Constants denote exact words. Values starting
at 2^64 name arbitrary data. Only constants may be used as addresses.
A store invalidates every overlapping eight-byte slot, including on
unaligned vector writes. The array of slots is packed into a natural
number to make the checked reductions independent of a host evaluator. -/
namespace Fastpq.Security.DeployDalekAbstract
open DeployDalekDecode (Op reg decode)
open DeployDalekMachine (size half sext page literals)
open DeployDalekWords
open DeployWords (blackBox blackBoxEntry step1 step1Entry decompress decompressEntry
  smallOrder smallOrderEntry)
open DeployDalekCalls (top)
set_option maxRecDepth 32000
set_option maxHeartbeats 3000000

def unit : Nat := 2^80
def slot (a i : Nat) := a / unit^i % unit
def patch (a lo n x : Nat) := a % unit^lo + unit^lo * (x + unit^n * (a / unit^(lo+n)))
def field (bits p n : Nat) := bits / 2^p % 2^n
def mask (p n : Nat) := (2^n-1) * 2^p

structure A where
  regs : Nat := 0
  cells : Nat := 0
  bits : Nat := 0
  clock : Nat := size
  deriving Repr, DecidableEq

def A.raw (a : A) (i : Nat) := slot a.regs i
def A.x (a : A) (i : Nat) := if i = 31 then 0 else a.raw i
def A.set (a : A) (i x : Nat) := {a with regs := patch a.regs i 1 x}
def A.put (a : A) (i x : Nat) := if i = 31 then a else a.set i x
def A.fresh (a : A) (i : Nat) : Option A :=
  if a.clock + 1 < unit then some {(a.set i a.clock) with clock := a.clock+1} else none
def A.arbitrary (a : A) (i : Nat) := if i = 31 then some a else a.fresh i
def A.sp (a : A) := a.raw 31

def literal (p n : Nat) : Bool :=
  (List.range n).all fun i =>
    (literals.findSome? fun (q,b) => if q ≤ p+i then b[p+i-q]? else none).isSome

def ready (a : A) (p n : Nat) : Bool :=
  if 2560 ≤ p then literal p n else field a.bits p n == 2^n-1

def span (p n : Nat) := (p+n+7)/8-p/8
def token (a : A) (p n i : Nat) :=
  if n = 8 ∧ p%8 = 0 then a.x i + 1 else 0

def written (a : A) (p n i : Nat) : A :=
  {a with bits := a.bits ||| mask p n,
          cells := patch a.cells (p/8) (span p n) (token a p n i)}

def fetch (a : A) (p n i : Nat) : Option A :=
  if n = 16 then some a
  else if p < 2560 ∧ n = 8 ∧ p%8 = 0 ∧ slot a.cells (p/8) ≠ 0 then
    some (a.put i (slot a.cells (p/8)-1))
  else a.arbitrary i

def access (a : A) (ld : Bool) (p n i : Nat) : Option A :=
  if ld then
    if ready a p n then fetch a p n i else none
  else if p+n ≤ 2560 ∧ 0 < n then some (written a p n i) else none

def single (a : A) (w width : Nat) (unscaled : Bool) : Option A :=
  let off := if unscaled then sext ((w >>> 12)%512) 9 else (w >>> 10)%4096 * width
  let base := a.raw (reg w 5)
  if base < size then access a (w.testBit 22) ((base+off)%size) width (reg w 0) else none

def double (a : A) (w width : Nat) : Option A := do
  let rn := reg w 5
  let mode := (w >>> 23)%4
  let base := a.raw rn
  guard (base < size)
  let endp := (base + sext ((w >>> 15)%128) 7 * width)%size
  let p := if mode = 1 then base else endp
  let t ← access a (w.testBit 22) p width (reg w 0)
  let u ← access t (w.testBit 22) (p+width) width (reg w 10)
  return if mode = 2 then u else u.set rn endp

def op (pc w : Nat) (a : A) (kind : Op) : Option A :=
  let d := reg w 0
  let n := reg w 5
  let m := reg w 16
  let off := (w >>> 10)%4096
  let imm := ((w >>> 5)%65536) <<< (16*((w >>> 21)%4))
  match kind with
  | .loadStore k unscaled => single a w k unscaled
  | .pair k => double a w k
  | .addr => some (a.put d (page pc w))
  | .plus => if a.raw n < size then some (a.set d ((a.raw n+off)%size)) else a.fresh d
  | .minus => if a.raw n < size then some (a.set d ((a.raw n+size-off)%size)) else a.fresh d
  | .literal => some (a.put d (imm%size))
  | .orX => if n = 31 then some (a.put d (a.x m)) else a.arbitrary d
  | .insert | .invert | .bias | .mask51 | .mask8 | .mask1 | .bitfield | .narrow | .bfi
  | .timesAdd | .timesHi | .wide | .extract | .add | .adds | .sub | .adc | .inc
  | .andX | .andW | .orW | .eq | .ne | .low | .high => a.arbitrary d
  | .cmp | .testByte | .fromX | .dup | .zero | .zip | .ext | .acc
  | .vsub | .vadd | .vand | .vor | .sel | .keep | .replace => some a
  | _ => none

abbrev Calls := Nat → A → Option A

def preserved (a b : A) : Bool :=
  a.sp == b.sp && a.sp < size && a.sp%16 == 0 &&
    (List.range 13).all (fun i => a.x (18+i) == b.x (18+i))

def invoke (call : Calls) (pc w : Nat) (a : A) : Option A := do
  let frame := if w >>> 26 == 37 then a.put 30 ((pc+4)%size) else a
  let t ← call (GuardControl.target pc w) frame
  guard (preserved frame t)
  return t

def next (call : Calls) (pc w : Nat) (a : A) :=
  match decode w with
  | .bl | .tail => invoke call pc w a
  | .ret => some a
  | kind => op pc w a kind

def block (call : Calls) (pc : Nat) (ws : List Nat) (a : A) :=
  ws.zipIdx.foldlM (fun t (w,i) => next call (pc+4*i) w t) a

def noneLeft : Calls := fun _ _ => none

def erase (a : A) (i : Nat) := if i = 8 ∨ i = 9 ∨ i = 18 then some a else a.fresh i

def squares (a : A) : Option A := do
  guard (a.x 1 < size ∧ 0 < a.x 1%half ∧ a.x 1%half ≤ 100)
  let s ← block noneLeft powLastEntry (powLast.take 5) a
  let t ← (List.range 21).foldlM erase s
  block noneLeft (powLastEntry+340) (powLast.drop 85) t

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

def initial (p n : Nat) :=
  let a : A := { bits := mask p n }
  ((a.set 31 top).put 0 p).put 30 0x100000004

def keyFrame := (initial (top+336) 32).put 8 (top+168)
def pointFrame := initial top 160
def start := block curve decompressEntry (decompress.take 11) keyFrame

def finish (a : A) (ok : Bool) : Option A := do
  let t ← if ok then block curve (decompressEntry+48) ((decompress.drop 12).take 63) a
           else next curve (decompressEntry+304) decompress[76]! a
  block curve (decompressEntry+308) (decompress.drop 77) t

def compareXY := block fields smallOrderEntry (smallOrder.take 150) pointFrame
def conclude (a : A) := block fields (smallOrderEntry+600) (smallOrder.drop 150) a

def tag (a : A) := slot a.cells ((top+168)/8)
def outcome (ok : Bool) (a : A) :=
  preserved keyFrame a && tag a == (if ok then 2 else 1) &&
    (!ok || ready a (top+176) 160)

def small (a : A) := a.sp == 1440 &&
  ((conclude a).map (preserved pointFrame)).getD false

def valid : Bool :=
  (start.map fun s => [false,true].all fun b =>
    ((finish s b).map (outcome b)).getD false).getD false &&
  (compareXY.map small).getD false

end Fastpq.Security.DeployDalekAbstract
