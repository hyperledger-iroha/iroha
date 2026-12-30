import FastpqGuardPower

/-! Decode the straight-line body of the linked AArch64 helper. A word index
counts from the entry, before the eight-word prologue. Calls are observed at
the BL boundary. The three preserved pointers and the frame pointer come
from the prologue. Stack offsets and the input and output names are disjoint.
The decoder reads instruction fields without consulting the assembler. -/
namespace Fastpq.Security.GuardPowerDecode
open GuardPower (Op input output)
open GuardText (pow58Entry squareNEntry productEntry)
set_option maxRecDepth 32768
set_option maxHeartbeats 3000000

/-- Sign-extend an immediate, scale it and add it to a nonnegative base.
Reject underflow instead of truncating an invalid effective address. -/
def offset (base field modulus scale : Nat) : Option Nat :=
  let sum := base + field*scale
  let minus := if field < modulus/2 then 0 else modulus*scale
  if minus ≤ sum then some (sum-minus) else none

def targetAt (base i w : Nat) : Option Nat := do
  guard (w / 2^26 = 0x25)
  let pc := base + 4*i
  guard (pc + 4 < 2^64)
  let dest ← offset pc (w % 2^26) (2^26) 4
  guard (dest < 2^64)
  return dest

def target := targetAt pow58Entry

inductive Form where
  | addSP (k : Nat)
  | subFP (k : Nat)
  | fromX19
  | fromX20

/-- ADD/SUB Xd,SP/FP,#imm12 (no shift), or unshifted ORR Xd,XZR,Xm. -/
def form (w reg : Nat) : Option Form := do
  guard (w%32 = reg ∧ reg < 31)
  let rn := w/32%32
  let k := w/1024%4096
  if w/2^22 = 0x244 ∧ rn = 31 then return .addSP k
  if w/2^22 = 0x344 ∧ rn = 29 then return .subFP k
  guard (w/2^21 = 0x550 ∧ w/32%2048 = 31)
  match w/65536%32 with
  | 19 => return .fromX19
  | 20 => return .fromX20
  | _ => none

def Form.name : Form → Option Nat
  | .addSP k => if k+40 ≤ 448 then some k else none
  | .subFP k => if k ≤ 480 ∧ 480-k+40 ≤ 448 then some (480-k) else none
  | .fromX19 => some input
  | .fromX20 => some output

def ptr (w reg : Nat) := (form w reg).bind Form.name

def Form.eval (sp x19 x20 : Nat) : Form → Nat
  | .addSP k => sp+k
  | .subFP k => sp+480-k
  | .fromX19 => x19
  | .fromX20 => x20

def denote (sp x19 x20 loc : Nat) :=
  if loc = input then x19 else if loc = output then x20 else sp+loc

theorem stack_denote {loc : Nat} (h : loc+40 ≤ 448) (sp x19 x20 : Nat) :
    denote sp x19 x20 loc = sp+loc := by
  simp [denote,input,output,show loc ≠ 512 by omega,show loc ≠ 552 by omega]

/-- The symbolic slot denotes the address that the setup instruction
places in its destination register. Addresses here use mathematical bytes. -/
theorem ptr_correct {w reg loc : Nat} (ok : ptr w reg = some loc) (sp x19 x20 : Nat) :
    (form w reg).map (Form.eval sp x19 x20) = some (denote sp x19 x20 loc) := by
  unfold ptr at ok
  cases h : form w reg with
  | none => rw [h] at ok; contradiction
  | some a =>
    rw [h] at ok
    change a.name = some loc at ok
    cases a with
    | fromX19 | fromX20 => cases ok; rfl
    | addSP k | subFP k =>
      rw [Form.name] at ok
      split at ok
      · cases ok
        simp only [Option.map_some,Form.eval,Option.some.injEq]
        rw [stack_denote (by omega)] <;> omega
      · contradiction

