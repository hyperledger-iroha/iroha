import FastpqPermitNativeLink
import FastpqPermitMir

/-! Execute the three linked arm64 functions on the Core permit path.
Addresses are unslid. The stack window, the two uniquely borrowed cells,
the permit and executable text occupy disjoint regions. SP starts aligned.
A true flag in the permit is the byte 1. The word at offset 0, the borrowed
expected write, is never dereferenced by these functions.

On overflow the machine records the call to panic_const_add_overflow.
The subsequent cleanup is conditional on the unwinder delivering the
exception at the captured landing pad with the frame intact.
TODO: derive this transfer from unwind metadata, prove external runtime
behavior and obtain the calling layout and joint ownership from native
callers. The object code is the Core test build. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn applied(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::impl<K, Q> Drop for QuantityWritePermit<'_, K, Q> {
namespace Fastpq.Security.PermitNative
open WritePermits (Cursor)
open PermitNativeLink
set_option maxRecDepth 32768
set_option maxHeartbeats 4500000

def fetchBody (b : Body) (pc : Nat) : Option Nat :=
  if entry b ≤ pc then (linked b)[(pc-entry b)/4]? else none

def fetch (pc : Nat) : Option Nat :=
  if pc%4 = 0 then fetchBody .apply pc <|> fetchBody .glue pc <|>
    fetchBody .destroy pc <|> islands.lookup pc
  else none

inductive Value where
  | word (n : Nat)
  | stack (off : Nat)
  | pc (addr : Nat)
  | bit (b : Bool)
  | permit
  | counter
  | failed
  | caller
  | fp
  | exception
  | selector
  | unknown
  deriving DecidableEq, BEq

structure Machine where
  reg : Nat → Value
  frame : Nat → Value
  cursor : Cursor
  applied : Bool
  lower : Bool := false

def initial (s : Cursor) (done : Bool) : Machine :=
  { reg := fun | 0 => .permit | 29 => .fp | 30 => .caller | 31 => .stack 80 | _ => .unknown
    frame := fun _ => .unknown
    cursor := s
    applied := done }

def put (m : Machine) (i : Nat) (v : Value) : Machine :=
  {m with reg := fun j => if j == i then v else m.reg j}

def spill (m : Machine) (i : Nat) (v : Value) : Machine :=
  {m with frame := fun j => if i == j then v else m.frame j}

def load64 (m : Machine) (src : Value) (off : Nat) : Option Value :=
  match src with
  | .stack i =>
    if i+off < 80 ∧ (i+off)%8 = 0 then some (m.frame (i+off)) else none
  | .permit => match off with | 8 => some .counter | 16 => some .failed | _ => none
  | .counter => if off = 0 then some (.word m.cursor.consumed) else none
  | _ => none

def store64 (m : Machine) (src : Value) (off : Nat) (v : Value) : Option Machine :=
  match src,v with
  | .stack i,_ =>
    if i+off < 80 ∧ (i+off)%8 = 0 then some (spill m (i+off) v) else none
  | .counter,.word n =>
    if off = 0 then some {m with cursor := {m.cursor with consumed := n}} else none
  | _,_ => none

def alu (pc w : Nat) (m : Machine) : Option Machine := do
  let rd := w%32
  let rn := w/32%32
  let imm := w/1024%4096
  let src := m.reg rn
  match w with
  | 0xa9027bfd | 0xa9bf7bfd =>
    let .stack p := m.reg 31 | none
    let pre := w == 0xa9bf7bfd
    let off := if pre then p-16 else p+32
    guard (16 ≤ p ∧ off+16 ≤ 80 ∧ off%16 = 0)
    let z := spill (spill m off (m.reg 29)) (off+8) (m.reg 30)
    return if pre then put z 31 (.stack off) else z
  | 0xa9427bfd | 0xa8c17bfd =>
    let .stack p := m.reg 31 | none
    let post := w == 0xa8c17bfd
    let off := if post then p else p+32
    guard (off+16 ≤ 80 ∧ off%16 = 0)
    let z := put (put m 29 (m.frame off)) 30 (m.frame (off+8))
    return if post then put z 31 (.stack (p+16)) else z
  | 0xeb090108 =>
    let .word x := src | none
    let .word y := m.reg 9 | none
    return {(put m rd (.word ((x+2^64-y)%2^64))) with lower := decide (x < y)}
  | 0x52800028 => return put m rd (.word 1)
  | 0x39406008 =>
    guard (src == .permit && imm == 24)
    return put m rd (.bit m.applied)
  | 0x39006008 | 0x39000128 =>
    guard (m.reg rd == .word 1)
    match src,imm with
    | .permit,24 => return {m with applied := true}
    | .failed,0 => return {m with cursor := {m.cursor with failed := true}}
    | _,_ => none
  | 0xf017eb60 =>
    let pages := w/32%2^19*4+w/2^29%4
    guard (pages < 2^20)
    return put m rd (.word ((pc/4096+pages)*4096))
  | 0xaa0103e8 => return put m 8 (m.reg 1)
  | 0xb9001be8 =>
    let .stack i := src | none
    guard (i+imm*4+4 ≤ 80 && m.reg rd == .selector)
    return spill m (i+imm*4) .selector
  | _ =>
    if w/2^22 == 0xf9400000/2^22 then return put m rd (← load64 m src (8*imm))
    if w/2^22 == 0xf9000000/2^22 then store64 m src (8*imm) (m.reg rd)
    else if w/2^22 == 0xd1000000/2^22 then
      let .stack p := src | none
      guard (imm ≤ p)
      return put m rd (.stack (p-imm))
    else if w/2^22 == 0x91000000/2^22 then
      match src with
      | .stack p =>
        guard (p+imm ≤ 80)
        return put m rd (.stack (p+imm))
      | .word n => return put m rd (.word ((n+imm)%2^64))
      | _ => none
    else none

inductive Trace where
  | returned (s : Cursor) (done : Bool)
  | fork (test : Bool) (taken skipped : Trace)
  | overflow (s : Cursor) (cleanup : Trace)
  | resumed (s : Cursor)
  | invalid

def landingPad (m : Machine) : Machine :=
  {m with reg := fun
    | 0 => .exception | 1 => .selector | 29 => m.reg 29 | 31 => m.reg 31 | _ => .unknown}

def executeWith (read : Nat → Option Nat) : Nat → Nat → Machine → Trace
  | 0,_,_ => .invalid
  | fuel+1,pc,m =>
    if pc == panic then
      if m.reg 0 == .word location && m.reg 30 == .pc (entry .apply+96) &&
          m.reg 31 == .stack 32 && m.reg 29 == .stack 64 then
        .overflow m.cursor (executeWith read fuel (entry .apply+112) (landingPad m))
      else .invalid
    else if pc == resume then
      if m.reg 0 == .exception && m.reg 30 == .pc (entry .apply+144) &&
          m.reg 31 == .stack 32 && m.reg 29 == .stack 64 then .resumed m.cursor
      else .invalid
    else match read pc with
    | none => .invalid
    | some w =>
      if w == 0xd65f03c0 then
        match m.reg 30 with
        | .pc addr => executeWith read fuel addr m
        | .caller =>
          if m.reg 31 == .stack 80 && m.reg 29 == .fp then .returned m.cursor m.applied
          else .invalid
        | _ => .invalid
      else if w/2^26 == 37 then executeWith read fuel (Link.branch pc w) (put m 30 (.pc (pc+4)))
      else if w/2^26 == 5 then executeWith read fuel (Link.branch pc w) m
      else if w == 0x54000183 then
        .fork m.lower (executeWith read fuel (pc+4*(w/32%2^19)) m) (executeWith read fuel (pc+4) m)
      else if w == 0x370000e8 then
        match m.reg (w%32) with
        | .bit value =>
          .fork value (executeWith read fuel (pc+4*(w/32%2^14)) m) (executeWith read fuel (pc+4) m)
        | _ => .invalid
      else match alu pc w m with
        | some z => executeWith read fuel (pc+4) z
        | none => .invalid

def execute := executeWith fetch

def dropTree (s : Cursor) (done : Bool) : Trace :=
  .fork done (.returned s done) (.returned (PermitMir.poison s) done)

def inc (s : Cursor) := (s.consumed+1)%2^64
def advanced (s : Cursor) : Cursor := ⟨inc s,s.failed⟩

theorem destroy (s : Cursor) (done : Bool) :
    execute 80 (entry .destroy) (initial s done) = dropTree s done := by rfl

theorem glue (s : Cursor) (done : Bool) :
    execute 80 (entry .glue) (initial s done) = dropTree s done := by rfl

theorem application (s : Cursor) (done : Bool) :
    execute 80 (entry .apply) (initial s done) =
      .fork (decide (inc s < s.consumed))
        (.overflow s (.fork done (.resumed s) (.resumed (PermitMir.poison s))))
        (dropTree (advanced s) true) := by rfl

/-- An overflow call starts unwinding. Observation of its cleanup assumes
the unwinder enters the indicated landing pad and accepts Unwind_Resume. -/
def observe : Trace → Option PermitMir.Answer
  | .invalid => none
  | .returned s _ => some (s,.ok)
  | .resumed s => some (s,.unwind)
  | .fork b y n => if b then observe y else observe n
  | .overflow _ k => observe k

def retire (s : Cursor) (applied : Bool) : Option PermitMir.Answer :=
  observe (execute 80 (if applied then entry .apply else entry .glue) (initial s false))

theorem dropped (s : Cursor) (done : Bool) :
    observe (execute 80 (entry .destroy) (initial s done)) =
      PermitMir.run PermitMir.silent 6 PermitMir.dropCode 0
        {(PermitMir.init s) with applied := done} := by
  rw [destroy]
  cases done <;> rfl

theorem acknowledged (s : Cursor) (fit : s.consumed+1 < 2^64) :
    retire s true = some (⟨s.consumed+1,s.failed⟩,.ok) := by
  change observe (execute 80 (entry .apply) (initial s false)) = _
  rw [application]
  have lower : decide (inc s < s.consumed) = false := by
    simp [inc,Nat.mod_eq_of_lt fit]
  rw [lower]
  change some (advanced s,PermitMir.Tag.ok) = _
  simp only [advanced,inc,Nat.mod_eq_of_lt fit]

theorem refinement (s : Cursor) (applied : Bool) (fit : s.consumed+1 < 2^64) :
    retire s applied = PermitMir.run PermitMir.silent 6
      (if applied then PermitMir.applyCode else PermitMir.dropCode) 0 (PermitMir.init s) := by
  cases applied with
  | false =>
    change observe (execute 80 (entry .glue) (initial s false)) = _
    rw [glue]
    rfl
  | true => exact (acknowledged s fit).trans (PermitMir.acknowledged s fit).symm

theorem overflow (s : Cursor) (full : s.consumed = 2^64-1) :
    retire s true = some (PermitMir.poison s,.unwind) := by
  change observe (execute 80 (entry .apply) (initial s false)) = _
  rw [application]
  have lower : decide (inc s < s.consumed) = true := by
    rw [inc,full]
    decide
  rw [lower]
  rfl

theorem represented (s : Cursor) (applied : Bool) (fit : s.consumed < 2^64) :
    retire s applied = PermitMir.run PermitMir.silent 6
      (if applied then PermitMir.applyCode else PermitMir.dropCode) 0 (PermitMir.init s) := by
  by_cases more : s.consumed+1 < 2^64
  · exact refinement s applied more
  cases applied with
  | false =>
    change observe (execute 80 (entry .glue) (initial s false)) = _
    rw [glue]
    rfl
  | true => exact (overflow s (by omega)).trans (PermitMir.overflow s more).symm

end Fastpq.Security.PermitNative
