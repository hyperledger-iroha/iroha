import FastpqGroupDecode
import FastpqGroupLink
import FastpqReturnFrame

/-! Control flow and write bounds of the inlined double-scalar operation.
All offsets are relative to the main 1440-byte group work area. Each
direct BL has one leaf target with its own disjoint scratch space. This
analysis uses the projected control operations. GroupCalls checks the
field and point helpers. InvMachine gives the ten inversion rounds. -/
namespace Fastpq.Security.GroupFlow
open GroupDecode (Events)
open GroupText
open IteratorMapping (Process)
set_option maxRecDepth 16384
set_option maxHeartbeats 4500000

def between (xs : Events) (lo hi : Nat) :=
  xs.filter fun e => lo ≤ e.1 && e.1 < hi

def offset (w : Nat) := 8*(w/32768%128)

def pair (w r : Nat) : Bool :=
  w/2^21 == 0x548 && w/32%32 == r && offset w < 512

def callTarget (pc w : Nat) := pc+w%2^26

def backTarget (pc w : Nat) := pc-(2^19-w/32%2^19)

structure Leaf where
  start : Nat
  stop : Nat
  bytes : Nat
  deriving DecidableEq, Repr

/-- Check the matching SUB/ADD and return through X30, which the
projection keeps live. Every indirect pair is relative to X22. -/
def leaf (xs : Events) (start stop : Nat) : Option Leaf := do
  let inside := between xs start stop
  let (_,first) ← inside[0]?
  let n := first/1024%4096
  guard (n = GroupDecode.limit start ∧ n ≤ 192 ∧ n%16 = 0)
  guard (inside.take 1 = [(start,0xd10003ff+n*1024)])
  guard (inside.drop (inside.length-2) = [(stop-2,0x910003ff+n*1024),(stop-1,0xd65f03c0)])
  for (_,w) in (inside.drop 1).take (inside.length-3) do
    guard (pair w 22 && offset w+16 ≤ 128)
  return ⟨start,stop,n⟩

def procedures (xs : Events) : Option (List Leaf) := do
  return [← leaf xs 2338 3099,← leaf xs 3099 3766,
          ← leaf xs 3766 4775,← leaf xs 4775 5546]

def bodies : List Leaf :=
  [⟨2338,3099,160⟩,⟨3099,3766,160⟩,⟨3766,4775,192⟩,⟨4775,5546,192⟩]

theorem helpers : procedures GroupDecode.schedule = some bodies := by rfl

structure Path where
  x22 : Option Nat := none
  calls : Nat := 0
  steps : Nat := 0
  peak : Nat := 0
  deriving DecidableEq, Repr

/-- In the setup and scalar window a destination is an offset within the
group frame. Each call saves the next instruction in X30. A checked leaf
returns there with SP restored and without modifying any live counter. -/
def step (leaves : List Leaf) (s : Path) (e : Nat × Nat) : Option Path := do
  let (pc,w) := e
  if w/2^26 = 0x25 then
    let x ← s.x22
    let p ← leaves.find? (fun f => f.start == callTarget pc w)
    guard (x+128 ≤ 1440 ∧ x%16 = 0)
    return {s with calls := s.calls+1, steps := s.steps+(p.stop-p.start), peak := max s.peak p.bytes}
  if w/2^22 = 0x244 ∧ w%1024 = 31*32+22 then
    return {s with x22 := some (w/1024%4096)}
  if w = 0x910202d6 then
    let x ← s.x22
    return {s with x22 := some (x+128)}
  guard (pair w 22)
  let x ← s.x22
  guard (x+offset w+16 ≤ 1440)
  return s

/-- MOV X19,#252 is isolated from the stores and calls before and after it. -/
def start (xs : Events) (leaves : List Leaf) : Option (Nat × Path) := do
  let left ← (between xs 6 193).foldlM (step leaves) {}
  let [(193,mov)] := between xs 193 194 | none
  guard (mov/2^21 = 0x694 ∧ mov%32 = 19)
  let right ← (between xs 194 613).foldlM (step leaves) left
  return (mov/32%65536,right)

/-- Each iteration resets X22 before its first use. The only other
control instructions are the decrement and the backward CBNZ. -/
def window (xs : Events) (leaves : List Leaf) : Option (Nat × Path) := do
  let [(613,sub)] := between xs 613 614 | none
  let [(1097,branch)] := between xs 1097 1098 | none
  guard (sub/2^22 = 0x344 ∧ sub%1024 = 19*32+19)
  guard (branch/2^24 = 0xb5 ∧ branch%32 = 19 ∧ backTarget 1097 branch = 613)
  let cost ← (between xs 614 1097).foldlM (step leaves) {}
  return (sub/1024%4096,cost)

/-- The first branch enters the middle of inversion. SUBS and B.NE
are adjacent, so no other flag writer can affect the loop condition. -/
def inverse (xs : Events) : Option (Nat × Nat × Nat) := do
  let [(1098,0x910483e0),(1100,0xaa0003f4),(1144,mov),(1145,0xd2800036),
      (1146,b),(2021,0xaa0103f6),(2022,sub),(2023,cond)] := between xs 1098 2024 | none
  guard (mov/2^21 = 0x694 ∧ mov%32 = 21 ∧ sub/2^22 = 0x3c4 ∧ sub%1024 = 21*32+21)
  guard (b/2^26 = 5 ∧ callTarget 1146 b = 1413)
  guard (cond/2^24 = 0x54 ∧ cond%32 = 1 ∧ backTarget 2023 cond = 1147)
  return (mov/32%65536,sub/1024%4096,callTarget 1146 b-1147)

