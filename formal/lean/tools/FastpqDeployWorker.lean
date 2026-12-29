import FastpqDeployPool

/-! Core unit 46 at e3ab3bf1dc1a, deploy profile on arm64. This is the
successful CPU engine-construction path through blocks 154, 160, 163, 166
and 221 and the entry to RealProofEngine::verify. The worker receives
the caller's result address. The worker closure ends its lifetime only
after the call returns. No result is observable on unwind.

TODO: prove worker startup, engine publication, trait dispatch, linked
pointer provenance and the Rayon scheduling, call and unwind semantics.
The constructor projection begins with the loaded sidecar cap and the
worker handle on the successful branch. A layer using this projection
must supply live disjoint buffers, a valid registry and defined loads. -/

-- Rust: crates/iroha_core/src/fastpq/lane.rs::fn build_engine(
-- Rust: crates/iroha_core/src/fastpq/lane.rs::impl FastpqProofEngine for RealProofEngine
-- Rust: crates/iroha_core/src/fastpq/lane/background.rs::pub(super) fn run<T: Send>(
namespace Fastpq.Security.DeployWorker

open DeployPool (Inputs Load Reg)
open DeployResult (Image)
set_option maxHeartbeats 1000000
set_option maxRecDepth 4096

/-- Unit 46's trait table has three header words, followed by the three
methods in declaration order. Its data pointee is 344 bytes, aligned to 8. -/
inductive Method where
  | limits | prove | verify
  deriving DecidableEq

def methods : List (Nat × Method) := [(24, .limits), (32, .prove), (40, .verify)]

theorem table :
    methods.lookup 24 = some .limits ∧ methods.lookup 40 = some .verify := by decide

/-- The address in a.limits is the **engine base** in this entry only.
The limits method copies proving policy from byte 272, then verification
policy from byte zero. This layout makes the engine base also the
address of the borrowed verification policy. -/
def copies : List DeployResult.Op := [.move 0 0 1 272 72, .move 0 72 1 0 264]

def limits (engine : Image) : Image :=
  DeployResult.exec (fun slot => if slot = 1 then engine else fun _ => none) copies 0

theorem layout (engine : Image) :
    (∀ i : Fin 72, limits engine i.val = engine (272 + i.val)) ∧
    (∀ i : Fin 264, limits engine (72 + i.val) = engine i.val) := by
  constructor <;> intro i <;> simp [limits, copies, DeployResult.exec, DeployResult.step,
    DeployResult.put, i.isLt]
  all_goals repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- Physical word order in %6. The fresh Arc allocation has a 16-byte
header before the 264-byte verification policy. The final word below
points at the Rayon allocation. The proving policy follows it. -/
def policy (cap : Nat) : List Nat :=
  [min cap 1048576,1048576,20971520,20971520,26214400,100663296,32,
   128,256,262144,256,1024,2,1048576,1048576,524288,154,134217728,
   256,262144,500084,6,77,128,23,16,301,67108864,
   20971520,20971520,31457280,201326592,32]

def initialized (cap worker : Nat) : List Nat := [1, 1] ++ policy cap ++ [worker]

theorem configuration (cap worker : Nat) :
    (policy cap).length * 8 = 264 ∧
    (initialized cap worker)[16 / 8]? = some (min cap 1048576) ∧
    (initialized cap worker)[(16 + 136) / 8]? = some 134217728 ∧
    (initialized cap worker)[(16 + 216) / 8]? = some 67108864 ∧
    (initialized cap worker).drop ((16 + 224) / 8) =
      [20971520, 20971520, 31457280, 201326592, 32, worker] :=
  ⟨rfl, rfl, rfl, rfl, rfl⟩

/-- Read a word in the initialized portion of the fresh allocation.
Addresses outside those words retain the heap's earlier contents. -/
def fresh (m : Load) (base cap worker : Nat) : Load := fun i =>
  if base ≤ i ∧ (i - base) % 8 = 0 then
    ((initialized cap worker)[(i - base) / 8]?).getD (m i)
  else m i

theorem initializedWord (m : Load) (base cap worker offset word : Nat)
    (aligned : offset % 8 = 0)
    (present : (initialized cap worker)[offset / 8]? = some word) :
    fresh m base cap worker (base + offset) = word := by
  unfold fresh
  rw [Nat.add_sub_cancel_left, present]
  split
  · rfl
  · omega

/-- Read the selected wire limit, bundle and segment allocation ceilings,
and all five total-decode limits from the newly allocated engine. -/
theorem selected (m : Load) (base cap worker : Nat) :
    let read := fun i => fresh m base cap worker (base + 16 + i)
    read 0 = min cap 1048576 ∧ read 136 = 134217728 ∧ read 216 = 67108864 ∧
      (read 224, read 232, read 240, read 248, read 256) =
        (20971520, 20971520, 31457280, 201326592, 32) := by
  dsimp only
  simp only [Nat.add_assoc]
  refine ⟨?_, ?_, ?_, ?_⟩
  · exact initializedWord m base cap worker (16 + 0) _ rfl rfl
  · exact initializedWord m base cap worker (16 + 136) _ rfl rfl
  · exact initializedWord m base cap worker (16 + 216) _ rfl rfl
  · rw [initializedWord m base cap worker (16 + 224) 20971520 rfl rfl,
        initializedWord m base cap worker (16 + 232) 20971520 rfl rfl,
        initializedWord m base cap worker (16 + 240) 31457280 rfl rfl,
        initializedWord m base cap worker (16 + 248) 201326592 rfl rfl,
        initializedWord m base cap worker (16 + 256) 32 rfl rfl]

def args (a : Inputs) (out : Nat) : Reg
  | 0 => out
  | 1 => a.limits
  | 2 => a.data
  | 3 => a.count
  | 4 => a.expected
  | 5 => a.budget
  | 6 => a.reservation
  | _ => 0

def registryOps : List DeployPool.Op := [.offset 9 1 264, .read 10 9, .offset 11 10 128]
def stores : List (Nat × Nat) := [(0,2),(8,3),(16,4),(24,1),(32,5),(40,6)]
def operands : Nat × Nat × Nat := (0,11,8)

structure Call where
  out : Nat
  registry : Nat
  fields : List Nat

def enter (m : Load) (a : Inputs) (out : Nat) : Call :=
  let r := registryOps.foldl (DeployPool.applyOp m) (args a out)
  let slot := fun (index : Nat) =>
    if index = 8 then stores.map (fun p => r p.2) else []
  ⟨r operands.1, r operands.2.1, slot operands.2.2⟩

theorem arguments (m : Load) (a : Inputs) (out : Nat) :
    (enter m a out).out = out ∧
    (enter m a out).registry = m (a.limits + 264) + 128 ∧
    (enter m a out).fields = [a.data, a.count, a.expected, a.limits, a.budget, a.reservation] :=
  ⟨rfl, rfl, rfl⟩

theorem registry (m : Load) (a : Inputs) (base cap worker out : Nat)
    (location : a.limits = base + 16) :
    (enter (fresh m base cap worker) a out).registry = worker + 128 := by
  rw [(arguments ..).2.1, location, Nat.add_assoc,
    initializedWord m base cap worker (16 + 264) worker rfl rfl]

/-- Project a fully initialized six-word closure. The positional order
is the argument order expected by the quantity verifier in unit 06. -/
def unpack : List Nat → Option Inputs
  | [data,count,expected,engine,budget,reservation] =>
    some ⟨data,count,expected,engine,budget,reservation⟩
  | _ => none

theorem closure (m : Load) (a : Inputs) (out : Nat) :
    stores.map Prod.fst = (List.range 6).map (8 * ·) ∧
    unpack (enter m a out).fields = some a := ⟨by decide, rfl⟩

/-- The sole normal successor of the worker call ends the lifetime of
the closure slot %8. There is no result copy. The output slot %0 and
%8 denote disjoint allocations even when their contents coincide. -/
def finishOps : List DeployResult.Op := [.clear 8]

def finish (state : DeployResult.Store) : DeployResult.Store :=
  DeployResult.exec state finishOps

theorem returned (state : DeployResult.Store) :
    (∀ i : Fin 472, finish state 0 i.val = state 0 i.val) ∧
    (∀ i, finish state 8 i = none) ∧
    (∀ slot, slot ≠ 8 → ∀ i, finish state slot i = state slot i) := by
  refine ⟨fun _ => rfl, fun _ => rfl, ?_⟩
  intro slot h i
  simp [finish, finishOps, DeployResult.exec, DeployResult.step, h]

/-- Quantify over the worker's actual exit. A propagated unwind never
makes an initialized return object available to the caller. -/
def run (m : Load) (a : Inputs) (out : Nat)
    (worker : Call → Option DeployResult.Store) : Option Image :=
  (worker (enter m a out)).map fun result => finish result 0

theorem pass (m : Load) (a : Inputs) (out : Nat)
    (worker : Call → Option DeployResult.Store) :
    run m a out worker =
      (worker ⟨out, m (a.limits + 264) + 128,
        [a.data,a.count,a.expected,a.limits,a.budget,a.reservation]⟩).map (fun s => s 0) :=
  rfl

#print axioms table
#print axioms initializedWord
#print axioms selected
#print axioms layout
#print axioms configuration
#print axioms arguments
#print axioms registry
#print axioms closure
#print axioms returned
#print axioms pass
end Fastpq.Security.DeployWorker
