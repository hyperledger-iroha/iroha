import FastpqGroupSchedule
import FastpqGroupText
import FastpqGroupArithmetic
import FastpqGroupWindows
import FastpqInvCombine
import FastpqInvSetup
import FastpqSignatureRoute
import FastpqReturnPoint

/-! Differential replay of the inlined Graviola 0.4.5 arm64 double-scalar
routine on the signed transfer fixture. Decode all linked words and run
from the four arguments supplied by the signature path. Compare the eight
output words to independently computed affine coordinates before executing
the encoding and comparison. At each inversion round check the signed
inputs, both modular cofactors and the matrix emitted by the register
code. Test the signing and external entry digests separately. These
are concrete executions of the instruction forms in this capture.
TODO: refine slot operations to byte memory. -/
namespace Fastpq.Security.GroupReplay
open SignatureInput (Point)
open SignatureRoute (install operands)
set_option maxRecDepth 8192
set_option maxHeartbeats 1600000

private def entrySP : Nat := WideStack.sp ChallengeInputs.caller
private def bottom : Nat := entrySP - 1696
private def output : Nat := entrySP + 512
private def table : Array UInt64 := (GroupText.constants.map Nat.toUInt64).toArray

/- Internally register 31 denotes XZR and 32 denotes SP. -/
private def base (r : Nat) := if r = 31 then 32 else r

private structure Flags where
  n : Bool := false
  z : Bool := false
  c : Bool := false
  v : Bool := false

private def condition (f : Flags) (cc : Nat) : Bool :=
  match cc with
  | 0 => f.z
  | 1 => !f.z
  | 2 => f.c
  | 3 => !f.c
  | 4 => f.n
  | 5 => !f.n
  | 6 => f.v
  | 7 => !f.v
  | 8 => f.c && !f.z
  | 9 => !f.c || f.z
  | 10 => f.n == f.v
  | 11 => f.n != f.v
  | 12 => f.n == f.v && !f.z
  | 13 => f.n != f.v || f.z
  | _ => true

private def negative (x : UInt64) : Bool := x >>> 63 != 0

private def nzcv (x y z : UInt64) (carry : Bool) : Flags :=
  ⟨negative z,z == 0,decide (z < x) || (carry && z == x),
    negative x == negative y && negative x != negative z⟩

private def signExtend (x : UInt64) (width : Nat) : UInt64 :=
  let sign := (1 : UInt64) <<< (width-1).toUInt64
  (x ^^^ sign) - sign

private def mask (n : Nat) := (2^n-1 : Nat).toUInt64

/-- Logical immediates use a rotated run of ones repeated across the word. -/
private def immediate (w : Nat) : Option UInt64 := do
  let n := w / 2^22 % 2
  let s := w / 2^10 % 64
  let r := w / 2^16 % 64
  let width := 2 ^ (n*64+63-s).log2
  let ones := s % width + 1
  guard (width > 1 ∧ ones < width)
  let lo := 2^ones-1
  let shift := r%width
  let run := lo / 2^shift + lo % 2^shift * 2^(width-shift)
  return (run * ((2^64-1)/(2^width-1))).toUInt64

private inductive Arg where
  | literal (value : UInt64)
  | reg (i : Nat)
  | left (i : Nat) (amount : UInt64)
  | signed (i : Nat) (amount : Nat)

private inductive Op where
  | literal (d : Nat) (value keep : UInt64)
  | arith (d n : Nat) (rhs : Arg) (sub carry flags : Bool)
  | logical (d n : Nat) (rhs : Arg) (mode : Nat)
  | select (d n m cc mode : Nat)
  | compare (n m cc : Nat) (fallback : Flags)
  | product (d n m a : Nat) (sub : Bool)
  | high (d n m : Nat) (signed : Bool)
  | shift (d n m : Nat)
  | field (d n lo width : Nat) (signed : Bool)
  | extract (d n m : Nat) (amount : UInt64)
  | transfer (d n : Nat) (off : Arg) (read : Bool)
  | pair (d t n : Nat) (off : UInt64) (read pre post : Bool)
  | jump (pc : Nat) (link : Bool)
  | nonzero (pc n : Nat)
  | branch (pc cc : Nat)
  | ret (n : Nat)