/-- Resolve a memory operand relative to the helper frame. X0 still
denotes the input only during the entry transfer. X21 is SP+360.
A load from a stack address cannot be relabelled as an external read. -/
def memory (i rn width imm modulus scale : Nat) : Option Nat := do
  if rn = 0 then
    guard (i = 8)
    let off ← offset 0 imm modulus scale
    guard (off+width ≤ 40)
    return input+off
  let frame ← match rn with
    | 31 => some 0
    | 29 => some 480
    | 21 => some 360
    | _ => none
  let off ← offset frame imm modulus scale
  guard (off+width ≤ 448)
  return off

/-- LDP/STP Q0,Q1 with signed, scaled imm7 and no writeback. -/
def pair (i w : Nat) (load : Bool) : Option Nat := do
  guard (w/2^22 = (if load then 0x2b5 else 0x2b4) ∧ w%32 = 0 ∧ w/1024%32 = 1)
  memory i (w/32%32) 32 (w/32768%128) 128 16

/-- LDUR Q0/Q1, LDUR X8 and STUR X8. The two mode bits must be zero. -/
def unscaled (i w opcode reg width : Nat) : Option Nat := do
  guard (w/2^21 = opcode ∧ w/1024%4 = 0 ∧ w%32 = reg)
  memory i (w/32%32) width (w/4096%512) 512 1

def load8 (i w : Nat) : Option Nat := do
  if w/2^22 = 0x3e5 then
    guard (w%32 = 8)
    -- LDR X8 uses an unsigned imm12, always below half of 8192.
    return ← memory i (w/32%32) 8 (w/1024%4096) 8192 8
  unscaled i w 0x7c2 8 8

def pieces (i src store lo last : Nat) : Bool :=
  pair i store false == some 400 &&
  load8 i lo == some (src+32) &&
  unscaled i last 0x7c0 8 8 == some 432

/-- A copy consists of one paired or two single vector loads followed
by the paired store, the high limb load and the high limb store. -/
def copy (i : Nat) : List Nat → Option (Op × Nat)
  | a::b::c::d::rest => do
    if a/2^22 = 0x2b5 then
      let src ← pair i a true
      guard (pieces i src b c d)
      return (.copy src,4)
    let src ← unscaled i a 0x1e6 0 16
    guard (unscaled i b 0x1e6 1 16 = some (src+16))
    let e ← rest.head?
    guard (pieces i src c d e)
    return (.copy src,5)
  | _ => none

/-- MOVZ W2,#imm16 without a shift. X8 carries the indirect result for
product. Its setup may precede or follow that of X0. -/
def call (square product dest a b c : Nat) : Option Op := do
  if dest = square then
    guard (c/2^21 = 0x294 ∧ c%32 = 2)
    return .sq (← ptr a 0) (← ptr b 1) (c/32%65536)
  guard (dest = product)
  let (d,x) := if a%32 = 8 then (a,b) else (b,a)
  return .mul (← ptr d 8) (← ptr x 0) (← ptr c 1)

def instruction (base square product i : Nat) (ws : List Nat) : Option (Op × Nat) := do
  let a::b::c::d::_ := ws | none
  if a/2^22 = 0x2b5 ∨ a/2^21 = 0x1e6 then return ← copy i ws
  let dest ← targetAt base (i+3) d
  return (← call square product dest a b c,4)

def stepAt (base square product i : Nat) (ws : List Nat) : Option (Op × Nat) := do
  guard (square ≠ product)
  let (op,n) ← instruction base square product i ws
  guard (GuardPower.safe op ∧ (n = 4 ∨ n = 5) ∧ n ≤ ws.length)
  return (op,n)

def step := stepAt pow58Entry squareNEntry productEntry

def walk (base square product : Nat) : Nat → Nat → List Nat → Option (List Op)
  | _,_,[] => some []
  | 0,_,_::_ => none
  | fuel+1,i,w::ws => do
    let (op,n) ← stepAt base square product i (w::ws)
    return op :: (← walk base square product fuel (i+n) ((w::ws).drop n))

def decodeAt (base square product : Nat) (ws : List Nat) : Option (List Op) :=
  walk base square product ws.length 8 ws

def decode := decodeAt pow58Entry squareNEntry productEntry

theorem decoded : decode ((GuardText.pow58.drop 8).take 117) = some GuardPower.body := by
  rfl

