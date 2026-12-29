import FastpqDeployScope

/-! Composition for the deploy ordinary-effect verifier at e3ab3bf1dc1a.

The input is the caller's memory and six argument words. Entry is defined
by the refund-route comparison and actual success branch of the constructor
model. The constructor and the layer snapshot may read different TLS values.
At the inlined verifier we quantify over paths of the projected unit 07 CFG.
The postconditions concern both caller-visible bytes and resource effects.

TODO: connect the closure's decision and its paths to the full Norito decoder
and AIR verifier. Establish the memory, key lifetime, concurrent count, ABI
and machine-code hypotheses from the linked node. -/

-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/norito/src/core.rs::pub fn with_decode_limits_scope
-- Rust: crates/norito/src/core/budget_scope.rs::pub(super) fn with_layers<R>(
namespace Fastpq.Security.DeployDecode
open DeployResult (Image)
open DeployContext (Words read64)
open DeployScope (Exit Trace ExceptionPair)
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

structure Inputs where
  mem : DeployPool.Load
  bytes : Image
  args : DeployPool.Inputs
  old : Image
  fresh : Image
  tls : Words
  ptr : Nat
  observer : Option Words
  panic : DeployContext.PanicFlow

structure Started where
  call : DeployPool.Call
  localBytes : Image
  arc : Image
  observed : Words

def limits (c : DeployPool.Call) : Image :=
  fun i => if h : i < 40 then c.policy ⟨i,h⟩ else none

/-- A mismatch never calls the constructor. A failed constructor never
invokes with_layers. Retain the initialized counter bytes separately. -/
def start (a : Inputs) : Option Started := do
  let c ← DeployPool.enter a.mem a.bytes a.args
  match DeployContext.run a.old (limits c) a.fresh a.tls a.ptr a.observer a.panic with
  | .returned obj arc w => some ⟨c,obj,arc,w⟩
  | _ => none

theorem mismatch (a : Inputs)
    (diff : DeployPool.pool a.mem a.args.reservation ≠ DeployPool.pool a.mem a.args.budget) :
    start a = none := by
  have no := (DeployPool.foreign a.mem a.bytes a.old a.args (fun _ => a.old) diff).1
  simp [start, no]

theorem noAllocation (a : Inputs) (null : a.ptr = 0) : start a = none := by
  unfold start
  cases DeployPool.enter a.mem a.bytes a.args with
  | none => rfl
  | some c => simp [null, (DeployContext.refused ..).2]

structure Layout (a : Inputs) (s : Started) : Prop where
  funded : DeployPool.pool a.mem a.args.reservation = DeployPool.pool a.mem a.args.budget
  fields : s.call.fields = [a.args.data, a.args.count, a.args.limits,
    a.mem a.args.expected, a.args.expected+8, a.args.budget, a.args.reservation]
  copied : ∀ i, i < 40 → s.localBytes (16+i) = a.bytes (a.args.limits+224+i)
  live : a.ptr ≠ 0
  tag : read64 s.localBytes 0 = 0
  pointer : read64 s.localBytes 8 = a.ptr
  base : read64 s.localBytes 56 = a.tls 48
  depth : read64 s.localBytes 64 = a.tls 48
  counters : ∃ w, a.observer = some w ∧ w 0 = 0 ∧ s.observed 0 = 0 ∧
    read64 s.arc 0 = (if DeployContext.takesReference w then 2 else 1) ∧
    read64 s.arc 8 = 1 ∧ ∀ i, i < 24 → s.arc (16+i) = some 0

theorem entered (a : Inputs) (s : Started) (hp : a.ptr < 2^64) (hd : a.tls 48 < 2^64)
    (ok : start a = some s) : Layout a s := by
  have eq : DeployPool.pool a.mem a.args.reservation = DeployPool.pool a.mem a.args.budget := by
    apply Classical.byContradiction
    intro h
    rw [mismatch a h] at ok
    contradiction
  let c : DeployPool.Call := ⟨fun i => a.bytes (a.args.limits+224+i.val),
    [a.args.data,a.args.count,a.args.limits,a.mem a.args.expected,a.args.expected+8,
      a.args.budget,a.args.reservation]⟩
  have call : DeployPool.enter a.mem a.bytes a.args = some c :=
    (DeployPool.funded a.mem a.bytes a.old a.args (fun _ => a.old) eq).1
  unfold start at ok
  rw [call] at ok
  simp [Option.bind] at ok
  cases h : DeployContext.run a.old (limits c) a.fresh a.tls a.ptr a.observer a.panic with
  | returned obj arc w =>
    rw [h] at ok
    cases ok
    obtain ⟨live, rfl, counters⟩ := DeployContext.onReturn _ _ _ _ _ _ _ _ _ _ hp h
    refine ⟨eq, rfl, ?_, live, DeployContext.tag .., DeployContext.pointer _ _ _ _ hp,
      DeployContext.baseDepth _ _ _ _ hd, DeployContext.scopeDepth _ _ _ _ hd, counters⟩
    intro i hi
    apply (DeployContext.limitBytes _ _ _ _ i hi).trans
    simp [limits, hi, c]
  | _ => rw [h] at ok; contradiction

/-- Strong and weak observations are taken at release, independently of
the values at allocation. These arguments do not assert sole ownership. -/
def frame (s : Started) (ctx strong weak : Nat) (panic : Option ExceptionPair) :
    DeployScope.Frame := ⟨ctx, read64 s.localBytes, strong, weak, panic⟩

def caller (old : Image) (t : Trace) : Option Image :=
  match t.outcome with
  | .returned bytes => some ((DeployResult.run old bytes).2 0)
  | _ => none

/-- The reached result buffer in unit 07 feeds the very same nested
return slot read in unit 06. Both header tests fit inside that buffer. -/
theorem published (a : Inputs) (s : Started) (hp : a.ptr < 2^64) (hd : a.tls 48 < 2^64)
    (ok : start a = some s) (ctx strong weak node : Nat) (panic : Option ExceptionPair)
    (saved after : Words) (old slot value : Image) (layers : Nat → Nat → Exit)
    (path : DeployLayers.Reach saved node (a.tls 48) 355 after)
    (output : layers 1 (a.tls 48) = .returned (DeployLayers.publish slot value)) :
    let t := DeployScope.run (frame s ctx strong weak panic) layers
    after 56 = saved 56 ∧ after 48 = saved 48 ∧
    t.blocks = DeployScope.normalBlocks strong ∧
    t.events = DeployRelease.normal ctx 0 a.ptr strong weak ∧
    ∃ out, caller old t = some out ∧ (∀ i, i < 10 → out i = value i) ∧
      (DeployResult.defined out ↔ DeployResult.defined value) := by
  have layout := entered a s hp hd ok
  have h := DeployScope.returns (frame s ctx strong weak panic) layers
    (DeployLayers.publish slot value) layout.tag (by simp only [frame, layout.depth, output])
  simp only [frame, layout.pointer] at h
  intro t
  have tls := DeployLayers.exits path (.inl rfl)
  unfold t frame
  rw [h]
  refine ⟨tls.1, tls.2, rfl, rfl, _, rfl, ?_, ?_⟩
  · intro i hi
    apply (DeployResult.header old _ i hi).trans
    simp [DeployLayers.publish, show i < 472 by omega]
  · apply (DeployResult.preserved old _).2.2.trans
    have first (i : Nat) (hi : i < 10) : DeployLayers.publish slot value i = value i :=
      by simp [DeployLayers.publish, show i < 472 by omega]
    have tag : DeployResult.ones (DeployLayers.publish slot value) 0 8 ↔
        DeployResult.ones value 0 8 := by
      apply forall_congr'
      intro i
      rw [first (0 + i.val) (by omega)]
    unfold DeployResult.defined
    rw [tag, first 7 (by decide)]
    constructor <;> rintro ⟨ok, bound, rest⟩
    · refine ⟨fun i h => ?_, bound, fun v i l h => ?_⟩
      · rw [← first i (by omega)]; exact ok i h
      · rw [← first i h]; exact rest v i l h
    · refine ⟨fun i h => ?_, bound, fun v i l h => ?_⟩
      · rw [first i (by omega)]; exact ok i h
      · rw [first i h]; exact rest v i l h

theorem unwound (a : Inputs) (s : Started) (hp : a.ptr < 2^64) (hd : a.tls 48 < 2^64)
    (ok : start a = some s) (ctx strong weak node : Nat) (panic : Option ExceptionPair)
    (saved after : Words) (old : Image) (layers : Nat → Nat → Exit) (fault : ExceptionPair)
    (path : DeployLayers.Reach saved node (a.tls 48) 360 after)
    (output : layers 1 (a.tls 48) = .raised fault) :
    let t := DeployScope.run (frame s ctx strong weak panic) layers
    after 56 = saved 56 ∧ after 48 = saved 48 ∧
    t.blocks = [3,7,22] ∧ t.events = DeployRelease.normal ctx 0 a.ptr strong weak ∧
    t.outcome = .raised fault ∧ caller old t = none := by
  have layout := entered a s hp hd ok
  have h := DeployScope.resumes (frame s ctx strong weak panic) layers fault
    layout.tag (by simp only [frame, layout.depth, output])
  simp only [frame, layout.pointer] at h
  intro t
  have tls := DeployLayers.exits path (.inr rfl)
  unfold t frame
  rw [h]
  exact ⟨tls.1, tls.2, rfl, rfl, rfl, rfl⟩

/-- Exact conditions for reaching the layer call. Pool identity alone
is insufficient. A missing key or a borrowed observer takes the panic path. -/
theorem starts (a : Inputs) (hp : a.ptr < 2^64) (hd : a.tls 48 < 2^64) :
    (∃ s, start a = some s) ↔
    DeployPool.pool a.mem a.args.reservation = DeployPool.pool a.mem a.args.budget ∧
      a.ptr ≠ 0 ∧ ∃ w, a.observer = some w ∧ w 0 = 0 := by
  constructor
  · rintro ⟨s, ok⟩
    have x := entered a s hp hd ok
    obtain ⟨w, obs, free, _⟩ := x.counters
    exact ⟨x.funded, x.live, w, obs, free⟩
  · rintro ⟨funded, live, w, obs, free⟩
    have h := (DeployPool.funded a.mem a.bytes a.old a.args (fun _ => a.old) funded).1
    unfold start
    rw [h]
    simp [Option.bind, obs, DeployContext.normal _ _ _ _ _ _ _ live hp free]

/-- Recover an arbitrary eight-byte window of the policy directly from
the caller's address space. The caller supplies defined policy words for the numeric checks. -/
theorem originalWord (a : Inputs) (s : Started) (layout : Layout a s)
    (i : Nat) (h : i + 8 ≤ 40) :
    read64 s.localBytes (16+i) = read64 a.bytes (a.args.limits+224+i) := by
  suffices all : ∀ k j, j + k ≤ 40 →
      DeployContext.read s.localBytes (16+j) k =
      DeployContext.read a.bytes (a.args.limits+224+j) k from all 8 i h
  intro k
  induction k with
  | zero => intros; rfl
  | succ k ih =>
    intro j hj
    rw [DeployContext.read, DeployContext.read, layout.copied j (by omega),
        Nat.add_assoc 16 j 1, Nat.add_assoc (a.args.limits+224) j 1, ih (j+1) (by omega)]

/-- Unit 07 uses the sequence, field, and nesting words at policy offsets
0, 8, and 32. The nesting bound is relative to the captured depth. This
is the cached limit check, before the exact cumulative counter walk. -/
theorem summary (a : Inputs) (s : Started) (hp : a.ptr < 2^64) (hd : a.tls 48 < 2^64)
    (ok : start a = some s) (parent : Words) (field sequence depth : Nat)
    (bound : depth ≤ DeployLayers.maximum) :
    DeployLayers.admits (DeployLayers.tighten parent (read64 s.localBytes))
        field sequence depth ↔
    DeployLayers.admits parent field sequence depth ∧
      field ≤ read64 a.bytes (a.args.limits+232) ∧
      sequence ≤ read64 a.bytes (a.args.limits+224) ∧
      depth - a.tls 48 ≤ read64 a.bytes (a.args.limits+256) := by
  have layout := entered a s hp hd ok
  have eq := DeployLayers.exactLimits parent (read64 s.localBytes) field sequence depth bound
  have fieldWord : read64 s.localBytes 24 = read64 a.bytes (a.args.limits+232) :=
    originalWord a s layout 8 (by decide)
  have countWord : read64 s.localBytes 16 = read64 a.bytes (a.args.limits+224) :=
    originalWord a s layout 0 (by decide)
  have nestWord : read64 s.localBytes 48 = read64 a.bytes (a.args.limits+256) :=
    originalWord a s layout 32 (by decide)
  rw [eq, fieldWord, countWord, layout.base, nestWord]

/-- Block 56 sends the decoder error through block 60, then through the
guard and out of unit 07. Other results continue in the inlined verifier.
Keep the continuation arbitrary rather than assign a verdict to those bytes. -/
def afterDecode (scratch decoded : Image) (continueWith : Exit) : Exit :=
  match DeployLayers.errorRoute scratch decoded with
  | some result => .returned result
  | none => continueWith

theorem rejectedBytes (a : Inputs) (s : Started) (hp : a.ptr < 2^64) (hd : a.tls 48 < 2^64)
    (ok : start a = some s) (ctx strong weak : Nat) (panic : Option ExceptionPair)
    (old scratch decoded : Image) (rest : Exit) (bad : DeployResult.ones decoded 0 8) :
    let t := DeployScope.run (frame s ctx strong weak panic)
      (fun _ _ => afterDecode scratch decoded rest)
    t.events = DeployRelease.normal ctx 0 a.ptr strong weak ∧
    ∃ out, caller old t = some out ∧
      ∀ i, out i = if i < 10 then some 255 else if i < 16 then none else
        if i < 112 then decoded (i-8) else old i := by
  have layout := entered a s hp hd ok
  obtain ⟨result, route, _, bytes⟩ := DeployLayers.errorCaller old scratch decoded bad
  have h := DeployScope.returns (frame s ctx strong weak panic)
    (fun _ _ => afterDecode scratch decoded rest) result layout.tag (by simp [afterDecode, route])
  intro t
  unfold t
  rw [h]
  exact ⟨by simp only [frame, layout.pointer], _, rfl, bytes⟩

/-- If neither atomic count changes between construction and the owner's
release, an observer that retained the family keeps the allocation alive.
The general release theorem permits distinct concurrent observations. -/
theorem unchangedCounts (a : Inputs) (s : Started) (ctx : Nat) (w : Words)
    (hp : a.ptr < 2^64 - 1) (hd : a.tls 48 < 2^64) (ok : start a = some s)
    (obs : a.observer = some w) :
    DeployRelease.freeCalls
        (DeployRelease.normal ctx 0 a.ptr (read64 s.arc 0) (read64 s.arc 8)) =
      if DeployContext.takesReference w then [] else [(a.ptr,40,8)] := by
  have layout := entered a s (by omega) hd ok
  obtain ⟨other, eq, _, _, strong, weak, _⟩ := layout.counters
  rw [obs] at eq
  cases eq
  rw [DeployRelease.allocator, strong, weak]
  cases keep : DeployContext.takesReference w <;> simp [Nat.ne_of_lt hp]

#print axioms starts
#print axioms originalWord
#print axioms summary
#print axioms rejectedBytes
#print axioms unchangedCounts
#print axioms mismatch
#print axioms noAllocation
#print axioms entered
#print axioms published
#print axioms unwound
end Fastpq.Security.DeployDecode
