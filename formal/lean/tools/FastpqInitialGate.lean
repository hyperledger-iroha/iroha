import FastpqInitialPermission

/-! Initial executor authority selection, from extraction at bb295 to the
call at bb312. The projection records the signer in local 398 and every
call which can unwind. It stops at the error exits or the authorized call.
The host has selected Initial and reached this part of the instruction.
TODO: derive that entry condition and the post-call drop and cleanup
behavior from the linked executor. -/

-- Rust: crates/iroha_core/src/executor.rs::fn execute_initial_instruction(
namespace Fastpq.Security.InitialGate
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open FieldRealization FixedAirInputs
open TransferDispatch (Call)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

inductive Test where
  | genesis | typed | swap | residual | allowed

inductive Block where
  | call (next unwind : Nat)
  | branch (test : Test) (first second : Nat) (invalid : Option Nat := none)
  | owner (next : Nat)
  | goto (next : Nat)
  | exit

/-- Successor order is the order in rustc's switch, including impossible
discriminants for the option and the result of Try.branch. -/
def code : Nat → Block
  | 295 => .call 296 355
  | 296 => .branch .genesis 297 310
  | 297 => .branch .typed 298 310 (some 28)
  | 298 => .call 299 329
  | 299 => .branch .swap 303 300
  | 300 => .call 301 329
  | 301 => .call 302 329
  | 302 => .owner 310
  | 303 => .call 304 329
  | 304 => .call 305 329
  | 305 => .branch .residual 306 307 (some 28)
  | 306 => .branch .allowed 308 310
  | 307 => .call 380 329
  | 308 => .call 309 329
  | 309 => .goto 316
  | 310 => .call 311 329
  | 311 => .call 312 329
  | 312 => .call 313 329
  | _ => .exit

def successors (pc : Nat) : List Nat × Option Nat :=
  match code pc with
  | .call n u => ([n], some u)
  | .branch _ i j k => ([i,j] ++ k.toList, none)
  | .owner n | .goto n => ([n], none)
  | .exit => ([], none)

structure Input where
  genesis : Bool
  typed : Bool
  swap : Bool
  permission : Except Err Bool

def first (i : Input) : Test → Bool
  | .genesis => !i.genesis
  | .typed => i.typed
  | .swap => !i.swap
  | .residual => match i.permission with | .ok _ => true | .error _ => false
  | .allowed => match i.permission with | .ok b => !b | .error _ => false

inductive Result where
  | handoff (actor : AccountId)
  | denied
  | residual (error : Err)
  | unwind (cleanup : Nat)
  | invalid

inductive Path where
  | call (site cleanup : Nat) (next : Path)
  | stop (result : Result)

/-- Select the first unwinding call. No later call can run on that exit. -/
def finish (raises : Nat → Bool) : Path → Result
  | .call pc u k => if raises pc then .unwind u else finish raises k
  | .stop r => r

/-- Local 398 starts as the caller in bb296. Only bb302 substitutes the
source owner. In bb312 the executor copies that local into argument two. -/
def walk (i : Input) (owner : AccountId) : Nat → Nat → AccountId → Path
  | 0, _, _ => .stop .invalid
  | n+1, pc, a =>
    match code pc with
    | .call j u => .call pc u (walk i owner n j a)
    | .branch t l r _ => walk i owner n (if first i t then l else r) a
    | .owner j => walk i owner n j owner
    | .goto j => walk i owner n j a
    | .exit => .stop (match pc, i.permission with
      | 313, _ => .handoff a
      | 316, _ => .denied
      | 380, .error e => .residual e
      | _, _ => .invalid)

def direct (a owner : AccountId) (p : Except Err Bool) :=
  walk ⟨false, true, false, p⟩ owner 19 295 a

theorem allowed (a o : AccountId) : direct a o (.ok true) =
    .call 295 355 (.call 298 329 (.call 303 329 (.call 304 329
      (.call 310 329 (.call 311 329 (.call 312 329 (.stop (.handoff a)))))))) := by rfl

theorem denied (a o : AccountId) : direct a o (.ok false) =
    .call 295 355 (.call 298 329 (.call 303 329 (.call 304 329
      (.call 308 329 (.stop .denied))))) := by rfl

theorem failed (a o : AccountId) (e : Err) : direct a o (.error e) =
    .call 295 355 (.call 298 329 (.call 303 329 (.call 304 329
      (.call 307 329 (.stop (.residual e)))))) := by rfl

private theorem through (raise : Nat → Bool) (pc u : Nat) (k : Path) (b : AccountId) :
    finish raise (.call pc u k) = .handoff b ↔
      raise pc = false ∧ finish raise k = .handoff b := by
  cases h : raise pc <;> simp [finish, h]

/-- A handoff means the call returned, including a returned error. Any subset of
the Rust calls can unwind. Neither refusal path can reach the handler. -/
theorem handoff_iff (a o b : AccountId) (p : Except Err Bool) (raises : Nat → Bool) :
    finish raises (direct a o p) = .handoff b ↔
      b = a ∧ p = .ok true ∧ raises 295 = false ∧ raises 298 = false ∧
      raises 303 = false ∧ raises 304 = false ∧ raises 310 = false ∧
      raises 311 = false ∧ raises 312 = false := by
  cases p with
  | error e => rw [failed]; simp only [through]; simp [finish]
  | ok p =>
    cases p
    · rw [denied]; simp only [through]; simp [finish]
    · rw [allowed]; simp only [through]; simp [finish]; grind

/-- The direct path at blocks 295–297 selects a non-genesis typed
transfer and the direct adapters supplied no swap debit. -/
def route (w : W) (x : Call) :=
  direct x.actor x.source.account (InitialPermission.run w x.actor x.source)

def Verified (raw : NoritoProof.Bytes) (w : W) (d : Evidence) : Prop :=
  let x := TransferDispatch.stated d
  InitialPermission.run w x.actor x.source = .ok true ∧
  ((TransferDispatch.select raw).bind TransferDispatch.forward).map (route w) =
    some (direct x.actor x.source.account (.ok true)) ∧
  ∀ raises b, finish raises (route w x) = .handoff b ↔
    b = x.actor ∧ raises 295 = false ∧ raises 298 = false ∧ raises 303 = false ∧
      raises 304 = false ∧ raises 310 = false ∧ raises 311 = false ∧ raises 312 = false

theorem verified {v : Verifier.Profile Base Extension} {h : StatementVerifier.Program}
    {q c w r d} (bound : TransferDispatch.Bound v h q c w r d) :
    Verified q.signedBytes w d := by
  obtain ⟨selected, results⟩ := bound
  obtain ⟨prog, done, _⟩ := results ⟨none, none, false⟩
  rw [prog, Option.map_some] at done
  obtain ⟨_, _, _, _, owner, _⟩ := (Transfer.ok ..).mp (Option.some.inj done)
  have pass := InitialPermission.submitted owner
  unfold Verified
  simp only [selected, Option.bind_some, TransferDispatch.forwarded, Option.map_some,
    route, TransferDispatch.stated, pass, handoff_iff,
    true_and, implies_true]

#print axioms allowed
#print axioms denied
#print axioms failed
#print axioms handoff_iff
#print axioms verified

end Fastpq.Security.InitialGate
