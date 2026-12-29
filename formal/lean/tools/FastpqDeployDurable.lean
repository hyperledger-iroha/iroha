import FastpqDeployBinding
import FastpqDeployDecode
import FastpqDeployDemand

/-! A single execution of the caller, decode scope, and return from the
ordinary verifier. Each edge updates the return slot and thread-local
state together. The origin of a published result is derived from the
writes on that path. A normal exit can still carry a refusal.

TODO: realize the memory views, runtime calls, installed engine, and
publication events in the linked executable. The trace uses the
projected graph, observed call outcomes, and disjoint live slots.
Unspecified error payload bytes are universally quantified. -/

-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::pub(super) fn recover_next(
-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/norito/src/core/budget_scope.rs::pub(super) fn with_layers<R>(
namespace Fastpq.Security.DeployDurable

open DeployResult (Image ones)
open DeployContext (read64 Words)
open DeployLayers (Edge)
open DeployGate (Origin)
open DeployBinding (Context frame)
open DeployRecover (Observation)
set_option maxHeartbeats 700000
set_option maxRecDepth 8192

def write (pc : Nat) (old final payload : Image) : Image :=
  if pc = 312 then DeployLayers.publish old final
  else if pc ∈ DeployGate.failures then
    DeployContext.write payload 0 8 (fun _ => some 255)
  else old

inductive Walk (x : DeployArtifact.Frame) (saved : Words) (node depth : Nat)
    (scratch : Image) : Nat → Words → Image → Prop where
  | start : Walk x saved node depth scratch 5 (DeployLayers.install saved node depth) scratch
  | next {s t : Words} {old payload : Image} {e : Edge} :
      Walk x saved node depth scratch e.src s old →
      e ∈ DeployLayers.edges → DeployGate.permitted (DeployArtifact.pass x) e →
      DeployLayers.effect saved s t e →
      Walk x saved node depth scratch e.dst t (write e.src old (DeployArtifact.result x) payload)

def tracks (origin : Origin) (final slot : Image) :=
  origin = .fresh ∨ DeployGate.Represents origin final slot

theorem changed (pc : Nat) (tag : Origin) (old final payload : Image)
    (prev : tracks tag final old) :
    tracks (DeployGate.update pc tag) final (write pc old final payload) := by
  by_cases full : pc = 312
  · simp only [write,DeployGate.update,full,ite_true]
    right
    change ∀ i : Fin 472, DeployLayers.publish old final i.val = final i.val
    intro i
    simp [DeployLayers.publish,i.isLt]
  by_cases bad : pc ∈ DeployGate.failures
  · simp only [write,DeployGate.update,full,bad,ite_false,ite_true]
    right
    change ones (DeployContext.write payload 0 8 (fun _ => some 255)) 0 8
    intro i
    simp [DeployContext.write,i.isLt]
  · simpa only [write,DeployGate.update,full,bad,ite_false] using prev

theorem trace {x saved node depth scratch pc after slot}
    (walk : Walk x saved node depth scratch pc after slot) :
    DeployLayers.Reach saved node depth pc after ∧
    ∃ tag, DeployGate.Run (DeployArtifact.pass x) pc tag ∧
      tracks tag (DeployArtifact.result x) slot := by
  induction walk with
  | start => exact ⟨.start,.fresh,.start,.inl rfl⟩
  | @next s t old payload e _ edge test effect ih =>
    obtain ⟨path,tag,run,prev⟩ := ih
    exact ⟨.next path edge effect,_,.step run edge test,changed e.src tag old _ payload prev⟩

theorem returned {x saved node depth scratch after slot}
    (walk : Walk x saved node depth scratch 355 after slot) :
    (after 56 = saved 56 ∧ after 48 = saved 48) ∧
    ∃ tag, DeployGate.Run (DeployArtifact.pass x) 355 tag ∧
      DeployGate.Represents tag (DeployArtifact.result x) slot := by
  obtain ⟨path,tag,run,ok⟩ := trace walk
  refine ⟨DeployLayers.exits path (.inl rfl),tag,run,?_⟩
  exact ok.resolve_left ((DeployGate.invariant run).2.1 (by decide))

/-- Inputs at the allocation guard and observations at the two atomic
operations. The actual worker closure is fixed by the recovery call. -/
structure Runtime where
  decoder : DeployDecode.Inputs
  node : Nat
  ctx : Nat
  strong : Nat
  weak : Nat
  panic : Option DeployScope.ExceptionPair
  saved : Words
  after : Words
  scratch : Image
  old : Image
  layers : Nat → Nat → DeployScope.Exit

def input (c : Context) (o : Observation) (r : Runtime) :=
  {r.decoder with mem := c.m, args := (frame c o).args}

def scope (r : Runtime) (s : DeployDecode.Started) :=
  DeployScope.run (DeployDecode.frame s r.ctx r.strong r.weak r.panic) r.layers

/-- The value handed back to Core is the result of the scope interpreter,
including release of the counter. There is no premise that Core accepts. -/
structure Normal (c : Context) (o : Observation) (r : Runtime)
    (s : DeployDecode.Started) (slot : Image) : Prop where
  prepared : DeployBinding.preparation c o = some o.prepared
  pointer : r.decoder.ptr < 2^64
  depth : r.decoder.tls 48 < 2^64
  started : DeployDecode.start (input c o r) = some s
  path : Walk (frame c o) r.saved r.node (r.decoder.tls 48) r.scratch 355 r.after slot
  output : r.layers 1 (r.decoder.tls 48) = .returned slot
  received : ∃ out, DeployDecode.caller r.old (scope r s) = some out ∧
    DeployDelivery.Returned out o.verified

theorem release {c o r s slot} (run : Normal c o r s slot) :
    scope r s = ⟨DeployScope.normalBlocks r.strong,
      DeployRelease.normal r.ctx 0 r.decoder.ptr r.strong r.weak,.returned slot⟩ := by
  have h := DeployDecode.entered (input c o r) s run.pointer run.depth run.started
  have result := DeployScope.returns (DeployDecode.frame s r.ctx r.strong r.weak r.panic)
    r.layers slot h.tag (by simp only [DeployDecode.frame,h.depth]; exact run.output)
  simp only [DeployDecode.frame,h.pointer] at result
  exact result

theorem execution {c o r s slot} (run : Normal c o r s slot) :
    DeployBinding.Execution c o ∧ r.after 56 = r.saved 56 ∧ r.after 48 = r.saved 48 := by
  obtain ⟨restored,tag,path,rep⟩ := returned run.path
  obtain ⟨out,h,received⟩ := run.received
  rw [release run] at h
  have eq : (DeployResult.run r.old slot).2 0 = out := Option.some.inj h
  subst out
  exact ⟨⟨run.prepared,r.old,slot,tag,path,rep,received⟩,restored⟩

structure Site where
  addr : Nat → Nat
  submitter : Nat
  executor : Nat
  latch : Nat

/-- The locals used by the concrete recovery call and the consistency
of one machine-word load from the stack copy. -/
structure Storage (c : Context) (o : Observation) (j : Site) : Prop where
  aligned : c.m (c.m (c.engine+8)+16) = 8
  position : c.m (c.producer+79392) = o.cursor
  src : j.addr 9 = c.src
  base : j.addr 17 = c.base
  live : read64 o.record 8 ≠ 0
  worker : j.executor ≠ 0
  load : c.m c.dst = read64 (frame c o).record 0

def registers (c : Context) (o : Observation) (j : Site) :=
  DeployRecover.registers c.m c.engine c.producer j.addr o.record o.prepared

theorem actual {c o j} (localViews : Storage c o j) :
    let reg := registers c o j
    DeployRecover.limitsArgs.map reg = [j.addr 18,c.m c.engine+16] ∧
    DeployRecover.prepareArgs.map reg =
      [j.addr 14,c.producer+65104,o.cursor,j.addr 20,j.addr 19] ∧
    DeployRecover.verifyArgs.map reg =
      [j.addr 10,c.m c.engine+16,read64 o.record 8,read64 o.record 16,c.src,
        read64 o.prepared 24,c.base+552] ∧
    DeployHandoff.invocation c.m (DeployBinding.caller c o)
      (j.addr 10) j.submitter j.executor j.latch c.dst = some (frame c o).args := by
  have args := DeployRecover.arguments c.m c.engine o.record o.prepared c.src c.base localViews.aligned
  have h := DeployRecover.sites c.m c.engine c.producer j.addr o.record o.prepared
  dsimp only at h
  rw [localViews.position,localViews.src,localViews.base,args] at h
  exact ⟨h.1,h.2.1,h.2.2,(DeployBinding.arguments c o _ _ _ _
    localViews.aligned localViews.live localViews.worker).1⟩

theorem captured {c o r s slot j e} (run : Normal c o r s slot)
    (memory : Storage c o j) (valid : DeployBinding.Addressable c o)
    (chosen : DeployBinding.selected c o = some e) :
    s.call.fields = [read64 o.record 8,read64 o.record 16,c.m c.engine+16,
      e.leaf,c.dst+8,e.pool,c.base+552] ∧
    (∀ i : Fin 16, o.prepared (552+i.val) = (DeployBinding.work c e).reserved i.val) := by
  obtain ⟨entry,pick,_,built⟩ := DeployBinding.original c o run.prepared
  have eq : entry = e := Option.some.inj (pick.symm.trans chosen)
  subst entry
  obtain ⟨leaf,pool⟩ := valid e chosen
  have ptr : c.m c.dst = e.leaf := by
    rw [memory.load]
    change read64 (DeployBinding.moved o.prepared c.src c.dst) 0 = _
    rw [DeployBinding.pointer,built]
    exact DeployPrepare.leafPtr _ _ _ _ _ leaf
  have owner : read64 o.prepared 24 = e.pool := by
    rw [built]
    exact DeployPrepare.poolPtr _ _ _ _ _ pool
  have args := (DeployBinding.arguments c o (j.addr 10) j.submitter j.executor j.latch
    memory.aligned memory.live memory.worker).2
  have fields := (DeployDecode.entered (input c o r) s run.pointer run.depth run.started).fields
  dsimp only [input] at fields
  rw [args] at fields
  dsimp only at fields
  rw [ptr,owner] at fields
  refine ⟨fields,?_⟩
  rw [built]
  exact (DeployPrepare.ownership _ _ _ _ _).2

/-- The store is the event being explained. The deadline and destruction
of the recovered value are subsequent operations. The entry is unique,
and the guard, digest and copy conclusions all refer to that same entry. -/
theorem advanced {c o r s slot j} (run : Normal c o r s slot)
    (memory : Storage c o j) (valid : DeployBinding.Addressable c o)
    (changed : DeployRecover.cursorAfter o ≠ o.cursor)
    (position : o.cursor < o.count) (bound : o.count < 2^64) :
    DeployRecover.cursorAfter o = o.cursor+1 ∧ DeployRecover.cursorAfter o ≤ o.count ∧
    r.after 56 = r.saved 56 ∧ r.after 48 = r.saved 48 ∧
    (scope r s).events = DeployRelease.normal r.ctx 0 r.decoder.ptr r.strong r.weak ∧
    ∃ e, DeployBinding.Bound c o e ∧
      (∀ other, DeployBinding.selected c o = some other → other = e) ∧
      s.call.fields = [read64 o.record 8,read64 o.record 16,c.m c.engine+16,
        e.leaf,c.dst+8,e.pool,c.base+552] ∧
      (∀ i : Fin 16, o.prepared (552+i.val) = (DeployBinding.work c e).reserved i.val) := by
  obtain ⟨path,active,depth⟩ := execution run
  obtain ⟨step,inside,e,h,unique⟩ := DeployBinding.progress c o valid path changed position bound
  exact ⟨step,inside,active,depth,by rw [release run],e,h,unique,captured run memory valid h.entry⟩

/-- Once the success copy runs, these blocks either return the copy
or clean up on unwind. None writes an error into the result slot. -/
def exitBlocks : List Nat := [313,344,349,351,353,355,356,358,360]

def clean (e : Edge) : Bool :=
  decide ((e.src ∈ DeployGate.spine → e.src ∈ DeployGate.checks ∨
      (e.src = 312 ∧ e.dst ∈ exitBlocks)) ∧
    (e.src ∈ exitBlocks → e.src ∉ DeployGate.failures ∧ e.dst ∈ exitBlocks))

set_option maxHeartbeats 2000000 in
theorem graph : DeployLayers.edges.all clean = true := by decide

theorem preserved {pass pc tag} (path : DeployGate.Run pass pc tag)
    (all : DeployGate.Passed pass DeployGate.checks) :
    pc ∈ DeployGate.spine ∨ (tag = .copied ∧ pc ∈ exitBlocks) := by
  induction path with
  | start => exact .inl (by decide)
  | @step e o _ edge test ih =>
    obtain ⟨pre,post⟩ := of_decide_eq_true (List.all_eq_true.mp graph e edge)
    rcases ih with on | ⟨rfl,atExit⟩
    · rcases pre on with checked | ⟨atCopy,after⟩
      · exact .inl ((test checked).mpr (all e.src checked))
      · exact .inr ⟨by simp [DeployGate.update,atCopy],after⟩
    · obtain ⟨noErr,after⟩ := post atExit
      exact .inr ⟨by simp [DeployGate.update,noErr],after⟩

/-- A maximal little-endian word cannot be produced by any missing
byte or by any value less than 255. -/
theorem maximal (x : Image) (off n : Nat)
    (eq : DeployContext.read x off n = DeployContext.read (fun _ => some 255) off n) :
    ones x off n := by
  induction n generalizing off with
  | zero => intro i; exact Fin.elim0 i
  | succ n ih =>
    rw [DeployContext.read,DeployContext.read] at eq
    change ((x off).getD 0).toNat + 256 * DeployContext.read x (off+1) n =
      255 + 256 * DeployContext.read (fun _ => some 255) (off+1) n at eq
    have bound := ((x off).getD 0).toNat_lt
    have low : ((x off).getD 0).toNat = 255 := by omega
    have rest := ih (off+1) (by omega)
    intro i
    cases i using Fin.cases with
    | zero =>
      change x (off + 0) = some 255
      rw [Nat.add_zero]
      cases h : x off with
      | none => rw [h] at low; contradiction
      | some b =>
        rw [h] at low
        exact congrArg some (UInt8.toNat_inj.mp low)
    | succ j =>
      change x (off+(j.val+1)) = some 255
      rw [show off+(j.val+1) = off+1+j.val by omega]
      exact rest j

theorem successful {c o} (path : DeployBinding.Execution c o)
    (all : DeployGate.Passed (DeployArtifact.pass (frame c o)) DeployGate.checks) :
    read64 o.verified 0 ≠ 2^64-1 ∧
    read64 o.verified 456 = read64 (DeployArtifact.result (frame c o)) 456 := by
  obtain ⟨_,old,slot,tag,run,rep,received⟩ := path
  have copied := ((preserved run all).resolve_left (by decide)).1
  subst tag
  have clear := (DeployArtifact.nested _ all).2.2.2.2.2.2
  have good : ¬ ones slot 0 8 := by
    intro h
    apply clear
    intro i
    exact (rep ⟨0+i.val,by omega⟩).symm.trans (h i)
  have out : ¬ ones ((DeployResult.run old slot).2 0) 0 8 :=
    fun h => good ((DeployResult.preserved old slot).1.mp h)
  have same := (DeployGate.accepted _ _ _ run rep out).2
  obtain ⟨header,length⟩ := DeployDelivery.fields received
  refine ⟨?_,length.trans (DeployRecover.sameWord _ _ 456 456 (fun i => same ⟨456+i.val,by omega⟩))⟩
  intro bad
  apply out
  exact maximal _ 0 8 (header.symm.trans (bad.trans (by decide)))

/-- A necessary and sufficient test for the store, without taking
a Core success tag or the decision itself as an input. -/
theorem exactStore {c o r s slot} (run : Normal c o r s slot) :
    DeployRecover.decision o = 198 ↔
    DeployRecover.Ready o ∧ o.verifyReturned = true ∧
    DeployGate.Passed (DeployArtifact.pass (frame c o)) DeployGate.checks ∧
    read64 (DeployArtifact.result (frame c o)) 456 = read64 o.record 16 := by
  rw [DeployRecover.stored]
  have path := (execution run).1
  constructor
  · intro ok
    obtain ⟨_,old,value,_,walk,rep,received⟩ := path
    obtain ⟨passed,_,length⟩ := DeployDelivery.copied _ old value _ walk rep received ok
    exact ⟨ok.1,ok.2.1,passed,length⟩
  · rintro ⟨ready,done,all,length⟩
    obtain ⟨good,same⟩ := successful path all
    exact ⟨ready,done,good,same.trans length⟩

theorem cursorIff {c o r s slot} (run : Normal c o r s slot)
    (ready : DeployRecover.Ready o) (done : o.verifyReturned = true)
    (position : o.cursor < o.count) (bound : o.count < 2^64) :
    DeployRecover.cursorAfter o = o.cursor+1 ↔
    DeployGate.Passed (DeployArtifact.pass (frame c o)) DeployGate.checks ∧
    read64 (DeployArtifact.result (frame c o)) 456 = read64 o.record 16 := by
  constructor
  · intro step
    have ok : DeployRecover.Accepted o := by
      apply Classical.byContradiction
      intro refusal
      rw [DeployRecover.unchanged o refusal] at step
      exact Nat.ne_of_lt (Nat.lt_succ_self _) step
    exact ((exactStore run).mp ((DeployRecover.stored o).mpr ok)).2.2
  · intro checks
    have atStore := (exactStore run).mpr ⟨ready,done,checks⟩
    exact (DeployRecover.advanced o ((DeployRecover.stored o).mp atStore) position bound).1

/-- Join the reservation request before materialization to the pool,
source and public inputs checked on this very same store. -/
theorem funded {c o r s slot} (run : Normal c o r s slot)
    (valid : DeployBinding.Addressable c o) (store : DeployRecover.decision o = 198) :
    ∃ e, DeployBinding.Bound c o e ∧
      let w := DeployBinding.work c e
      let n := DeployDemand.total w
      let fresh := DeployDemand.work c.prepare (DeployBinding.limits c 20)
        (DeployBinding.limits c 19) e n
      n ≤ DeployPrepare.maxWord ∧
      DeployDemand.request e (c.image e.leaf) w = some ((frame c o).args.budget,n) ∧
      w.allocated = c.prepare.reserve e.pool n ∧
      read64 (c.prepare.reserve e.pool n) 0 = DeployPrepare.maxWord ∧
      w.materialized = fresh.1 ∧ DeployPrepare.marked (c.image e.leaf) = true ∧
      (∀ i : Fin 16, o.prepared (552+i.val) = fresh.2 i.val) := by
  obtain ⟨e,h⟩ := DeployBinding.store c o valid (execution run).1 ((DeployRecover.stored o).mp store)
  obtain ⟨entry,pick,details⟩ := DeployDemand.success c.m c.bytes c.image
    (c.producer+DeployRecover.code.job) o.cursor c.prepare
    (DeployBinding.limits c 20) (DeployBinding.limits c 19) o.prepared run.prepared
  have eq : entry = e := Option.some.inj (pick.symm.trans h.entry)
  subst entry
  obtain ⟨fits,request,allocated,tag,materialized,marked,_,_,bytes⟩ := details
  refine ⟨e,h,?_⟩
  intro w n fresh
  rw [h.pool]
  exact ⟨fits,request,allocated,tag,materialized,marked,bytes⟩

#print axioms cursorIff
#print axioms funded
#print axioms graph
#print axioms preserved
#print axioms maximal
#print axioms successful
#print axioms exactStore
#print axioms actual
#print axioms captured
#print axioms advanced
#print axioms changed
#print axioms trace
#print axioms returned
#print axioms release
#print axioms execution
end Fastpq.Security.DeployDurable
