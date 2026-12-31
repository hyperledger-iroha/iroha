import FastpqDeployDalekDecode

/-! Semantics for the arithmetic, SIMD and memory operations in the
linked Dalek routines. Byte memory records initialization. A missing
byte or an out-of-range store invalidates the trace. Comparisons and
carry are the only condition codes read by these words. -/
namespace Fastpq.Security.DeployDalekMachine
open DeployDalekDecode (Op decode reg)
open NoritoProof (Bytes)
set_option maxRecDepth 20000
set_option maxHeartbeats 800000

def size := 2^64
def half := 2^32
def pair (lo hi : Nat) := lo%size + size*(hi%size)
def each (f : Nat → Nat → Nat) (a b : Nat) :=
  pair (f (a%size) (b%size)) (f (a/size) (b/size))
def blend (mask yes no : Nat) := no ^^^ (mask &&& (yes ^^^ no))
def sext (x bits : Nat) :=
  if x < 2^(bits-1) then x else x+size-2^bits

abbrev Mem := Array (Option UInt8)
structure State where
  g : Array Nat := Array.replicate 32 0
  q : Array Nat := Array.replicate 32 0
  mem : Mem := Array.replicate 2560 none
  c : Bool := false
  z : Bool := false
  ok : Bool := true

def State.raw (s : State) (i : Nat) := s.g[i]?.getD 0
def State.x (s : State) (i : Nat) := if i = 31 then 0 else s.raw i
def State.v (s : State) (i : Nat) := s.q[i]?.getD 0
def State.base (s : State) (i a : Nat) := {s with g := s.g.setIfInBounds i (a%size)}
def State.put (s : State) (i a : Nat) := if i = 31 then s else s.base i a
def State.vec (s : State) (i a : Nat) := {s with q := s.q.setIfInBounds i (a%2^128)}
def State.check (s : State) (ok : Bool) := {s with ok := s.ok && ok}
def State.sp (s : State) := s.raw 31

def literals : List (Nat × Bytes) :=
  [(DeployDalekWords.sqrtM1Entry,DeployDalekWords.sqrtM1),
   (DeployWords.oneEntry,DeployWords.one),(DeployWords.dalekBiasEntry,DeployWords.dalekBias),
   (DeployWords.dalekUnitEntry,DeployWords.dalekUnit),
   (DeployWords.dalekIdentityEntry,DeployWords.dalekIdentity),
   (DeployWords.dalekCurveEntry,DeployWords.dalekCurve)]

def read (m : Mem) (a : Nat) : Option UInt8 :=
  if a < m.size then m[a]?.join else
    literals.findSome? fun (p,b) => if p ≤ a then b[a-p]? else none

def bytes (m : Mem) (p count : Nat) : Bytes :=
  (List.range count).map fun i => (read m (p+i)).getD 0

def load (m : Mem) (p width : Nat) : Nat × Bool :=
  (List.range width).foldl (fun (x,b) i =>
    let t := read m (p+i)
    (x + ((t.getD 0).toNat <<< (8*i)), b && t.isSome)) (0,true)

def write (m : Mem) (p : Nat) (b : Bytes) :=
  b.zipIdx.foldl (fun a (v,i) => a.setIfInBounds (p+i) (some v)) m

def store (m : Mem) (p width val : Nat) :=
  (List.range width).foldl (fun a i =>
    a.setIfInBounds (p+i) (some (val >>> (8*i)).toUInt8)) m

def access (s : State) (ld : Bool) (p width i : Nat) :=
  if ld then
    let (x,ok) := load s.mem p width
    if width = 16 then (s.check ok).vec i x else (s.check ok).put i x
  else
    let x := if width = 16 then s.v i else s.x i
    {s with mem := store s.mem p width x, ok := s.ok && p+width ≤ s.mem.size}

def single (s : State) (w width : Nat) (unscaled : Bool) :=
  let off := if unscaled then sext ((w >>> 12)%512) 9 else (w >>> 10)%4096 * width
  let p := (s.raw (reg w 5)+off)%size
  access s (w.testBit 22) p width (reg w 0)