/-- Keep only the encodings used by the pinned executable. PC is a byte
address in the text segment. All flags and registers are updated at run time. -/
private def decode (pc w : Nat) : Option Op := do
  let d := w%32
  let n := w/32%32
  let t := w/1024%32
  let m := w/65536%32
  let k := w/2^21
  let cc := w/4096%16
  let mode := w/2^29%4
  let bits := w/1024%64
  let rot := w/65536%64
  if k == 0x480 then
    let pages := w/32%2^19*4 + w/2^29%4
    return .literal d ((pc/4096+pages)*4096).toUInt64 0
  if [0x494,0x497,0x694,0x695,0x697,0x795,0x796,0x797].contains k then
    let sh := (16*(k%4)).toUInt64
    let v := (w/32%65536).toUInt64 <<< sh
    if mode == 0 then return .literal d (~~~v) 0
    return .literal d v (if mode == 3 then ~~~(65535 <<< sh) else 0)
  if [0x492,0x590,0x592,0x792,0x793].contains k then
    let imm ← immediate w
    return .logical d n (.literal imm) mode
  if [0x450,0x550,0x650,0x750].contains k then
    guard (bits = 0)
    return .logical d n (.reg m) mode
  if [0x488,0x489,0x48a,0x588,0x688,0x788].contains k then
    let imm := (w/1024%4096 * (if w/2^22%2 = 1 then 4096 else 1)).toUInt64
    return .arith (if mode%2 == 1 then d else base d) (base n) (.literal imm)
      (mode ≥ 2) false (mode%2 == 1)
  if [0x458,0x45c,0x558,0x658,0x758].contains k then
    let arg := if k == 0x45c then Arg.signed m bits else Arg.left m bits.toUInt64
    return .arith d n arg (mode ≥ 2) false (mode%2 == 1)
  if [0x4d0,0x5d0,0x6d0,0x7d0].contains k then
    guard (bits = 0)
    return .arith d n (.reg m) (mode ≥ 2) true (mode%2 == 1)
  if k == 0x4d4 || k == 0x6d4 then
    guard (bits%4 ≤ 1)
    return .select d n m cc (mode+bits%2)
  if k == 0x7d2 then
    guard (bits%4 = 0 ∧ d < 16)
    return .compare n m cc ⟨d ≥ 8,d/4%2 == 1,d/2%2 == 1,d%2 == 1⟩
  if k == 0x4d8 then return .product d n m t (bits ≥ 32)
  if k == 0x4da || k == 0x4de then
    guard (bits = 31)
    return .high d n m (k == 0x4da)
  if k == 0x4d6 && bits == 9 then return .shift d n m
  if [0x49a,0x49b,0x69a,0x69b].contains k then
    guard (rot ≤ bits)
    return .field d n rot (bits-rot+1) (k < 0x600)
  if k == 0x49e then return .extract d n m bits.toUInt64
  if k == 0x7c3 && bits == 30 then return .transfer d (base n) (.left m 3) true
  if k == 0x7c8 || k == 0x7ca then
    return .transfer d (base n) (.literal (w/1024%4096*8).toUInt64) (k == 0x7ca)
  if [0x546,0x548,0x54a,0x54d].contains k then
    let offset := signExtend (w/32768%128).toUInt64 7 * 8
    return .pair d t (base n) offset (k == 0x546 || k == 0x54a) (k == 0x54d) (k == 0x546)
  if k == 0xa0 || k == 0x4a0 then return .jump (pc + w%2^26*4) (k == 0x4a0)
  if k == 0x2a7 || k == 0x5af then
    let target := (pc.toUInt64 + signExtend (w/32%2^19).toUInt64 19 * 4).toNat
    if k == 0x5af then return .nonzero target d
    guard (d < 16)
    return .branch target d
  if w == 0xd65f03c0 then return .ret n
  none

