import FastpqIteratorImage

/-! Execute the linked non-ZST slice iterator, Enumerate::next and Vec::deref.
The borrow points to a three-word record disjoint from the two call frames.
Stack and code addresses are relative to their respective bases. No value
is assumed for the unused first result register on iterator exhaustion. -/
namespace Fastpq.Security.IteratorMachine
open IteratorImage (code)
set_option maxRecDepth 32768
set_option maxHeartbeats 3000000

structure Triple where
  first : Nat
  middle : Nat
  last : Nat
  deriving DecidableEq, Repr

inductive Val where
  | word (n : Nat)
  | bit (b : Bool)
  | arg
  | sp (p : Nat)
  | pc (i : Nat)
  | fp
  | caller
  | unknown
  deriving DecidableEq, Repr

structure State where
  reg : Nat → Val
  stack : Nat → Val
  data : Triple
  eq : Bool := false
  lo : Bool := false

def start (d : Triple) : State :=
  ⟨fun i => match i with
    | 0 => .arg | 29 => .fp | 30 => .caller | 31 => .sp 112 | _ => .unknown,
   fun _ => .unknown,d,false,false⟩

def put (s : State) (i : Nat) (v : Val) : State :=
  {s with reg := fun j => if i == j then v else s.reg j}

def store (s : State) (b : Val) (off : Nat) (v : Val) : Option State :=
  match b with
  | .sp a =>
    if a+off < 112 ∧ (a+off)%8 = 0 then
      some {s with stack := fun j => if j == a+off then v else s.stack j}
    else none
  | .arg =>
    match off,v with
    | 0,.word n => some {s with data := {s.data with first := n}}
    | 16,.word n => some {s with data := {s.data with last := n}}
    | _,_ => none
  | _ => none

def load (s : State) (b : Val) (off : Nat) : Option Val :=
  match b with
  | .sp a => if a+off < 112 ∧ (a+off)%8 = 0 then some (s.stack (a+off)) else none
  | .arg =>
    match off with
    | 0 => some (.word s.data.first)
    | 8 => some (.word s.data.middle)
    | 16 => some (.word s.data.last)
    | _ => none
  | _ => none

def alu (s : State) (w : Nat) : Option State := do
  let rt := w%32
  let rn := w/32%32
  let src := s.reg rn
  let imm := w/1024%4096
  match w with
  | 0xa9047bfd =>
    let t ← store s (s.reg 31) 64 (s.reg 29)
    store t (s.reg 31) 72 (s.reg 30)
  | 0xa9447bfd =>
    return put (put s 29 (← load s (s.reg 31) 64)) 30 (← load s (s.reg 31) 72)
  | 0xaa0003e8 => return put s 8 (s.reg 0)
  | 0x90000020 => return put s 0 (.word 16384)
  | 0x9a9f07e8 => return put s 8 (.bit (!s.eq))
  | 0xeb090108 | 0xf1000108 =>
    let .word a := src | none
    let .word b := (if w == 0xeb090108 then s.reg 9 else .word 0) | none
    return {(put s rt (.word ((a+2^64-b)%2^64))) with eq := a == b, lo := decide (a < b)}
  | _ =>
    if w/2^22 == 0xf9400000/2^22 then return put s rt (← load s src (8*imm))
    if w/2^22 == 0xf9000000/2^22 then
      store s src (8*imm) (if rt == 31 then .word 0 else s.reg rt)
    else if w/2^21 == 0xf8400000/2^21 || w/2^21 == 0xf8000000/2^21 then
      let .sp a := src | none
      let n := 512 - w/4096%512
      guard (w/1024%4 = 0 ∧ n ≤ a ∧ n ≤ 256)
      if w/2^22%2 == 1 then return put s rt (← load s (.sp (a-n)) 0)
      store s (.sp (a-n)) 0 (s.reg rt)
    else if w/2^22 == 0xd1000000/2^22 then
      let .sp a := src | none
      guard (imm ≤ a)
      return put s rt (.sp (a-imm))
    else if w/2^22 == 0x91000000/2^22 then
      match src with
      | .sp a => return put s rt (.sp (a+imm))
      | .word a => return put s rt (.word ((a+imm)%2^64))
      | _ => none
    else none

inductive Result where
  | returned (data : Triple) (x0 x1 : Val)
  | panic (data : Triple) (site : Val)
  | invalid
  deriving DecidableEq, Repr

/-- A conditional branch retains both successors until evaluation. -/
inductive Tree where
  | stop (r : Result)
  | fork (b : Bool) (yes no : Tree)

def eval : Tree → Result
  | .stop r => r
  | .fork b y n => if b then eval y else eval n

def relative (pc imm width : Nat) : Nat :=
  if imm < 2^(width-1) then pc+imm else pc+imm-2^width

def run : Nat → Nat → State → Tree
  | 0,_,_ => .stop .invalid
  | fuel+1,i,s =>
    match code[i]? with
    | none => .stop .invalid
    | some w =>
      if w == 0xd65f03c0 then
        match s.reg 30 with
        | .pc r => run fuel r s
        | .caller =>
          if s.reg 29 == .fp && s.reg 31 == .sp 112 then
            .stop (.returned s.data (s.reg 0) (s.reg 1))
          else .stop .invalid
        | _ => .stop .invalid
      else if w/2^26 == 37 then
        let target := relative i (w%2^26) 26
        if target == 72 then .stop (.panic s.data (s.reg 0))
        else run fuel target (put s 30 (.pc (i+1)))
      else if w/2^26 == 5 then run fuel (relative i (w%2^26) 26) s
      else if w == 0x540000e0 || w == 0x54000223 then
        .fork (if w%16 == 0 then s.eq else s.lo)
          (run fuel (relative i (w/32%2^19) 19) s) (run fuel (i+1) s)
      else if w == 0x37000048 then
        match s.reg 8 with
        | .bit b => .fork b (run fuel (relative i (w/32%2^14) 14) s) (run fuel (i+1) s)
        | _ => .stop .invalid
      else match alu s w with
      | some t => run fuel (i+1) t
      | none => .stop .invalid

def execute (pc : Nat) (d : Triple) := eval (run 80 pc (start d))

def bump (d : Triple) : Triple := {d with first := (d.first+24)%2^64}

def branches (d : Triple) (p : Nat) : Tree :=
  .fork (!(p == 0))
    (.fork (decide ((d.last+1)%2^64 < d.last))
      (.stop (.panic d (.word (16384%2^64))))
      (.stop (.returned {d with last := (d.last+1)%2^64} (.word d.last) (.word p))))
    (.stop (.returned d .unknown (.word 0)))

theorem deref (d : Triple) :
    execute 68 d = .returned d (.word d.middle) (.word d.last) := by rfl

theorem slice (d : Triple) :
    run 80 0 (start d) =
      .fork (d.first == d.middle)
        (.stop (.returned d (.word 0) .unknown))
        (.stop (.returned (bump d) (.word d.first) .unknown)) := by rfl

theorem expansion (d : Triple) :
    run 80 26 (start d) =
      .fork (d.first == d.middle) (branches d 0) (branches (bump d) d.first) := by rfl

end Fastpq.Security.IteratorMachine
