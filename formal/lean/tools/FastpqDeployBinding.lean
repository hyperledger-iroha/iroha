import FastpqDeployPrepare
import FastpqDeployDelivery
import FastpqDeployArtifact
import FastpqDeployHandoff

/-! Join the two source-owner layouts to the ordinary verifier and
back to the durable job cursor. Keep the incoming stored vector separate
from the source selected at this cursor. The caller's statement digest
and the verifier's independently recomputed digest use different calls.

The frame is for the production engine on a normal return. Word loads,
images, and boundary-call observations are parameters. TODO: realize
these views from one Rust memory, prove the dynamic method selection,
and derive the owner contents from authenticated ledger execution. -/

-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::pub(super) fn recover_next(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
namespace Fastpq.Security.DeployBinding

open DeployResult (Image)
open DeployContext (read64)
open DeployRecover (Observation)
open DeployPrepare (Entry Invocation)
open DeployEquality (readLeaf)
set_option maxRecDepth 8192
set_option maxHeartbeats 550000

/-- Shift the local buffer to its actual stack address before the
worker moves the 224 bytes to its own destination. -/
def moved (p : Image) (src dst : Nat) : Image := fun i =>
  DeployRegistry.moved (fun j => DeployRecover.expected p (j-src)) src dst (dst+i)

theorem copied (p : Image) (src dst : Nat) (i : Fin 224) :
    moved p src dst i.val = DeployRecover.expected p i.val := by
  unfold moved
  rw [DeployRegistry.copied _ _ _ _ i.isLt,Nat.add_sub_cancel_left]

theorem pointer (p : Image) (src dst : Nat) :
    read64 (moved p src dst) 0 = read64 p 16 := by
  refine Eq.trans ?_ (DeployRecover.expectation p).2.2
  apply DeployRecover.sameWord
  intro i
  exact copied p src dst ⟨0+i.val,by omega⟩

theorem tail (p : Image) (src dst : Nat) (i : Fin 216) :
    moved p src dst (8+i.val) = p (568+i.val) :=
  (copied p src dst ⟨8+i.val,by omega⟩).trans ((DeployRecover.expectation p).2.1 i)

def built (e : Entry) (leaf : Image) (w : Invocation) :=
  DeployPrepare.assemble e leaf w.materialized w.reserved w.digestResult

theorem segments (e : Entry) (leaf : Image) (w : Invocation) (src dst : Nat) :
    let r := moved (built e leaf w) src dst
    (∀ i : Fin 32, r (8+i.val) = leaf (120+i.val)) ∧
    (∀ i : Fin 32, r (40+i.val) = w.digestResult (2+i.val)) ∧
    (∀ i : Fin 152, r (72+i.val) = w.materialized (336+i.val)) := by
  obtain ⟨a,b,c⟩ := DeployPrepare.expectations e leaf w.materialized w.reserved w.digestResult
  refine ⟨fun i => (tail _ src dst ⟨i.val,by omega⟩).trans (a i),?_,?_⟩
  · intro i
    have h : moved (built e leaf w) src dst (8+(32+i.val)) =
        built e leaf w (568+(32+i.val)) :=
      tail _ _ _ ⟨32+i.val,by omega⟩
    rw [← Nat.add_assoc,← Nat.add_assoc] at h
    exact h.trans (b i)
  · intro i
    have h : moved (built e leaf w) src dst (8+(64+i.val)) =
        built e leaf w (568+(64+i.val)) :=
      tail _ _ _ ⟨64+i.val,by omega⟩
    rw [← Nat.add_assoc,← Nat.add_assoc] at h
    exact h.trans (c i)

structure Context where
  m : DeployPool.Load
  bytes : Nat → UInt8
  image : Nat → Image
  producer : Nat
  engine : Nat
  base : Nat
  src : Nat
  dst : Nat
  artifact : Nat
  view : Nat
  prepare : DeployPrepare.Calls
  verify : DeployArtifact.Calls

def limits (c : Context) :=
  DeployRecover.preparePolicies (c.image (c.m c.engine + 16))

def selected (c : Context) (o : Observation) :=
  DeployPrepare.selectEntry c.m (DeployPrepare.archiveEntry c.m c.bytes)
    (c.producer + DeployRecover.code.job) o.cursor

def work (c : Context) (e : Entry) :=
  DeployPrepare.wire c.prepare (limits c 20) (limits c 19) e

def preparation (c : Context) (o : Observation) :=
  DeployPrepare.run c.m c.bytes c.image (c.producer + DeployRecover.code.job)
    o.cursor c.prepare (limits c 20) (limits c 19)

def caller (c : Context) (o : Observation) :=
  DeployRecover.inputs c.m c.engine o.record o.prepared c.src c.base

def frame (c : Context) (o : Observation) : DeployArtifact.Frame :=
  ⟨c.m,c.image,{caller c o with expected := c.dst},moved o.prepared c.src c.dst,
    c.artifact,c.view,c.verify⟩

theorem arguments (c : Context) (o : Observation) (out submitter executor latch : Nat)
    (aligned : c.m (c.m (c.engine+8)+16) = 8) (live : read64 o.record 8 ≠ 0)
    (worker : executor ≠ 0) :
    DeployHandoff.invocation c.m (caller c o) out submitter executor latch c.dst =
      some (frame c o).args ∧
    (frame c o).args = ⟨read64 o.record 8,read64 o.record 16,c.dst,c.m c.engine+16,
      read64 o.prepared 24,c.base+552⟩ := by
  have args := DeployRecover.arguments c.m c.engine o.record o.prepared c.src c.base aligned
  have nz : (caller c o).data ≠ 0 := by rw [caller,args]; exact live
  refine ⟨DeployHandoff.arguments _ _ _ _ _ _ _ nz worker,?_⟩
  unfold frame caller
  rw [args]

/-- Keep the selection and the guards as conclusions, even on the
archive path where the entry is obtained by an indexed lookup. -/
theorem original (c : Context) (o : Observation)
    (prepared : preparation c o = some o.prepared) :
    ∃ e, selected c o = some e ∧
      DeployPrepare.guards (c.image e.leaf) (work c e) = true ∧
      o.prepared = built e (c.image e.leaf) (work c e) :=
  (DeployPrepare.returned c.m c.bytes c.image (c.producer + DeployRecover.code.job)
    o.cursor c.prepare (limits c 20) (limits c 19) o.prepared).mp prepared

/-- These equalities join values from different objects, including
the three disjoint byte ranges copied to the child's input. -/
structure Agreement (x : DeployArtifact.Frame) (leaf : Image) (w : Invocation) : Prop where
  source : readLeaf (DeployArtifact.offered x) = readLeaf leaf
  digest : ∀ i : Fin 32, DeployArtifact.digest x (2+i.val) = w.digestResult (2+i.val)
  finalDigest : ∀ i : Fin 32, (DeployArtifact.finalArgs x).digest i.val = w.digestResult (2+i.val)
  effects : ∀ i : Fin 32, (DeployArtifact.child x).input (16+i.val) = leaf (120+i.val)
  statement : ∀ i : Fin 32, (DeployArtifact.child x).input (48+i.val) = w.digestResult (2+i.val)
  publicInputs : ∀ i : Fin 152,
    (DeployArtifact.child x).input (80+i.val) = w.materialized (336+i.val)

theorem joined (x : DeployArtifact.Frame) (e : Entry) (w : Invocation) (src dst : Nat)
    (fresh : x.record = moved (built e (x.atAddr e.leaf) w) src dst)
    (fits : e.leaf < 2^64) (passed : DeployGate.Passed (DeployArtifact.pass x) DeployGate.checks) :
    Agreement x (x.atAddr e.leaf) w := by
  have ptr : read64 x.record 0 = e.leaf := by
    rw [fresh,pointer]
    exact DeployPrepare.leafPtr _ _ _ _ _ fits
  have source := DeployArtifact.source x passed
  rw [DeployArtifact.expected,ptr] at source
  obtain ⟨a,b,d⟩ := segments e (x.atAddr e.leaf) w src dst
  rw [← fresh] at a b d
  have child := (DeployArtifact.consistentInputs x).2.2.2.2.1
  refine ⟨source,fun i => (DeployArtifact.compared x passed i).2.trans (b i),
    fun i => (DeployArtifact.compared x passed i).1.trans (b i),?_,?_,?_⟩
  · intro i
    rw [show 16+i.val = 8+(8+i.val) by omega]
    exact (child ⟨8+i.val,by omega⟩).trans (a i)
  · intro i
    rw [show 48+i.val = 8+(40+i.val) by omega]
    exact (child ⟨40+i.val,by omega⟩).trans (b i)
  · intro i
    rw [show 80+i.val = 8+(72+i.val) by omega]
    exact (child ⟨72+i.val,by omega⟩).trans (d i)

/-- This relation allows all represented errors as well as a copied
final result. It requires neither successful comparisons nor a store. -/
def Execution (c : Context) (o : Observation) : Prop :=
  preparation c o = some o.prepared ∧
  ∃ slot inner origin,
    DeployGate.Run (DeployArtifact.pass (frame c o)) 355 origin ∧
    DeployGate.Represents origin (DeployArtifact.result (frame c o)) inner ∧
    DeployDelivery.Returned ((DeployResult.run slot inner).2 0) o.verified

def Addressable (c : Context) (o : Observation) :=
  ∀ e, selected c o = some e → e.leaf < 2^64 ∧ e.pool < 2^64

structure Bound (c : Context) (o : Observation) (e : Entry) : Prop where
  entry : selected c o = some e
  guards : DeployPrepare.guards (c.image e.leaf) (work c e) = true
  pool : (frame c o).args.budget = e.pool
  matchEntry : Agreement (frame c o) (c.image e.leaf) (work c e)
  checks : DeployGate.Passed (DeployArtifact.pass (frame c o)) DeployGate.checks
  bytes : ∀ i : Fin 472, o.verified i.val = DeployArtifact.result (frame c o) i.val
  length : read64 (DeployArtifact.result (frame c o)) 456 = read64 o.record 16

theorem store (c : Context) (o : Observation) (valid : Addressable c o)
    (run : Execution c o) (accepted : DeployRecover.Accepted o) :
    ∃ e, Bound c o e := by
  obtain ⟨prep,slot,inner,origin,path,body,received⟩ := run
  obtain ⟨e,chosen,guard,builtEq⟩ := original c o prep
  obtain ⟨fits,pool⟩ := valid e chosen
  obtain ⟨passed,same,len⟩ := DeployDelivery.copied o slot inner
    (DeployArtifact.result (frame c o)) path body received accepted
  have fresh : (frame c o).record = moved (built e (c.image e.leaf) (work c e)) c.src c.dst :=
    congrArg (fun v => moved v c.src c.dst) builtEq
  have budget : read64 o.prepared 24 = e.pool := by
    rw [builtEq]
    exact DeployPrepare.poolPtr _ _ _ _ _ pool
  exact ⟨e,chosen,guard,budget,joined _ _ _ _ _ fresh fits passed,passed,same,len⟩

theorem progress (c : Context) (o : Observation) (valid : Addressable c o)
    (run : Execution c o) (changed : DeployRecover.cursorAfter o ≠ o.cursor)
    (position : o.cursor < o.count) (bound : o.count < 2^64) :
    DeployRecover.cursorAfter o = o.cursor+1 ∧ DeployRecover.cursorAfter o ≤ o.count ∧
    ∃ e, Bound c o e ∧ ∀ other, selected c o = some other → other = e := by
  have ok : DeployRecover.Accepted o := Classical.byContradiction fun refused =>
    changed (DeployRecover.unchanged o refused)
  obtain ⟨a,b⟩ := DeployRecover.advanced o ok position bound
  obtain ⟨e,h⟩ := store c o valid run ok
  exact ⟨a,b,e,h,fun _ pick => Option.some.inj (pick.symm.trans h.entry)⟩

theorem mismatch (c : Context) (o : Observation) (valid : Addressable c o)
    (run : Execution c o) (e : Entry) (pick : selected c o = some e)
    (miss : readLeaf (DeployArtifact.offered (frame c o)) ≠ readLeaf (c.image e.leaf) ∨
      ∃ i : Fin 32, DeployArtifact.digest (frame c o) (2+i.val) ≠ (work c e).digestResult (2+i.val)) :
    DeployRecover.cursorAfter o = o.cursor := by
  apply DeployRecover.unchanged
  intro ok
  obtain ⟨other,h⟩ := store c o valid run ok
  have eq : other = e := Option.some.inj (h.entry.symm.trans pick)
  subst other
  rcases miss with bad | ⟨i,bad⟩
  · exact bad h.matchEntry.source
  · exact bad (h.matchEntry.digest i)

#print axioms joined
#print axioms store
#print axioms progress
#print axioms mismatch
#print axioms copied
#print axioms pointer
#print axioms tail
#print axioms segments
#print axioms arguments
#print axioms original
end Fastpq.Security.DeployBinding
