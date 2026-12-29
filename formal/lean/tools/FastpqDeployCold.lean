import FastpqDeployWorker

/-! The non-worker path of Rayon 1.13.0 Registry::in_worker_cold for the
deploy verifier in Iroha Core unit 32, e3ab3bf1dc1a. The projection also
covers the JobResult drop glue selected on either exceptional edge.
All word observations are unsigned and byte offsets are relative to a
live object. The payload starts at offset 56 in the borrowed stack job.

TODO: prove the TLS, scheduler, latch and allocation contracts, including
publication and sole ownership of a completed job, lifetime of the latch
after injection and the atomic ordering before the readback. The model
assumes valid typed loads, disjoint buffers and successful destructor
registration on first use. It records destructor calls
and their observed unwinds, leaving the callees and linked ABI open. -/

-- Rust: crates/iroha_core/src/fastpq/lane.rs::impl FastpqProofEngine for RealProofEngine
-- Rust: crates/iroha_core/src/fastpq/lane/background.rs::pub(super) fn run<T: Send>(
namespace Fastpq.Security.DeployCold
open DeployResult (Image)
open DeployPool (Inputs Load)
open DeployWorker (Call)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

structure Layout where
  job : Nat
  scratch : Nat
  state : Nat
  latch : Nat
  fields : Nat
  result : Nat
  payload : Nat
  empty : Nat
  excluded : Nat
  mask : Nat
  cases : Nat
  otherwise : Nat
  denied : Nat

def layout : Layout :=
  ⟨528,448,32,48,48,56,472,2^63,2^63+1,2^63,3,1,2^64-2⟩

def tlsCases : List (Nat × Nat) := [(0,11), (2,37), (1,10)]
def resultCases : List (Nat × Nat) := [(0,27), (1,34), (2,28)]
def invokes : List (Nat × Nat × Nat) := [(11,14,30), (14,16,30), (30,29,32)]

structure Job where
  registry : Nat
  fields : List Nat
  latch : Nat
  initialTag : Nat

def submit (call : Call) (latch : Nat) : Job :=
  ⟨call.registry, call.fields.take (layout.fields / 8), latch, layout.empty⟩

theorem submitted (m : Load) (a : Inputs) (out latch : Nat) :
    let j := submit (DeployWorker.enter m a out) latch
    j.registry = m (a.limits + 264) + 128 ∧
    j.fields = [a.data, a.count, a.expected, a.limits, a.budget, a.reservation] ∧
    DeployWorker.unpack j.fields = some a ∧ j.latch = latch ∧ j.initialTag = 2^63 :=
  ⟨rfl, rfl, rfl, rfl, rfl⟩

theorem frame :
    layout.fields = layout.latch ∧ layout.latch + 8 = layout.result ∧
    layout.result + layout.payload = layout.job ∧ layout.scratch + 24 = layout.payload :=
  ⟨rfl, rfl, rfl, rfl⟩

/-- The three scalar loads into %17, %19 and %21 precede the tail
copy into %5. Slot 4 is viewed relative to its result at byte 56. -/
def resultOps : List DeployResult.Op :=
  [.move 17 0 4 0 8, .move 19 0 4 8 8, .move 21 0 4 16 8,
   .move 5 0 4 24 448, .clear 4, .move 0 0 17 0 8, .move 0 8 19 0 8,
   .move 0 16 21 0 8, .move 0 24 5 0 448, .clear 5]

def copyResult (old payload : Image) : Image :=
  let slots : DeployResult.Store := fun i =>
    if i = 0 then old else if i = 4 then payload else fun _ => none
  DeployResult.exec slots resultOps 0

theorem retrieved (old payload : Image) (i : Nat) :
    copyResult old payload i = if i < 472 then payload i else old i := by
  simp [copyResult, resultOps, DeployResult.exec, DeployResult.step, DeployResult.put]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- The selector uses a niche in the first word. The llvm.assume in
block 16 excludes the hole between the empty and panic encodings. -/
inductive Kind where
  | invalid
  | empty
  | panic
  | denied
  | value
  deriving DecidableEq

def dispatch (tag : Nat) : Kind :=
  if tag = layout.excluded then .invalid else
  let bits := tag ^^^ layout.mask
  let key := if bits < layout.cases then bits else layout.otherwise
  match resultCases.lookup key with
  | some 27 => .empty
  | some 28 => .panic
  | some 34 => if tag = layout.denied then .denied else .value
  | _ => .invalid

theorem niches :
    dispatch (2^63) = .empty ∧ dispatch (2^63 + 1) = .invalid ∧
    dispatch (2^63 + 2) = .panic ∧ dispatch (2^64 - 2) = .denied ∧
    dispatch (2^64 - 1) = .value := by decide

theorem classified (tag : Nat) :
    dispatch tag = .value ↔ tag ≠ 2^63 ∧ tag ≠ 2^63+1 ∧
      tag ≠ 2^63+2 ∧ tag ≠ 2^64-2 := by
  constructor
  · intro h
    refine ⟨?_,?_,?_,?_⟩ <;> intro eq <;> subst tag <;> revert h <;> decide
  · rintro ⟨e, hole, panic, deny⟩
    have inv : (tag ^^^ 2^63) ^^^ 2^63 = tag := by
      rw [Nat.xor_assoc, Nat.xor_self, Nat.xor_zero]
    have large : ¬ tag ^^^ 2^63 < 3 := by
      intro h
      have cases : tag ^^^ 2^63 = 0 ∨ tag ^^^ 2^63 = 1 ∨ tag ^^^ 2^63 = 2 := by omega
      rcases cases with h0|h1|h2
      · rw [h0] at inv; exact e inv.symm
      · rw [h1] at inv; exact hole inv.symm
      · rw [h2] at inv; exact panic inv.symm
    simp only [dispatch, layout, hole, large, ite_false]
    change (if tag = 2^64-2 then Kind.denied else Kind.value) = Kind.value
    simp [deny]

/-- Unit 32 drop glue attaches range !10093 to the outer word. On
that narrower domain a returned artifact or error cannot hit -2. -/
theorem legal (tag : Nat) (ordinary : tag < 2^63 ∨ tag = 2^64-1) : dispatch tag = .value :=
  (classified tag).2 (by omega)

abbrev Fault := Nat × UInt32

/-- The following fields are read on the selected cleanup branch only.
For a worker panic the data and vtable are at offsets 8 and 16 in the
result. The vtable has destructor, size and alignment in its first words. -/
structure DropState where
  tag : Nat
  inner : Nat
  codec : Nat
  data : Nat
  destructor : Nat
  size : Nat
  alignment : Nat
  unwinds : Bool

inductive Action where
  | artifact
  | proofError
  | codecError
  | invoke (fn data : Nat)
  | free (address size alignment : Nat)

def dropTags : Nat × Nat × Nat := (2^64-1, 2^16-1, 29)

def dispose (s : DropState) : List Action :=
  if s.size = 0 then [] else [.free s.data s.size s.alignment]

/-- Project destructor calls made by the JobResult drop glue. The Boolean
is true when the selected destructor propagates a second unwind. Deallocation
of a panic payload follows both edges of the indirect destructor call. -/
def dropResult (s : DropState) : List Action × Bool :=
  match dispatch s.tag with
  | .empty => ([], false)
  | .panic =>
    if s.destructor = 0 then (dispose s, false)
    else (.invoke s.destructor s.data :: dispose s, s.unwinds)
  | .value =>
    if s.tag ≠ dropTags.1 then ([.artifact], s.unwinds)
    else if s.inner ≠ dropTags.2.1 then ([.proofError], s.unwinds)
    else if s.codec > dropTags.2.2 then ([], false)
    else ([.codecError], s.unwinds)
  | _ => ([], false)

inductive Exit where
  | returned (out : Image)
  | access
  | empty
  | propagate (data vtable : Nat)
  | resumed (original : Fault) (actions : List Action)
  | abort (actions : List Action)
  | invalid

def cleanup (s : DropState) (fault : Fault) : Exit :=
  if (s.tag < 2^63+3 ∨ s.tag = 2^64-1) ∧ s.tag ≠ 2^63+1 then
    let (actions, second) := dropResult s
    if second then .abort actions else .resumed fault actions
  else .invalid

theorem untouched (s : DropState) (fault : Fault) (initial : s.tag = layout.empty) :
    cleanup s fault = .resumed fault [] := by
  simp [cleanup, dropResult, initial, layout, show dispatch 9223372036854775808 = .empty by decide]

theorem panicDrop (s : DropState) (fault : Fault) (panic : s.tag = 2^63+2) :
    cleanup s fault =
      if s.destructor = 0 then .resumed fault (dispose s)
      else if s.unwinds then .abort (.invoke s.destructor s.data :: dispose s)
      else .resumed fault (.invoke s.destructor s.data :: dispose s) := by
  by_cases h : s.destructor = 0 <;>
    simp [cleanup, dropResult, panic, h, show dispatch 9223372036854775810 = .panic by decide]

theorem releaseOnce (s : DropState) :
    dispose s = [] ↔ s.size = 0 := by simp [dispose]

theorem valueDrop (s : DropState) (ordinary : s.tag < 2^63 ∨ s.tag = 2^64-1) :
    dropResult s =
      if s.tag ≠ 2^64-1 then ([.artifact], s.unwinds)
      else if s.inner ≠ 65535 then ([.proofError], s.unwinds)
      else if s.codec > 29 then ([], false)
      else ([.codecError], s.unwinds) := by
  rw [dropResult, legal s.tag ordinary]
  rfl

/-- A completed wait supplies the result bytes together with its observed
word loads. Injection and wait may also unwind. Neither exceptional edge
reaches the result-copy blocks. -/
inductive Observation where
  | injectFailed (fault : Fault) (state : DropState)
  | waitFailed (fault : Fault) (state : DropState)
  | completed (payload : Image) (tag data vtable : Nat)

def finish (old : Image) : Observation → Exit
  | .injectFailed f s | .waitFailed f s => cleanup s f
  | .completed payload tag data vtable =>
    match dispatch tag with
    | .value => .returned (copyResult old payload)
    | .panic => if data = 0 ∨ vtable = 0 then .invalid else .propagate data vtable
    | .empty => .empty
    | .denied => .access
    | .invalid => .invalid

inductive Event where
  | register (latch : Nat)
  | setState (offset value : Nat)
  | inject (job : Job)
  | waitReset (latch : Nat)
  | drop (offset : Nat)
  | inspect (offset : Nat)

def events (j : Job) : Observation → List Event
  | .injectFailed .. => [.inject j, .drop layout.result]
  | .waitFailed .. => [.inject j, .waitReset j.latch, .drop layout.result]
  | .completed .. => [.inject j, .waitReset j.latch, .inspect layout.result]

def run (call : Call) (old : Image) (latch state : Nat)
    (schedule : Job → Observation) : List Event × Exit :=
  let j := submit call latch
  let seen := schedule j
  let body := (events j seen, finish old seen)
  match tlsCases.lookup state with
  | some 11 => body
  | some 10 => (.register latch :: .setState layout.state 0 :: body.1, body.2)
  | some 37 => ([], .access)
  | _ => ([], .invalid)

theorem registered (call : Call) (old : Image) (latch : Nat) (schedule : Job → Observation) :
    run call old latch 1 schedule =
      (.register latch :: .setState 32 0 :: (run call old latch 0 schedule).1,
       (run call old latch 0 schedule).2) := rfl

theorem refused (call : Call) (old : Image) (latch : Nat) (schedule : Job → Observation) :
    run call old latch 2 schedule = ([], .access) := rfl

theorem waitFor (call : Call) (old : Image) (latch state : Nat) (schedule : Job → Observation)
    (ready : state = 0 ∨ state = 1) (payload : Image) (tag data vt : Nat)
    (observed : schedule (submit call latch) = .completed payload tag data vt) :
    (run call old latch state schedule).1 =
      (if state = 1 then [.register latch, .setState 32 0] else []) ++
        [.inject (submit call latch), .waitReset latch, .inspect 56] := by
  rcases ready with rfl | rfl <;> simp only [run, observed] <;> rfl

theorem returned (call : Call) (old : Image) (latch state : Nat) (schedule : Job → Observation)
    (ready : state = 0 ∨ state = 1) (payload : Image) (tag data vt : Nat)
    (observed : schedule (submit call latch) = .completed payload tag data vt)
    (ordinary : tag < 2^63 ∨ tag = 2^64-1) :
    (run call old latch state schedule).2 = .returned (copyResult old payload) := by
  rcases ready with rfl | rfl <;> simp only [run, observed, finish, legal _ ordinary] <;> rfl

theorem exceptional (old : Image) (fault : Fault) (s : DropState) :
    finish old (.injectFailed fault s) = cleanup s fault ∧
    finish old (.waitFailed fault s) = cleanup s fault ∧
    ∀ out, cleanup s fault ≠ .returned out := by
  refine ⟨rfl,rfl,?_⟩
  intro out
  simp only [cleanup]
  split <;> repeat' first | split | simp

theorem rejected (old payload : Image) (data vt : Nat) :
    finish old (.completed payload (2^63) data vt) = .empty ∧
    finish old (.completed payload (2^63+1) data vt) = .invalid ∧
    finish old (.completed payload (2^64-2) data vt) = .access ∧
    finish old (.completed payload (2^63+2) data vt) =
      if data = 0 ∨ vt = 0 then .invalid else .propagate data vt :=
  ⟨rfl,rfl,rfl,rfl⟩

theorem onlyValue (old : Image) (observation : Observation) (out : Image)
    (success : finish old observation = .returned out) :
    ∃ payload tag data vt, observation = .completed payload tag data vt ∧
      dispatch tag = .value ∧ out = copyResult old payload := by
  cases observation with
  | injectFailed f s | waitFailed f s =>
    exact False.elim ((exceptional old f s).2.2 out success)
  | completed payload tag data vt =>
    refine ⟨payload,tag,data,vt,rfl,?_⟩
    cases h : dispatch tag <;> simp [finish,h] at success
    · split at success <;> contradiction
    · exact ⟨rfl,success.symm⟩

/-- The observer of even a single normal return can recover a completed
wait and the entire result. A panic or registration refusal supplies no
payload. The only admissible TLS states at this load are 0, 1 and 2. -/
theorem published (call : Call) (old : Image) (latch state : Nat)
    (schedule : Job → Observation) (out : Image) (valid : state < 3)
    (success : (run call old latch state schedule).2 = .returned out) :
    (state = 0 ∨ state = 1) ∧
    ∃ payload tag data vt, schedule (submit call latch) = .completed payload tag data vt ∧
      dispatch tag = .value ∧
      ∀ i, out i = if i < 472 then payload i else old i := by
  have ready : state = 0 ∨ state = 1 := by
    by_cases h : state = 2
    · subst state
      rw [refused] at success
      contradiction
    omega
  have ok : finish old (schedule (submit call latch)) = .returned out := by
    rcases ready with rfl | rfl <;> exact success
  obtain ⟨payload,tag,data,vt,seen,kind,rfl⟩ := onlyValue old _ out ok
  exact ⟨ready,payload,tag,data,vt,seen,kind,retrieved old payload⟩

/-- Only the wait-failure path has performed a wait. Both cleanup
sites target the result slot and resume the original fault if drop returns. -/
theorem failedSteps (call : Call) (latch : Nat) (old : Image) (s : DropState) (f : Fault) :
    let j := submit call latch
    run call old latch 0 (fun _ => .injectFailed f s) =
      ([.inject j, .drop 56], cleanup s f) ∧
    run call old latch 0 (fun _ => .waitFailed f s) =
      ([.inject j, .waitReset latch, .drop 56], cleanup s f) := ⟨rfl,rfl⟩

/-- Publication is a byte equality on the result slot after a completed
wait. Given that observation, retrieval preserves all 472 bytes including
any undefined bytes of the payload. It never reads the scratch tail as
part of the discriminant. -/
theorem synchronized (old job value : Image)
    (visible : ∀ i : Fin 472, job (56 + i.val) = value i.val)
    (i : Fin 472) :
    copyResult old (fun j => job (layout.result + j)) i.val = value i.val := by
  simp only [retrieved, i.isLt, ite_true]
  exact visible i

#print axioms failedSteps
#print axioms synchronized
#print axioms submitted
#print axioms frame
#print axioms retrieved
#print axioms niches
#print axioms classified
#print axioms legal
#print axioms untouched
#print axioms panicDrop
#print axioms releaseOnce
#print axioms valueDrop
#print axioms registered
#print axioms refused
#print axioms waitFor
#print axioms returned
#print axioms exceptional
#print axioms rejected
#print axioms onlyValue
#print axioms published
end Fastpq.Security.DeployCold