def Invoked (square product dest a b c : Nat) : Op → Prop
  | .copy _ => False
  | .sq d x n => dest = square ∧ ptr a 0 = some d ∧ ptr b 1 = some x ∧
    c/2^21 = 0x294 ∧ c%32 = 2 ∧ n = c/32%65536
  | .mul d x y => dest = product ∧ ptr c 1 = some y ∧
    ((ptr a 8 = some d ∧ ptr b 0 = some x) ∨ (ptr b 8 = some d ∧ ptr a 0 = some x))

theorem invoked {square product dest a b c : Nat} {op : Op}
    (h : call square product dest a b c = some op) : Invoked square product dest a b c op := by
  by_cases sq : dest = square
  · simp [call,sq] at h
    obtain ⟨_,imm,h⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨d,hd,h⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨x,hx,h⟩ := Option.bind_eq_some_iff.mp h
    cases h
    simp [guard] at imm
    exact ⟨sq,hd,hx,imm.1,imm.2,rfl⟩
  · simp [call,sq] at h
    obtain ⟨_,prod,h⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨d,hd,h⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨x,hx,h⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨y,hy,h⟩ := Option.bind_eq_some_iff.mp h
    cases h
    simp [guard] at prod
    refine ⟨prod,hy,?_⟩
    by_cases first : a%32 = 8
    · left
      simp [first] at hd hx
      exact ⟨hd,hx⟩
    · right
      simp [first] at hd hx
      exact ⟨hd,hx⟩
/-- Evidence for each accepted prefix, including the two vector lanes,
final u64, ABI setup and the PC of the BL. -/
inductive Transfer (base square product i a b c d : Nat) (rest : List Nat) : Op → Nat → Prop where
  | paired {src : Nat} (read : pair i a true = some src)
      (write : pieces i src b c d = true) : Transfer base square product i a b c d rest (.copy src) 4
  | singles {src e : Nat} (lo : unscaled i a 0x1e6 0 16 = some src)
      (hi : unscaled i b 0x1e6 1 16 = some (src+16)) (last : rest.head? = some e)
      (write : pieces i src c d e = true) : Transfer base square product i a b c d rest (.copy src) 5
  | invoke {dest : Nat} {op : Op} (bl : targetAt base (i+3) d = some dest)
      (setup : Invoked square product dest a b c op) :
      Transfer base square product i a b c d rest op 4

theorem transfer {base square product i a b c d n : Nat} {rest : List Nat} {op : Op}
    (h : instruction base square product i (a::b::c::d::rest) = some (op,n)) :
    Transfer base square product i a b c d rest op n := by
  by_cases vector : a/2^22 = 0x2b5 ∨ a/2^21 = 0x1e6
  · simp [instruction,vector] at h
    by_cases paired : a/2^22 = 0x2b5
    · simp [copy,paired] at h
      obtain ⟨src,ha,h⟩ := Option.bind_eq_some_iff.mp h
      obtain ⟨_,hw,h⟩ := Option.bind_eq_some_iff.mp h
      cases h
      simp [guard] at hw
      exact .paired ha hw
    · simp [copy,paired] at h
      obtain ⟨src,ha,h⟩ := Option.bind_eq_some_iff.mp h
      obtain ⟨_,hb,h⟩ := Option.bind_eq_some_iff.mp h
      obtain ⟨e,he,h⟩ := Option.bind_eq_some_iff.mp h
      obtain ⟨_,hw,h⟩ := Option.bind_eq_some_iff.mp h
      cases h
      simp [guard] at hb hw
      exact .singles ha hb he hw
  · simp [instruction,vector] at h
    obtain ⟨dest,bl,h⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨o,ho,h⟩ := Option.bind_eq_some_iff.mp h
    cases h
    exact .invoke bl (invoked ho)