/-- X20 retains group SP+288 across inversion. X25 retains the output
address, 64+1440+512 bytes above the group SP. -/
def destinations (xs : Events) : Option (List Nat) := do
  let [(2123,0xaa1403e4),(2124,a),(2125,b),(2126,0xaa1903f6),(2227,c),(2228,d),
       (2229,0x91008336),(2330,e),(2331,f)] := between xs 2024 2332 | none
  guard (pair a 4 && pair b 4 && pair c 22 && pair d 22 && pair e 22 && pair f 22)
  return [288+offset a,288+offset b,2016+offset c,2016+offset d,2048+offset e,2048+offset f]

def writes := [288,304,2016,2032,2048,2064]

theorem output (a : ScalarMachine.Caller) (deep : 2560 ≤ a.sp) :
    (∀ i ∈ writes, ReturnFrame.groupSP a + i + 16 ≤ ReturnFrame.groupSP a + 1440 ∨
      (WideStack.src a ≤ ReturnFrame.groupSP a+i ∧
      ReturnFrame.groupSP a+i+16 ≤ WideStack.src a + 64)) ∧
    ReturnFrame.groupSP a-192 = a.sp-2560 ∧ WideStack.src a + 64 ≤ a.sp-80 := by
  unfold ReturnFrame.groupSP WideStack.src WideStack.sp
  refine ⟨?_,by omega,by omega⟩
  intro i hi
  simp only [writes,List.mem_cons,List.not_mem_nil,or_false] at hi
  omega

theorem phases :
    start GroupDecode.schedule bodies = some (252,⟨some 160,8,6842,192⟩) ∧
    window GroupDecode.schedule bodies = some (4,⟨some 160,6,4542,192⟩) ∧
    inverse GroupDecode.schedule = some (10,1,266) ∧
    destinations GroupDecode.schedule = some writes := by
  exact ⟨rfl,rfl,rfl,rfl⟩


/-- A taken edge returns to the same decrement until the counter is
zero. Refuse subtraction past zero or running out of iterations. -/
def trips (byStep : Nat) : Nat → Nat → Option Nat
  | 0, _ => none
  | fuel+1, x =>
    if byStep > x then none
    else if x-byStep = 0 then some 1
    else (trips byStep fuel (x-byStep)).map Nat.succ

theorem countdown (byStep : Nat) (positive : 0 < byStep) (n : Nat) :
    trips byStep (n+1) ((n+1)*byStep) = some (n+1) := by
  induction n with
  | zero => simp [trips]
  | succ n ih =>
    have pos : 0 < (n+1)*byStep := Nat.mul_pos (Nat.succ_pos n) positive
    rw [trips,Nat.succ_mul]
    simp only [Nat.add_sub_cancel,show ¬ byStep > (n+1)*byStep+byStep by omega,
      Nat.ne_of_gt pos,↓reduceIte,ih]
    rfl

structure Cost where
  windows : Nat
  inverseRounds : Nat
  calls : Nat
  steps : Nat
  deepest : Nat
  stores : List Nat
  deriving DecidableEq, Repr

def analyze (xs : Events) : Option Cost := do
  guard ((between xs 0 6).map Prod.snd = ReturnFrame.push)
  guard ((between xs 2332 2338).map Prod.snd = ReturnFrame.pop)
  let leaves ← procedures xs
  let (n,p) ← start xs leaves
  let (stepSize,q) ← window xs leaves
  let (m,k,skip) ← inverse xs
  let outs ← destinations xs
  let w ← trips stepSize 63 n
  let r ← trips k 10 m
  let main := 2338+(w-1)*(1098-613)+(r-1)*(2024-1147)-skip
  return ⟨w,r,p.calls+w*q.calls,main+p.steps+w*q.steps,
    864+64+1440+max p.peak q.peak,outs⟩

def exactCost : Cost := ⟨63,10,386,333023,2560,writes⟩

theorem counted : analyze GroupDecode.schedule = some exactCost := by
  have countdownW : trips 4 63 252 = some 63 := countdown 4 (by decide) 62
  have countdownI : trips 1 10 10 = some 10 := countdown 1 (by decide) 9
  have enters : (between GroupDecode.schedule 0 6).map Prod.snd = ReturnFrame.push := rfl
  have exits : (between GroupDecode.schedule 2332 2338).map Prod.snd = ReturnFrame.pop := rfl
  obtain ⟨a,b,c,d⟩ := phases
  simp only [analyze,enters,exits,helpers,a,b,c,d,guard,↓reduceIte,pure,bind,
    Option.bind_some,countdownW,countdownI]
  rfl

def trace (m : Process) (slide : Nat) : Option Cost := do
  let code ← ContextLink.words m (slide+entry) 5546
  analyze (GroupDecode.scan 0 code)

theorem linked {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) : trace m slide = some exactCost := by
  simp only [trace,GroupLink.group h v,bind,Option.bind_some,GroupDecode.projected,counted]

end Fastpq.Security.GroupFlow
