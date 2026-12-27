import Fastpq.Security.LinkImage
import Fastpq.Security.CodegenMachine

/-! Validate signed arm64 branch relocations against the linked text.
Only the Mach-O symbol addresses, object records and linked words enter
the checker. It derives call tags by looking up the decoded destination.
Imported functions end at the named stub. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(

namespace Fastpq.Security.Link
open Native
set_option maxRecDepth 8192
set_option maxHeartbeats 6000000

/-- BL uses the address of the branch itself, with an immediate in words. -/
def patch (pc dest : Int) : Option Nat :=
  let d := dest - pc
  if d % 4 = 0 ∧ -134217728 ≤ d ∧ d < 134217728 then
    some (0x94000000 + ((d/4) % 67108864).toNat)
  else none

def landing (pc : Int) (w : Nat) : Int :=
  let n := (w % 67108864 : Nat)
  if n < 33554432 then pc + 4 * (n : Int)
  else pc + 4 * ((n : Int) - 67108864)

theorem range (pc dest : Int) :
    (patch pc dest).isSome = true ↔
      (dest-pc) % 4 = 0 ∧ -134217728 ≤ dest-pc ∧ dest-pc < 134217728 := by
  unfold patch
  dsimp
  split <;> simp_all

theorem correct {pc dest : Int} {w : Nat} (h : patch pc dest = some w) :
    w / 67108864 = 37 ∧ landing pc w = dest := by
  simp only [patch] at h
  split at h
  · simp only [Option.some.injEq] at h
    unfold landing
    dsimp
    split <;> constructor <;> omega
  · contradiction

theorem slide (pc dest shift : Int) (w : Nat) :
    patch (pc+shift) (dest+shift) = patch pc dest ∧
    landing (pc+shift) w = landing pc w + shift := by
  constructor
  · simp [patch,show dest+shift-(pc+shift) = dest-pc by omega]
  · unfold landing
    dsimp
    split <;> omega

def encode (pc dest : Nat) : Nat :=
  0x94000000 + ((dest + 268435456 - pc) / 4) % 67108864

def branch (pc w : Nat) : Nat :=
  if w % 67108864 < 33554432 then pc + 4 * (w % 67108864)
  else pc + 4 * (w % 67108864) - 268435456

def write (s : Slot) (pc : Nat) (w : Nat) : Nat :=
  match (fixups s).lookup pc with
  | none => w
  | some id =>
    match symbols.find? (fun row => row.2.1 == id) with
    | some (dest,_,_) => encode (address s + 4 * pc) dest
    | none => 0

def assign (s : Slot) : Nat → List Nat → List Nat
  | _, [] => []
  | i, w::ws => write s i w :: assign s (i+1) ws

def relocate (s : Slot) := assign s 0 (original s).words

theorem emitted (s : Slot) : relocate s = words s := by
  cases s <;> rfl

def clean (w : Nat) := if w/67108864 == 37 then 0x94000000 else w

def parseCalls (base : Nat) : Nat → List Nat → List (Nat × Nat × Call)
  | _,[] => []
  | i,w::ws =>
    let tail := parseCalls base (i+1) ws
    if w / 67108864 == 37 then
      match symbols.lookup (branch (base+4*i) w) with
      | some (id,tag) => (i,id,tag)::tail
      | none => (i,1000000,.abort)::tail
    else tail

def load (s : Slot) : Image × List (Nat × Nat) :=
  let parsed := parseCalls (address s) 0 (words s)
  (⟨(words s).map clean,parsed.map (fun row => (row.1,row.2.2))⟩,
    parsed.map (fun row => (row.1,row.2.1)))

theorem restored (s : Slot) :
    load s = (original s,fixups s) := by
  cases s <;> rfl

/-- Each internal edge must land at the selected monomorphization, not
merely at some symbol that happens to have the same operation tag. -/
def slot (r : Abi.Relation) : Codegen.Owner → Slot
  | .frame => match r with | .transfer => .entryAxt | .effect => .entryEffect
  | .committed => match r with | .transfer => .commitAxt | .effect => .commitEffect
  | .segment => .segment
  | .defaults => .exact
  | .borrow => .borrow
  | .mapWork => .mapWork
  | .erase => match r with | .transfer => .eraseAxt | .effect => .eraseEffect
  | .invokeWork => .invokeWork
  | .readWork => .readWork
  | .discard => match r with | .transfer => .unitAxt | .effect => .unitEffect

def routed (r : Abi.Relation) (o : Codegen.Owner) : Bool :=
  let s := slot r o
  (original s).calls.all fun (pc,tag) =>
    match Codegen.target o tag with
    | none => true
    | some child =>
      match (words s)[pc]? with
      | some w => branch (address s + 4*pc) w == address (slot r child)
      | none => false

theorem edges (r : Abi.Relation) (o : Codegen.Owner) : routed r o = true := by
  cases r <;> cases o <;> rfl

/-- Execute the recovered call sites in the ABI machine. -/
def program (r : Abi.Relation) : Codegen.Program := fun o =>
  (load (slot r o)).1

theorem program_eq (r : Abi.Relation) : program r = Codegen.image r := by
  funext o
  unfold program
  rw [restored]
  cases r <;> cases o <;> rfl

theorem trace (r : Abi.Relation) (err : Bool) :
    Codegen.trace (program r) err = Codegen.trace (Codegen.image r) err := by
  rw [program_eq]

theorem allocation (n a : Nat) :
    Native.eval (load .charge).1.words 20 0 {x0 := n,x1 := a} =
      some (min (2^64-1) (n + min a 8388608)) := by
  rw [restored]
  exact Native.payload n a

theorem limits :
    Abi.observe (load .limits).1 5 =
      some ([(.minimum,[.arg 1,.num 8388608]),
        (.newLimits,[.num 1283,.arg 0,.num 6182,.produced .minimum 0,.num 16])],
        Abi.outputs .newLimits 5) := by
  rw [restored]
  exact Abi.allocation
end Fastpq.Security.Link
