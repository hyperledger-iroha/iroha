import Std

/-! LockLatch for the non-worker route. Core unit 32 calls the setter
after writing the StackJob result. Rayon Core unit 0 supplies the waiting
loop. The reply list streams the mutex result followed by zero or more
condition-variable results, including spurious wakes. An exhausted list
leaves a pending call. It does not assert that a blocked thread will wake.

TODO: derive the observed calls, guard identity, lock exclusion, wakeup
and memory visibility from the platform mutex and condition variable.
The model records the atomic observations, assumes the calls on the normal
unlock path return, and treats standard-library unwinds as inputs. Byte
addresses are live, aligned as required and do not wrap. -/

-- Rust: crates/iroha_core/src/fastpq/lane/background.rs::pub(super) fn run<T: Send>(
-- Rayon Core 1.13.0 src/latch.rs::LockLatch::wait_and_reset
-- Rayon Core 1.13.0 src/latch.rs::impl Latch for LockLatch
namespace Fastpq.Security.DeployLock
set_option maxHeartbeats 700000
set_option maxRecDepth 4096

structure Layout where
  resultBytes : Nat
  mutexField : Nat
  priorField : Nat
  flag : Nat
  condition : Nat
  poison : Nat
  panicMask : Nat

def layout : Layout := ⟨24,8,16,9,16,8,2^63-1⟩

/-- The operands of the two flag stores and key control-flow edges.
Conditional triples record the source block, true edge and false edge. -/
def written : Bool × Bool := (true,false)
def setEdges : List (Nat × Nat × Nat) :=
  [(1,6,19),(28,38,31),(31,38,35),(35,38,37)]
def waitEdges : List (Nat × Nat × Nat) :=
  [(1,8,21),(21,55,30),(34,39,48),(48,55,34),(55,67,60),(60,67,64),(64,67,66)]

structure Guard where
  mutex : Nat
  panicking : Bool
  deriving DecidableEq

/-- Observations on the final guard drop. The raw native mutex pointer
comes from the atomic load at offset zero of the guard's mutex. -/
structure Release where
  panicCount : Nat
  slowZero : Bool
  raw : Nat

inductive Event where
  | lock (addr : Nat)
  | check (addr : Nat) (flag : Bool)
  | store (addr : Nat) (flag : Bool)
  | wait (condition : Nat) (guard : Guard)
  | notifyAll (condition : Nat)
  | loadPanic
  | slowCheck
  | poison (addr : Nat)
  | loadNative (addr : Nat)
  | unlock (raw : Nat)
  | unwrapFailed
  | dropError (g : Guard)
  | dropGuard (g : Guard)
  | panicInCleanup
  deriving DecidableEq

inductive Exit where
  | normal (g : Guard)
  | pending
  | unwind
  | abort
  deriving DecidableEq

/-- An ok guard carries the Boolean observed while holding it. The
setter overwrites the value without first inspecting it. -/
inductive Reply where
  | ok (g : Guard) (value : Bool)
  | poisoned (g : Guard) (dropUnwinds : Bool)
  | unwound
  deriving DecidableEq

structure Trace where
  events : List Event
  exit : Exit
  unused : List Reply

def prepend (head : List Event) (t : Trace) : Trace :=
  {t with events := head ++ t.events}

def poisonCheck (g : Guard) (r : Release) : List Event :=
  if g.panicking then [] else
    .loadPanic :: (if r.panicCount &&& layout.panicMask = 0 then []
      else .slowCheck :: (if r.slowZero then [] else [.poison (g.mutex + layout.poison)]))

def release (g : Guard) (r : Release) : List Event :=
  poisonCheck g r ++ [.loadNative g.mutex, .unlock r.raw]

theorem poisonedExactly (g : Guard) (r : Release) :
    Event.poison (g.mutex+8) ∈ release g r ↔
      g.panicking = false ∧ r.panicCount &&& (2^63-1) ≠ 0 ∧ r.slowZero = false := by
  cases h : g.panicking <;> cases v : r.slowZero <;>
    by_cases n : r.panicCount &&& (2^63-1) = 0 <;>
      simp [release, poisonCheck, layout, h, v, n]

def exceptional (actions : List Event) (second : Bool) (unused : List Reply) : Trace :=
  if second then ⟨actions ++ [.panicInCleanup], .abort, unused⟩
  else ⟨actions, .unwind, unused⟩

def set (latch : Nat) (reply : Reply) (notifyFailed dropFailed : Bool) (r : Release) : Trace :=
  prepend [.lock latch] (match reply with
    | .unwound => ⟨[],.unwind,[]⟩
    | .poisoned g second => exceptional [.unwrapFailed,.dropError g] second []
    | .ok g _ =>
      prepend [.store (g.mutex+layout.flag) written.1,.notifyAll (latch+layout.condition)]
        (if notifyFailed then exceptional [.dropGuard g] dropFailed []
         else ⟨release g r,.normal g,[]⟩))

theorem setter (latch : Nat) (g : Guard) (old failed : Bool) (r : Release) :
    set latch (.ok g old) false failed r =
      ⟨[.lock latch,.store (g.mutex+9) true,.notifyAll (latch+16)] ++
       poisonCheck g r ++ [.loadNative g.mutex,.unlock r.raw],.normal g,[]⟩ := rfl

theorem notificationFailure (latch : Nat) (g : Guard) (old second : Bool) (r : Release) :
    set latch (.ok g old) true second r =
      ⟨[.lock latch,.store (g.mutex+9) true,.notifyAll (latch+16),.dropGuard g] ++
        (if second then [.panicInCleanup] else []),
        if second then .abort else .unwind,[]⟩ := by cases second <;> rfl

theorem setNormal (latch : Nat) (reply : Reply) (failed second : Bool) (r : Release) (g : Guard) :
    (set latch reply failed second r).exit = .normal g ↔
      failed = false ∧ ∃ old, reply = .ok g old := by
  cases reply <;> cases failed <;> cases second <;> simp [set, prepend, exceptional]
  all_goals split <;> simp

/-- Blocks 21 and 48 check the flag in the *returned* guard. In block
34 the previous guard is passed to wait. On return the PHI pair in 55
selects either the initial guard or the most recent reacquired guard. -/
def observe (latch : Nat) (r : Release) : List Reply → Trace
  | [] => ⟨[],.pending,[]⟩
  | .unwound :: tail => ⟨[],.unwind,tail⟩
  | .poisoned g second :: tail => exceptional [.unwrapFailed,.dropError g] second tail
  | .ok g false :: tail =>
    prepend [.check (g.mutex+layout.flag) false,.wait (latch+layout.condition) g]
      (observe latch r tail)
  | .ok g true :: tail =>
    ⟨[.check (g.mutex+layout.flag) true,.store (g.mutex+layout.flag) written.2] ++
      release g r,.normal g,tail⟩

def waitReset (latch : Nat) (r : Release) (xs : List Reply) : Trace :=
  prepend [.lock latch] (observe latch r xs)

def misses (prior : List Guard) := prior.map (fun g => Reply.ok g false)
def waits (latch : Nat) (prior : List Guard) :=
  prior.flatMap (fun g => [Event.check (g.mutex+9) false,.wait (latch+16) g])

theorem skipped (latch : Nat) (r : Release) (prior : List Guard) (tail : List Reply) :
    observe latch r (misses prior ++ tail) =
      prepend (waits latch prior) (observe latch r tail) := by
  induction prior with
  | nil => rfl
  | cons g prior ih =>
    change observe latch r (.ok g false :: (misses prior ++ tail)) = _
    rw [observe, ih]
    simp [prepend, waits, layout]

theorem spurious (latch : Nat) (r : Release) (prior : List Guard) :
    waitReset latch r (misses prior) =
      ⟨.lock latch :: waits latch prior,.pending,[]⟩ := by
  have h := skipped latch r prior []
  rw [List.append_nil] at h
  simp [waitReset,h,observe,prepend]

theorem completed (latch : Nat) (r : Release) (prior : List Guard) (g : Guard)
    (tail : List Reply) :
    waitReset latch r (misses prior ++ .ok g true :: tail) =
      ⟨.lock latch :: (waits latch prior ++
        [.check (g.mutex+9) true,.store (g.mutex+9) false] ++
        poisonCheck g r ++ [.loadNative g.mutex,.unlock r.raw]), .normal g,tail⟩ := by
  rw [waitReset, skipped, observe]
  simp [prepend,layout,written,release]

theorem normal (latch : Nat) (r : Release) (xs : List Reply) (g : Guard) :
    (waitReset latch r xs).exit = .normal g ↔
      ∃ prior tail, xs = misses prior ++ .ok g true :: tail := by
  constructor
  · change (observe latch r xs).exit = .normal g → _
    induction xs with
    | nil => simp [observe]
    | cons sample xs ih =>
      cases sample with
      | unwound => simp [observe]
      | poisoned q fail => cases fail <;> simp [observe, exceptional]
      | ok q seen =>
        cases seen with
        | false =>
          intro success
          obtain ⟨prior,tail,h⟩ := ih success
          exact ⟨q :: prior,tail,by rw [h]; rfl⟩
        | true =>
          intro success
          have eq : q = g := Exit.normal.inj success
          exact ⟨[],xs,by subst q; rfl⟩
  · rintro ⟨prior,tail,rfl⟩
    rw [completed]

/-- A poisoned reacquisition drops the error guard. No reset follows. -/
theorem waitPoison (latch : Nat) (r : Release) (prior : List Guard) (g : Guard)
    (second : Bool) (tail : List Reply) :
    waitReset latch r (misses prior ++ .poisoned g second :: tail) =
      ⟨.lock latch :: (waits latch prior ++ [.unwrapFailed,.dropError g] ++
        if second then [.panicInCleanup] else []),
        if second then .abort else .unwind,tail⟩ := by
  rw [waitReset, skipped, observe]
  cases second <;> simp [prepend,exceptional]

/-- Sequential projection for the latch byte. Only the explicitly
marked flag stores update it. Poison and system mutex state do not alias
the flag. Intervals between reads can contain operations by other threads. -/
def evolve (address : Nat) (initial : Bool) (actions : List Event) : Bool :=
  actions.foldl (fun state action =>
    match action with
    | .store a bit => if a = address then bit else state
    | _ => state) initial

theorem append (address : Nat) (initial : Bool) (xs ys : List Event) :
    evolve address initial (xs ++ ys) = evolve address (evolve address initial xs) ys :=
  List.foldl_append

theorem neutral (address : Nat) (initial : Bool) (g : Guard) (r : Release) :
    evolve address initial (poisonCheck g r) = initial := by
  unfold poisonCheck
  split
  · rfl
  · split
    · rfl
    · split <;> rfl

theorem setWrites (latch : Nat) (g : Guard) (old failed second : Bool) (r : Release)
    (initial : Bool) :
    evolve (g.mutex+9) initial (set latch (.ok g old) failed second r).events = true := by
  cases failed with
  | false =>
    rw [setter]
    simp only [append,neutral]
    simp [evolve]
  | true =>
    rw [notificationFailure]
    cases second <;> simp [evolve]

theorem resetWrites (latch : Nat) (r : Release) (xs : List Reply) (g : Guard) (initial : Bool)
    (ok : (waitReset latch r xs).exit = .normal g) :
    evolve (g.mutex+9) initial (waitReset latch r xs).events = false := by
  obtain ⟨prior,tail,rfl⟩ := (normal latch r xs g).mp ok
  rw [completed]
  change evolve _ initial ([.lock latch] ++
    (waits latch prior ++ [.check (g.mutex+9) true,.store (g.mutex+9) false] ++
      poisonCheck g r ++ [.loadNative g.mutex,.unlock r.raw])) = _
  simp only [append, neutral]
  simp [evolve]

theorem priorWrite (address : Nat) (xs : List Event)
    (raised : evolve address false xs = true) : Event.store address true ∈ xs := by
  induction xs with
  | nil => contradiction
  | cons event tail ih =>
    cases event with
    | store a b =>
      by_cases same : a = address
      · subst a
        cases b with
        | false => exact List.mem_cons_of_mem _ (ih (by simpa [evolve] using raised))
        | true => exact List.mem_cons_self
      · exact List.mem_cons_of_mem _ (ih (by simpa [evolve, same] using raised))
    | _ => exact List.mem_cons_of_mem _ (ih raised)

/-- On a serialized successful acquisition or reacquisition, the guard
is for this latch. The list starts immediately after initialization or
the previous reset. Later intervals start after the preceding false read.
The interleaving is an input, not a statement about platform fairness. -/
structure Interval where
  before : List Event
  panicking : Bool

def samples (latch : Nat) (initial : Bool) : List Interval → List Reply
  | [] => []
  | x :: tail =>
    let flag := evolve (latch+layout.flag) initial x.before
    .ok ⟨latch,x.panicking⟩ flag :: samples latch flag tail

/-- A successful reset from an initially clear latch has a same-address
write of true between the final pair of observations (or before the very
first read). The remaining intervals have not yet been consumed. -/
theorem signalled (latch : Nat) (r : Release) (xs : List Interval) (g : Guard)
    (ok : (waitReset latch r (samples latch false xs)).exit = .normal g) :
    ∃ prior last tail, xs = prior ++ last :: tail ∧
      Event.store (latch+9) true ∈ last.before ∧
      g = ⟨latch,last.panicking⟩ ∧
      (waitReset latch r (samples latch false xs)).unused = samples latch true tail := by
  induction xs with
  | nil => contradiction
  | cons head tail ih =>
    cases h : evolve (latch+layout.flag) false head.before with
    | false =>
      rw [samples, h] at ok ⊢
      obtain ⟨p,x,t,eq,stored,guard,unused⟩ := ih ok
      exact ⟨head :: p,x,t,by rw [eq]; rfl,stored,guard,unused⟩
    | true =>
      rw [samples, h] at ok ⊢
      exact ⟨[],head,tail,rfl,priorWrite _ head.before h,(Exit.normal.inj ok).symm,rfl⟩

/-- Independently check the control-flow claim on the complete projected
graphs, including invoke cleanup edges and any number of loop iterations.
A branch triple contributes both edges. An invoke contributes its normal
and unwind edges. The path keeps the most recent edge at the front. -/
abbrev Edge := Nat × Nat

def expand (pairs : List (Nat × Nat × Nat)) : List Edge :=
  pairs.flatMap fun (pc,yes,no) => [(pc,yes),(pc,no)]

def setOther : List Edge :=
  [(6,14),(6,12),(12,17),(12,15),(19,28),(19,26),(26,17),(26,40),(37,38)]
def waitOther : List Edge :=
  [(8,16),(8,14),(14,19),(14,17),(30,34),(39,45),(39,43),(43,19),(43,46),(66,67)]

def setGraph := expand setEdges ++ setOther
def waitGraph := expand waitEdges ++ waitOther

inductive Path (edges : List Edge) : Nat → List Edge → Prop where
  | start : Path edges 1 []
  | step {pc next history} : Path edges pc history → (pc,next) ∈ edges →
      Path edges next ((pc,next) :: history)

def covered (edges : List Edge) (region : List Nat) (entry : List Edge) :=
  edges.all (fun e => decide (e.2 ∈ region → e.1 ∈ region ∨ e ∈ entry))

theorem necessary {edges entry : List Edge} {region : List Nat} {pc : Nat} {history : List Edge}
    (outside : 1 ∉ region) (valid : covered edges region entry = true)
    (path : Path edges pc history) (inside : pc ∈ region) :
    ∃ e, e ∈ history ∧ e ∈ entry := by
  induction path with
  | start => contradiction
  | @step pc next history before edge ih =>
    have ok : next ∈ region → pc ∈ region ∨ (pc,next) ∈ entry :=
      of_decide_eq_true (List.all_eq_true.mp valid _ edge)
    rcases ok inside with prior | gate
    · obtain ⟨e,h,hit⟩ := ih prior
      exact ⟨e,List.mem_cons_of_mem _ h,hit⟩
    · exact ⟨(pc,next),List.mem_cons_self,gate⟩

theorem setReturn {history : List Edge} (path : Path setGraph 38 history) :
    (1,19) ∈ history ∧ (19,28) ∈ history := by
  obtain ⟨x,hx,bx⟩ := necessary (region := [19,28,31,35,37,38]) (entry := [(1,19)])
    (by decide) (by decide) path (by decide)
  obtain ⟨y,hy,by'⟩ := necessary (region := [28,31,35,37,38]) (entry := [(19,28)])
    (by decide) (by decide) path (by decide)
  simp only [List.mem_singleton] at bx by'
  exact ⟨bx ▸ hx,by' ▸ hy⟩

theorem waitReturn {history : List Edge} (path : Path waitGraph 67 history) :
    (21,55) ∈ history ∨ (48,55) ∈ history := by
  obtain ⟨x,hx,bx⟩ := necessary (region := [55,60,64,66,67]) (entry := [(21,55),(48,55)])
    (by decide) (by decide) path (by decide)
  simp only [List.mem_cons, List.not_mem_nil, or_false] at bx
  rcases bx with rfl|rfl
  · exact .inl hx
  · exact .inr hx

#print axioms poisonedExactly
#print axioms setter
#print axioms notificationFailure
#print axioms setNormal
#print axioms skipped
#print axioms spurious
#print axioms completed
#print axioms normal
#print axioms waitPoison
#print axioms append
#print axioms neutral
#print axioms setWrites
#print axioms resetWrites
#print axioms priorWrite
#print axioms signalled
#print axioms necessary
#print axioms setReturn
#print axioms waitReturn
end Fastpq.Security.DeployLock
