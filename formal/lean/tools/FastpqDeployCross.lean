import FastpqDeployWorker

/-! Core unit 32. Cross-registry dispatch through Rayon's SpinLatch.
The word at job + 48 is the discriminant of a nested JobResult. The two
following words are moved with their pointer provenance in LLVM. Here
we track their byte images, including possibly uninitialized bytes.

TODO: derive the observations from scheduling and the Rust memory model,
including publication before the acquire or the return from wait, valid
payload pointers, ownership on unwind and disjoint live stack storage.
The panic payload and JobResult destructor are external calls. -/

-- Rust: crates/iroha_core/src/fastpq/lane/background.rs::pub(super) fn run<T: Send>(
-- Rayon: rayon-core-1.13.0/src/registry.rs::unsafe fn in_worker_cross
namespace Fastpq.Security.DeployCross
open DeployResult (Image)
open DeployPool (Inputs Load)
open DeployWorker (Call)

set_option maxHeartbeats 1400000
set_option maxRecDepth 4096

/-- Writes from block 4 as offset, width in bytes, and source. -/
inductive Source where
  | address (offset : Nat)
  | load (offset : Nat)
  | literal (value : Nat)

def writes : List (Nat × Nat × Source) :=
  [(520,8,.address 272), (528,8,.literal 0), (536,8,.load 256),
   (544,1,.literal 1), (48,8,.literal (2^63))]

def prepare (m : Load) (current : Nat) : List (Nat × Nat × Nat) :=
  writes.map fun (offset,width,value) =>
    (offset, width, match value with
      | .address d => current + d
      | .load d => m (current + d)
      | .literal n => n)

def closureBytes := 48
def fields (call : Call) := call.fields.take (closureBytes / 8)

theorem arguments (m : Load) (a : Inputs) (out : Nat) :
    fields (DeployWorker.enter m a out) =
      [a.data,a.count,a.expected,a.limits,a.budget,a.reservation] := rfl

theorem setup (m : Load) (current : Nat) :
    prepare m current =
      [(520,8,current+272), (528,8,0), (536,8,m (current+256)),
       (544,1,1), (48,8,2^63)] ∧
    closureBytes + 472 = 520 ∧ 544 + 1 ≤ 552 := ⟨rfl,rfl,by decide⟩

/-- Data operands grouped by call site, each as a base register and
a byte displacement. The static function in the injected JobRef is the
SpinLatch executor selected by the pinned cross-registry instance. -/
def operands : List (List (Nat × Nat)) :=
  [[(1,0),(5,0)], [(2,0),(5,528)], [(5,48)]]

def destinations (call : Call) (current job : Nat) :=
  let base : Nat → Nat := fun reg =>
    if reg = 1 then call.registry else if reg = 2 then current else job
  operands.map (fun site => site.map (fun (reg,offset) => base reg + offset))

theorem sites (m : Load) (a : Inputs) (out current job : Nat) :
    destinations (DeployWorker.enter m a out) current job =
      [[m (a.limits + 264) + 128,job], [current,job+528], [job+48]] := rfl

/-- Scalar loads before the switch and block 31 stores, including
the final lifetime.end of job slot 5. -/
def moves : List DeployResult.Op :=
  [.move 19 0 5 48 8, .move 21 0 5 56 8, .move 23 0 5 64 8,
   .move 0 0 19 0 8, .move 0 8 21 0 8, .move 0 16 23 0 8,
   .move 0 24 5 72 448, .clear 5]

def finish (job old : Image) : DeployResult.Store :=
  DeployResult.exec (fun slot => if slot = 0 then old else job) moves

def copy (job old : Image) := finish job old 0

theorem copied (job old : Image) (i : Fin 472) :
    copy job old i.val = job (48 + i.val) := by
  simp [copy, finish, moves, DeployResult.exec, DeployResult.step, DeployResult.put, i.isLt]
  all_goals repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

theorem ended (job old : Image) :
    (∀ i, finish job old 5 i = none) ∧
    (∀ i, 472 ≤ i → copy job old i = old i) := by
  refine ⟨fun _ => rfl, ?_⟩
  intro i hi
  simp [copy, finish, moves, DeployResult.exec, DeployResult.step, DeployResult.put]
  all_goals repeat' first | rfl | omega | split

abbrev Word := BitVec 64

def littleEndian (f : Fin 8 → Option UInt8) : Option Word := do
  let bytes ← (List.finRange 8).mapM f
  return bytes.foldr (fun b rest => BitVec.ofNat 64 b.toNat + rest * 256) 0

def read (job : Image) := littleEndian (fun i => job (48 + i.val))

def select (tag : Word) : Word :=
  let masked := tag ^^^ 0x8000000000000000
  if masked < 3 then masked else 1

/-- All 64-bit inputs. LLVM excludes the pattern high-bit + 1 by
assume. That pattern cannot serve as evidence for a successful return. -/
theorem discriminate (tag : Word) :
    select tag = if tag = 0x8000000000000000 then 0
      else if tag = 0x8000000000000002 then 2 else 1 := by
  by_cases zero : tag = 0x8000000000000000
  · subst tag
    rfl
  by_cases panic : tag = 0x8000000000000002
  · subst tag
    rfl
  let mask : Word := 0x8000000000000000
  have n0 : (tag ^^^ mask).toNat ≠ 0 := fun h =>
    zero ((BitVec.xor_left_inj mask).mp (BitVec.eq_of_toNat_eq (h.trans (by unfold mask; decide))))
  have n2 : (tag ^^^ mask).toNat ≠ 2 := fun h =>
    panic ((BitVec.xor_left_inj mask).mp (BitVec.eq_of_toNat_eq (h.trans (by unfold mask; decide))))
  simp only [select,zero,panic,↓reduceIte]
  split
  · rename_i bound
    have small : (tag ^^^ mask).toNat < 3 := bound
    apply BitVec.eq_of_toNat_eq
    change (tag ^^^ mask).toNat = 1
    omega
  · rfl

inductive Exit where
  | returned | emptyPanic | resumePanic | resumeCleanup | doublePanic | undefined
  deriving DecidableEq

def dispatch (tag : Option Word) : Exit :=
  match tag with
  | none => .undefined
  | some w =>
    if w = 0x8000000000000001 then .undefined
    else if select w = 0 then .emptyPanic
    else if select w = 1 then .returned
    else if select w = 2 then .resumePanic else .undefined

theorem sentinel :
    dispatch (some 0x8000000000000000) = .emptyPanic ∧
    dispatch (some 0x8000000000000001) = .undefined ∧
    dispatch (some 0x8000000000000002) = .resumePanic ∧
    dispatch (some 0xffffffffffffffff) = .returned := by decide

/-- Observations at the external invocations. The latch is read using
an acquire load only on the normal successor of inject. -/
structure Sync where
  injected : Bool
  latch : Nat
  waited : Bool
  dropped : Bool

def cleanup (dropped : Bool) : Exit :=
  if dropped then .resumeCleanup else .doublePanic

def exit (job : Image) (sync : Sync) : Exit :=
  if sync.injected then
    if sync.latch = 3 then dispatch (read job)
    else if sync.waited then dispatch (read job) else cleanup sync.dropped
  else cleanup sync.dropped

def run (job old : Image) (sync : Sync) : Option Image :=
  if exit job sync = .returned then some (copy job old) else none

def ready (s : Sync) : Prop := s.injected = true ∧ (s.latch = 3 ∨ s.waited = true)

theorem synchronized (job : Image) (s : Sync) (done : ready s) :
    exit job s = dispatch (read job) := by
  rcases done with ⟨h, h'|h'⟩
  · simp [exit,h,h']
  · simp [exit,h,h']

theorem cleanup_only (job old : Image) (s : Sync) (failed : ¬ready s) :
    exit job s = cleanup s.dropped ∧ run job old s = none := by
  have h : exit job s = cleanup s.dropped := by
    unfold exit
    split
    · split
      · exact False.elim (failed ⟨by assumption,Or.inl (by assumption)⟩)
      · split
        · exact False.elim (failed ⟨by assumption,Or.inr (by assumption)⟩)
        · rfl
    · rfl
  refine ⟨h,?_⟩
  rw [run,h]
  cases s.dropped <;> rfl

theorem result_iff (job old : Image) (s : Sync) :
    (run job old s).isSome = true ↔ ready s ∧ ∃ w, read job = some w ∧
      w ≠ 0x8000000000000000 ∧ w ≠ 0x8000000000000001 ∧ w ≠ 0x8000000000000002 := by
  by_cases done : ready s
  · rw [run, synchronized job s done]
    cases read job with
    | none => simp [dispatch]
    | some w =>
      simp only [dispatch, discriminate, done]
      split <;> simp_all
      all_goals split <;> simp_all
      all_goals split <;> simp_all
  · simp [(cleanup_only job old s done).2, done]

theorem returned (job old : Image) (s : Sync) (value : Image)
    (got : run job old s = some value) (i : Fin 472) :
    value i.val = job (48 + i.val) := by
  unfold run at got
  split at got
  · cases got
    exact copied job old i
  · contradiction


/-- Link to the executor through the bytes actually published in
the job. This includes padding that was not initialized by a verifier. -/
theorem published (job old value : Image) (s : Sync)
    (done : ready s) (publication : ∀ i : Fin 472, job (48+i.val) = value i.val)
    (w : Word) (header : littleEndian (fun i => value i.val) = some w)
    (valid : w ≠ 0x8000000000000000 ∧ w ≠ 0x8000000000000001 ∧ w ≠ 0x8000000000000002) :
    ∃ out, run job old s = some out ∧ ∀ i : Fin 472, out i.val = value i.val := by
  have equal : (fun i : Fin 8 => job (48 + i.val)) =
      (fun i : Fin 8 => value i.val) := by
    funext i
    exact publication ⟨i.val, by omega⟩
  have readJob : read job = some w := by
    unfold read
    rw [equal]
    exact header
  have yes := (result_iff job old s).mpr ⟨done,w,readJob,valid⟩
  cases h : run job old s with
  | none => rw [h] at yes; contradiction
  | some out => exact ⟨out,rfl,fun i => (returned job old s out h i).trans (publication i)⟩

#print axioms published
#print axioms arguments
#print axioms setup
#print axioms sites
#print axioms copied
#print axioms ended
#print axioms discriminate
#print axioms sentinel
#print axioms synchronized
#print axioms cleanup_only
#print axioms result_iff
#print axioms returned
end Fastpq.Security.DeployCross