private structure CPU where
  pc : Nat
  x : Array UInt64
  mem : Array (Option UInt64)
  flags : Flags := {}
  calls : Nat := 0
  returns : Nat := 0
  loads : Nat := 0
  stores : Nat := 0
  constants : Nat := 0
  outMask : Nat := 0
  minSP : Nat := entrySP

private def reg (s : CPU) (r : Nat) := s.x[r]!

private def read (s : CPU) : Arg → UInt64
  | .literal v => v
  | .reg r => reg s r
  | .left r k => reg s r <<< k
  | .signed r k => signExtend (reg s r >>> k.toUInt64) (64-k)

private def set (s : CPU) (d : Nat) (v : UInt64) : CPU :=
  if d == 31 then s else
    {s with x := s.x.set! d v, minSP := if d == 32 then min s.minSP v.toNat else s.minSP}

private def highHalf (x y : UInt64) (signed : Bool) :=
  let hi := (x.toNat*y.toNat/2^64).toUInt64
  let p := if signed && negative x then hi-y else hi
  if signed && negative y then p-x else p

private def arithmetic (s : CPU) (d : Nat) (x y : UInt64)
    (sub carry flags : Bool) : CPU :=
  let y := if sub then ~~~y else y
  let c := if carry then s.flags.c else sub
  let z := x + y + (if c then 1 else 0)
  let s := if flags then {s with flags := nzcv x y z c} else s
  set s d z

private def choose (s : CPU) (d n m cc mode : Nat) :=
  let y := reg s m
  let z := if condition s.flags cc then reg s n else
    match mode with
    | 0 => y
    | 1 => y+1
    | 2 => ~~~y
    | _ => 0-y
  set s d z

/-- Each slot denotes one aligned 64-bit little-endian word. Uninitialized
slots stay empty until a store. The input regions and table are read-only. -/
private def load (s : CPU) (r addr : Nat) : Except String CPU := do
  if addr%8 != 0 then throw s!"unaligned load {addr}"
  if addr ≥ GroupText.table then
    let index := (addr-GroupText.table)/8
    let some value := table[index]? | throw s!"invalid table read {addr}"
    unless index == s.constants%96 do throw "unexpected fixed-base table address"
    return set {s with loads := s.loads+1,constants := s.constants+1} r value
  if addr < (reg s 32).toNat || addr < bottom then throw s!"load below frame {addr}"
  let some (some v) := s.mem[(addr-bottom)/8]? | throw s!"missing frame word at {addr}"
  return set {s with loads := s.loads+1} r v

private def store (s : CPU) (addr : Nat) (v : UInt64) : Except String CPU := do
  let out := output ≤ addr && addr < output+64
  let spill := s.pc ≤ GroupText.entry+16 && entrySP-64 ≤ addr && addr < entrySP
  let work := bottom ≤ addr && (reg s 32).toNat ≤ addr && addr < entrySP-64
  unless addr%8 == 0 && (work || spill || out) do throw s!"invalid frame store {addr}"
  let bits := if out then s.outMask ||| (1 <<< ((addr-output)/8)) else s.outMask
  let mem := s.mem.set! ((addr-bottom)/8) (some v)
  return {s with mem,stores := s.stores+1,outMask := bits}

