import FastpqGuardRoot

/-! Recover the byte operations of strict_point::sqrt. Addresses are
relative to the preimage SP. In these coordinates strict has SP = 304,
and subtracting 224 in the root gives SP = 80. The two callers pass the
same output address and different borrowed arguments. -/
namespace Fastpq.Security.GuardRootPlan
open GuardRootOps
open GuardText (rootEntry strictEntry root strict squareNEntry toBytesEntry productEntry pow58Entry)
set_option maxRecDepth 24576
set_option maxHeartbeats 3000000

/-- Relocate the local frame and option buffer. The two read-only sources
retain their symbolic names until the input and literal are supplied. -/
def slot (p : Nat) :=
  if p < 224 then p+80 else if output ≤ p ∧ p < output+48 then p-output+608 else p

inductive Op where
  | copy (dst src : Nat)
  | power (dst src : Nat)
  | product (dst a b : Nat)
  | square (dst src n : Nat)
  | pack (dst src : Nat)
  | negate (dst src : Nat)
  deriving BEq, Repr

inductive Flow where
  | step (op : Op) (rest : Flow)
  | test (a b : Nat) (yes no : Flow)
  | publish (tag : Nat)
  deriving BEq, Repr

def addr (s : State) (i : Nat) := (address s i).map slot

def helper (s : State) (pc : Nat) : Option Op := do
  let p ← addr s 0
  if pc = pow58Entry then return .power (← addr s 8) p
  let q ← addr s 1
  if pc = productEntry then return .product (← addr s 8) p q
  if pc = toBytesEntry then return .pack p q
  let .imm n ← s.reg 2 | none
  guard (pc == squareNEntry && n > 0)
  return .square p q n

def through (ws : List Nat) (i n : Nat) (s : State) :=
  (((ws.drop i).take n).zipIdx i).foldlM (fun t (w,j) => step t j w) s

/-- The two internal copies store a pair at SP+80. The direct success
path writes two unscaled vectors through X19. Require the trailing
scalar load and store to cover exactly the fifth limb in each case. -/
def copyAt (ws : List Nat) (i : Nat) (s : State) : Option (Nat × Op) := do
  let w ← ws[i]?
  let r := w/32%32
  guard (w == 0xad400400+32*r)
  let p ← address s r
  let next ← ws[i+1]?
  let (n,d) ← if next == 0xad0287e0 then do
      guard (ws[i+3]? == some 0xf9003be8)
      pure (4,(← address s 31)+80)
    else do
      guard (next == 0x3c808260 && ws[i+2]? == some 0x3c818261 &&
        ws[i+4]? == some 0xf9001668)
      pure (5,(← address s 19)+8)
  guard (ws[i+n-2]? == some (0xf9401008+32*r))
  return (n,.copy (slot d) (slot p))

def pairAt (s : State) (w x y : Nat) : Option Nat := do
  let r := w/32%32
  let k := w/32768%128
  guard (w == GuardInlineOps.pair 0xa9400000 x y r k)
  return slot (← pairAddress s r k 8)

/-- CMP and the three CCMP instructions read four pairs of words.
The conditional branch target is a forward displacement in words. -/
def comparisonAt (ws : List Nat) (i : Nat) (s : State) : Option (Nat × Nat × Nat) := do
  let p ← pairAt s (← ws[i]?) 8 9
  let q ← pairAt s (← ws[i+1]?) 10 11
  guard ((← pairAt s (← ws[i+2]?) 12 13) == p+16)
  guard ((← pairAt s (← ws[i+3]?) 14 15) == q+16)
  guard ((ws.drop (i+4)).take 4 == GuardCompare.sequence)
  let branch ← ws[i+8]?
  guard (branch/2^23 == 0x54000000/2^23 && branch%32 == 0)
  return (p,q,i+8+branch/32%2^18)

def opening := [0xd10383ff,0xa90c4ff4,0xa90d7bfd,0x910343fd]
def closing := [0xf9000268,0xa94d7bfd,0xa94c4ff4,0x910383ff,0xd65f03c0]

