import Fastpq.Security.CounterImage

/-! The work-producing blocks in authenticate, verify_tree and walk_chains.
Fetch by instruction index in the original function. Stepping outside the
captured window is a fault unless the caller explicitly stops there.
A carry can only terminate a path at a checked overflow handler. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_tree(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.CounterMachine
open CounterImage ReportMachine
set_option maxRecDepth 16384
set_option maxHeartbeats 4800000

def relocate (pc : Nat) : CounterImage.Word → Nat
  | .same w | .page _ w => w
  | .call dest => Link.encode pc dest

def fetch (p : Slice) (i : Nat) : Option Nat := do
  guard (p.first ≤ i)
  let w ← p.words[i-p.first]?
  return relocate (p.base+4*i) w

def code (p : Slice) (i : Nat) : Option ReportCode.Op :=
  (fetch p i).map fun w =>
    match w with
    | 0x3cc08140 => .ldrQ 0 10 8
    | 0x3cc18140 => .ldrQ 0 10 24
    | 0x3c808140 => .strQ 0 10 8
    | _ => ReportCode.decode (p.base+4*i) i w

theorem targets (r : Native.Abi.Relation) :
    ReportCode.called r 881 = some CounterImage.save.base ∧
    ReportCode.called r 954 = some CounterImage.forward.base ∧
    code CounterImage.forward 19 = some (.call CounterImage.spills.base) := by
  cases r <;> exact ⟨rfl,rfl,rfl⟩

theorem overflow_edges :
    [(quotient,254,262),(quotient,276,284),(finishPair,428,438),(finishPair,436,452),
      (CounterImage.round,667,677),(CounterImage.round,687,701),(increment,1318,1332)].all
      (fun (p,i,j) => code p i == some (.below j) && ReportCode.panic (code p) j) = true := by
  decide +kernel

def lengthCall (s : State) : Option State := do
  let words ← [0,1].mapM (fetch CounterImage.size)
  let n ← ReportCode.helper (load s) words (s.regs 0)
  return setReg {mem := s.mem} 0 n

theorem length_load (s : State) :
    lengthCall s = (load s (s.regs 0) 16).map (setReg {mem := s.mem} 0) := by
  change (do let n ← (load s (s.regs 0) 16).bind some
             pure (setReg {mem := s.mem} 0 n)) = _
  cases load s (s.regs 0) 16 <;> rfl

/-- STRH changes only the low sixteen bits of the discriminant word. -/
def tag (s : State) (w : Nat) (padding : UInt64) : Option State := do
  let .ptr a i := s.regs (w/32%32) | none
  guard (a == .result)
  let .num bits := s.regs (w%32) | none
  guard (bits == 65535)
  return {s with mem := store s.mem a i (ReportTry.tagWord (s.mem a i) padding)}

def transition (p : Slice) (pad : UInt64) (i : Nat) (s : State) : Edge :=
  let next := fun q : Option State => q.elim Edge.fault (Edge.next (i+1))
  match fetch p i with
  | some 0x79000128 => next (tag s 0x79000128 pad)
  | some 0x79000149 => next (tag s 0x79000149 pad)
  | _ =>
    match code p i with
    | some (.call 2133232) => next (lengthCall s)
    | _ => step (code p) i s

def run (p : Slice) (pad : UInt64) (stop : Nat) : Nat → Nat → State → Option State
  | 0,_,_ => none
  | n+1,i,s =>
    if i = stop then some s else
    match transition p pad i s with
    | .fault => none
    | .next j t => run p pad stop n j t
    | .stopIf b => if b then none else run p pad stop n (i+1) s

def trace (p : Slice) (pad : UInt64) (stop : Nat) : Nat → Nat → State → Option (List Bool × State)
  | 0,_,_ => none
  | n+1,i,s =>
    if i = stop then some ([],s) else
    match transition p pad i s with
    | .fault => none
    | .next j t => trace p pad stop n j t
    | .stopIf b => (trace p pad stop n (i+1) s).map fun (bs,t) => (b::bs,t)

theorem trace_eq (p : Slice) (pad : UInt64) (stop n i : Nat) (s : State) :
    run p pad stop n i s = (trace p pad stop n i s).bind halt := by
  induction n generalizing i s with
  | zero => rfl
  | succ n ih =>
    rw [run,trace]
    split
    · rfl
    cases transition p pad i s with
    | fault => rfl
    | next j t => exact ih j t
    | stopIf b =>
      rw [ih]
      cases trace p pad stop n (i+1) s with
      | none => cases b <;> rfl
      | some z => cases z; cases b <;> rfl

def execute {α : Type} (p : Slice) (pad : UInt64) (stop : Nat) (s : State) (view : State → α) :=
  (run p pad stop (p.words.length+1) p.first s).map view

def observe {α : Type} (p : Slice) (pad : UInt64) (stop : Nat) (s : State) (view : State → α) :=
  (trace p pad stop (p.words.length+1) p.first s).map fun (bs,t) => (bs,view t)

theorem observed {α : Type} {p pad stop s} {view : State → α} {bs : List Bool} {out : α}
    (h : observe p pad stop s view = some (bs,out)) :
    execute p pad stop s view = if bs.any id then none else some out := by
  unfold observe at h
  rw [execute,trace_eq]
  obtain ⟨⟨xs,t⟩,tr,same⟩ := Option.map_eq_some_iff.mp h
  rw [tr,← (Prod.mk.inj same).1,← (Prod.mk.inj same).2]
  cases eq : xs.any id <;> simp [halt,eq]

end Fastpq.Security.CounterMachine