private def step (s : CPU) (op : Op) : Except String CPU := do
  let s := {s with pc := s.pc+4}
  match op with
  | .literal d value keep => return set s d ((reg s d &&& keep) ||| value)
  | .arith d n rhs sub carry flags =>
    return arithmetic s d (reg s n) (read s rhs) sub carry flags
  | .logical d n rhs mode =>
    let x := reg s n
    let y := read s rhs
    let z := if mode == 1 then x ||| y else if mode == 2 then x ^^^ y else x &&& y
    let s := if mode == 3 then {s with flags := ⟨negative z,z == 0,false,false⟩} else s
    return set s d z
  | .select d n m cc mode => return choose s d n m cc mode
  | .compare n m cc fallback =>
    if condition s.flags cc then return arithmetic s 31 (reg s n) (reg s m) true false true
    return {s with flags := fallback}
  | .product d n m a sub =>
    let v := reg s n * reg s m
    return set s d (if sub then reg s a - v else reg s a + v)
  | .high d n m signed => return set s d (highHalf (reg s n) (reg s m) signed)
  | .shift d n m => return set s d (reg s n >>> (reg s m &&& 63))
  | .field d n lo width signed =>
    let t := (reg s n >>> lo.toUInt64) &&& mask width
    return set s d (if signed then signExtend t width else t)
  | .extract d n m amount =>
    return set s d ((reg s n <<< (64-amount)) ||| (reg s m >>> amount))
  | .transfer d n off isLoad =>
    let addr := (reg s n + read s off).toNat
    if isLoad then load s d addr else store s addr (reg s d)
  | .pair d t n off isLoad pre post =>
    let loc := reg s n
    let addr := (if post then loc else loc+off).toNat
    let s ← if isLoad then do
      let s ← load s d addr
      load s t (addr+8)
    else do
      let s ← store s addr (reg s d)
      store s (addr+8) (reg s t)
    return if pre || post then set s n (loc+off) else s
  | .jump target link =>
    let s := if link then set {s with calls := s.calls+1} 30 s.pc.toUInt64 else s
    return {s with pc := target}
  | .nonzero target n => return if reg s n != 0 then {s with pc := target} else s
  | .branch target cc => return if condition s.flags cc then {s with pc := target} else s
  | .ret n => return {s with pc := (reg s n).toNat,returns := s.returns+1}

private def program : Except String (Array Op) := do
  let words := GroupText.text.toArray
  unless words.size == 5546 do throw "incorrect group text length"
  let mut code := #[]
  for i in [:words.size] do
    let some instr := decode (GroupText.entry+i*4) words[i]!
      | throw s!"unsupported word {i} encoding {words[i]!}"
    code := code.push instr
  return code

private def initial (k : Nat) (q : Point) (s : Nat) : CPU := Id.run do
  let mut m : Array (Option UInt64) := Array.replicate ((output+64-bottom)/8) none
  for (p,v) in [(entrySP,s),(entrySP+32,k),(entrySP+304,q.x),(entrySP+336,q.y),
      (output,0),(output+32,0)] do
    for i in [:4] do
      m := m.set! ((p-bottom)/8+i) (some (v/2^(64*i)).toUInt64)
  let mut x : Array UInt64 := Array.replicate 33 0
  let a := ChallengeInputs.caller
  for (r,v) in [(0,output.toUInt64),(1,(entrySP+32).toUInt64),(2,(entrySP+304).toUInt64),
      (3,entrySP.toUInt64),(19,a.reg 1),(20,a.reg 0),(21,output.toUInt64),(22,a.reg 2),
      (23,a.reg 23),(24,a.reg 24),(25,a.reg 25),(30,0x100e943dc),(32,entrySP.toUInt64)] do
    x := x.set! r v
  return {pc := GroupText.entry,x,mem := m}

private def coordinate (cpu : CPU) (addr : Nat) : Except String Nat := do
  let mut value := 0
  for i in [:4] do
    let some (some limb) := cpu.mem[(addr-bottom)/8+i]? | throw "missing output limb"
    value := value + limb.toNat * 2^(64*i)
  return value

