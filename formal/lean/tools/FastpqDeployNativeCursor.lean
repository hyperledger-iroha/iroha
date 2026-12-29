import FastpqDeployDurable

/-! Arm64 post-ThinLTO Core unit 46, Producer::advance_job. The object
windows identify the cursor load, the record-length spill and the indirect
call. The final window contains every instruction from the verifier's
return to the recovery store, including both conditional exits.

The decoder tracks origins of intact 64-bit words. Smaller and vector
loads have opaque results and every overlapping scratch write kills the
old word. Address arithmetic assumes live disjoint stack, producer and
method-table storage with in-bounds offsets. Integer arithmetic wraps.
TODO: prove the AArch64 model, stack and register correspondence across
the gaps, actual call and relocation semantics, and the mapping of the
object text into the loaded binary. The two calls and memcpy use their
normal-return contracts. The result stops before destructor calls. -/

-- Rust: crates/iroha_core/src/fastpq/lane/producer.rs::fn advance_job(
-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::pub(super) fn recover_next(
namespace Fastpq.Security.DeployNativeCursor
open DeployRecover (Observation)
open DeployContext (read64)
set_option maxRecDepth 16384
set_option maxHeartbeats 5000000

def little : List Nat → List Nat
  | a::b::c::d::more => (a + 256*b + 65536*c + 16777216*d) :: little more
  | [] => []
  | _ => [2^32]

def wordsAt (window : Nat × List Nat) := (window.1, little window.2)

def windows : List (Nat × List Nat) := [
  (0x12d950, [0x91404c29, 0x910e8134, 0xf9414297]),
  (0x12da8c, [0xf940147c]),
  (0x12db00, [0xf9000bfc]),
  (0x12db14, [0x9102e3e8]),
  (0x12db24, [0x94000000, 0x394467ea, 0xa94bdbe9, 0xf94067e8, 0xf90017e8]),
  (0x12dc44, [0x91401ffa, 0x911b835a]),
  (0x12dfbc, [0x9102e3e8, 0xf94027e9, 0x91004120, 0x91401fe3, 0x91244063, 0x9108a145,
     0xaa1603e1, 0xf94017e2, 0xf9400be9, 0xd63f0120]),
  (0x12dfe4, [0xa94bd7f9, 0xa94cabeb, 0xf9406ffb, 0x394483e8, 0x39088348, 0x3cce03e0,
     0x9102e3e8, 0x3cc38101, 0xad0f0740, 0x3cc48100, 0x3cc58101, 0xad100740,
     0x394487ec, 0xb846a108, 0x79424fe9, 0x7903bb49, 0xb901db48, 0xb100073f,
     0x540006e0, 0x9102e3e8, 0x91401fe9, 0x911b8129, 0x9101c120, 0x9101c101,
     0x52802d02, 0xaa0a03f8, 0xaa0b03fc, 0xb90053ec, 0x94000000, 0xad4f0740,
     0x3c828340, 0x3c838341, 0xad500740, 0x3c848340, 0xf93b7bfc, 0xf93b7ff8,
     0xf93b83fb, 0x39488348, 0x91401fe9, 0x910f4129, 0x390de128, 0x3c858341,
     0xb94053e8, 0x3901a748, 0xb941db48, 0x7943bb49, 0x7900df49, 0xb806a348,
     0xf93b77f5, 0xf93b73f9, 0xf97c57e8, 0xf94017e9, 0xeb09011f, 0x54000481,
     0x910006e8, 0xf9014288])]

inductive Base where | stack | producer | table
  deriving DecidableEq, Repr

inductive Phase where | entry | record | verified
  deriving DecidableEq, Repr

inductive Value where
  | ptr (base : Base) (off : Nat)
  | word (base : Base) (off : Nat) (whenRead : Phase) (increment : Nat)
  | imm (n : Nat)
  | unknown
  deriving DecidableEq, Repr

def plus (v : Value) (n : Nat) : Value :=
  match v with
  | .ptr b off => .ptr b (off+n)
  | .word b off t k => .word b off t (k+n)
  | .imm k => .imm ((k+n)%2^64)
  | .unknown => .unknown

inductive Effect where
  | record (buffer : Value)
  | verify (method buffer bytes : Value)
  | branch (onEq : Bool) (left right : Value) (target : Nat)
  | copy (dst src count : Nat)
  | store (dst width : Nat) (value : Value)
  deriving DecidableEq, Repr

structure Patch where
  dst : Nat
  count : Nat
  src : Option Nat
  value : Value

/-- Only complete aligned words read back as their old origins. A
memcpy source is resolved in the state preceding that copy. -/
def stackRead (phase : Phase) (off : Nat) : List Patch → Value
  | [] => .word .stack off phase 0
  | p :: more =>
    if off + 8 ≤ p.dst ∨ p.dst + p.count ≤ off then stackRead phase off more
    else match p.src with
      | some src =>
        if p.dst ≤ off ∧ off+8 ≤ p.dst+p.count then stackRead phase (src+(off-p.dst)) more
        else .unknown
      | none => if off = p.dst ∧ p.count = 8 then p.value else .unknown

structure State where
  regs : List (Nat × Value) := [(31,.ptr .stack 0),(1,.ptr .producer 0),(3,.ptr .table 0)]
  writes : List Patch := []
  phase : Phase := .entry
  flag : Value × Value := (.unknown,.unknown)
  effects : List Effect := []

def get (s : State) (i : Nat) : Value := (s.regs.lookup i).getD .unknown
def put (s : State) (i : Nat) (v : Value) := {s with regs := (i,v)::s.regs}
def emit (s : State) (e : Effect) := {s with effects := e::s.effects}

def access (s : State) (load : Bool) (width rt rn off : Nat) : Option State :=
  match plus (get s rn) off with
  | .ptr base a =>
    if load then
      let v := if width ≠ 8 then Value.unknown else
        if base = .stack then stackRead s.phase a s.writes else .word base a s.phase 0
      some (if width = 16 then s else put s rt v)
    else
      let v := if width = 8 then get s rt else .unknown
      match base with
      | .stack => some {s with writes := ⟨a,width,none,v⟩ :: s.writes}
      | .producer => some (emit s (.store a width v))
      | .table => none
  | _ => none

def pair (s : State) (load : Bool) (width rt rt2 rn off : Nat) : Option State := do
  let t ← access s load width rt rn off
  access t load width rt2 rn (off+width)

/-- Calls can destroy the scratch registers and condition flags.
Only the callee-saved registers and SP survive in this slice. -/
def clobber (s : State) :=
  let keep := s.regs.filter (fun r => decide (19 ≤ r.1 ∧ r.1 < 30) || r.1 == 31)
  {s with regs := keep, flag := (.unknown,.unknown)}

def copied (s : State) : Option State :=
  match get s 0, get s 1, get s 2 with
  | .ptr .stack dst, .ptr .stack src, .imm n =>
    if src + n ≤ dst ∨ dst + n ≤ src then
      some (emit {clobber s with writes := ⟨dst,n,some src,.unknown⟩ :: s.writes} (.copy dst src n))
    else none
  | _,_,_ => none

def bits (w start count : Nat) := (w >>> start) % 2^count

/-- Decode the observed subsets of integer, SIMD, memory and branch
encodings. Offset loads and stores have no writeback. Signed offsets in
these windows are nonnegative. Conditional branches use only Z. -/
def step (pc w : Nat) (s : State) : Option State :=
  let rd := bits w 0 5
  let rn := bits w 5 5
  let rm := bits w 16 5
  let imm := bits w 10 12
  let tag := w &&& 0xffc00000
  let pairTag := w &&& 0xffe00000
  let unscaled := w &&& 0xfff00c00
  if w ≥ 2^32 then none
  else if tag = 0x91000000 ∨ tag = 0x91400000 then
    some (put s rd (plus (get s rn) (imm * (if tag = 0x91400000 then 4096 else 1))))
  else if pairTag = 0x52800000 then some (put s rd (.imm (bits w 5 16)))
  else if w &&& 0xffe0ffff = 0xaa0003e0 + rd then some (put s rd (get s rm))
  else if tag = 0xf9400000 ∨ tag = 0xf9000000 then
    access s (tag == 0xf9400000) 8 rd rn (imm*8)
  else if tag = 0xb9400000 ∨ tag = 0xb9000000 then
    access s (tag == 0xb9400000) 4 rd rn (imm*4)
  else if tag = 0x79400000 ∨ tag = 0x79000000 then
    access s (tag == 0x79400000) 2 rd rn (imm*2)
  else if tag = 0x39400000 ∨ tag = 0x39000000 then
    access s (tag == 0x39400000) 1 rd rn imm
  else if pairTag = 0xa9400000 then
    pair s true 8 rd (bits w 10 5) rn (bits w 15 6 * 8)
  else if pairTag = 0xad400000 ∨ pairTag = 0xad000000 then
    pair s (pairTag == 0xad400000) 16 rd (bits w 10 5) rn (bits w 15 6 * 16)
  else if unscaled = 0x3cc00000 ∨ unscaled = 0x3c800000 then
    access s (unscaled == 0x3cc00000) 16 rd rn (bits w 12 8)
  else if unscaled = 0xb8400000 ∨ unscaled = 0xb8000000 then
    access s (unscaled == 0xb8400000) 4 rd rn (bits w 12 8)
  else if w &&& 0xffc0001f = 0xb100001f then
    some {s with flag := (plus (get s rn) imm, .imm 0)}
  else if w &&& 0xffe0fc1f = 0xeb00001f then
    some {s with flag := (get s rn, get s rm)}
  else if w &&& 0xff80001e = 0x54000000 then
    some (emit s (.branch (w%2 == 0) s.flag.1 s.flag.2 (pc + bits w 5 18 * 4)))
  else if w &&& 0xfffffc1f = 0xd63f0000 then
    some (emit {clobber s with phase := .verified}
      (.verify (get s rn) (get s 8) (get s 2)))
  else if w = 0x94000000 ∧ pc = 0x12db24 then
    some (emit {clobber s with phase := .record} (.record (get s 8)))
  else if w = 0x94000000 ∧ pc = 0x12e054 then copied s
  else none

def run (pc : Nat) (s : State) : List Nat → Option State
  | [] => some s
  | w::more => (step pc w s).bind fun t => run (pc+4) t more

def trace (code : List (Nat × List Nat)) : Option (List Effect) := do
  let s ← code.foldlM (fun s window => run window.1 s window.2) ({} : State)
  return s.effects.reverse

def expected : List Effect := [
  .record (.ptr .stack 184),
  .verify (.word .table 40 .entry 0) (.ptr .stack 184) (.word .stack 200 .record 0),
  .branch true (.word .stack 184 .verified 1) (.imm 0) 0x12e108,
  .copy (0x76e0+112) (184+112) 360,
  .branch false (.word .stack (184+456) .verified 0) (.word .stack 200 .record 0) 0x12e148,
  .store 79392 8 (.word .producer 79392 .entry 1)]

theorem decoded : trace windows = some expected := by decide

/-- A word read from the same stack address can have distinct origins
before the storage and verifier calls. -/
abbrev View := Base → Nat → Phase → Nat

def eval (m : View) : Value → Option Nat
  | .word b off t increment => some ((m b off t + increment) % 2^64)
  | .imm n => some n
  | _ => none

inductive Exit where
  | branch (target : Nat)
  | write (off bytes value : Nat)
  deriving DecidableEq, Repr

/-- Symbolic execution followed the fall-through blocks. Stop at the
first taken branch so that effects on the untaken path are discarded. -/
def resolve (m : View) : List Effect → Option Exit
  | [] => none
  | .store off width v :: _ => (eval m v).map (.write off width)
  | .branch onEq a b target :: more => do
    let x ← eval m a
    let y ← eval m b
    if onEq then
      if x = y then some (.branch target) else resolve m more
    else
      if x = y then resolve m more else some (.branch target)
  | _ :: more => resolve m more

def outcome (m : View) := (trace windows).bind (resolve m)

/-- The durable observations describe the input memory and the two
returned objects. No branch decision or value to be stored is assumed. -/
structure Represents (m : View) (o : Observation) : Prop where
  cursor : m .producer 79392 .entry = o.cursor
  record : m .stack 200 .record = read64 o.record 16
  tag : m .stack 184 .verified = read64 o.verified 0
  length : m .stack 640 .verified = read64 o.verified 456

theorem bounded (image : DeployResult.Image) (off width : Nat) :
    DeployContext.read image off width < 256^width := by
  induction width generalizing off with
  | zero => simp [DeployContext.read]
  | succ width ih =>
    have byte := ((image off).getD 0).toNat_lt
    have high := ih (off+1)
    rw [DeployContext.read,Nat.pow_succ]
    omega

theorem cmn (x : Nat) (h : x < 2^64) :
    (x+1)%2^64 = 0 ↔ x = 2^64-1 := by omega

theorem branches (m : View) :
    outcome m =
      if (m .stack 184 .verified + 1)%2^64 = 0 then some (.branch 0x12e108)
      else if (m .stack 640 .verified)%2^64 = (m .stack 200 .record)%2^64 then
        some (.write 79392 8 ((m .producer 79392 .entry + 1)%2^64))
      else some (.branch 0x12e148) := by
  rw [outcome,decoded]
  rfl

theorem result (m : View) (o : Observation) (rep : Represents m o) :
    outcome m =
      if read64 o.verified 0 = 2^64-1 then some (.branch 0x12e108)
      else if read64 o.verified 456 = read64 o.record 16 then
        some (.write 79392 8 ((o.cursor + 1)%2^64))
      else some (.branch 0x12e148) := by
  have cap (x : DeployResult.Image) (i : Nat) : read64 x i < 2^64 := bounded x i 8
  rw [branches,rep.cursor,rep.tag,rep.length,rep.record,
    Nat.mod_eq_of_lt (cap o.verified 456),Nat.mod_eq_of_lt (cap o.record 16)]
  simp only [cmn _ (cap o.verified 0)]

/-- A taken edge leaves the original counter intact at the exit of
this slice. This says nothing about later work after the edge. -/
def after (m : View) : Option Nat :=
  match outcome m with
  | some (.write 79392 8 value) => some value
  | some (.branch _) => some (m .producer 79392 .entry)
  | _ => none

theorem afterCursor (m : View) (o : Observation) (rep : Represents m o)
    (ready : DeployRecover.Ready o) (done : o.verifyReturned = true) :
    after m = some (DeployRecover.cursorAfter o) := by
  have store : DeployRecover.decision o = 198 ↔
      read64 o.verified 0 ≠ 2^64-1 ∧ read64 o.verified 456 = read64 o.record 16 := by
    rw [DeployRecover.stored]
    simp [DeployRecover.Accepted,ready,done]
  unfold after
  rw [result m o rep,rep.cursor]
  by_cases refused : read64 o.verified 0 = 2^64-1
  · simp [refused,DeployRecover.cursorAfter,store]
  · by_cases same : read64 o.verified 456 = read64 o.record 16 <;>
      simp [refused,same,DeployRecover.cursorAfter,DeployRecover.stepSize,store]

theorem cursorIff {c o r s slot} (normal : DeployDurable.Normal c o r s slot)
    (m : View) (rep : Represents m o) (ready : DeployRecover.Ready o)
    (done : o.verifyReturned = true) (position : o.cursor < o.count) (bound : o.count < 2^64) :
    after m = some (o.cursor+1) ↔
    DeployGate.Passed (DeployArtifact.pass (DeployBinding.frame c o)) DeployGate.checks ∧
    read64 (DeployArtifact.result (DeployBinding.frame c o)) 456 = read64 o.record 16 := by
  rw [afterCursor m o rep ready done,Option.some.injEq]
  exact DeployDurable.cursorIff normal ready done position bound

theorem exactStore {c o r s slot} (normal : DeployDurable.Normal c o r s slot)
    (m : View) (rep : Represents m o) (ready : DeployRecover.Ready o)
    (done : o.verifyReturned = true) (position : o.cursor < o.count) (bound : o.count < 2^64) :
    outcome m = some (.write 79392 8 (o.cursor+1)) ↔
    DeployGate.Passed (DeployArtifact.pass (DeployBinding.frame c o)) DeployGate.checks ∧
    read64 (DeployArtifact.result (DeployBinding.frame c o)) 456 = read64 o.record 16 := by
  rw [← cursorIff normal m rep ready done position bound]
  unfold after
  rw [result m o rep,rep.cursor,Nat.mod_eq_of_lt (show o.cursor+1 < 2^64 by omega)]
  split
  · simp
  · split <;> simp

#print axioms decoded
#print axioms bounded
#print axioms cmn
#print axioms branches
#print axioms result
#print axioms afterCursor
#print axioms cursorIff
#print axioms exactStore
end Fastpq.Security.DeployNativeCursor
