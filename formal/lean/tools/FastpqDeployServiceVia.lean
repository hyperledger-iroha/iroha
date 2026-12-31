import FastpqDeployServiceFetch

/-! Re-fetch both branch islands and the three stub instructions with
the process's execute permissions. The result is the address of the
symbol slot. The slot read has its own data permission check. -/
namespace Fastpq.Security.DeployService
open IteratorMapping (Process)
open PlatformProcess (bytes)
open ScalarMachine (Caller)
open ImportMemory (Memory)
set_option maxRecDepth 16000
set_option maxHeartbeats 500000

def words (m : Process) (pc n : Nat) : Option (List Nat) :=
  (List.range n).mapM fun i => IteratorMapping.fetch m (pc+4*i)

def jump (m : Process) (pc : Nat) : Option Nat := do
  let [w] ← words m pc 1 | none
  guard (w/2^26 = 5)
  return GuardControl.target pc w

def via (m : Process) (pc : Nat) : Option Nat := do
  let p ← jump m pc
  let q ← jump m p
  ContextStubs.stub q (← words m q 3)

variable {a : Caller} {s cache : Nat} {b d : Memory} {m : Process}

private theorem words_eq (h : Resident a s cache b m d) {pc n : Nat} {ws : List Nat}
    (ok : DeployFile.instructions (bytes m) s pc n = some ws) : words m pc n = some ws := by
  unfold DeployFile.instructions at ok
  unfold words
  generalize List.range n = indices at ok ⊢
  induction indices generalizing ws with
  | nil => exact ok
  | cons i rest ih =>
    rw [List.mapM_cons] at ok ⊢
    obtain ⟨w,head,tail⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨xs,body,done⟩ := Option.bind_eq_some_iff.mp tail
    exact Option.bind_eq_some_iff.mpr ⟨w,fetched h head,
      Option.bind_eq_some_iff.mpr ⟨xs,ih body,done⟩⟩

private theorem jump_eq (h : Resident a s cache b m d) {pc dst : Nat}
    (ok : DeployBind.jump (bytes m) s pc = some dst) : jump m pc = some dst := by
  obtain ⟨ws,read,next⟩ := Option.bind_eq_some_iff.mp ok
  exact Option.bind_eq_some_iff.mpr ⟨ws,words_eq h read,next⟩

theorem via_eq (h : Resident a s cache b m d) {pc dst : Nat}
    (ok : DeployBind.via (bytes m) s pc = some dst) : via m pc = some dst := by
  obtain ⟨p,left,rest⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨q,right,stub⟩ := Option.bind_eq_some_iff.mp rest
  obtain ⟨ws,read,decoded⟩ := Option.bind_eq_some_iff.mp stub
  exact Option.bind_eq_some_iff.mpr ⟨p,jump_eq h left,
    Option.bind_eq_some_iff.mpr ⟨q,jump_eq h right,
      Option.bind_eq_some_iff.mpr ⟨ws,words_eq h read,decoded⟩⟩⟩

#print axioms via_eq
end Fastpq.Security.DeployService
