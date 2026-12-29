import Std

/-! Rayon Core 1.13.0, deploy code generation unit 1. The control
projection includes every branch, switch arm, invoke continuation and
exceptional successor in WorkerThread::wait_until_cold. A probe is
specifically the acquire load of the latch through argument %1. The
sequentially consistent operations on the idle counter are separate.

A finite path ending at the sole ret void must have observed SET via
an acquire load. Any earlier probes missed SET. Job outcomes and branch
choices unrelated to the latch are unrestricted, so the result covers
arbitrarily many loop iterations and gives no progress guarantee.

TODO: derive latch identity and lifetime, reads-from, synchronizes-with
and visibility of the producer's writes in a linked memory model. This
theorem checks the waiting thread's observations only. -/

-- Rust: crates/iroha_core/src/fastpq/lane/background.rs::pub(super) fn run<T: Send>(
-- Rayon Core 1.13.0 src/registry.rs::unsafe fn wait_until_cold(
-- Rayon Core 1.13.0 src/latch.rs::impl CoreLatch
namespace Fastpq.Security.DeployWait

set_option maxHeartbeats 1200000
set_option maxRecDepth 4096

structure Sample where
  address : Nat
  register : Nat
  value : Nat
  deriving Repr, DecidableEq

inductive Guard where
  | plain
  | unwind
  | probe (reg expected : Nat) (hit : Bool)
  deriving Repr, DecidableEq

structure Edge where
  src : Nat
  dst : Nat
  guard : Guard
  deriving Repr, DecidableEq

def edges : List Edge :=
[
    ⟨2, 45, .probe 6 3 true⟩, ⟨2, 8, .probe 6 3 false⟩, ⟨8, 27, .plain⟩,
    ⟨17, 25, .plain⟩, ⟨19, 25, .plain⟩, ⟨21, 25, .plain⟩,
    ⟨23, 25, .plain⟩, ⟨25, 106, .plain⟩, ⟨25, 104, .unwind⟩,
    ⟨27, 29, .plain⟩, ⟨27, 21, .unwind⟩, ⟨29, 32, .plain⟩,
    ⟨29, 46, .plain⟩, ⟨32, 33, .plain⟩, ⟨32, 19, .unwind⟩,
    ⟨33, 35, .plain⟩, ⟨33, 40, .plain⟩, ⟨33, 36, .plain⟩,
    ⟨33, 39, .plain⟩, ⟨36, 40, .plain⟩, ⟨39, 32, .plain⟩,
    ⟨40, 46, .plain⟩, ⟨46, 52, .plain⟩, ⟨46, 50, .plain⟩,
    ⟨50, 59, .plain⟩, ⟨50, 21, .unwind⟩, ⟨52, 95, .probe 57 3 true⟩,
    ⟨52, 62, .probe 57 3 false⟩, ⟨59, 45, .probe 60 3 true⟩, ⟨59, 27, .probe 60 3 false⟩,
    ⟨62, 64, .plain⟩, ⟨62, 17, .unwind⟩, ⟨64, 67, .plain⟩,
    ⟨64, 84, .plain⟩, ⟨67, 74, .plain⟩, ⟨67, 72, .plain⟩,
    ⟨72, 77, .plain⟩, ⟨72, 80, .plain⟩, ⟨74, 75, .plain⟩,
    ⟨74, 17, .unwind⟩, ⟨75, 81, .plain⟩, ⟨77, 79, .plain⟩,
    ⟨77, 17, .unwind⟩, ⟨79, 81, .plain⟩, ⟨79, 17, .unwind⟩,
    ⟨80, 81, .plain⟩, ⟨80, 17, .unwind⟩, ⟨81, 95, .probe 82 3 true⟩,
    ⟨81, 62, .probe 82 3 false⟩, ⟨84, 92, .plain⟩, ⟨84, 21, .unwind⟩,
    ⟨92, 94, .plain⟩, ⟨92, 21, .unwind⟩, ⟨94, 59, .plain⟩,
    ⟨95, 103, .plain⟩, ⟨95, 23, .unwind⟩, ⟨103, 45, .plain⟩]

/-- Only latch comparisons constrain the observed value. Other
decisions are nondeterministic within the edges of the same block. -/
def enabled (value : Nat) : Guard → Prop
  | .probe _ expected hit => (value = expected ↔ hit = true)
  | _ => True

def record (address value : Nat) (history : List Sample) : Guard → List Sample
  | .probe reg _ _ => ⟨address,reg,value⟩ :: history
  | _ => history

/-- Newest samples are first. Each transition uses a fresh observation,
including visits to the same LLVM register on later iterations. -/
inductive Path (address start : Nat) (initial : List Sample) : Nat → List Sample → Prop where
  | here : Path address start initial start initial
  | step {e : Edge} {history : List Sample} (value : Nat)
      (earlier : Path address start initial e.src history)
      (member : e ∈ edges) (guard : enabled value e.guard) :
      Path address start initial e.dst (record address value history e.guard)

abbrev Reach (address : Nat) := Path address 2 []

/-- Blocks 95 and 103 handle accounting and wakeups on the path to
return block 45. Landing pads never rejoin the waiting loop. -/
inductive Phase where
  | waiting | observed | cleanup
  deriving Repr, DecidableEq

def phase (pc : Nat) : Phase :=
  if pc = 45 ∨ pc = 95 ∨ pc = 103 then .observed
  else if pc = 17 ∨ pc = 19 ∨ pc = 21 ∨ pc = 23 ∨ pc = 25 ∨ pc = 104 ∨ pc = 106 then .cleanup
  else .waiting

def consistent : Phase → Phase → Guard → Bool
  | .waiting, .waiting, .plain
  | .observed, .observed, .plain
  | .cleanup, .cleanup, .plain
  | _, .cleanup, .unwind => true
  | .waiting, .observed, .probe reg expected hit =>
    decide ((reg = 6 ∨ reg = 57 ∨ reg = 60 ∨ reg = 82) ∧ expected = 3 ∧ hit = true)
  | .waiting, .waiting, .probe reg expected hit =>
    decide ((reg = 6 ∨ reg = 57 ∨ reg = 60 ∨ reg = 82) ∧ expected = 3 ∧ hit = false)
  | _, _, _ => false

def valid (e : Edge) := consistent (phase e.src) (phase e.dst) e.guard

theorem graph : edges.all valid = true := rfl

private theorem both {a b : Bool} (h : (a && b) = true) : a = true ∧ b = true := by
  cases a <;> cases b <;> first | exact ⟨rfl,rfl⟩ | cases h

private theorem checked {e : Edge} {es : List Edge} (member : e ∈ es)
    (ok : es.all valid = true) : valid e = true := by
  induction member with
  | head => exact (both ok).1
  | tail _ _ ih => exact ih (both ok).2

def Misses (address : Nat) : List Sample → Prop
  | [] => True
  | s :: rest => s.address = address ∧ s.register ∈ [6,57,60,82] ∧
      s.value ≠ 3 ∧ Misses address rest

def Invariant (address : Nat) (history : List Sample) : Phase → Prop
  | .waiting => Misses address history
  | .observed => ∃ reg rest, reg ∈ [6,57,60,82] ∧
      history = ⟨address,reg,3⟩ :: rest ∧ Misses address rest
  | .cleanup => True

private theorem site {reg : Nat} (h : reg = 6 ∨ reg = 57 ∨ reg = 60 ∨ reg = 82) :
    reg ∈ [6,57,60,82] := by
  rcases h with rfl | rfl | rfl | rfl
  · exact .head _
  · exact .tail _ (.head _)
  · exact .tail _ (.tail _ (.head _))
  · exact .tail _ (.tail _ (.tail _ (.head _)))

private theorem transfer (address value : Nat) (history : List Sample)
    (src dst : Phase) (g : Guard)
    (before : Invariant address history src)
    (edge : consistent src dst g = true) (test : enabled value g) :
    Invariant address (record address value history g) dst := by
  cases g with
  | plain => cases src <;> cases dst <;> first | exact before | contradiction
  | unwind => cases src <;> cases dst <;> first | exact True.intro | contradiction
  | probe reg expected hit =>
    cases src <;> cases dst <;> try contradiction
    · obtain ⟨known,rfl,rfl⟩ := of_decide_eq_true edge
      exact ⟨rfl,site known,fun h => Bool.false_ne_true (test.mp h),before⟩
    · obtain ⟨known,rfl,rfl⟩ := of_decide_eq_true edge
      have good : value = 3 := test.mpr rfl
      cases good
      exact ⟨reg,history,site known,rfl,before⟩

theorem invariant {address pc : Nat} {history : List Sample}
    (path : Reach address pc history) : Invariant address history (phase pc) := by
  induction path with
  | here => exact True.intro
  | @step e h value _ member test ih =>
    exact transfer address value h _ _ e.guard ih (checked member graph) test

theorem firstSet {address : Nat} {history : List Sample}
    (path : Reach address 45 history) :
    ∃ reg rest, reg ∈ [6,57,60,82] ∧
      history = ⟨address,reg,3⟩ :: rest ∧ Misses address rest :=
  invariant path

theorem returned {address : Nat} {history : List Sample}
    (path : Reach address 45 history) :
    ∃ reg rest, reg ∈ [6,57,60,82] ∧ history = ⟨address,reg,3⟩ :: rest := by
  obtain ⟨reg,rest,site,eq,_⟩ := firstSet path
  exact ⟨reg,rest,site,eq⟩

private theorem stays {src dst : Phase} {g : Guard}
    (c : consistent src dst g = true) :
    src = .cleanup ∨ g = .unwind → dst = .cleanup := by
  intro h
  rcases h with rfl | rfl
  · cases dst <;> cases g <;> first | rfl | contradiction
  · cases src <;> cases dst <;> first | rfl | contradiction

theorem afterException {address pc initialPC : Nat} {initial history : List Sample}
    (rest : Path address initialPC initial pc history)
    (landing : phase initialPC = .cleanup) : phase pc = .cleanup := by
  induction rest with
  | here => exact landing
  | step _ _ member _ ih => exact stays (checked member graph) (.inl ih)

theorem noReturnAfterUnwind {address : Nat} {initial history : List Sample}
    {e : Edge} (member : e ∈ edges) (fault : e.guard = .unwind) :
    ¬ Path address e.dst initial 45 history := by
  intro rest
  have landing := stays (checked member graph) (.inr fault)
  have impossible : Phase.observed = Phase.cleanup := afterException rest landing
  contradiction

/-- Witnesses that all four exit probes have paths to the return in
this graph. Nondeterministic work choices here make no assertion about
which schedules the operating system realizes. -/
private theorem advance {address src dst : Nat} {history : List Sample}
    (p : Reach address src history) (member : ⟨src,dst,.plain⟩ ∈ edges) :
    Reach address dst history :=
  .step (e := ⟨src,dst,.plain⟩) 0 p member True.intro

private theorem hit {address src dst reg : Nat} {history : List Sample}
    (p : Reach address src history) (member : ⟨src,dst,.probe reg 3 true⟩ ∈ edges) :
    Reach address dst (⟨address,reg,3⟩ :: history) :=
  .step (e := ⟨src,dst,.probe reg 3 true⟩) 3 p member ⟨fun _ => rfl, fun _ => rfl⟩

private theorem miss {address src dst reg : Nat} {history : List Sample}
    (p : Reach address src history) (member : ⟨src,dst,.probe reg 3 false⟩ ∈ edges) :
    Reach address dst (⟨address,reg,0⟩ :: history) :=
  .step (e := ⟨src,dst,.probe reg 3 false⟩) 0 p member
    ⟨fun h => by contradiction, fun h => by contradiction⟩

theorem immediate (address : Nat) : Reach address 45 [⟨address,6,3⟩] :=
  hit (src := 2) .here (by decide)

private theorem beginSearch (address : Nat) : Reach address 27 [⟨address,6,0⟩] :=
  advance (src := 8) (miss (src := 2) .here (by decide)) (by decide)

private theorem chooseJob {address : Nat} {history : List Sample}
    (p : Reach address 27 history) : Reach address 46 history :=
  advance (src := 29) (advance p (by decide)) (by decide)

private theorem finishJob {address : Nat} {history : List Sample}
    (p : Reach address 27 history) : Reach address 59 history :=
  advance (src := 50) (advance (chooseJob p) (by decide)) (by decide)

/-- Arbitrarily many misses can precede a normal return. This example
uses the branch taking a local job on each loop traversal. -/
theorem afterJobs (address n : Nat) :
    Reach address 45
      (⟨address,60,3⟩ :: (List.replicate n ⟨address,60,0⟩ ++ [⟨address,6,0⟩])) := by
  have loops : Reach address 27
      (List.replicate n ⟨address,60,0⟩ ++ [⟨address,6,0⟩]) := by
    induction n with
    | zero => exact beginSearch address
    | succ _ prev => exact miss (finishJob prev) (by decide)
  exact hit (finishJob loops) (by decide)

private theorem finishIdle {address : Nat} {history : List Sample}
    (p : Reach address 95 history) : Reach address 45 history :=
  advance (src := 103) (advance p (by decide)) (by decide)

private theorem idle (address : Nat) : Reach address 52 [⟨address,6,0⟩] :=
  advance (chooseJob (beginSearch address)) (by decide)

theorem atIdle (address : Nat) :
    Reach address 45 [⟨address,57,3⟩, ⟨address,6,0⟩] :=
  finishIdle (hit (idle address) (by decide))

theorem afterYield (address : Nat) :
    Reach address 45 [⟨address,82,3⟩, ⟨address,57,0⟩, ⟨address,6,0⟩] := by
  have a : Reach address 62 [⟨address,57,0⟩, ⟨address,6,0⟩] :=
    miss (idle address) (by decide)
  have b := advance (dst := 64) a (by decide)
  have c := advance (dst := 67) b (by decide)
  have d := advance (dst := 74) c (by decide)
  have e := advance (dst := 75) d (by decide)
  have f := advance (dst := 81) e (by decide)
  exact finishIdle (hit f (by decide))

#print axioms immediate
#print axioms afterJobs
#print axioms atIdle
#print axioms afterYield

#print axioms graph
#print axioms invariant
#print axioms firstSet
#print axioms returned
#print axioms afterException
#print axioms noReturnAfterUnwind
end Fastpq.Security.DeployWait
