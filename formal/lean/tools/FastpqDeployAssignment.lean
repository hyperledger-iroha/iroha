import FastpqDeployProposal
import FastpqDeploySealIR
import FastpqDeployContext

/-! Relate the typed proposal state to the native cache consumer, Result
layout, packing and StateBlock assignment at e3ab3bf1dc1a. Successful
writer and worker results enter at their ABI boundaries. The projection
observes the hash bytes only when the return tag permits a read.

TODO: prove the typed ABI relation for actual callee returns and the
scheduler's installation and destruction of the owner in native memory. -/

-- Rust: crates/iroha_core/src/state/output_seal.rs::state.set_fastpq_tx_set_hash(tx_set.into());
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn set_fastpq_tx_set_hash(
namespace Fastpq.Security.DeployAssignment
open DeployProposal (Stamp Cache Saved Writer Event Reader View pointer)
open DeploySealIR (Image select publish hit choose assign)
open DeployContext (encode)
open SourceAdmission (Hash)
set_option maxHeartbeats 450000
set_option maxRecDepth 8192
noncomputable section

def stamp (s : Stamp) : Image := fun i =>
  if i < 8 then encode (pointer s.registry) i
  else if i < 10 then encode s.chain.toNat (i-8) else none

theorem loaded (x : Image) (a n : Nat) : select x a n = DeployContext.read x a n := by
  induction n generalizing a with
  | zero => rfl
  | succ n ih => rw [select,DeployContext.read,ih]

theorem words (s : Stamp) :
    select (stamp s) 0 8 = pointer s.registry ∧ select (stamp s) 8 2 = s.chain.toNat := by
  rw [loaded,loaded]
  constructor
  · apply DeployContext.readWritten
    · intro i hi
      simp only [stamp,Nat.zero_add,hi,↓reduceIte]
    · cases s.registry with
      | none => decide
      | some a => change a.val+1 < 256^8; omega
  · apply DeployContext.readWritten
    · intro i hi
      simp only [stamp,show ¬8+i < 8 by omega,show 8+i < 10 by omega,↓reduceIte,Nat.add_sub_cancel_left]
    · exact s.chain.toNat_lt

structure Machine where
  before : Image
  old : Image
  proposal : Image
  compared : Image

def Machine.outer (m : Machine) := select m.before 55280 8
def Machine.inner (m : Machine) := select m.before 0 8
def Machine.plan (m : Machine) := select m.before 50584 8

/-- Metadata ranges and the block 15 assume on a normal call. -/
structure Defined (m : Machine) : Prop where
  initialized : ∀ base ∈ [55280,0,50584], ∀ i : Fin 8, (m.before (base+i.val)).isSome
  outer : m.outer < 3
  inner : m.inner < 3
  plan : m.plan = 2^64-1 ∨ m.plan < 11 ∧ m.plan ≠ 9

def returned (tag : UInt8) (h : Hash) : Image
  | 0 => some tag
  | i+1 => h.toList[i]?

def writer : Option Hash → Image
  | none => fun i => if i = 0 then some 1 else none
  | some h => returned 0 h

def slot (m : Machine) : Saved → Image
  | none => fun i => if i < 8 then some 0 else m.proposal i
  | some c => publish m.proposal m.compared (returned 1 c.hash) (stamp c.stamp)

theorem guard (m : Machine) (c : Cache) (v : View) :
    DeploySealIR.current v.unmetered v.flags (select (slot m (some c)) 80 2) v.stamp.chain.toNat
        (select (slot m (some c)) 72 8) (pointer v.stamp.registry) = true ↔
      DeployProposal.current c.stamp v = true := by
  have w := DeploySealIR.stampWords m.proposal m.compared (returned 1 c.hash) (stamp c.stamp)
  simp only [slot,w.1,w.2,(words c.stamp).1,(words c.stamp).2,DeploySealIR.profile,
    DeployProposal.current,DeployProposal.root,Bool.and_eq_true,Bool.not_eq_true',
    beq_iff_eq,UInt16.toNat_inj,and_assoc]

theorem cacheTag (m : Machine) (saved : Saved) :
    select (slot m saved) 0 8 = if saved.isSome then 1 else 0 := by
  cases saved
  · rfl
  · rfl

def reply (m : Machine) (write : Writer) (saved : Saved) (r : Reader) :=
  let p := slot m saved
  choose (decide (select p 0 8 = 1)) r.view.unmetered r.view.flags
    (select p 80 2) r.view.stamp.chain.toNat (select p 72 8) (pointer r.view.stamp.registry)
    m.old p (writer (DeployProposal.fallback write r))

def Represents (x : Image) : Option Hash → Prop
  | none => x 0 ≠ some 0
  | some h => x 0 = some 0 ∧ ∀ i : Fin 32, x (1+i.val) = h.toList[i.val]?

theorem abi (h : Option Hash) : Represents (writer h) h := by
  cases h with
  | none => exact fun eq => by cases eq
  | some h =>
    refine ⟨rfl,fun i => ?_⟩
    rw [Nat.add_comm]
    rfl

theorem consumer (m : Machine) (write : Writer) (saved : Saved) (r : Reader) :
    Represents (reply m write saved r) (DeployProposal.read write saved r) := by
  cases saved with
  | none =>
    have clear : select (slot m none) 0 8 = 0 := cacheTag m none
    simp only [reply,clear]
    exact abi (DeployProposal.fallback write r)
  | some c =>
    simp only [reply,choose,cacheTag,Option.isSome_some,decide_true,↓reduceIte,guard,DeployProposal.read,
      DeployProposal.cached,bind,Option.bind_some]
    by_cases yes : DeployProposal.current c.stamp r.view = true
    · simp only [yes,↓reduceIte]
      refine ⟨rfl,fun i => ?_⟩
      rw [DeploySealIR.hitBytes,slot,DeploySealIR.publication,Nat.add_comm]
      rfl
    · simp only [yes]
      exact abi _

def execute (m : Machine) (write : Writer) (history : List Event) (r : Reader) :=
  assign m.before (reply m write (DeployProposal.replay write history).saved r)
    m.outer m.inner m.plan

def value (out : Image) : Hash :=
  Vector.ofFn fun i => (out (55206+i.val)).getD 0

def readBack (out : Image) : Option Hash :=
  if out 55205 = some 1 then some (value out) else none

theorem contents {out : Image} {h : Hash}
    (bytes : ∀ i : Fin 32, out (55206+i.val) = h.toList[i.val]?) : value out = h := by
  apply Vector.ext
  intro i hi
  have eq := bytes ⟨i,hi⟩
  simp [value,eq,hi]

theorem assigned {m write history r out} (ok : execute m write history r = some out) :
    DeploySealIR.setter m.outer m.inner m.plan = true ∧ out 55205 = some 1 ∧
    DeployProposal.ordered write history r = some (value out) ∧
    readBack out = some (value out) ∧
    ∀ i : Fin 32, out (55206+i.val) = (value out).toList[i.val]? := by
  obtain ⟨tag,eligible,live,copy⟩ := DeploySealIR.assigned _ _ _ _ _ _ ok
  have rep : Represents (reply m write (DeployProposal.replay write history).saved r)
      (DeployProposal.ordered write history r) := consumer ..
  cases result : DeployProposal.ordered write history r with
  | none =>
    rw [result] at rep
    exact (rep tag).elim
  | some h =>
    rw [result] at rep
    have bytes : ∀ i : Fin 32, out (55206+i.val) = h.toList[i.val]? :=
      fun i => (copy i).trans (rep.2 i)
    rw [contents bytes]
    exact ⟨eligible,live,rfl,by simp only [readBack,live,↓reduceIte,contents bytes],bytes⟩

theorem guards {m write history r out} (defined : Defined m)
    (ok : execute m write history r = some out) :
    select m.before 55280 8 = 2 ∧ select m.before 0 8 < 2 ∧
    (select m.before 50584 8 = 2^64-1 ∨ select m.before 50584 8 ∈ [2,3,4,5,8]) := by
  obtain ⟨outer,inner,plan⟩ := (DeploySealIR.permitted _ _ _ defined.plan).mp (assigned ok).1
  refine ⟨outer,show m.inner < 2 by have := defined.inner; omega,?_⟩
  simpa only [Machine.plan,List.mem_cons,List.not_mem_nil,or_false] using plan

#print axioms cacheTag
#print axioms guards
#print axioms loaded
#print axioms words
#print axioms guard
#print axioms abi
#print axioms consumer
#print axioms contents
#print axioms assigned
end
end Fastpq.Security.DeployAssignment
