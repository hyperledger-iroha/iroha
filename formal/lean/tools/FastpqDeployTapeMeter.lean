import FastpqDeployCredit

/-! Relate the accepted caller's allocation quote to the number of
effects in its selected tape. The tree receives two rows per effect and
the smaller of that count and the two key caps. An accepted nonempty
tape always takes the scratch-root branch.

TODO: refine the two cost functions and prepare/derive calls themselves
to the Rust implementation. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::pub fn materialization_allocation_bytes(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn materialize_effect_components(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
namespace Fastpq.Security.DeployTapeMeter
open DeployContext (read64)
open DeployPrepare (Entry window policy maxWord)
open DeployMaterial (Frame view ok16 quote inlineCost inputs)
open DeployCredit (Environment Receipt install plan reserve)
open DeployBinding (Context work)
open DeployRecover (Observation)
set_option maxRecDepth 8192
set_option maxHeartbeats 580000

def keys (x : Frame) (n : Nat) :=
  min (min (n * 2) (read64 (view x.policy) 24)) (read64 (view x.tree) 8)

def publicReply (x : Frame) := x.calls.publicCost x.effects (view x.policy)
def treeReply (x : Frame) (n : Nat) := x.calls.treeCost (view x.tree) (n * 2) (keys x n)

structure Charge (x : Frame) (n amount : Nat) : Prop where
  length : x.m (x.effects+16) = n
  quoted : quote x = some amount
  inline : inlineCost x = some amount
  rows : 0 < n * 2 ∧ n * 2 < 2^63
  publicOK : ok16 (publicReply x) = true
  treeOK : ok16 (treeReply x n) = true
  sum : amount = read64 (publicReply x) 8 + read64 (treeReply x n) 8
  fits : amount ≤ maxWord
  prepared : ∀ child, (DeployMaterial.work x child).prepared =
    (x.calls.prepare x.effects (inputs x.leaf x.calls.scratch) (view x.policy) x.budget child).1

theorem charge {x : Frame} {n amount : Nat} (positive : 0 < n)
    (len : x.m (x.effects+16) = n) (ok : quote x = some amount) : Charge x n amount := by
  have h := DeployMaterial.checked x amount ok
  dsimp only at h
  have keyEq : min (read64 (view x.tree) 8) (min (read64 (view x.policy) 24) (n*2)) =
      keys x n := by unfold keys;omega
  rw [len,keyEq] at h
  obtain ⟨p,b,t,total,fit⟩ := h
  refine ⟨len,ok,(DeployMaterial.sameCost x).trans ok,by omega,p,t,total,fit,?_⟩
  intro child
  simp only [DeployMaterial.work,len, Nat.ne_of_gt positive,↓reduceIte]

def frame (c : Context) (env : Environment) (e : Entry) :=
  plan c env e (DeployDemand.total (work (install c env) e))

def amount (c : Context) (env : Environment) (e : Entry) :=
  read64 (work (install c env) e).first 8

theorem receipt {c : Context} {env : Environment} {o : Observation} {e : Entry} {n : Nat}
    (paid : Receipt c env o e) (positive : 0 < n) (len : c.m (e.effects+16) = n) :
    Charge (frame c env e) n (amount c env e) := by
  apply charge positive len
  have first := (DeployCredit.tags _ _ paid.bound.guards).1
  exact DeployCredit.quoted c env e.effects e.leaf (policy (DeployBinding.limits c 19))
    (window (DeployBinding.limits c 20) 0 40) e.pool
    (window (reserve c env e.pool (DeployDemand.total (work (install c env) e))) 8 16) first

#print axioms charge
#print axioms receipt
end Fastpq.Security.DeployTapeMeter