/-- Index the 65 macro entries by linked word offset. Compare each output
before the following instruction can overwrite its slot. -/
private def fields : Array (Option (GroupSites.Call × Nat)) := Id.run do
  let mut a := Array.replicate 5546 none
  for (first,cs) in [(45,GroupSites.init),(75,GroupSites.seed),(2129,GroupSites.outX),
      (2232,GroupSites.outY),(2339,GroupSites.epdouble),(3100,GroupSites.pdouble),
      (3767,GroupSites.epadd),(4776,GroupSites.pepadd)] do
    let mut pc := first
    for c in cs do
      let next := pc + (GroupSites.code c.kind).length
      a := a.set! pc (some (c,next))
      pc := next
  return a

private def fieldResult (s : CPU) (c : GroupSites.Call) : Except String (Nat × Nat) := do
  let addr := fun (d : GroupOps.Address) => (reg s (base d.base)).toNat + d.offset
  let x ← match c.kind with
    | .constant => pure 0
    | _ => coordinate s (addr c.args.left)
  let y ← match c.kind with
    | .plus | .minus | .product | .canonical => coordinate s (addr c.args.right)
    | _ => pure 0
  let memory := fun b off => GroupRecode.limbs
    (if b == c.args.left.base && off == c.args.left.offset then x else y)
  let expected := GroupSchedule.eval GroupSchedule.field memory c
  return (addr c.args.dst,GroupScan.unpack expected)

/-- The instruction interpreter has byte addresses. Compare the unreduced
four-word representatives before any conversion to affine coordinates. -/
private def checkPoint (s : CPU) (atSP : Nat) (p : GroupPointBase.Extended) :
    Except String Unit := do
  let sp := ReturnFrame.groupSP ChallengeInputs.caller
  unless (reg s 32).toNat == sp do throw "wrong point frame"
  for (off,f) in [(0,p.x),(32,p.y),(64,p.z),(96,p.w)] do
    unless (← coordinate s (sp+atSP+off)) == GroupScan.unpack f do
      throw s!"wrong extended coordinate at SP+{atSP+off}"

/-- Word 1413 precedes MOV X1,X22 and the two low-word loads. The
first pass reaches it directly. Later passes have applied the preceding
matrix to the signed inputs and the two unsigned cofactor slots. -/
private def inversionStart (s : CPU) (frame z j : Nat) :
    Except String (Int × InvMatrix.Mat) := do
  unless (reg s 32).toNat == frame && (reg s 20).toNat == frame+288 &&
      (reg s 21).toNat == 10-j do throw s!"wrong inversion frame or counter at round {j}"
  let input := InvSteps.initial z
  let state := InvSteps.run input (59*j)
  let f := (BitVec.ofNat 256 (← coordinate s frame)).toInt
  let g := (BitVec.ofNat 256 (← coordinate s (frame+32))).toInt
  unless (reg s 22).toBitVec.toInt == state.d && f == state.f && g == state.g do
    throw s!"wrong signed inversion state at round {j}"
  let matrix := InvMatrix.matrix input (59*j)
  for (off,b) in [(64,matrix.x.b),(96,matrix.y.b)] do
    let value ← coordinate s (frame+off)
    let residue := (b * (InvSetup.seed : Int)) % (SignatureInput.prime : Int)
    unless value % SignatureInput.prime == residue.toNat do
      throw s!"wrong inversion cofactor at SP+{off}, round {j}"
  return InvCombine.batch state

/-- Word 2022 is just after MOV X22,X1 and before decrementing X21.
X10 through X13 still contain the signed two-by-two matrix. -/
private def inversionEnd (s : CPU) (frame j : Nat) (expected : Int × InvMatrix.Mat) :
    Except String Unit := do
  unless (reg s 32).toNat == frame && (reg s 20).toNat == frame+288 &&
      (reg s 21).toNat == 10-j && (reg s 22).toBitVec.toInt == expected.1 do
    throw s!"wrong inversion counter or delta after round {j}"
  let m := expected.2
  for (r,a) in [(10,m.x.a),(11,m.x.b),(12,m.y.a),(13,m.y.b)] do
    unless (reg s r).toBitVec.toInt == a do
      throw s!"wrong inversion coefficient X{r} after round {j}"

