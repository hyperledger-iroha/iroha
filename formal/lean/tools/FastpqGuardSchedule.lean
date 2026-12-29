import FastpqGuardOrigins

/-! Read the data dependencies in is_strict_encoding. Every instruction
is a scalar or vector transfer, part of a checked arithmetic slice, a
call, a comparison or a branch. Each failing branch must lead to a
zero return, or carry the failing W0 directly into the epilogue. -/
namespace Fastpq.Security.GuardSchedule
open GuardOrigins
open GuardText (strict curveEntry differenceEntry coefficientEntry zeroEntry negativeEntry)
set_option maxRecDepth 32768
set_option maxHeartbeats 4000000

def temp (s : State) := five (s.x 24) (s.x 25) (s.x 26) (s.x 27) (s.x 28)
def setTemp (s : State) (id : Nat) :=
  {s with x := fun r => if 24 ≤ r ∧ r ≤ 28 then .field id (r-24) else s.x r}

/-- The first two limbs of the first double remain in X23 and X22.
The next two are spilled at SP and SP+8. The top limb is in X19. -/
def between (s : State) : Option Nat := do
  let .split src 0 := s.x 23 | none
  guard (s.x 22 == .split src 1 && s.mem 0 == .split src 2 &&
    s.mem 8 == .split src 3 && s.x 19 == .split src 4)
  return src

def spill (s : State) (src : Nat) :=
  let u := store (store s 0 (.split src 2)) 8 (.split src 3)
  reg (reg (reg (reg u 19 (.split src 4)) 22 (.split src 1)) 23 (.split src 0)) 14 (.imm 19)

/-- Match the exact instructions before projecting each inline operation.
Live operands are recovered from the origin bank, including the carry in
X21 and the fifth limb of the first root saved by word 225. -/
def block (s : State) (i : Nat) : Option State := do
  let t := clear s
  match i with
  | 12 => return reg t 20 .bias
  | 28 =>
    guard (s.x 20 == .bias)
    let y ← atField s 96
    return emit (reg (field t 136 i) 19 (.imm 19)) (.delta i y)
  | 65 =>
    guard (s.x 19 == .imm 19)
    return emit (field t 176 i) (.incr i (← atField s 304))
  | 119 =>
    guard (s.x 20 == .bias)
    let y ← atField s 56
    let u := field t 216 i
    let u := reg (reg (reg u 23 (.field i 0)) 22 (.field i 1)) 27 (.field i 2)
    let u := reg (reg u 28 (.field i 3)) 24 (.field i 4)
    return emit (reg (reg u 19 (u.x 23)) 26 (u.x 22)) (.offset i y)
  | 190 =>
    let e ← five (s.x 23) (s.x 22) (s.x 27) (s.x 28) (s.x 24)
    guard (s.x 19 == s.x 23 && s.x 26 == s.x 22)
    return spill t e
  | 207 =>
    guard (s.x 14 == .imm 19 && s.x 29 == .addr 576)
    let u ← atField s 440
    return emit (setTemp (store t 16 (s.x 25)) i) (.twiceU i u)
  | 245 =>
    let u ← temp s
    let v ← atField s 304
    return emit (reg (reg (setTemp t i) 21 (.carry i)) 14 (.imm 19)) (.plusU i u v)
  | 268 =>
    guard (s.x 14 == .imm 19)
    let e ← between s
    return emit (reg (field t 304 i) 19 (.imm 19)) (.quad i e)
  | 294 =>
    let sum ← temp s
    guard (s.x 21 == .carry sum && s.x 20 == .bias && s.x 19 == .imm 19 &&
      s.x 29 == .addr 576)
    return emit (field t 360 i) (.minusU i sum (← atField s 400))
  | 330 =>
    guard (s.x 19 == .imm 19)
    let ru ← five (s.mem 32) (s.mem 24) (s.mem 40) (s.mem 48) (s.mem 16)
    return emit (field t 304 i) (.twiceRoot i ru)
  | _ => none

def inlineOps : Nat → List GuardInlineOps.Op
  | 12 => GuardInlineOps.balance
  | 28 => GuardInlineOps.delta
  | 65 => GuardInlineOps.unit
  | 119 => GuardInlineOps.offset
  | 190 => GuardInlineOps.packA
  | 207 => GuardInlineOps.twiceU
  | 245 => GuardInlineOps.plusU
  | 268 => GuardInlineOps.packB
  | 294 => GuardInlineOps.subtract
  | 330 => GuardInlineOps.twiceRoot
  | _ => []

