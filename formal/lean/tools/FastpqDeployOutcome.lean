import FastpqDeploySealed

/-! Exact success and refusal at the assignment and journal boundary.
A successful cache or scratch result can avoid a failed general writer.
With a working serializer the ordered budget alone decides whether the
proposal can supply the seal, independently of scheduling. -/

-- Rust: crates/iroha_core/src/state/output_seal.rs::state.set_fastpq_tx_set_hash(tx_set.into());
-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::pub fn ordered_transaction_digest(
namespace Fastpq.Security.DeployOutcome
open SourceAdmission (Hash)
open DeployAssignment (Machine execute reply consumer readBack value)
open DeployProposal (Writer Event Reader ordered replay)
open DeployOrdered (commit digest cap cost)
open DeploySealed (Trace produce write)
set_option maxHeartbeats 420000
set_option maxRecDepth 16384
noncomputable section

theorem marked (xs : List NoritoProof.Bytes) :
    SourceAdmission.marked (digest xs) = true ∧ digest xs ≠ Vector.replicate 32 0 := by
  have bit : SourceAdmission.marked (digest xs) = true := by
    rw [SourceAdmission.marked_iff,digest,HashWriter.new,HashWriter.mark,
      Vector.getElem_set_self,UInt8.toNat_or,Nat.or_mod_two_eq_one]
    exact Or.inr rfl
  refine ⟨bit,fun eq => ?_⟩
  rw [eq] at bit
  exact (by decide : SourceAdmission.marked (Vector.replicate 32 0) ≠ true) bit

def permitted (m : Machine) := DeploySealIR.setter m.outer m.inner m.plan

/-- This equivalence includes the case in which the fallback serializer
fails. The Result tag and the setter branch jointly decide the write. -/
theorem reached (m : Machine) (w : Writer) (events : List Event) (r : Reader) (h : Hash) :
    (∃ out, execute m w events r = some out ∧ readBack out = some h) ↔
      permitted m = true ∧ ordered w events r = some h := by
  constructor
  · rintro ⟨out,ok,got⟩
    obtain ⟨allow,_,used,read,_⟩ := DeployAssignment.assigned ok
    exact ⟨allow,used.trans (read.symm.trans got)⟩
  · rintro ⟨allow,ok⟩
    let x := reply m w (replay w events).saved r
    have rep : DeployAssignment.Represents x (ordered w events r) := consumer ..
    rw [ok] at rep
    have live : x 0 = some 0 ∧ DeploySealIR.setter m.outer m.inner m.plan = true :=
      ⟨rep.1,allow⟩
    have store : execute m w events r = some (DeploySealIR.writeState m.before x) := by
      change DeploySealIR.assign m.before x _ _ _ = _
      simp only [DeploySealIR.assign,live,and_self,↓reduceIte]
    obtain ⟨_,_,actual,read,_⟩ := DeployAssignment.assigned store
    exact ⟨_,store,read.trans (actual.symm.trans ok)⟩

theorem exactRows (x : Trace) (b : BlockReader.Block) (ls : List SourceAdmission.Leaf) :
    (∃ out, produce x b = some (out,ls)) ↔
      permitted x.machine = true ∧ ∃ h, ordered (write x b) x.history x.reader = some h ∧
        DeployInventory.prepare x.journal (some h) = some ls := by
  constructor
  · rintro ⟨out,run⟩
    obtain ⟨after,stored,next⟩ := Option.bind_eq_some_iff.mp run
    obtain ⟨rows,prepared,eq⟩ := Option.bind_eq_some_iff.mp next
    cases eq
    obtain ⟨ok,_,used,read,_⟩ := DeployAssignment.assigned stored
    rw [read] at prepared
    exact ⟨ok,_,used,prepared⟩
  · rintro ⟨ok,h,used,rows⟩
    obtain ⟨out,store,read⟩ := (reached ..).mpr ⟨ok,used⟩
    refine ⟨out,?_⟩
    simp only [produce,store,bind,Option.bind_some,read,rows]
    rfl

def canonical (x : Trace) (b : BlockReader.Block) (ls : List SourceAdmission.Leaf) :=
  let xs := DeployOccurrence.bodies x.other b
  permitted x.machine = true ∧ cost xs ≤ cap ∧
    DeployInventory.prepare x.journal (some (digest xs)) = some ls

theorem exactBudget (x : Trace) (b : BlockReader.Block) (ls : List SourceAdmission.Leaf)
    (available : x.reader.serializerOK = true) :
    (∃ out, produce x b = some (out,ls)) ↔ canonical x b ls := by
  rw [exactRows,DeployProposal.canonical _ _ _ available,DeployOrdered.immutable]
  simp only [write,↓reduceIte,canonical]
  by_cases fit : cost (DeployOccurrence.bodies x.other b) ≤ cap
  · simp only [fit,↓reduceIte,Option.some.injEq,true_and]
    constructor
    · rintro ⟨allowed,_,rfl,rows⟩; exact ⟨allowed,rows⟩
    · rintro ⟨allowed,rows⟩; exact ⟨allowed,_,rfl,rows⟩
  · simp only [fit,↓reduceIte,reduceCtorEq,false_and,exists_const]

theorem independent (x : Trace) (b : BlockReader.Block) (events : List Event)
    (available : x.reader.serializerOK = true) (ls : List SourceAdmission.Leaf) :
    (∃ out, produce { x with history := events } b = some (out,ls)) ↔
      ∃ out, produce x b = some (out,ls) := by
  exact (exactBudget { x with history := events } b ls available).trans
    (exactBudget x b ls available).symm

#print axioms marked
#print axioms reached
#print axioms exactRows
#print axioms exactBudget
#print axioms independent
end
end Fastpq.Security.DeployOutcome