def visit (ws : List Nat) : Nat → Nat → State → Option Flow
  | 0,_,_ => none
  | fuel+1,i,s => do
    let w ← ws[i]?
    if w == 0xf9000268 then
      guard (ws.drop i == closing && (← addr s 19) == 608)
      let .imm tag ← s.reg 8 | none
      let _ ← GuardRoot.finish (← through ws i 4 s)
      return .publish tag
    if w/2^25 == 0x14000000/2^25 then return ← visit ws fuel (i+w%2^25) s
    if w/2^22 == 0xa9400000/2^22 then
      let (p,q,target) ← comparisonAt ws i s
      let t ← through ws i 8 s
      return .test p q (← visit ws fuel target t) (← visit ws fuel (i+9) t)
    if w/2^22 == 0xad400000/2^22 then
      let (n,op) ← copyAt ws i s
      return .step op (← visit ws fuel (i+n) (← through ws i n s))
    if w == 0x928004a8 then
      let ops := GuardInlineOps.negation
      guard ((ws.drop i).take ops.length == ops.map GuardInlineOps.encode)
      return .step (.negate (slot 80) (← addr s 20))
        (← visit ws fuel (i+ops.length) (← negated s))
    let t ← step s i w
    if w/2^26 == 37 then
      let op ← helper s (GuardControl.target (rootEntry+4*i) w)
      return .step op (← visit ws fuel (i+1) t)
    -- No store can escape the copy, negation and publication cases.
    guard (w/2^22 == 0x91000000/2^22 || w/2^22 == 0xd1000000/2^22 ||
      w/2^21 == 0x52800000/2^21 || w/2^21 == 0xd2800000/2^21 ||
      w/2^21 == 0xaa000000/2^21 || w/2^24%32 == 16)
    visit ws fuel (i+1) t

def decode (ws : List Nat) : Option Flow := do
  guard (ws.length == 108 && ws.take 4 == opening)
  visit ws 108 4 (← through ws 0 4 initial)

def thenDo (ops : List Op) (k : Flow) : Flow := ops.foldr Flow.step k

def body : List Op :=
  [.copy 160 input,.power 120 160,.product 80 120 input,.copy 160 80,
   .square 120 160 1,.pack 240 120,.pack 160 input]

def alternative : List Op := [.negate 160 input,.pack 208 120,.pack 240 160]

def expected : Flow :=
  thenDo body (.test 240 160 (.step (.copy 616 80) (.publish 1))
    (thenDo alternative (.test 208 240
      (.step (.product 616 80 GuardText.correctionEntry) (.publish 1)) (.publish 0))))

theorem decoded : decode root = some expected := by rfl

/-- Resolve the two BLs and the following tag tests from the strict
routine. X29 is 576 bytes above its SP and points at 880 here. -/
def caller (i : Nat) : Option (Nat × Nat × Nat × Nat × Nat) := do
  let a ← strict[i-2]?
  let b ← strict[i-1]?
  let bl ← strict[i]?
  let l ← strict[i+1]?
  let j ← strict[i+2]?
  guard (a/2^22 == 0x91000000/2^22 && a%1024 == 31*32)
  guard (b/2^22 == 0xd1000000/2^22 && b%1024 == 29*32+1 && b/1024%4096 ≤ 880)
  guard (bl/2^26 == 37 && GuardControl.target (strictEntry+4*i) bl == rootEntry)
  let some (_,op,361) := GuardControl.localJump (i+2) j | none
  let load := l/2^22
  guard (l%1024 == 31*32+8)
  guard ((load == 0xf9400000/2^22 && op == 0xb4000008) ||
    (load == 0xb9400000/2^22 && op == 0x36000008))
  let size := if load == 0xf9400000/2^22 then 8 else 4
  return (304+a/1024%4096,880-b/1024%4096,strictEntry+4*(i+1),304+size*(l/1024%4096),size)

theorem callers :
    caller 158 = some (608,744,strictEntry+4*159,608,8) ∧
    caller 182 = some (608,664,strictEntry+4*183,608,4) := by decide +kernel

end Fastpq.Security.GuardRootPlan
