import FastpqDeployTapeIdentity
import FastpqDeployTapeTraversal
import FastpqDeployTapeCompletion

/-! Complete a canonical prepared sequence from the original file and
transfer its two buffers exactly once. The initial pass starts with
reserved buffers and a fresh owner. The field schedule contains earlier
quantity visits. A failed traversal preserves the prefix for a retry.

TODO: extract the complete pending owner and these branches from the
running decoder, including span allocation, work, error values and the
actual interleaving of partial and cached calls. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn decode_payload(&mut self, bytes: &[u8]) -> Result<(), Error> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::if effects.capacity() != count
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn finish(&mut self) -> Result<AllocatedFastpqEffectsV1, Error> {
-- Rust: crates/norito/src/core/prepared_sequence.rs::pub fn decode_elements<T, E>(
namespace Fastpq.Security.DeployTapePending
open NoritoProof (Bytes)
open DeployArchiveRead (Tape Full)
open DeployTapePools (Recovered)
open DeployTapeAllocate (Supply Issued ceiling count)
open DeployTapeDeposit (Outputs)
open DeployTapeIdentity (State Input packet input fresh bound enter)
open DeployTapePushes (Pending Output empty moveOut)
open DeployTapeBatch (pass result)
open DeployTapeTraversal (visit)
open DeployTapeInputs (Schedule Filled)
set_option maxHeartbeats 840000
set_option maxRecDepth 12288

/-- Both reserved arrays and the decoded context are present in this
phase of the reader. The tag, source and context identities survive
the final move. The two buffers themselves no longer belong to it. -/
structure Owner where
  id : State
  arrays : Option Pending

def start : Owner := ⟨fresh,some empty⟩
def taken (x : Input) : Owner := ⟨bound x .taken,none⟩

def finish (s : Owner) : Owner × Option Output :=
  match s.id.phase,s.arrays with
  | .complete,some a => (⟨{s.id with phase := .taken},none⟩,some (moveOut a))
  | _,_ => (s,none)

def attempt (s : Owner) (x : Input) (raw : Bytes) (plan : Schedule)
    (i limit left right : Nat) (work exactEnd : Bool) : Owner × Bool :=
  let (id,allowed) := enter s.id x
  let pending : Owner := ⟨id,s.arrays⟩
  if !allowed then (pending,false) else
  match s.arrays with
  | none => (pending,false)
  | some a =>
    let n := x.tape.effects.length
    if n ≤ limit ∧ left = n ∧ right = n ∧ a.effects.length = a.ledger.length ∧ work = true then
      let (next,ok) := visit n a (pass raw plan i x.tape)
      let good := ok && exactEnd
      (⟨{id with phase := if good then .complete else .pending},some next⟩,good)
    else (pending,false)

theorem once (x y : Input) (raw : Bytes) (p : Schedule) (i lim l r : Nat) (w e : Bool) :
    finish (taken x) = (taken x,none) ∧
    attempt (taken x) y raw p i lim l r w e = (taken x,false) := by
  simp only [attempt,taken,DeployTapeIdentity.terminal]
  exact ⟨rfl,rfl⟩

theorem refused (s : Owner) (x : Input) (raw : Bytes) (p : Schedule)
    (i lim l r : Nat) (w e : Bool) (id : State)
    (no : enter s.id x = (id,false)) :
    attempt s x raw p i lim l r w e = (⟨id,s.arrays⟩,false) := by
  rw [attempt,no]
  rfl

theorem endFailure (s : Owner) (x : Input) (raw : Bytes) (p : Schedule)
    (i limit : Nat) (a : Pending) (id : State)
    (accepted : enter s.id x = (id,true)) (held : s.arrays = some a)
    (ok : x.tape.effects.length ≤ limit) (same : a.effects.length = a.ledger.length) :
    let n := x.tape.effects.length
    let after := (visit n a (pass raw p i x.tape)).1
    let pending : Owner := ⟨{id with phase := .pending},some after⟩
    attempt s x raw p i limit n n true false = (pending,false) ∧
      finish pending = (pending,none) := by
  simp only [attempt,accepted,held,ok,same,Bool.not_true,
    Bool.false_eq_true,↓reduceIte,and_self,Bool.and_false]
  exact ⟨True.intro,rfl⟩

variable {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P} {u : Supply}
  {r : Full} {lim : DeployArchiveRecord.Limits} {g : Issued u r lim} {os : Outputs}
  {budget i : Nat} {raw : Bytes} {stable : Bool} {t : Tape} {schedule : Schedule}
  {hist : DeployTapeLifetimes.Heap}

/-- The prepared pass uses the actual reserved capacities and the
verified effective limit. Here the span reads, sequence work and
outer consumption checks have succeeded. -/
def move (u : Supply) (lim : DeployArchiveRecord.Limits) (base : Nat) (raw : Bytes)
    (p : Schedule) (i : Nat) : Option (Owner × Output) := do
  let x ← input base raw i
  let (done,ok) := attempt start x raw p i (ceiling lim).toNat
    (u.effects i).backing.capacity (u.ledgers i).backing.capacity true true
  if ok then
    let (s,v) := finish done
    return (s,← v)
  else none

theorem projected (ok : Recovered c g os budget raw stable)
    (hit : r.tapes[i]? = some t) :
    ∃ off, ∀ base,
      move u lim base raw schedule i =
        if (visit t.effects.length empty (pass raw schedule i t)).2 then
          some (taken (packet base off t), result raw schedule i t)
        else none := by
  obtain ⟨span,_,_,loaded⟩ := DeployTapeIdentity.view ok hit
  obtain ⟨l,r⟩ := g.nested i t hit
  have small := (DeployTapeAllocate.effective ok hit).2
  refine ⟨span.start,?_⟩
  intro base
  have init : enter start.id (packet base span.start t) =
      (bound (packet base span.start t) .pending,true) := DeployTapeIdentity.initial _
  have tape : (packet base span.start t).tape = t := rfl
  have a : start.arrays = some empty := rfl
  have same : empty.effects.length = empty.ledger.length := rfl
  simp only [move,loaded,bind,Option.bind,attempt,init,a,tape,count l,count r,
    small,same,Bool.not_true,Bool.false_eq_true,↓reduceIte,and_self,Bool.and_true]
  cases good : (visit t.effects.length empty (pass raw schedule i t)).2 with
  | false => rfl
  | true =>
    rw [DeployTapeTraversal.success good]
    rfl

def Complete (u : Supply) (lim : DeployArchiveRecord.Limits) (base : Nat) (r : Full)
    (raw : Bytes) (p : Schedule) :=
  ∀ i t, r.tapes[i]? = some t → (move u lim base raw p i).isSome = true

theorem criteria (ok : Recovered c g os budget raw stable)
    (steps : DeployTapeDeposit.History g os hist) (base : Nat) :
    Complete u lim base r raw schedule ↔ DeployTapeResolve.passed r raw schedule = true := by
  constructor
  · intro all
    apply (DeployTapeCompletion.exactCount steps).mp
    intro i t hit
    obtain ⟨_,eq⟩ := projected (schedule := schedule) ok hit
    have got := all i t hit
    rw [eq base] at got
    split at got
    · exact DeployTapeTraversal.full (by assumption)
    · contradiction
  · intro passed i t hit
    obtain ⟨_,eq⟩ := projected (schedule := schedule) ok hit
    rw [eq base,DeployTapeTraversal.ofFilled ((DeployTapeResolve.accepted steps).mp passed) hit]
    rfl

theorem delivered (ok : Recovered c g os budget raw stable)
    (done : Filled u r os raw schedule) (hit : r.tapes[i]? = some t) :
    ∃ off, ∀ base, move u lim base raw schedule i =
      some (taken (packet base off t),result raw schedule i t) := by
  obtain ⟨off,eq⟩ := projected (schedule := schedule) ok hit
  refine ⟨off,fun base => ?_⟩
  rw [eq base,DeployTapeTraversal.ofFilled done hit]
  rfl

#print axioms once
#print axioms refused
#print axioms endFailure
#print axioms projected
#print axioms criteria
#print axioms delivered
end Fastpq.Security.DeployTapePending