private def run (code : Array Op) (start : CPU) (table : GroupLookup.Stack) :
    Except String (CPU × Nat × Nat) := do
  let mut s := start
  let mut visited := Array.replicate code.size false
  let mut pending : Option (Nat × Nat × Nat) := none
  let mut completed := 0
  let mut prefixes := 0
  let mut acc := GroupVariable.identity
  let mut built := false
  let mut rounds := 0
  let mut batch : Option (Int × InvMatrix.Mat) := none
  let mut inverted := false
  let frame := ReturnFrame.groupSP ChallengeInputs.caller
  for steps in [:1000000] do
    if let some (stop,addr,value) := pending then
      if s.pc == GroupText.entry+4*stop then
        unless (← coordinate s addr) == value do throw s!"field mismatch before word {stop}"
        completed := completed+1
        pending := none
    if s.pc == 0x100e99c78 then
      let count := visited.foldl (fun n b => if b then n+1 else n) (0 : Nat)
      unless pending.isNone && completed == 5550 do throw s!"checked {completed} field blocks"
      unless built && prefixes == 64 && inverted do throw "incomplete group checkpoints"
      return (s,steps,count)
    unless s.pc ≥ GroupText.entry && s.pc%4 == 0 do throw s!"unaligned or out of range PC {s.pc}"
    let i := (s.pc-GroupText.entry)/4
    if i == 193 then
      unless !built do throw "repeated table construction"
      for j in [:8] do
        checkPoint s (GroupBuild.address j) (GroupVariable.row table j)
      built := true
    -- The back edge returns to word 613. The last window falls through
    -- to 1098, just before inversion reuses the digit slots.
    if i == 613 || i == 1098 then
      unless built && prefixes < 64 && (i == 1098) == (prefixes == 63) do
        throw "wrong accumulator schedule"
      for j in [:8] do
        unless s.mem[(frame-bottom)/8+j]? == some (some (table (8*j)).toUInt64) do
          throw s!"changed scalar spill at window {prefixes}, word {j}"
      let term := GroupWindows.entry table (63-prefixes)
      acc := if prefixes == 0 then term else GroupPoint.epadd (GroupDouble.window acc) term
      checkPoint s 160 acc
      prefixes := prefixes + 1
    if i == 1413 then
      unless prefixes == 64 && !inverted && rounds < 10 && batch.isNone do
        throw "unexpected inversion round entry"
      batch := some (← inversionStart s frame (GroupScan.unpack acc.z) rounds)
    if i == 2022 then
      let some expected := batch | throw "missing inversion round entry"
      inversionEnd s frame rounds expected
      rounds := rounds+1
      batch := none
    if i == 2126 then
      unless rounds == 10 && batch.isNone && !inverted && (reg s 32).toNat == frame &&
          reg s 21 == 0 do throw s!"incomplete inversion after {rounds} rounds"
      unless (← coordinate s (frame+288)) == SignatureInput.invert (GroupScan.unpack acc.z) do
        throw "native reciprocal differs from the field inverse"
      inverted := true
    if let some (c,stop) := fields[i]! then
      unless pending.isNone do throw s!"overlapping field schedules before word {i}"
      let (addr,value) ← fieldResult s c
      pending := some (stop,addr,value)
    let some ins := code[i]? | throw s!"missing instruction at {s.pc}"
    if !visited[i]! then visited := visited.set! i true
    match step s ins with
    | .ok after => s := after
    | .error why => throw s!"word {i} at step {steps}: {why}"
  throw "group replay exceeded instruction bound"

