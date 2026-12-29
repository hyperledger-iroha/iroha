import Fastpq.Security.ReportCode

/-! Execution of the successful check_chains continuation up to and
including the write of the Ok tag. Pointer offsets are bytes in disjoint
objects. Scalar arithmetic wraps modulo 2^64. ReportCode reads the actual
arm64 words at each index, including the panic edge of each B.LO. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {

namespace Fastpq.Security.ReportMachine
open Native.Abi ReportCode
set_option maxRecDepth 8192
set_option maxHeartbeats 2400000

inductive Area where
  | stack | proof | result
  deriving DecidableEq, Repr

inductive Value where
  | ptr (owner : Area) (offset : Nat)
  | num (x : Nat)
  | absent
  deriving Repr, DecidableEq

structure Args where
  root : Nat
  bytes : Nat
  terminal : Nat
  firstLeaves : Nat
  firstParents : Nat
  folds : Nat
  friLeaves : Nat
  friParents : Nat

abbrev Memory := Area → Nat → Value
abbrev Regs := Nat → Value

structure Copy where
  src : Area
  start : Nat
  dst : Area
  dest : Nat
  count : Nat
  deriving DecidableEq, Repr

structure State where
  mem : Memory
  regs : Regs := fun _ => .absent
  q0 : Value × Value := (.absent,.absent)
  lower : Option Bool := none
  copies : List Copy := []

def initial (x : Args) : Memory
  | .stack, 0x328 => .ptr .result 0
  | .stack, 0x350 => .ptr .proof 0
  | .stack, 0x340 => .num x.bytes
  | .stack, 0xb8 => .num x.firstLeaves
  | .stack, 0xc0 => .num x.firstParents
  | .stack, 0x2050 => .num x.folds
  | .stack, 0x2058 => .num x.friLeaves
  | .stack, 0x2060 => .num x.friParents
  | .proof, 0xe8 => .num x.terminal
  | .proof, 0xf0 => .num (x.root % Codegen.radix)
  | .proof, 0xf8 => .num (x.root / Codegen.radix % Codegen.radix)
  | .proof, 0x100 => .num (x.root / Codegen.radix / Codegen.radix % Codegen.radix)
  | .proof, 0x108 => .num (x.root / Codegen.radix / Codegen.radix / Codegen.radix % Codegen.radix)
  | _,_ => .absent

def setReg (s : State) (reg : Nat) (v : Value) : State :=
  {s with regs := fun k => if k = reg then v else s.regs k}

def store (m : Memory) (a : Area) (i : Nat) (v : Value) : Memory :=
  fun b j => if b = a ∧ j = i then v else m b j

def move (m : Memory) (c : Copy) : Memory :=
  fun a j => if a = c.dst ∧ c.dest ≤ j ∧ j < c.dest + c.count
    then m c.src (c.start + (j - c.dest)) else m a j

def base (s : State) (i : Nat) : Value :=
  if i = 31 then .ptr .stack 0 else s.regs i

def load (s : State) (p : Value) (off : Nat) : Option Value := do
  let .ptr a i := p | none
  match s.mem a (i+off) with
  | .absent => none
  | v => some v

def addImmediate (v : Value) (k : Nat) : Option Value :=
  match v with
  | .num n => some (.num ((n+k)%Codegen.radix))
  | .ptr a i => some (.ptr a (i+k))
  | .absent => none

/-- Both C calls consume X0,X1,X2. Returning destroys the volatile
registers and the flags. Subsequent instructions have to reload pointers. -/
def externalCall (s : State) (dest : Nat) : Option State := do
  let after : State := {mem := s.mem,copies := s.copies}
  if dest = 3924864 then
    let .ptr a d := s.regs 0 | none
    let .ptr b p := s.regs 1 | none
    let .num n := s.regs 2 | none
    let c : Copy := ⟨b,p,a,d,n⟩
    guard (a != .proof && p % 8 == 0 && d % 8 == 0 && n % 8 == 0)
    guard (a != b || p+n ≤ d || d+n ≤ p)
    return setReg {after with mem := move s.mem c, copies := c::s.copies} 0 (.ptr a d)
  else
    let v ← helper (load s) (accessor dest) (s.regs 0)
    return setReg after 0 v

def instruction (s : State) (op : Op) : Option State := do
  match op with
  | .ldr d a k =>
    let v ← load s (base s a) k
    return setReg s d v
  | .str d a k =>
    let .ptr b i := base s a | none
    let v := if d = 31 then .num 0 else s.regs d
    guard (b != .proof && v != .absent)
    return {s with mem := store s.mem b (i+k) v}
  | .ldrQ 0 a k =>
    let lo ← load s (base s a) k
    let hi ← load s (base s a) (k+8)
    return {s with q0 := (lo,hi)}
  | .strQ 0 a k =>
    let .ptr b i := base s a | none
    guard (b != .proof && s.q0.1 != .absent && s.q0.2 != .absent)
    return {s with mem := store (store s.mem b (i+k) s.q0.1) b (i+k+8) s.q0.2}
  | .mov d b => return setReg s d (s.regs b)
  | .imm d n => return setReg s d (.num n)
  | .plus d a k => return setReg s d (← addImmediate (base s a) k)
  | .add d a b =>
    let .num x := s.regs a | none
    let .num y := s.regs b | none
    return setReg s d (.num ((x+y)%Codegen.radix))
  | .subs d a b =>
    let .num x := s.regs a | none
    let .num y := s.regs b | none
    return setReg {s with lower := some (decide (x < y))} d
      (.num ((Codegen.radix+x-y)%Codegen.radix))
  | .call dest => externalCall s dest
  | _ => none

inductive Edge where
  | next (index : Nat) (s : State)
  | stopIf (below : Bool)
  | fault

abbrev Program := Nat → Option Op

def step (p : Program) (i : Nat) (s : State) : Edge :=
  match p i with
  | none => .fault
  | some (.jump j) => .next j s
  | some (.below j) =>
    match s.lower with
    | some b => if panic p j then .stopIf b else .fault
    | none => .fault
  | some op => match instruction s op with
    | some t => .next (i+1) t
    | none => .fault

/-- An overflow branches to a verified nonreturning stub. -/
def run (p : Program) : Nat → Nat → State → Option State
  | 0,_,_ => none
  | n+1,i,s =>
    if i = 1104 then some s else
    match step p i s with
    | .fault => none
    | .next j t => run p n j t
    | .stopIf b => if b then none else run p n (i+1) s

/-- Collect failure flags without deciding any comparison on symbolic
operands. The next theorem justifies this evaluation strategy. -/
def trace (p : Program) : Nat → Nat → State → Option (List Bool × State)
  | 0,_,_ => none
  | n+1,i,s =>
    if i = 1104 then some ([],s) else
    match step p i s with
    | .fault => none
    | .next j t => trace p n j t
    | .stopIf b => (trace p n (i+1) s).map fun (bs,t) => (b::bs,t)

def halt (z : List Bool × State) : Option State :=
  if z.1.any id then none else some z.2

theorem trace_eq (p : Program) (n i : Nat) (s : State) :
    run p n i s = (trace p n i s).bind halt := by
  induction n generalizing i s with
  | zero => rfl
  | succ n ih =>
    rw [run,trace]
    split
    · rfl
    cases step p i s with
    | fault => rfl
    | next j t => exact ih j t
    | stopIf b =>
      rw [ih]
      cases trace p n (i+1) s with
      | none => cases b <;> rfl
      | some z => cases z; cases b <;> rfl

end Fastpq.Security.ReportMachine