/-- An accepted link instruction has a 26-bit signed displacement from
its own PC. The next instruction supplies the link register value. -/
theorem relative {base i w dest : Nat} (h : targetAt base i w = some dest) :
    w / 2^26 = 0x25 ∧ base + 4*(i+1) < 2^64 ∧ dest < 2^64 ∧
    dest + (if w % 2^26 < 2^25 then 0 else 2^28) = base + 4*i + w%2^26*4 := by
  unfold targetAt at h
  obtain ⟨_,h1,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,h2,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨q,h3,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,h4,h⟩ := Option.bind_eq_some_iff.mp h
  cases h
  simp [guard] at h1 h2 h4
  refine ⟨h1,by omega,h4,?_⟩
  unfold offset at h3
  change _ + (if w % 2^26 < 2^26/2 then 0 else 2^26*4) = _
  generalize (if w % 2^26 < 2^26/2 then 0 else 2^26*4) = sub at h3 ⊢
  generalize (base + 4*i + w%2^26*4) = sum at h3 ⊢
  change (if sub ≤ sum then some (sum-sub) else none) = some dest at h3
  split at h3
  · cases h3
    exact Nat.sub_add_cancel (by assumption)
  · contradiction

theorem step_fields {base square product i n : Nat} {ws : List Nat} {op : Op}
    (h : stepAt base square product i ws = some (op,n)) :
    square ≠ product ∧ instruction base square product i ws = some (op,n) ∧
    GuardPower.safe op = true ∧ (n = 4 ∨ n = 5) ∧ n ≤ ws.length := by
  unfold stepAt at h
  obtain ⟨_,diff,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨⟨o,k⟩,inst,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨_,checks,h⟩ := Option.bind_eq_some_iff.mp h
  cases h
  simp [guard] at diff checks
  exact ⟨diff,inst,checks⟩

/-- No gaps between transfers. At each current word the decoder fetched
the operation with its checked length, and the next suffix begins there. -/
inductive Trace (base square product : Nat) : Nat → List Nat → List Op → Nat → Prop where
  | done (i : Nat) : Trace base square product i [] [] i
  | next {i n stop : Nat} {ws : List Nat} {op : Op} {ops : List Op}
      (step : stepAt base square product i ws = some (op,n))
      (tail : Trace base square product (i+n) (ws.drop n) ops stop) :
      Trace base square product i ws (op::ops) stop

theorem walked {base square product fuel i : Nat} {ws : List Nat} {ops : List Op}
    (h : walk base square product fuel i ws = some ops) :
    Trace base square product i ws ops (i+ws.length) := by
  induction fuel generalizing i ws ops with
  | zero =>
    cases ws <;> rw [walk] at h
    · cases h; exact .done i
    · contradiction
  | succ n ih =>
    cases ws with
    | nil => rw [walk] at h; cases h; exact .done i
    | cons w ws =>
      rw [walk] at h
      obtain ⟨⟨op,k⟩,first,h⟩ := Option.bind_eq_some_iff.mp h
      obtain ⟨rest,tail,h⟩ := Option.bind_eq_some_iff.mp h
      cases h
      apply Trace.next first
      have fit := (step_fields first).2.2.2.2
      have t := ih tail
      rw [List.length_drop,show i+k+((w::ws).length-k) = i+(w::ws).length by omega] at t
      exact t

theorem covered {base square product : Nat} {ws : List Nat} {ops : List Op}
    (h : decodeAt base square product ws = some ops) :
    Trace base square product 8 ws ops (8+ws.length) := walked h

theorem trace_safe {base square product i stop : Nat} {ws : List Nat} {ops : List Op}
    (h : Trace base square product i ws ops stop) : ops.all GuardPower.safe = true := by
  induction h with
  | done _ => rfl
  | next step _ ih => simp only [List.all_cons,(step_fields step).2.2.1,ih,Bool.and_self]

theorem linked_trace :
    Trace pow58Entry squareNEntry productEntry 8 ((GuardText.pow58.drop 8).take 117)
      GuardPower.body 125 := covered decoded

#print axioms stack_denote
#print axioms ptr_correct
#print axioms decoded
#print axioms invoked
#print axioms transfer
#print axioms relative
#print axioms step_fields
#print axioms walked
#print axioms covered
#print axioms trace_safe
#print axioms linked_trace

end Fastpq.Security.GuardPowerDecode
