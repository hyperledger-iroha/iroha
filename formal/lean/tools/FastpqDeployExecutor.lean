import FastpqDeployWorker

/-! Core deploy unit 32, the LockLatch and SpinLatch StackJob executors
for the real quantity verifier. Each job owns its closure until the take.
The heap model reads defined aligned words, byte images keep unspecified
bytes as none. Returning unwritten padding does not assign it a value.

TODO: prove ownership, alignment, non-overflow, scalar and pointer
representations, catch_unwind, prior-result destruction and the memory
ordering between job submission, execution, notification and observation.
An observation of an atomic instruction supplies its old value. Callback
outcomes are inputs. No fairness or progress assumption enters the model. -/

-- Rust: crates/iroha_core/src/fastpq/lane.rs::impl FastpqProofEngine for RealProofEngine
-- Rust: crates/iroha_core/src/fastpq/lane/background.rs::pub(super) fn run<T: Send>(
-- Rayon Core 1.13.0 src/job.rs::impl<L, F, R> Job for StackJob<L, F, R>
namespace Fastpq.Security.DeployExecutor

open DeployPool (Inputs Load)
open DeployResult (Image)
set_option maxHeartbeats 1200000
set_option maxRecDepth 4096

inductive Route where
  | cold
  | cross
  deriving DecidableEq, Repr

def offset : Route → Nat
  | .cold => 56
  | .cross => 48

/-- Source byte offsets for the verifier's six inputs. The third
operand supplies the source of the copy into local %3. -/
def sources : Route → List Nat
  | .cold => [0,8,16,24,32,40]
  | .cross => [0,8,16,24,32,40]

def read (r : Route) (fields : List Nat) : Option Inputs :=
  DeployWorker.unpack ((sources r).filterMap fun off => fields[off / 8]?)

def take (fields : List Nat) : List Nat :=
  match fields with
  | [] => []
  | _ :: tail => 0 :: tail

def invoke (r : Route) (fields : List Nat) (worker expectedCopy : Nat) : Option Inputs := do
  let a ← read r fields
  if a.data = 0 ∨ worker = 0 then none else some {a with expected := expectedCopy}

theorem submitted (r : Route) (a : Inputs) (worker expectedCopy : Nat)
    (live : a.data ≠ 0) (present : worker ≠ 0) :
    invoke r [a.data,a.count,a.expected,a.limits,a.budget,a.reservation] worker expectedCopy =
      some {a with expected := expectedCopy} := by
  have h : read r [a.data,a.count,a.expected,a.limits,a.budget,a.reservation] = some a := by
    cases r <;> rfl
  simp [invoke,h,live,present]

theorem workerEntry (r : Route) (m : Load) (a : Inputs) (out worker dst : Nat)
    (live : a.data ≠ 0) (present : worker ≠ 0) :
    invoke r (DeployWorker.enter m a out).fields worker dst =
      some {a with expected := dst} := by
  rw [(DeployWorker.arguments ..).2.2]
  exact submitted r a worker dst live present

theorem consumed (r : Route) (m : Load) (a : Inputs) (out worker dst : Nat) :
    invoke r (take (DeployWorker.enter m a out).fields) worker dst = none := by
  rw [(DeployWorker.arguments ..).2.2]
  cases r <;> rfl

/-- The memcpy reads its source before the destination is written. The
two storage regions must be disjoint in the physical execution. -/
def expectedBytes (mem : Image) (src dst : Nat) : Image :=
  fun i => if dst ≤ i ∧ i < dst + 224 then mem (src + (i - dst)) else mem i

theorem expected (mem : Image) (src dst : Nat) (i : Fin 224) :
    expectedBytes mem src dst (dst + i.val) = mem (src + i.val) := by
  unfold expectedBytes
  split
  · rw [Nat.add_sub_cancel_left]
  · omega

def moved (m : Load) (src dst : Nat) : Load :=
  fun i => if dst ≤ i ∧ i + 8 ≤ dst + 224 then m (src + (i - dst)) else m i

def separate (m : Load) (dst h : Nat) : Prop :=
  (h + 8 ≤ dst ∨ dst + 224 ≤ h) ∧ (m h + 16 ≤ dst ∨ dst + 224 ≤ m h + 8)

theorem poolPreserved (m : Load) (src dst h : Nat) (safe : separate m dst h) :
    DeployPool.pool (moved m src dst) h = DeployPool.pool m h := by
  have first : moved m src dst h = m h := by
    unfold moved
    split <;> first | rfl | unfold separate at safe; omega
  unfold DeployPool.pool
  rw [first]
  unfold moved
  split <;> first | rfl | unfold separate at safe; omega

theorem compare (m : Load) (a : Inputs) (dst : Nat) (hr : separate m dst a.reservation)
    (hb : separate m dst a.budget) :
    DeployPool.same (moved m a.expected dst) {a with expected := dst} ↔ DeployPool.same m a := by
  rw [DeployPool.comparison, DeployPool.comparison]
  change (DeployPool.pool _ a.reservation = DeployPool.pool _ a.budget) ↔ _
  rw [poolPreserved m a.expected dst a.reservation hr, poolPreserved m a.expected dst a.budget hb]

/-- The six scalar values and trailing memcpy routed by the result
PHIs. Each tuple gives the byte destination relative to the result,
source offset within %4, and width. The inttoptr in the second word
is interpreted as preserving its 64-bit representation. -/
def moves : List (Nat × Nat × Nat) :=
  [(0,0,8),(8,8,8),(16,16,8),(24,24,8),(32,32,8),(40,40,8),(48,48,424)]

def origin (i : Nat) : List (Nat × Nat × Nat) → Option Nat
  | [] => none
  | (dst,src,size) :: rest =>
    if dst ≤ i ∧ i < dst + size then some (src + (i - dst)) else origin i rest

theorem allBytes (i : Fin 472) : origin i.val moves = some i.val := by
  simp only [moves, origin]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- Update only the result region of the job after take. The old result
has already been dropped. Both the normal and unwind successors of that
drop store the new representation, but only the normal edge signals. -/
def write (r : Route) (old value : Image) : Image := fun i =>
  if offset r ≤ i ∧ i < offset r + 472 then
    (origin (i - offset r) moves).bind value
  else old i

def payload (r : Route) (job : Image) : Image := fun i => job (offset r + i)

theorem returned (r : Route) (old value : Image) (i : Fin 472) :
    write r old value (offset r + i.val) = value i.val := by
  unfold write
  split
  · rw [Nat.add_sub_cancel_left, allBytes]
    rfl
  · omega

theorem untouched (r : Route) (old value : Image) (i : Nat)
    (out : i < offset r ∨ offset r + 472 ≤ i) : write r old value i = old i := by
  unfold write
  split <;> first | rfl | omega

/-- Both catches forward the two cleanup pointers and replace the
discriminant with 2^63 + 2. The other PHI inputs are undef and the
424-byte scratch area has no initialized contents on this edge. -/
def panicTag : Nat := 9223372036854775810

def caught (panic : Image) : Image := fun i =>
  if i < 8 then some (UInt8.ofNat (panicTag / 256^i))
  else if i < 24 then panic (i - 8) else none

theorem panicBytes (r : Route) (old panic : Image) :
    let p := payload r (write r old (caught panic))
    (∀ i : Fin 8, p i.val = some (if i.val = 0 then 2 else if i.val = 7 then 128 else 0)) ∧
    (∀ i : Fin 16, p (8 + i.val) = panic i.val) ∧
    (∀ i : Fin 472, 24 ≤ i.val → p i.val = none) := by
  have word : ∀ i : Fin 8, UInt8.ofNat (panicTag / 256^i.val) =
      (if i.val = 0 then 2 else if i.val = 7 then 128 else 0) := by decide
  dsimp only [payload]
  refine ⟨fun i => ?_, fun i => ?_, fun i h => ?_⟩
  · rw [returned r old _ ⟨i.val, by omega⟩]
    simp [caught, i.isLt, word]
  · rw [returned r old _ ⟨8 + i.val, by omega⟩]
    simp [caught, show 8 + i.val < 24 by omega, show ¬(8 + i.val < 8) by omega]
  · rw [returned]
    simp [caught, show ¬i.val < 8 by omega, show ¬i.val < 24 by omega]

/-- Meaning of the two result writes after the drop of the previous
JobResult. A failed drop still stores the replacement before entering
the AbortIfPanic cleanup. It never signals successful completion. -/
inductive Action where
  | unwindGuard
  | cannotUnwind
  | cleanup (job : Image)
  | signal (job : Image)

def replace (r : Route) (old value : Image) (dropReturned : Bool) : Action :=
  if dropReturned then .signal (write r old value) else .cleanup (write r old value)

/-- An exception from the verifier and a missing WORKER_THREAD_STATE
both enter catch_unwind. None on the cleanup edge reaches panic_cannot_unwind.
The input job image has already had its closure pointer cleared. -/
def execute (r : Route) (fields : List Nat) (worker dst : Nat) (old : Image)
    (verify : Inputs → Option Image) (cleanup : Option Image) (dropReturned : Bool) : Action :=
  match read r fields with
  | none => .unwindGuard
  | some f =>
    if f.data = 0 then .unwindGuard else
    match (invoke r fields worker dst).bind verify with
    | some result => replace r old result dropReturned
    | none =>
      match cleanup with
      | none => .cannotUnwind
      | some pair => replace r old (caught pair) dropReturned

theorem resultPath (r : Route) (m : Load) (a : Inputs) (out worker dst : Nat)
    (old value : Image) (verify : Inputs → Option Image) (cleanup : Option Image)
    (live : a.data ≠ 0) (present : worker ≠ 0)
    (normal : verify {a with expected := dst} = some value) :
    execute r (DeployWorker.enter m a out).fields worker dst old verify cleanup true =
      .signal (write r old value) := by
  have rd : read r (DeployWorker.enter m a out).fields = some a := by cases r <;> rfl
  unfold execute
  rw [rd, workerEntry r m a out worker dst live present]
  simp [normal, live, replace]

theorem caughtPath (r : Route) (m : Load) (a : Inputs) (out worker dst : Nat)
    (old panic : Image) (verify : Inputs → Option Image) (live : a.data ≠ 0)
    (failure : worker = 0 ∨ verify {a with expected := dst} = none) :
    execute r (DeployWorker.enter m a out).fields worker dst old verify (some panic) true =
      .signal (write r old (caught panic)) := by
  have rd : read r (DeployWorker.enter m a out).fields = some a := by cases r <;> rfl
  unfold execute invoke
  rw [rd]
  by_cases present : worker = 0
  · simp [present, live, replace]
  · simp [present, live, failure.resolve_left present, replace]

theorem failedDrop (r : Route) (old value : Image) :
    replace r old value false = .cleanup (write r old value) := rfl

/-- The cross-registry SpinLatch acquires a registry reference only
when the flag at +544 is set. A negative signed old count reaches
llvm.trap before the latch exchange. The exchange publishes 3 at
+528 with acq_rel ordering. Only an old 2 requests a wakeup. -/
inductive Event where
  | lockSet (latch : Nat)
  | retain
  | trap
  | exchange (offset newValue : Nat)
  | notify (registry worker : Nat)
  | release
  | acquire
  | dropSlow
  | unwindGuard
  | panicInCleanup
  deriving DecidableEq, Repr

structure LatchLayout where
  coldAddress : Nat
  crossRegistry : Nat
  crossState : Nat
  crossIndex : Nat
  crossRetain : Nat
  setValue : Nat
  sleeping : Nat
  registryDelta : Nat

def latchLayout : LatchLayout := ⟨48, 520, 528, 536, 544, 3, 2, 128⟩

structure Observation where
  retained : Bool
  oldStrong : Nat
  oldLatch : Nat
  registry : Nat
  workerIndex : Nat
  notifyFailed : Bool
  releasedStrong : Nat
  dropFailed : Bool

/-- Pre-exchange reads. The retaining path reloads the registry Arc
after the atomic increment. The observation supplies the stable pointer. -/
def observe (m heap : Load) (oldStrong oldLatch releasedStrong : Nat)
    (notifyFailed dropFailed : Bool) : Observation :=
  ⟨decide (m latchLayout.crossRetain = 1), oldStrong, oldLatch,
    heap (m latchLayout.crossRegistry), m latchLayout.crossIndex,
    notifyFailed, releasedStrong, dropFailed⟩

def finishRef (o : Observation) (unwinding : Bool) : List Event :=
  let last := if unwinding then [Event.unwindGuard] else []
  if o.retained then
    if o.releasedStrong = 1 then
      [.release, .acquire, .dropSlow] ++
        (if o.dropFailed then [if unwinding then .panicInCleanup else .unwindGuard] else last)
    else [.release] ++ last
  else last

def exchange (o : Observation) : List Event :=
  .exchange latchLayout.crossState latchLayout.setValue :: (if o.oldLatch = latchLayout.sleeping then
    .notify (o.registry + latchLayout.registryDelta) o.workerIndex :: finishRef o o.notifyFailed
    else finishRef o false)

def signal (r : Route) (latch : Nat) (o : Observation) : List Event :=
  match r with
  | .cold => [.lockSet latch]
  | .cross =>
    if o.retained then .retain ::
      (if 2^63 ≤ o.oldStrong then [.trap] else exchange o)
    else exchange o

theorem observed (m heap : Load) (strong old released : Nat) (n d : Bool) :
    let o := observe m heap strong old released n d
    (o.registry, o.workerIndex, o.retained) = (heap (m 520), m 536, decide (m 544 = 1)) := rfl

theorem lockLatch (latch : Nat) (o : Observation) :
    signal .cold latch o = [.lockSet latch] := rfl

theorem overflow (latch : Nat) (o : Observation) (clone : o.retained = true)
    (negative : 2^63 ≤ o.oldStrong) :
    signal .cross latch o = [.retain, .trap] := by simp [signal, clone, negative]

theorem wake (latch : Nat) (o : Observation)
    (ok : o.retained = true → o.oldStrong < 2^63) :
    signal .cross latch o =
      (if o.retained then [.retain] else []) ++
      [.exchange 528 3] ++
      (if o.oldLatch = 2 then [.notify (o.registry + 128) o.workerIndex] else []) ++
      finishRef o (decide (o.oldLatch = 2) && o.notifyFailed) := by
  by_cases sleeping : o.oldLatch = 2 <;> cases h : o.retained
  all_goals simp [signal, h, exchange, latchLayout, sleeping]
  all_goals have small := ok h
  all_goals simp
  all_goals exact small

theorem balanced (o : Observation) (unwinding : Bool) (clone : o.retained = true) :
    ∃ tail, finishRef o unwinding = .release :: tail ∧
      (.acquire ∈ tail ↔ o.releasedStrong = 1) := by
  cases unwinding <;> cases h : o.dropFailed <;> by_cases last : o.releasedStrong = 1 <;>
    simp [finishRef, h, clone, last]

#print axioms resultPath
#print axioms caughtPath
#print axioms failedDrop
#print axioms observed
#print axioms lockLatch
#print axioms overflow
#print axioms wake
#print axioms balanced

#print axioms submitted
#print axioms workerEntry
#print axioms consumed
#print axioms expected
#print axioms poolPreserved
#print axioms compare
#print axioms allBytes
#print axioms returned
#print axioms untouched
#print axioms panicBytes
end Fastpq.Security.DeployExecutor