def checkWords (s : State) : Option State := do
  let .packed x 0 := s.x 8 | none
  let .packed y 0 := s.x 10 | none
  guard (s.x 9 == .packed x 1 && s.x 12 == .packed x 2 && s.x 13 == .packed x 3 &&
    s.x 11 == .packed y 1 && s.x 14 == .packed y 2 && s.x 15 == .packed y 3)
  return {s with compared := some (x,y)}

def jump (s : State) (op dst : Nat) : Option State := do
  if op == 0x34000000 && dst == 362 then
    guard (s.x 0 == .canonical)
    return emit s .canonical
  guard (dst == 361)
  if op == 0x54000000 then
    let some (x,y) := s.compared | none
    return emit {s with compared := none} (.requireNe x y)
  let some (out,arg) := s.pending | none
  guard ((op == 0xb4000008 && s.x 8 == .flag out) ||
         (op == 0x36000008 && s.x 8 == .low out))
  return emit {s with pending := none} (.probe out arg)

def step (i : Nat) (s : State) (ws : List Nat) : Option (Nat × State) := do
  let w :: _ := ws | none
  let ops := inlineOps i
  if !ops.isEmpty then
    guard (ws.take ops.length == ops.map GuardInlineOps.encode)
    return (ops.length,← block s i)
  if w == 0xeb0a011f then
    guard (ws.take 4 == GuardCompare.sequence)
    return (4,← checkWords s)
  if let some (_,op,dst) := GuardControl.localJump i w then
    return (1,← jump s op dst)
  return (1,← ordinary s i w)

def prologue : List Nat :=
  [0xa9ba6ffc,0xa90167fa,0xa9025ff8,0xa90357f6,0xa9044ff4,0xa9057bfd,0x910143fd,0xd107c3ff]

def epilogue : List Nat :=
  [0x14000002,0x52800000,0x9107c3ff,0xa9457bfd,0xa9444ff4,0xa94357f6,
   0xa9425ff8,0xa94167fa,0xa8c66ffc,0xd65f03c0]

def visit : Nat → Nat → State → List Nat → Option (List Action)
  | 0,_,_,_ => none
  | fuel+1,i,s,ws => do
    if i = 360 then
      guard (ws == epilogue && s.x 0 == .verdict && s.pending.isNone)
      return s.actions.reverse
    let (n,t) ← step i s ws
    visit fuel (i+n) t (ws.drop n)

def decode (ws : List Nat) : Option (List Action) := do
  guard (ws.take 8 == prologue)
  let fp := ws[6]!/1024%4096 + ws[7]!/1024%4096
  visit 160 8 (init fp) (ws.drop 8)

def body : List Action :=
  [.canonical,.read 18,.square 27 18,.delta 28 27,.mul 64 curveEntry 27,
   .incr 65 64,.requireNe 28 zeroEntry,.requireNe 18 zeroEntry,.offset 119 18,
   .mul 155 differenceEntry 28,.probe 158 155,.mul 179 negativeEntry 65,
   .probe 182 179,.twiceU 207 155,.square 239 119,.mul 244 coefficientEntry 239,
   .plusU 245 207 244,.quad 268 119,.mul 293 268 182,.minusU 294 245 293,
   .twiceRoot 330 158,.finish 294 330 119]

theorem decoded : decode strict = some body := by rfl

theorem savedDouble (s : State) (src : Nat) : between (spill s src) = some src := by
  have same (n : Nat) : (Cell.split src n == Cell.split src n) = true := by
    change ((src == src) && (n == n)) = true
    simp
  simp [between,spill,reg,store,put,same]
  rfl

theorem argument (s : State) (id : Nat) : temp (setTemp s id) = some id := by
  have same (n : Nat) : (Cell.field id n == Cell.field id n) = true := by
    change ((id == id) && (n == n)) = true
    simp
  simp [temp,setTemp,five,same]
  rfl

/-- Both tag tests must name the pending call. X8 supplies the first
64-bit tag, W8 supplies the low bit of the second. -/
theorem tag (s : State) (id src : Nat) (h : s.pending = some (id,src)) :
    let t := some (emit {s with pending := none} (.probe id src))
    (s.x 8 = .flag id → jump s 0xb4000008 361 = t) ∧
    (s.x 8 = .low id → jump s 0x36000008 361 = t) := by
  have flag : (Cell.flag id == Cell.flag id) = true := by change (id == id) = true;simp
  have low : (Cell.low id == Cell.low id) = true := by change (id == id) = true;simp
  constructor <;> intro b <;> simp [jump,h,b,flag,low] <;> rfl

end Fastpq.Security.GuardSchedule
