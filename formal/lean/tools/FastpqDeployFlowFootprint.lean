import FastpqDeployPreserveLocal
import FastpqDeployAdmissionSigned

/-! A read-only register projection for decoded local instructions.
The footprint is computed from the instruction memory of this process.
For an unknown instruction or a write to either observed register this
projection produces no result. The BL effect covers only the local link.
Executing each external call is a separate obligation. -/
namespace Fastpq.Security.DeployFlow
open DeployPreserve (protectedPair retire)
open DeployService (Resident)
open DeployReloc (body entry update updateEntry)
open ScalarMachine (Caller)
open GuardSave (Bank)
open IteratorMapping (Process)
open WideStack (Stack)
set_option maxHeartbeats 1200000
set_option maxRecDepth 30000

abbrev Pair := UInt64 × UInt64
def pair (v : Bank) : Pair := (v 27,v 28)
def file (r : Pair) (v : Bank) : Bank := GuardSave.set (GuardSave.set v 27 r.1) 28 r.2

def carry (ws : List Nat) (r : Pair) : Option Pair :=
  if ws.all protectedPair then some r else none

inductive Local (ws : List Nat) : Bank → Bank → Prop
  | empty (r : Bank) : Local ws r r
  | more {v w u : Bank} {op : Nat} (prev : Local ws v w)
      (inside : op ∈ ws) (writes : Bank) (tick : retire op w writes = some u) : Local ws v u

theorem carried {ws : List Nat} {v w : Bank} {r : Pair}
    (go : carry ws (pair v) = some r) (trace : Local ws v w) : pair w = r := by
  unfold carry at go
  split at go <;> rename_i h
  · rw [← Option.some.inj go]
    clear go
    induction trace with
    | empty => rfl
    | more _ inside writes tick ih =>
      have kept := DeployPreserve.saved_pair writes (List.all_eq_true.mp h _ inside) tick
      exact (Prod.ext kept.1 kept.2).trans ih
  · contradiction

def verifier (s : Nat) (m : Process) (r : Pair) : Option Pair :=
  (ContextLink.words m (s+entry) 5822).bind (fun ws => carry ws r)

def updates (s : Nat) (m : Process) (r : Pair) : Option Pair :=
  (ContextLink.words m (s+updateEntry) 93).bind (fun ws => carry ws r)

variable {disk b d : Stack} {height s cache : Nat} {a : Caller} {m : Process}

theorem verifier_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (r : Pair) : verifier s m r = some r := by
  have rd := DeployWide.span img ok h 0 5822 (by rw [DeployReloc.sizes.1]; decide)
  rw [Nat.mul_zero,Nat.add_zero,List.drop_zero,
    List.take_of_length_le (Nat.le_of_eq DeployReloc.sizes.1)] at rd
  rw [verifier,rd,Option.bind_some,carry,DeployPreserve.body_ok]
  rfl

theorem update_words (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d) :
    ContextLink.words m (s+updateEntry) 93 = some update := by
  have hread := DeployUpdate.fetched img ok h
  unfold DeployUpdate.fetch at hread
  obtain ⟨ws,read,rest⟩ := Option.bind_eq_some_iff.mp hread
  obtain ⟨_,guarded,_⟩ := Option.bind_eq_some_iff.mp rest
  have eq : ws = update := by
    apply Classical.byContradiction
    intro ne
    have diff : (ws == update) = false := beq_eq_false_iff_ne.mpr ne
    simp only [guard,diff,Bool.false_eq_true,↓reduceIte] at guarded
    contradiction
  exact read.trans (congrArg some eq)

theorem updates_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (r : Pair) : updates s m r = some r := by
  rw [updates,update_words img ok h,Option.bind_some,carry,DeployPreserve.update_ok]
  rfl

#print axioms carried
#print axioms verifier_eq
#print axioms update_words
#print axioms updates_eq
end Fastpq.Security.DeployFlow
