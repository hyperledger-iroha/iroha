import FastpqDeployDalekMachine

/-! Execute the linked Dalek words at preferred addresses. Straight-line
blocks end at the transfers enumerated in DeployDalekDecode.covered.
BL checks the callee's restored SP, saved registers and link at return.
The CT comparison ends with a tail branch to the byte round trip. -/
namespace Fastpq.Security.DeployDalekCalls
open DeployDalekWords DeployDalekMachine DeployDalekDecode
open DeployWords (blackBox blackBoxEntry step1 step1Entry decompress decompressEntry
  smallOrder smallOrderEntry)
open NoritoProof (Bytes)
set_option maxRecDepth 18000
set_option maxHeartbeats 1200000

abbrev Calls := Nat → State → State

def preserved (s t : State) : Bool :=
  s.sp == t.sp && s.sp%16 == 0 &&
    (List.range 13).all (fun i => s.x (18+i) == t.x (18+i))

def invoke (call : Calls) (pc w : Nat) (s : State) :=
  let frame := if w >>> 26 == 37 then s.put 30 (pc+4) else s
  let t := call (GuardControl.target pc w) frame
  t.check (preserved frame t)

def next (call : Calls) (pc w : Nat) (s : State) :=
  match decode w with
  | .bl | .tail => invoke call pc w s
  | .ret => s
  | kind => op pc w s kind

def block (call : Calls) (pc : Nat) (ws : List Nat) (s : State) :=
  ws.zipIdx.foldl (fun t (w,i) => next call (pc+4*i) w t) s

def noneLeft : Calls := fun _ t => t.check false

def before (s : State) := block noneLeft powLastEntry (powLast.take 5) s
def body (s : State) := block noneLeft (powLastEntry+20) ((powLast.drop 5).take 79) s
def repeatBody : Nat → State → State
  | 0,s => s
  | n+1,s =>
    let t := body s
    repeatBody n (t.check (t.z == (n == 0)))

def squares (s : State) :=
  let n := s.x 1%half
  let t := repeatBody n ((before s).check (n != 0 && n ≤ 100))
  block noneLeft (powLastEntry+340) (powLast.drop 85) t

def leaves : Calls := fun pc s =>
  if pc = blackBoxEntry then block noneLeft pc blackBox s
  else if pc = timesEntry then block noneLeft pc times s
  else if pc = packEntry then block noneLeft pc pack s
  else if pc = twiceEntry then block noneLeft pc twice s
  else if pc = powLastEntry then squares s
  else noneLeft pc s

def fields : Calls := fun pc s =>
  if pc = ctEqEntry then block leaves pc ctEq s
  else if pc = powEntry then block leaves pc pow s
  else leaves pc s

def ratio : Calls := fun pc s =>
  if pc = sqrtRatioEntry then block fields pc sqrtRatio s else fields pc s

def curve : Calls := fun pc s =>
  if pc = step1Entry then block ratio pc step1 s else ratio pc s

def start (s : State) := block curve decompressEntry (decompress.take 11) s

def finish (s : State) :=
  let t := if s.x 8%half = 0 then next curve (decompressEntry+304) decompress[76]! s
           else block curve (decompressEntry+48) ((decompress.drop 12).take 63) s
  block curve (decompressEntry+308) (decompress.drop 77) t

def compareXY (s : State) := block fields smallOrderEntry (smallOrder.take 150) s
def conclude (s : State) := block fields (smallOrderEntry+600) (smallOrder.drop 150) s

/-- A private stack followed by the validator's caller frame. The first
call reads the staged key at +336 and writes the option at +168. The
second call sees the 160-byte copy at offset zero. -/
def top := 2176
def initial (bytes : Bytes) (p : Nat) :=
  let s : State := {}
  let t := {s with mem := write s.mem p bytes}
  ((t.base 31 top).put 0 p).put 30 0x100000004

def keyFrame (key : Bytes) := (initial key (top+336)).put 8 (top+168)
def pointFrame (point : Bytes) := initial point top
def decompressed (key : Bytes) := finish (start (keyFrame key))
def point (key : Bytes) := bytes (decompressed key).mem (top+176) 160
def comparisons (p : Bytes) :=
  let t := compareXY (pointFrame p)
  ((t.x 19).toUInt32,(t.x 0).toUInt32)

def tag (s : State) := (load s.mem (top+168) 8).1
def payload (s : State) := bytes s.mem (top+176) 160

def inspect (input t : State) : Option UInt32 :=
  let u := conclude t
  if t.g.size = 32 ∧ t.sp = 1440 ∧ t.mem.size = 2560 ∧
     u.ok ∧ preserved input u ∧ u.x 0 ≤ 1 then some (u.x 0).toUInt32
  else none

def measure (s : State) : Option (UInt64 × UInt32) :=
  if tag s = 0 then some (0,0)
  else if (load s.mem (top+176) 160).2 then
    (inspect (pointFrame (payload s)) (compareXY (pointFrame (payload s)))).map fun b => (1,b)
  else none

def diagnostic (key : Bytes) : Option (UInt64 × UInt32) :=
  let frame := keyFrame key
  let s := decompressed key
  if key.length = 32 ∧ s.ok ∧ preserved frame s ∧
      (load s.mem (top+168) 8).2 ∧ tag s ≤ 1 then measure s
  else none

end Fastpq.Security.DeployDalekCalls