private def checkDigest (code : Array Op) (e : SignedWire.Envelope)
    (msg : SourceAdmission.Hash) (expected : Nat) : Except String String := do
  let some p := SignatureInput.decodePoint e.key | throw "malformed key"
  let stack := ChallengeInputs.place (fun _ => 0) e.signature e.key msg.toList
  -- This replay starts with a decoded point, after the diagnostic branches.
  let effects : GuardBuffer.Effects :=
    ⟨fun _ _ => 0, fun _ _ => 0, fun _ => (0,0), fun _ _ => 0, fun _ => List.replicate 16 0⟩
  let machine := install (fun _ => none) (fun _ => 0) ChallengeInputs.caller 0
    (by unfold ScalarLink.Valid;decide) stack (by decide) effects
  let some (k,q,s) := operands machine .graviola e.key msg e.signature p
    | throw "group inputs unavailable"
  let start := initial k q s
  let some spills := GroupRecode.execute machine.process machine.slide (fun _ => 0) k s
    | throw "missing scalar recoding"
  let seed := GroupArithmetic.initial SignatureExit.scratch q
  let some table := GroupBuild.execute machine.process machine.slide spills seed
    | throw "missing point table"
  let (final,steps,count) ← run code start table
  unless final.minSP == bottom && final.calls == final.returns && final.outMask == 255 do
    throw "stack, output or return mismatch"
  unless steps == 333023 && count == code.size && final.calls == 386 &&
      final.loads == 52939 && final.constants == 6144 && final.stores == 24233 do
    throw "unexpected instruction or memory trace"
  for r in [19,20,21,22,23,24,25,26,27,28,29,30,32] do
    unless reg final r == reg start r do throw s!"caller register {r} changed"
  let x ← coordinate final output
  let y ← coordinate final (output+32)
  let challenge := SignatureInput.challenge e.key msg (e.signature.take 32)
  let scalar := DecoderRefinement.little (e.signature.drop 32)
  let point := SignatureInput.add (SignatureInput.scale challenge (SignatureInput.opposite p))
    (SignatureInput.scale scalar SignatureInput.basePoint)
  let inv := SignatureInput.invert point.z
  unless x == SignatureInput.mul point.x inv && y == SignatureInput.mul point.y inv do
    throw "group result disagrees with affine coordinates"
  unless ReturnPoint.executeXY ReturnPoint.text e.signature x y == some expected &&
      SignatureInput.verifyEd e.key msg e.signature == (expected == 0xffffffff) do
    throw "incorrect verification result"
  return s!"{steps} steps at {count} of {code.size} words, {final.calls} calls, " ++
    s!"{final.loads} limb loads ({final.constants} table), {final.stores} limb stores, " ++
    s!"{ChallengeInputs.caller.sp-final.minSP} bytes of stack. Matched 5550 field results at 65 sites. " ++
    "Matched 8 table rows, 64 accumulators, both scalar spills at every window and the native reciprocal. " ++
    "Matched signed states, cofactors and matrices in all 10 inversion rounds."

private def replay (raw : NoritoProof.Bytes) : Except String String := do
  unless raw.length == 607 do throw "unexpected transfer size"
  let some e := SignedWire.decode raw | throw "malformed signed transfer"
  let code ← program
  let msg := HashWriter.new PaymentDigest.payment e.payload
  let entry := HashWriter.new PaymentDigest.payment (TransactionAuth.external e.payload)
  let signing ← checkDigest code e msg 0xffffffff
  let external ← checkDigest code e entry 5
  unless signing == external do throw "different trace counts"
  return "Matched both affine coordinates for the signing and entry digests, " ++
    "W0 = 0xffffffff and 5 respectively. Each replay checked " ++ signing

private def test : IO Unit := do
  let some file ← IO.getEnv "FASTPQ_SIGNED_TRANSFER" | throw (IO.userError "expected signed transfer")
  let raw := (← IO.FS.readBinFile file).data.toList
  match replay raw with
  | .ok message => IO.println message
  | .error why => throw (IO.userError why)

#eval test
end Fastpq.Security.GroupReplay
