import FastpqDeployPool

/-! The funded verifier enters the monomorphized Norito scope with one layer.
This projection uses the 67 blocks of FASTPQ unit 07 (104 CFG edges), the
Norito control and TLS selectors in units 15 and 00, and the six LocalKey
accessors in unit 06. The inline verifier may change either TLS field or
any other cell before unwinding or returning. A double panic can abort.

TODO: connect disjoint live stack slots, pointer provenance, a stable thread
key and the defined unsigned loads to the linked machine. Model the inlined
artifact checks, allocation and parent-chain walk before installation. -/

-- Rust: crates/norito/src/core/budget_scope.rs::pub(super) fn with_layers<R>(
-- Rust: crates/norito/src/core/budget_scope.rs::fn install(
-- Rust: crates/norito/src/core/budget_scope.rs::impl Drop for Restore
-- Rust: crates/norito/src/core.rs::struct DecodeTls
-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
namespace Fastpq.Security.DeployLayers

set_option maxRecDepth 4096
set_option maxHeartbeats 1100000

private theorem takeBranch {p : Prop} [d : Decidable p] (h : p) {α : Sort u} {a b : α} :
    (if p then a else b) = a := by
  cases d with
  | isTrue => rfl
  | isFalse no => exact False.elim (no h)

private theorem skipBranch {p : Prop} [d : Decidable p] (h : ¬ p) {α : Sort u} {a b : α} :
    (if p then a else b) = b := by
  cases d with
  | isFalse => rfl
  | isTrue yes => exact False.elim (h yes)

/-- Byte offsets name aligned words in this thread's DECODE storage. -/
abbrev TLS := Nat → Nat

def activeSlot : Nat := 56
def depthSlot : Nat := 48

def store (s : TLS) (addr val : Nat) : TLS :=
  fun i => if i = addr then val else s i

/-- The two extractvalue instructions on %39. The same two values return
in %42 and are stored at offsets 0 and 8 of the unwind guard %37 and
the guard %35 used on normal return. -/
def guard (s : TLS) : TLS :=
  store (store (fun _ => 0) 0 (s activeSlot)) 8 (s depthSlot)

def install (s : TLS) (node depth : Nat) : TLS :=
  store (store s activeSlot node) depthSlot (max depth (guard s 8))

def restore (saved current : TLS) : TLS :=
  store (store current activeSlot (guard saved 0)) depthSlot (guard saved 8)

theorem installed (s : TLS) (node depth : Nat) :
    install s node depth 56 = node ∧ install s node depth 48 = max depth (s 48) :=
  ⟨rfl, rfl⟩

theorem restored (saved current : TLS) :
    restore saved current 56 = saved 56 ∧ restore saved current 48 = saved 48 :=
  ⟨rfl, rfl⟩

theorem otherCells (saved s : TLS) (node depth i : Nat) (ha : i ≠ 56) (hd : i ≠ 48) :
    install s node depth i = s i ∧ restore saved s i = s i := by
  unfold install restore store activeSlot depthSlot
  rw [skipBranch hd, skipBranch ha, skipBranch hd, skipBranch ha]
  exact ⟨rfl, rfl⟩

/-- A null LocalKey accessor branches to panic_access_error. The concrete
callback supplied by unit 15 returns the nonnull thread-local address.
Each invocation selects the same DECODE storage on the current thread. -/
def localWrite (key : Option TLS) (offset value : Nat) : Option TLS :=
  key.map fun s => store s offset value

def dropGuard (saved : TLS) (current : Option TLS) : Option TLS :=
  localWrite (localWrite current activeSlot (guard saved 0)) depthSlot (guard saved 8)

theorem dropDefined (saved s : TLS) :
    dropGuard saved (some s) = some (restore saved s) := rfl

/-- In this specialization each layer occupies 64 bytes. For the single
candidate at position zero the same-slice duplicate loop is skipped.
The walk compares the owner variant at offset 0 and counter pointer at 8.
The list here represents prior raw layers in that walk's order. -/
def seen (candidate : TLS) (prior : List TLS) : Bool :=
  prior.any fun layer => layer 0 == candidate 0 && layer 8 == candidate 8

theorem seen_iff (candidate : TLS) (prior : List TLS) :
    seen candidate prior = true ↔
      ∃ layer ∈ prior, layer 0 = candidate 0 ∧ layer 8 = candidate 8 := by
  simp [seen, List.any_eq_true]

def maximum : Nat := 18446744073709551615

/-- Blocks 157, 176, 178, 180, 182, 184. Return the new count and
the optional cache index, or unwind before install on checked overflow.
Count 8 is the first spill, and the node still points to the layer slice. -/
def appendOne (count : Nat) (duplicate : Bool) : Option (Nat × Option Nat) :=
  if duplicate then some (count, none)
  else if count < 8 then some (count + 1, some count)
  else if count = maximum then none else some (count + 1, none)

theorem cache (count : Nat) :
    appendOne count true = some (count, none) ∧
    (count < 8 → appendOne count false = some (count + 1, some count)) ∧
    (8 ≤ count → count < maximum → appendOne count false = some (count + 1, none)) ∧
    appendOne maximum false = none := by
  refine ⟨rfl, fun small => ?_, fun large ok => ?_, rfl⟩
  · exact takeBranch small
  · exact (skipBranch (Nat.not_lt.mpr large)).trans (skipBranch (Nat.ne_of_lt ok))

/-- Loads and stores in chained_node blocks 109, 117 and 145. A missing
parent supplies all-ones words. The minimum fold includes duplicate
counters. The nesting ceiling uses an unsigned saturating addition. -/
structure Slots where
  field : Nat
  sequence : Nat
  base : Nat
  depth : Nat
  fieldOut : Nat
  sequenceOut : Nat
  ceilingOut : Nat

def limitSlots : Slots := ⟨24, 16, 56, 48, 104, 112, 120⟩

def tighten (parent layer : TLS) : TLS :=
  let p := limitSlots
  let field := min (layer p.field) (parent p.fieldOut)
  let sequence := min (layer p.sequence) (parent p.sequenceOut)
  let ceiling := min (min (layer p.base + layer p.depth) maximum) (parent p.ceilingOut)
  store (store (store parent p.fieldOut field) p.sequenceOut sequence) p.ceilingOut ceiling

def admits (summary : TLS) (field sequence depth : Nat) : Prop :=
  field ≤ summary 104 ∧ sequence ≤ summary 112 ∧ depth ≤ summary 120

theorem exactLimits (parent layer : TLS) (field sequence depth : Nat) (bound : depth ≤ maximum) :
    admits (tighten parent layer) field sequence depth ↔
      admits parent field sequence depth ∧ field ≤ layer 24 ∧ sequence ≤ layer 16 ∧
        depth - layer 56 ≤ layer 48 := by
  change (field ≤ min (layer 24) (parent 104) ∧ sequence ≤ min (layer 16) (parent 112) ∧
    depth ≤ min (min (layer 56 + layer 48) maximum) (parent 120)) ↔ _
  constructor
  · rintro ⟨f, s, d⟩
    have hf := Nat.le_min.mp f
    have hs := Nat.le_min.mp s
    have hd := Nat.le_min.mp d
    refine ⟨⟨hf.2, hs.2, hd.2⟩, hf.1, hs.1, Nat.sub_le_iff_le_add.mpr ?_⟩
    rw [Nat.add_comm]
    exact (Nat.le_min.mp hd.1).1
  · rintro ⟨⟨fp, sp, dp⟩, f, s, d⟩
    refine ⟨Nat.le_min.mpr ⟨f, fp⟩, Nat.le_min.mpr ⟨s, sp⟩,
      Nat.le_min.mpr ⟨Nat.le_min.mpr ⟨?_, bound⟩, dp⟩⟩
    rw [Nat.add_comm]
    exact Nat.sub_le_iff_le_add.mp d

/-- Separate node construction from installation. Only the checked-add
failure in block 184 is represented by none here. Failure of the prior
iterator remains outside this single-candidate fragment. -/
def prepare (parent layer : TLS) (prior : List TLS) : Option (Nat × Option Nat × TLS) :=
  (appendOne (parent 32) (seen layer prior)).map fun update =>
    (update.1, update.2, tighten parent layer)

theorem duplicate (parent layer : TLS) (prior : List TLS) (same : seen layer prior = true) :
    prepare parent layer prior = some (parent 32, none, tighten parent layer) := by
  unfold prepare
  rw [same]
  rfl

theorem overflow (parent layer : TLS) (prior : List TLS)
    (fresh : seen layer prior = false) (full : parent 32 = maximum) :
    prepare parent layer prior = none := by
  unfold prepare
  rw [fresh, full]
  rfl

/-- CFG edges preserve the distinction between branch and invoke unwind.
The entry number is the first unused number after five formal arguments. -/
structure Edge where
  src : Nat
  dst : Nat
  unwind : Bool
  deriving DecidableEq, Repr

def edges : List Edge :=
[
    ⟨5, 50, false⟩, ⟨5, 349, true⟩, ⟨50, 56, false⟩, ⟨50, 349, true⟩,
    ⟨56, 60, false⟩, ⟨56, 64, false⟩, ⟨60, 351, false⟩, ⟨64, 76, false⟩,
    ⟨64, 345, false⟩, ⟨76, 82, false⟩, ⟨76, 345, false⟩, ⟨82, 88, false⟩,
    ⟨82, 345, false⟩, ⟨88, 94, false⟩, ⟨88, 345, false⟩, ⟨94, 100, false⟩,
    ⟨94, 345, false⟩, ⟨100, 105, false⟩, ⟨100, 345, false⟩, ⟨105, 110, false⟩,
    ⟨105, 345, false⟩, ⟨110, 116, false⟩, ⟨110, 345, false⟩, ⟨116, 118, false⟩,
    ⟨116, 345, false⟩, ⟨118, 124, false⟩, ⟨118, 345, false⟩, ⟨124, 129, false⟩,
    ⟨124, 345, false⟩, ⟨129, 136, false⟩, ⟨129, 345, false⟩, ⟨134, 358, false⟩,
    ⟨134, 333, true⟩, ⟨136, 141, false⟩, ⟨136, 345, false⟩, ⟨141, 152, false⟩,
    ⟨141, 134, true⟩, ⟨152, 155, false⟩, ⟨152, 134, true⟩, ⟨155, 159, false⟩,
    ⟨155, 339, false⟩, ⟨159, 165, false⟩, ⟨159, 335, false⟩, ⟨165, 168, false⟩,
    ⟨165, 134, true⟩, ⟨166, 319, false⟩, ⟨166, 184, false⟩, ⟨168, 319, false⟩,
    ⟨168, 166, false⟩, ⟨184, 191, false⟩, ⟨184, 134, true⟩, ⟨191, 228, false⟩,
    ⟨191, 226, false⟩, ⟨226, 314, false⟩, ⟨228, 232, false⟩, ⟨228, 236, false⟩,
    ⟨232, 295, false⟩, ⟨236, 241, false⟩, ⟨236, 134, true⟩, ⟨241, 246, false⟩,
    ⟨241, 244, false⟩, ⟨244, 294, false⟩, ⟨246, 251, false⟩, ⟨246, 255, false⟩,
    ⟨251, 294, false⟩, ⟨255, 256, false⟩, ⟨255, 134, true⟩, ⟨256, 268, false⟩,
    ⟨256, 259, false⟩, ⟨259, 291, false⟩, ⟨268, 274, false⟩, ⟨268, 278, false⟩,
    ⟨274, 291, false⟩, ⟨278, 296, false⟩, ⟨278, 134, true⟩, ⟨291, 294, false⟩,
    ⟨294, 295, false⟩, ⟨295, 314, false⟩, ⟨296, 315, false⟩, ⟨296, 299, false⟩,
    ⟨299, 306, false⟩, ⟨299, 134, true⟩, ⟨306, 309, false⟩, ⟨306, 312, false⟩,
    ⟨309, 313, false⟩, ⟨312, 313, false⟩, ⟨313, 344, false⟩, ⟨314, 315, false⟩,
    ⟨315, 318, false⟩, ⟨318, 332, false⟩, ⟨319, 318, false⟩, ⟨332, 344, false⟩,
    ⟨335, 332, false⟩, ⟨339, 332, false⟩, ⟨344, 351, false⟩, ⟨344, 349, true⟩,
    ⟨345, 344, false⟩, ⟨349, 358, false⟩, ⟨351, 355, false⟩, ⟨351, 353, true⟩,
    ⟨353, 360, false⟩, ⟨353, 356, true⟩, ⟨358, 360, false⟩, ⟨358, 356, true⟩]
def isDrop (pc : Nat) : Bool := pc == 351 || pc == 358

/-- Apart from the two Restore::drop invocations, even an arbitrary TLS
state is permitted at a successor. The stack guard is private to the frame. -/
def effect (saved s t : TLS) (e : Edge) : Prop :=
  if isDrop e.src then
    match dropGuard saved (some s) with
    | some next => e.unwind = false ∧ t = next
    | none => e.unwind = true
  else True

inductive Reach (saved : TLS) (node depth : Nat) : Nat → TLS → Prop where
  | start : Reach saved node depth 5 (install saved node depth)
  | next {s t : TLS} {e : Edge} :
      Reach saved node depth e.src s → e ∈ edges → effect saved s t e →
      Reach saved node depth e.dst t

/-- Check the predecessor condition for each edge, including unreachable
cleanup blocks. 353 would drop the returned result if the normal guard
panicked. 356 would abort on an additional cleanup panic. -/
def valid (e : Edge) : Bool :=
  decide ((e.src ≠ 353 ∧ (isDrop e.src = true → e.unwind = false)) →
    e.dst ≠ 353 ∧ e.dst ≠ 356 ∧ (e.dst = 355 → e.src = 351) ∧ (e.dst = 360 → e.src = 358))

theorem graph : edges.all valid = true := by decide

private theorem both {a b : Bool} (h : (a && b) = true) : a = true ∧ b = true := by
  cases a <;> cases b <;> first | exact ⟨rfl, rfl⟩ | cases h

private theorem holds {e : Edge} {es : List Edge} (h : e ∈ es)
    (checked : es.all valid = true) : valid e = true := by
  induction h with
  | head => exact (both checked).1
  | tail _ _ ih => exact ih (both checked).2

theorem guards {saved s : TLS} {node depth pc : Nat}
    (path : Reach saved node depth pc s) :
    pc ≠ 353 ∧ pc ≠ 356 ∧
      ((pc = 355 ∨ pc = 360) → ∃ before, s = restore saved before) := by
  induction path with
  | start =>
    refine ⟨by decide, by decide, ?_⟩
    intro h
    exact False.elim ((by decide : ¬(5 = 355 ∨ 5 = 360)) h)
  | @next s t e _ member step ih =>
    have rule := holds member graph
    unfold valid at rule
    have drop : isDrop e.src = true → e.unwind = false ∧ t = restore saved s := by
      intro hd
      unfold effect at step
      rw [takeBranch hd, dropDefined] at step
      exact step
    obtain ⟨h1, h2, hr, hu⟩ := of_decide_eq_true rule ⟨ih.1, fun h => (drop h).1⟩
    refine ⟨h1, h2, fun h => ⟨s, (drop ?_).2⟩⟩
    rcases h with normal | unwind
    · rw [hr normal]
      rfl
    · rw [hu unwind]
      rfl

/-- Every finite path to the normal return or resume restores both
words. Block 333, an abort on a second panic in artifact cleanup, has
no such postcondition. A panic before install has no installed node. -/
theorem exits {saved s : TLS} {node depth pc : Nat}
    (path : Reach saved node depth pc s) (exit : pc = 355 ∨ pc = 360) :
    s 56 = saved 56 ∧ s 48 = saved 48 := by
  obtain ⟨before, rfl⟩ := (guards path).2.2 exit
  exact restored saved before

/-- Witnesses for two paths in the overapproximating graph. The closure's
branch conditions are free, so these are control paths, not Rust test inputs. -/
theorem decodeErrorPath (saved changed : TLS) (node depth : Nat) :
    Reach saved node depth 355 (restore saved changed) := by
  have first : Reach saved node depth 50 changed :=
    .next (e := ⟨5, 50, false⟩) .start (by decide) trivial
  have second : Reach saved node depth 56 changed :=
    .next (e := ⟨50, 56, false⟩) first (by decide) trivial
  have failed : Reach saved node depth 60 changed :=
    .next (e := ⟨56, 60, false⟩) second (by decide) trivial
  have cleanup : Reach saved node depth 351 changed :=
    .next (e := ⟨60, 351, false⟩) failed (by decide) trivial
  exact .next (e := ⟨351, 355, false⟩) cleanup (by decide) ⟨rfl, rfl⟩

theorem decodeUnwindPath (saved changed : TLS) (node depth : Nat) :
    Reach saved node depth 360 (restore saved changed) := by
  have first : Reach saved node depth 50 changed :=
    .next (e := ⟨5, 50, false⟩) .start (by decide) trivial
  have panic : Reach saved node depth 349 changed :=
    .next (e := ⟨50, 349, true⟩) first (by decide) trivial
  have cleanup : Reach saved node depth 358 changed :=
    .next (e := ⟨349, 358, false⟩) panic (by decide) trivial
  exact .next (e := ⟨358, 360, false⟩) cleanup (by decide) ⟨rfl, rfl⟩

/-- Block 355 performs a single nonvolatile memcpy from %36 to %0.
An uninitialized source byte remains unspecified. -/
abbrev Bytes := Nat → Option UInt8

def publish (old value : Bytes) : Bytes :=
  fun i => if i < 472 then value i else old i

theorem normal {saved s : TLS} {node depth : Nat}
    (path : Reach saved node depth 355 s) (old value : Bytes) :
    (s 56 = saved 56 ∧ s 48 = saved 48) ∧
    (∀ i : Fin 472, publish old value i = value i) ∧
    (∀ i, 472 ≤ i → publish old value i = old i) :=
  ⟨exits path (.inl rfl), fun i => takeBranch i.isLt, fun _ h => skipBranch (Nat.not_lt.mpr h)⟩

/-- The seven word loads from closure %4 in blocks 50, 64, 159 and 191.
Only the first three are needed at the initial decode call. -/
structure Fields where
  data : Nat
  count : Nat
  limits : Nat
  source : Nat
  statement : Nat
  budget : Nat
  reservation : Nat

def offsets : Fields := ⟨0, 8, 16, 24, 32, 40, 48⟩

def readFields (c : DeployPool.Call) : Option Fields := do
  let atOffset := fun (i : Nat) => c.fields[i / 8]?
  return ⟨← atOffset offsets.data, ← atOffset offsets.count, ← atOffset offsets.limits,
    ← atOffset offsets.source, ← atOffset offsets.statement,
    ← atOffset offsets.budget, ← atOffset offsets.reservation⟩

/-- Read the captured frame at each use along the path. The original
transport policy starts at offset zero of the outer limits. -/
theorem arguments (m : DeployPool.Load) (bytes : Bytes) (a : DeployPool.Inputs) :
    readFields (DeployPool.capture m bytes a) =
      some ⟨a.data, a.count, a.limits, m a.expected, a.expected + 8, a.budget, a.reservation⟩ :=
  rfl

structure Decoder where
  data : Nat
  count : Nat
  profile : Fin 32 → Option UInt8
  transport : Fin 56 → Option UInt8

def decodeArgs (f : Fields) (bytes profile : Bytes) : Decoder :=
  ⟨f.data, f.count, fun i => profile i.val, fun i => bytes (f.limits + i.val)⟩

theorem decodeCall (m : DeployPool.Load) (bytes profile : Bytes) (a : DeployPool.Inputs)
    (same : DeployPool.pool m a.reservation = DeployPool.pool m a.budget) :
    ((DeployPool.enter m bytes a).bind readFields).map (fun f => decodeArgs f bytes profile) =
      some ⟨a.data, a.count, fun i => profile i.val, fun i => bytes (a.limits + i.val)⟩ := by
  have equal : DeployPool.regs m a 14 = DeployPool.regs m a 15 :=
    (DeployPool.comparison m a).mpr same
  unfold DeployPool.enter
  rw [takeBranch (decide_eq_true equal)]
  rfl

/-- Unit 07 checks pool identity again at block 191. The heap may
have changed since unit 13's check. Reuse that unit's pointer-read
interpreter on the registers loaded from this closure. -/
def fundingOps : List DeployPool.Op :=
  [.read 219 218, .offset 220 219 8, .read 221 216, .offset 222 221 8,
   .read 223 220, .read 224 222]

def recheck (heap : DeployPool.Load) (f : Fields) : Nat :=
  let start := fun i => if i = 216 then f.budget else if i = 218 then f.reservation else 0
  let r := fundingOps.foldl (DeployPool.applyOp heap) start
  if r 223 = r 224 then 228 else 226

theorem checkedAgain (heap : DeployPool.Load) (f : Fields) :
    recheck heap f = 228 ↔ DeployPool.pool heap f.reservation = DeployPool.pool heap f.budget := by
  change (if DeployPool.pool heap f.reservation = DeployPool.pool heap f.budget
    then 228 else 226) = 228 ↔ _
  split <;> simp_all

/-- Policy %20 retains the per-child charge limit at offset 160.
The nested 40-byte policy %7 instead carries the bundle's own
allocation limit. Its word at offset 24 came through %12 + 40. -/
def bundleArgs (heap : DeployPool.Load) (f : Fields) (policyAddr : Nat) :=
  let policy := store (store (fun _ => 0) 80 (heap (f.limits + 136))) 160
    (heap (f.limits + 216))
  let bundle := fun i => policy (40 + i)
  let limits := store (store (fun _ => maximum) 24 (bundle 40)) 32 16
  let frame := store (store (store (fun _ => 0) 48 policyAddr) 56 f.budget) 64 f.reservation
  (policy, limits, frame)

theorem chargeLimits (heap : DeployPool.Load) (f : Fields) (policyAddr : Nat) :
    let (policy, limits, frame) := bundleArgs heap f policyAddr
    policy 160 = heap (f.limits + 216) ∧
    (limits 0, limits 8, limits 16, limits 24, limits 32) =
      (maximum, maximum, maximum, heap (f.limits + 136), 16) ∧
    (frame 48, frame 56, frame 64) = (policyAddr, f.budget, f.reservation) :=
  ⟨rfl, rfl, rfl⟩

/-- Blocks 56 and 60 of unit 07. Slot %32 holds the returned 656-byte
decoder result. Select block 60 on an all-ones first word. -/
def errorMoves : List DeployResult.Op :=
  [.move 16 0 32 8 96, .clear 32, .move 15 6 16 0 96, .minus 36 8 2,
   .move 36 10 15 0 102, .minus 36 0 8, .clear 15]

def decodeError (decoded : Bytes) : Bytes :=
  DeployResult.exec (fun slot => if slot = 32 then decoded else fun _ => none) errorMoves 36

/-- The temporary %15 has no writes at offsets 0 through 5. These six
bytes remain unwritten in %36, immediately after the two discriminants. -/
theorem decodeErrorBytes (decoded : Bytes) (i : Nat) :
    decodeError decoded i = if i < 10 then some 255 else
      if 16 ≤ i ∧ i < 112 then decoded (i - 8) else none := by
  simp [decodeError, DeployResult.exec, errorMoves, DeployResult.step, DeployResult.put]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

theorem errorTags (decoded : Bytes) :
    DeployResult.ones (decodeError decoded) 0 8 ∧ DeployResult.ones (decodeError decoded) 8 2 := by
  constructor <;> intro j <;> rw [decodeErrorBytes] <;> exact takeBranch (by omega)

/-- The normal guard cleanup in unit 07 hands exactly this error to
unit 06. This theorem starts after the nested decoder returns with a
defined all-ones word, and models the scratch slot used by that caller. -/
def errorRoute (scratch decoded : Bytes) : Option Bytes :=
  if DeployResult.ones decoded 0 8 then some (publish scratch (decodeError decoded)) else none

theorem errorCaller (old scratch decoded : Bytes) (bad : DeployResult.ones decoded 0 8) :
    ∃ result, errorRoute scratch decoded = some result ∧
      (DeployResult.run old result).1 = [7, 13, 19, 22, 33] ∧
      ∀ i, (DeployResult.run old result).2 0 i =
        if i < 10 then some 255 else if i < 16 then none else
        if i < 112 then decoded (i - 8) else old i := by
  let result := publish scratch (decodeError decoded)
  have tags : DeployResult.ones result 0 8 ∧ DeployResult.ones result 8 2 := by
    constructor <;> intro j <;> unfold result publish <;>
      rw [takeBranch (by omega), decodeErrorBytes] <;> exact takeBranch (by omega)
  obtain ⟨blocks, bytes⟩ := DeployResult.exceptional old result tags.1 tags.2
  refine ⟨result, takeBranch bad, blocks, fun i => ?_⟩
  rw [bytes]
  unfold result publish
  rw [decodeErrorBytes]
  repeat' first | rfl | omega | split

#print axioms installed
#print axioms restored
#print axioms otherCells
#print axioms dropDefined
#print axioms duplicate
#print axioms overflow
#print axioms seen_iff
#print axioms cache
#print axioms exactLimits
#print axioms graph
#print axioms guards
#print axioms exits
#print axioms decodeErrorPath
#print axioms decodeUnwindPath
#print axioms normal
#print axioms arguments
#print axioms decodeCall
#print axioms checkedAgain
#print axioms chargeLimits
#print axioms decodeErrorBytes
#print axioms errorTags
#print axioms errorCaller
end Fastpq.Security.DeployLayers