def double (s : State) (w width : Nat) :=
  let rn := reg w 5
  let mode := (w >>> 23)%4
  let base := s.raw rn
  let endp := (base + sext ((w >>> 15)%128) 7 * width)%size
  let p := if mode = 1 then base else endp
  let t := access s (w.testBit 22) p width (reg w 0)
  let u := access t (w.testBit 22) (p+width) width (reg w 10)
  if mode = 2 then u else u.base rn endp

def page (pc w : Nat) :=
  let k := ((w >>> 5)%2^19)*4 + (w >>> 29)%4
  (pc/4096*4096 + sext k 21 * 4096)%size

def bits (x r top : Nat) :=
  if r ≤ top then (x >>> r)%2^(top+1-r) else (x%2^(top+1)) <<< (64-r)

def op (pc w : Nat) (s : State) (kind : Op) : State :=
  let d := reg w 0
  let n := reg w 5
  let m := reg w 16
  let a := s.x n
  let b := s.x m
  let u := s.v n
  let v := s.v m
  let t := s.v d
  let sh := (w >>> 10)%64
  let off := (w >>> 10)%4096
  let shift := 16*((w >>> 21)%4)
  let imm := ((w >>> 5)%65536) <<< shift
  match kind with
  | .loadStore k unscaled => single s w k unscaled
  | .pair k => double s w k
  | .addr => s.put d (page pc w)
  | .plus => s.base d (s.raw n + off)
  | .minus => s.base d (s.raw n + size - off)
  | .literal => s.put d imm
  | .insert => s.put d (blend (65535 <<< shift) imm (s.x d))
  | .invert => s.put d (size-1-imm)
  | .bias => s.put d 0x7ffffffffffff0
  | .mask51 => s.put d (a%2^51)
  | .mask8 => s.put d (a%256)
  | .mask1 => s.put d (a%2)
  | .bitfield => s.put d (bits a ((w >>> 16)%64) sh)
  | .narrow => s.put d ((a%half) >>> 7)
  | .bfi => s.put d ((s.x d%8 + 8*a)%half)
  | .timesAdd => s.put d (a*b+s.x (reg w 10))
  | .wide => s.put d (a%half*(b%half)+s.x (reg w 10))
  | .timesHi => s.put d (a*b/size)
  | .extract => s.put d ((a*size+b) >>> sh)
  | .add => s.put d (a + (if w.testBit 22 then b >>> sh else b <<< sh))
  | .adds =>
    let x := a + (b <<< sh)%size
    {(s.put d x) with c := decide (size ≤ x), z := x%size == 0}
  | .adc => s.put d (a+b+s.c.toNat)
  | .inc => s.put d (a+s.c.toNat)
  | .sub => s.put d (a+size-b)
  | .andX => s.put d (a &&& b)
  | .andW => s.put d ((a &&& b)%half)
  | .orX => s.put d (a ||| b)
  | .orW => s.put d ((a ||| (b <<< sh))%half)
  | .cmp => {s with z := a%half == b%half, c := decide (b%half ≤ a%half)}
  | .testByte => {s with z := a%256 == 0, c := false}
  | .eq => s.put d s.z.toNat
  | .ne => s.put d (!s.z).toNat
  | .countdown =>
    let x := s.x 1%half
    {(s.put 1 ((x+half-1)%half)) with z := x == 1, c := x != 0}
  | .low => s.put d u
  | .high => s.put d (u/size)
  | .fromX => s.vec d a
  | .dup => s.vec d (pair a a)
  | .zero => s.vec d 0
  | .zip => s.vec d (pair u v)
  | .ext => s.vec d (pair (u/size) v)
  | .acc => s.vec d (each (fun x y => x + (y >>> 51)) t u)
  | .vsub => s.vec d (each (fun x y => x+size-y) u v)
  | .vadd => s.vec d (each (· + ·) u v)
  | .vand => s.vec d (u &&& v)
  | .vor => s.vec d (u ||| v)
  | .sel => s.vec d (blend t u v)
  | .keep => s.vec d (blend v t u)
  | .replace => s.vec d (blend v u t)
  | _ => s.check false

end Fastpq.Security.DeployDalekMachine
