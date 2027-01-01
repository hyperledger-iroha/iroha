import FastpqDeployImportDispatch
import FastpqDeployUpdateChain

/-! Thread the register pair through the import requests emitted by
each update. Execute each batch on the process with the just-saved
update frame, then publish the cursor and reload the saved stack bytes.
The update instructions themselves use the existing update projection. -/
namespace Fastpq.Security.DeployPreserve.Imports
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (get sp)
open ImportBinder (Bank)
open DeployUpdate (State Code prepare requests bank)
open DeployPadReturn (patch)
open DeploySpill (slots resume)
open PlatformProcess (allow bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 480000

def update (a : Caller) (s : Nat) (reg : Nat → Bank) (i : Nat) (u : State)
    (ops : List DeployArgs.Op) (r : Pair) : Option (State × Pair) := do
  let t ← prepare s u ops (reg i)
  let jobs ← requests a reg t.args i t.calls
  let saved ← slots t.result
  let (m,next) ← batch s (patch u.proc (u.base-64) saved) jobs r
  guard (allow m true (t.args.ctx+192) 8)
  let out := patch m (t.args.ctx+192) (writeLE 8 t.result.mem.used)
  guard (allow out false (u.base-64) 64)
  let done ← resume t.code t.result (get (bytes out) (u.base-64) 64)
  return (⟨out,u.base-192+done.sp,done.saved⟩,next)

private theorem unchanged {α β : Type} {x : Option α} {f : α → Option (β × Pair)}
    {g : α → Option β} {r : Pair} (h : ∀ a, f a = (g a).map (fun b => (b,r))) :
    (x >>= f) = (x >>= g).map (fun b => (b,r)) := by
  cases x with
  | none => rfl
  | some a => exact h a

private theorem carried {α β : Type} {x : Option α} {y : Option (α × Pair)}
    {f : α × Pair → Option (β × Pair)} {g : α → Option β} {r : Pair}
    (eq : y = x.map (fun a => (a,r)))
    (h : ∀ a, f (a,r) = (g a).map (fun b => (b,r))) :
    (y >>= f) = (x >>= g).map (fun b => (b,r)) := by
  rw [eq]
  cases x with
  | none => rfl
  | some a => exact h a

theorem update_eq (a : Caller) (s : Nat) (reg : Nat → Bank) (i : Nat) (u : State)
    (ops : List DeployArgs.Op) (r : Pair) :
    update a s reg i u ops r = (DeployUpdate.invoke a s reg i u ops).map (fun t => (t,r)) := by
  unfold update DeployUpdate.invoke
  refine unchanged fun t => ?_
  refine unchanged fun jobs => ?_
  refine unchanged fun saved => ?_
  refine carried (batch_eq _ _ _ _) fun m => ?_
  refine unchanged fun _ => ?_
  refine unchanged fun _ => ?_
  exact unchanged fun _ => rfl

def chain (s : Nat) (a : Caller) (m : Process) (reg : Nat → Bank) (v : Bank)
    (code : Code) (r : Pair) : Option (State × Pair) := do
  let saved ← bank a s (DeploySpill.bank v) code.before
  let (x,u) ← update a s reg 0 ⟨m,sp a,saved⟩ code.calls r
  let (y,w) ← update a s reg 1 x (code.calls.drop 4) u
  update a s reg 3 y (code.calls.drop 8) w

theorem chain_eq (s : Nat) (a : Caller) (m : Process) (reg : Nat → Bank) (v : Bank)
    (code : Code) (r : Pair) :
    chain s a m reg v code r = (DeployUpdate.chain s a m reg v code).map (fun t => (t,r)) := by
  unfold chain DeployUpdate.chain
  refine unchanged fun saved => ?_
  refine carried (update_eq _ _ _ _ _ _ _) fun x => ?_
  refine carried (update_eq _ _ _ _ _ _ _) fun y => ?_
  exact update_eq _ _ _ _ _ _ _

#print axioms update_eq
#print axioms chain_eq
end Fastpq.Security.DeployPreserve.Imports
