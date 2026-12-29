import FastpqDeployWorker
import FastpqDeployContext

/-! Core deploy unit 46 at e3ab3bf1dc1a. FastpqWitnessJob::recover_next
is inlined into Producer::advance_job. On the retained-record path this
module follows the caller's argument loads, copies, two indirect calls,
return discriminants, length comparison and cursor store. Images are
relative to the start of their named object. Padding can be unspecified.

TODO: derive the active trait object, pointer provenance, disjoint storage,
live ranges, and defined typed loads from the linked process. External calls
supply their outcomes. The proof does not establish the contents of Kura
or progress of the producer's later production and persistence branches. -/

-- Rust: crates/iroha_core/src/fastpq/lane/producer.rs::fn advance_job(
-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::pub(super) fn recover_next(
namespace Fastpq.Security.DeployRecover
open DeployPool (Load Inputs)
open DeployResult (Image)
open DeployContext (read64)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

structure Layout where
  job : Nat
  cursor : Nat
  table : Nat
  alignment : Nat
  header : Nat
  limits : Nat
  verify : Nat
  data : Nat
  length : Nat
  leaf : Nat
  pool : Nat
  reservation : Nat
  statement : Nat
  verified : Nat

def code : Layout :=
  ⟨65104,79392,8,16,16,24,40,8,16,16,24,552,568,456⟩

/-- Resolve the fat Arc stored at the producer's engine argument. The
concrete table is a runtime observation. Offset 16 contains the alignment
of the concrete pointee. The original IR rounds the Arc prefix with a
mask before adding the fixed header. -/
def table (m : Load) (engine : Nat) := m (engine + code.table)

def receiver (m : Load) (engine : Nat) :=
  let alignment := m (table m engine + code.alignment)
  m engine + ((alignment - 1) &&& (2^64 - code.header)) + code.header

def targets (m : Load) (engine : Nat) : Nat × Nat :=
  (m (table m engine + code.limits), m (table m engine + code.verify))

theorem methods :
    DeployWorker.methods.lookup code.limits = some .limits ∧
    DeployWorker.methods.lookup code.verify = some .verify := DeployWorker.table

theorem concrete (m : Load) (engine real limits verify : Nat)
    (installed : m (engine + 8) = real) (aligned : m (real + 16) = 8)
    (policies : m (real + 24) = limits) (checked : m (real + 40) = verify) :
    targets m engine = (limits,verify) ∧ receiver m engine = m engine + 16 := by
  simp [targets, receiver, table, code, installed, aligned, policies, checked]

/-- A transfer records (destination offset, source offset, width).
The first 112 bytes are reconstructed from scalar loads and two scratch
buffers. This includes the six bytes at 106 even when unspecified.
Block 151 copies the remaining 672 bytes. Block 183 copies 360. -/
abbrev Transfer := Nat × Nat × Nat

def prefixMoves : List Transfer :=
  [(0,0,8),(8,8,8),(16,16,8),(24,24,8),(32,32,8),
   (40,40,65),(105,105,1),(106,106,6)]

def preparedMoves := prefixMoves ++ [(112,112,672)]
def verifiedMoves := prefixMoves ++ [(112,112,360)]
def artifactMoves : List Transfer := [(0,0,8),(8,8,8),(16,16,8)]

def transfer (x : Image) (i : Nat) : List Transfer → Option UInt8
  | [] => none
  | (dst,src,n) :: tail =>
      if dst ≤ i ∧ i < dst+n then x (src+(i-dst)) else transfer x i tail

def rebuild (x : Image) (moves : List Transfer) : Image := fun i => transfer x i moves

theorem identical (x : Image) (n i : Nat) (h : i < 112+n) :
    rebuild x (prefixMoves ++ [(112,112,n)]) i = x i := by
  simp [rebuild, prefixMoves, transfer, h]
  repeat' first | rfl | omega | split
  all_goals intros; congr 1 <;> omega

theorem preparedBytes (prepared : Image) (i : Nat) (bound : i < 784) :
    rebuild prepared preparedMoves i = prepared i :=
  identical prepared 672 i bound

theorem verifiedBytes (verified : Image) (i : Nat) (bound : i < 472) :
    rebuild verified verifiedMoves i = verified i :=
  identical verified 360 i bound

theorem artifactBytes (record : Image) (i : Nat) (bound : i < 24) :
    rebuild record artifactMoves i = record i := by
  simp [rebuild,artifactMoves,transfer]
  repeat' first | rfl | omega | split
  all_goals intros; congr 1 <;> omega

theorem sameWord (x y : Image) (src dst : Nat)
    (agree : ∀ i : Fin 8, x (src+i.val) = y (dst+i.val)) :
    read64 x src = read64 y dst := by
  suffices aux : ∀ n j, j+n ≤ 8 →
      DeployContext.read x (src+j) n = DeployContext.read y (dst+j) n from aux 8 0 (by decide)
  intro n
  induction n with
  | zero => intros; rfl
  | succ n ih =>
    intro j hj
    rw [DeployContext.read, DeployContext.read, agree ⟨j,by omega⟩, Nat.add_assoc,
      Nat.add_assoc dst j, ih (j+1) (by omega)]

/-- Block 151. %140 holds the exact eight pointer bytes read at %14+16
before the source lifetime ended. %164 points into %17, not %14. -/
def fieldMoves : List DeployResult.Op :=
  [.move 9 8 17 code.statement 216, .move 9 0 140 0 8]

def expected (prepared : Image) : Image :=
  let slots : DeployResult.Store := fun slot =>
    if slot = 17 then rebuild prepared preparedMoves
    else if slot = 140 then fun i => prepared (code.leaf+i)
    else fun _ => none
  DeployResult.exec slots fieldMoves 9

theorem expectation (prepared : Image) :
    (∀ i : Fin 8, expected prepared i.val = prepared (16+i.val)) ∧
    (∀ i : Fin 216, expected prepared (8+i.val) = prepared (568+i.val)) ∧
    read64 (expected prepared) 0 = read64 prepared 16 := by
  have head : ∀ i : Fin 8, expected prepared i.val = prepared (16+i.val) := by
    intro i
    simp [expected,fieldMoves,DeployResult.exec,DeployResult.step,DeployResult.put,code,i.isLt]
  refine ⟨head,?_,sameWord _ _ _ _ (fun i => by simpa using head i)⟩
  intro i
  simp [expected,fieldMoves,DeployResult.exec,DeployResult.step,DeployResult.put,code,
    show ¬ 8+i.val < 8 by omega, show 8+i.val < 224 by omega]
  exact preparedBytes prepared _ (by omega)

/-- The two policy copies made before preparation use the same
receiver as verify. The source starts at the retained job address. -/
def policyMoves : List DeployResult.Op :=
  [.move 20 0 18 0 72,.move 19 0 18 72 264]

def preparePolicies (engine : Image) :=
  DeployResult.exec (fun s => if s = 18 then DeployWorker.limits engine else fun _ => none)
    policyMoves

theorem policies (engine : Image) :
    (∀ i : Fin 72, preparePolicies engine 20 i.val = engine (272+i.val)) ∧
    (∀ i : Fin 264, preparePolicies engine 19 i.val = engine i.val) := by
  constructor
  · intro i
    simp [preparePolicies,policyMoves,DeployResult.exec,DeployResult.step,DeployResult.put,
      i.isLt,(DeployWorker.layout engine).1]
  · intro i
    simp [preparePolicies,policyMoves,DeployResult.exec,DeployResult.step,DeployResult.put,
      i.isLt,(DeployWorker.layout engine).2]

/-- The incoming user of the six-word verification closure. 'slot' names
%9 and 'base' names the local prepared object %17. %142 is the pointer
loaded out of the original successful preparation result at +24. -/
def inputs (m : Load) (engine : Nat) (record prepared : Image) (slot base : Nat) : Inputs :=
  let artifact := rebuild record artifactMoves
  ⟨read64 artifact code.data, read64 artifact code.length, slot, receiver m engine,
    read64 prepared code.pool, base + code.reservation⟩

theorem arguments (m : Load) (engine : Nat) (record prepared : Image) (slot base : Nat)
    (aligned : m (m (engine+8)+16) = 8) :
    inputs m engine record prepared slot base =
      ⟨read64 record 8,read64 record 16,slot,m engine+16,read64 prepared 24,base+552⟩ := by
  have get (j : Nat) (h : j+8 ≤ 24) :
      read64 (rebuild record artifactMoves) j = read64 record j :=
    sameWord _ _ _ _ (fun i => artifactBytes record _ (by omega))
  simp [inputs,code,get 8 (by decide),get 16 (by decide),receiver,table,aligned]

/-- The successful position result carries the 32-byte storage lookup
key at byte 8. Four scalar moves feed the Kura call. -/
def keyMoves : List Transfer := [(0,8,8),(8,16,8),(16,24,8),(24,32,8)]

theorem lookupKey (position : Image) (i : Fin 32) :
    rebuild position keyMoves i.val = position (8+i.val) := by
  simp [rebuild,keyMoves,transfer]
  repeat' first | rfl | omega | split
  all_goals intros; congr 1 <;> omega

structure SourceLayout where
  tag : Nat
  directTag : Nat
  directCount : Nat
  shared : Nat
  sharedCount : Nat
  state : Nat
  kura : Nat
  inner : Nat

def source : SourceLayout := ⟨2,78752,78824,65696,24,93296,25416,16⟩

def leafCount (m : Load) (producer : Nat) :=
  if m (producer + code.job) = source.tag then
    if m (producer + source.directTag) = 2^64-1 then 0
    else m (producer + source.directCount)
  else m (m (producer + source.shared) + source.sharedCount)

def kura (m : Load) (producer : Nat) :=
  m (m (producer + source.state) + source.kura) + source.inner

theorem locations (m : Load) (producer : Nat) :
    leafCount m producer =
      (if m (producer+65104) = 2 then
         if m (producer+78752) = 2^64-1 then 0 else m (producer+78824)
       else m (m (producer+65696)+24)) ∧
    producer + code.job + 14288 = producer + code.cursor ∧
    kura m producer = m (m (producer+93296)+25416)+16 :=
  ⟨rfl,rfl,rfl⟩

/-- External call observations on a retained job. Unexecuted calls have
no influence on the path. The storage and position reads returning here
are normal returns. The two source length reads use the same live state.
The enclosing method handles an already exhausted job separately. -/
structure Observation where
  cursor : Nat
  count : Nat
  position : Image
  record : Image
  limitsReturned : Bool
  prepareReturned : Bool
  prepared : Image
  verifyReturned : Bool
  verified : Image

def recordTag := 97
def rejectedPreparation := 2
def stepSize := 1

/-- Entry of the inlined recovery at block 85. The block numbers give
the first stopping branch before verification or the verifier call. -/
def gate (o : Observation) : Nat :=
  if o.cursor = o.count then 254
  else if read64 o.position 0 ≠ 2^64-1 then 99
  else if o.record recordTag ≠ some 255 then 117
  else if read64 o.record 0 = 2^64-1 then 254
  else if !o.limitsReturned then 130
  else if !o.prepareReturned then 130
  else if read64 o.prepared 0 = rejectedPreparation then 229
  else 151

def Ready (o : Observation) : Prop :=
  o.cursor ≠ o.count ∧ read64 o.position 0 = 2^64-1 ∧
  o.record 97 = some 255 ∧ read64 o.record 0 ≠ 2^64-1 ∧
  o.limitsReturned = true ∧ o.prepareReturned = true ∧ read64 o.prepared 0 ≠ 2

theorem reaches (o : Observation) : gate o = 151 ↔ Ready o := by
  unfold gate Ready recordTag rejectedPreparation
  repeat' first | split | simp_all

theorem declined (o : Observation) (notReady : ¬ Ready o) :
    gate o = 254 ∨ gate o = 99 ∨ gate o = 117 ∨ gate o = 130 ∨ gate o = 229 := by
  have impossible : gate o ≠ 151 := fun h => notReady ((reaches o).mp h)
  unfold gate at *
  repeat' first | split | simp_all

/-- The actual successful return at %10 is rebuilt at %13. The comparison
in block 183 loads %13+456 and the vector length at %22+16. -/
def lengthOK (o : Observation) : Prop :=
  read64 (rebuild o.verified verifiedMoves) code.verified =
    read64 (rebuild o.record artifactMoves) code.length

theorem lengths (o : Observation) :
    lengthOK o ↔ read64 o.verified 456 = read64 o.record 16 := by
  have v : read64 (rebuild o.verified verifiedMoves) code.verified = read64 o.verified 456 := by
    apply sameWord
    intro i
    exact verifiedBytes o.verified (456+i.val) (by omega)
  have a : read64 (rebuild o.record artifactMoves) code.length = read64 o.record 16 := by
    apply sameWord
    intro i
    exact artifactBytes o.record (16+i.val) (by omega)
  rw [lengthOK,v,a]

def decision (o : Observation) : Nat :=
  if gate o ≠ 151 then gate o
  else if !o.verifyReturned then 149
  else if read64 o.verified 0 = 2^64-1 then 210
  else if read64 (rebuild o.verified verifiedMoves) code.verified =
      read64 (rebuild o.record artifactMoves) code.length then 198 else 200

def Accepted (o : Observation) :=
  Ready o ∧ o.verifyReturned = true ∧ read64 o.verified 0 ≠ 2^64-1 ∧
    read64 o.verified 456 = read64 o.record 16

theorem stored (o : Observation) : decision o = 198 ↔ Accepted o := by
  by_cases ready : Ready o
  · have start := (reaches o).mpr ready
    rw [Accepted, ← lengths]
    simp [decision, start, ready, lengthOK]
    repeat' first | split | simp_all
  · have skip : gate o ≠ 151 := fun h => ready ((reaches o).mp h)
    have stop : gate o ≠ 198 := by
      rcases declined o ready with h|h|h|h|h <;> omega
    simp [Accepted,decision,skip,stop,ready]

/-- Block 198 is an LLVM wrapping addition, before any of the following
drop calls. A valid source position rules out wraparound. -/
def cursorAfter (o : Observation) : Nat :=
  if decision o = 198 then (o.cursor + stepSize) % 2^64 else o.cursor

theorem advanced (o : Observation) (ok : Accepted o)
    (position : o.cursor < o.count) (bound : o.count < 2^64) :
    cursorAfter o = o.cursor + 1 ∧ cursorAfter o ≤ o.count := by
  simp only [cursorAfter,stepSize,(stored o).mpr ok,ite_true]
  rw [Nat.mod_eq_of_lt (by omega)]
  omega

theorem unchanged (o : Observation) (refusal : ¬ Accepted o) :
    cursorAfter o = o.cursor := by
  have ne : decision o ≠ 198 := fun h => refusal ((stored o).mp h)
  simp [cursorAfter,ne]

theorem absent (o : Observation) (unexhausted : o.cursor ≠ o.count)
    (position : read64 o.position 0 = 2^64-1) (storage : o.record 97 = some 255)
    (missing : read64 o.record 0 = 2^64-1) :
    decision o = 254 ∧ cursorAfter o = o.cursor := by
  simp [decision,gate,recordTag,unexhausted,position,storage,missing,cursorAfter]

theorem wrongLength (o : Observation) (ready : Ready o) (completed : o.verifyReturned = true)
    (result : read64 o.verified 0 ≠ 2^64-1)
    (diff : read64 o.verified 456 ≠ read64 o.record 16) :
    decision o = 200 ∧ cursorAfter o = o.cursor := by
  have mismatch : ¬ lengthOK o := fun h => diff ((lengths o).mp h)
  unfold lengthOK at mismatch
  simp [cursorAfter,decision,(reaches o).mpr ready,completed,result,mismatch]

/-- Edges up to the recovery boundary. Block 231 handles exhaustion
outside recovery. Block 254 starts the deadline check before production
on absence. Block 327 returns. Cleanup edges also enter this graph. -/
abbrev Edge := Nat × Nat
def edges : List Edge := [
  (8,53), (8,34), (34,38), (34,42), (38,50), (38,47),
  (42,50), (47,50), (50,231), (50,54), (54,73), (54,77),
  (73,85), (73,82), (77,85), (82,85), (85,254), (85,88),
  (88,105), (88,99), (99,235), (105,123), (105,117), (117,235),
  (123,254), (123,125), (125,132), (125,130), (128,224), (128,227),
  (130,128), (132,134), (132,130), (134,229), (134,151), (149,128),
  (149,227), (151,168), (151,149), (168,210), (168,183), (183,198),
  (183,200), (198,201), (198,149), (200,202), (200,149), (201,264),
  (201,130), (202,212), (202,130), (210,202), (212,226), (212,220),
  (220,224), (220,222), (226,235), (229,212), (235,327), (264,269),
  (264,273), (269,273), (273,327)]

def afterStore : List Nat := [201,264,269,273,327,149,128,130,224,227]

inductive Reach : Nat → Nat → Prop where
  | start : Reach 8 0
  | step {pc next stores} : Reach pc stores → (pc,next) ∈ edges →
      Reach next (stores + if pc = 198 then 1 else 0)

theorem closed : edges.all (fun e =>
    decide ((e.1 = 198 ∨ e.1 ∈ afterStore) → e.2 ∈ afterStore)) = true := by decide

/-- Once block 198 executes, not even an unwind can revisit the store. -/
theorem atMostOnce {pc n : Nat} (path : Reach pc n) :
    n ≤ 1 ∧ (n = 1 → pc ∈ afterStore) := by
  induction path with
  | start => simp
  | @step pc next n before edge ih =>
    have post : (pc = 198 ∨ pc ∈ afterStore) → next ∈ afterStore :=
      of_decide_eq_true (List.all_eq_true.mp closed _ edge)
    by_cases store : pc = 198
    · have prior : n ≠ 1 := by
        intro h
        have seen := ih.2 h
        subst pc
        exact (show 198 ∉ afterStore by decide) seen
      exact ⟨by simp only [store, ite_true]; omega, fun _ => post (.inl store)⟩
    · simp only [store, ite_false, Nat.add_zero]
      exact ⟨ih.1,fun e => post (.inr (ih.2 e))⟩

/-- Arguments in the limits, preparation and verification calls. The
registers within each list occur in the exact order of the ABI. -/
def limitsArgs : List Nat := [18,68]
def prepareArgs : List Nat := [14,31,36,20,19]
def verifyArgs : List Nat := [10,68,161,162,9,166,167]

def registers (m : Load) (engine producer : Nat) (localAddr : Nat → Nat)
    (record prepared : Image) : Nat → Nat
  | 31 => producer + code.job
  | 36 => m (producer + code.cursor)
  | 68 => receiver m engine
  | 161 => read64 (rebuild record artifactMoves) code.data
  | 162 => read64 (rebuild record artifactMoves) code.length
  | 166 => read64 prepared code.pool
  | 167 => localAddr 17 + code.reservation
  | n => localAddr n

theorem sites (m : Load) (engine producer : Nat) (localAddr : Nat → Nat)
    (record prepared : Image) :
    let reg := registers m engine producer localAddr record prepared
    let args := inputs m engine record prepared (localAddr 9) (localAddr 17)
    limitsArgs.map reg = [localAddr 18, args.limits] ∧
    prepareArgs.map reg = [localAddr 14,producer+65104,m (producer+79392),
      localAddr 20,localAddr 19] ∧
    verifyArgs.map reg = [localAddr 10,args.limits,args.data,args.count,args.expected,
      args.budget,args.reservation] := ⟨rfl,rfl,rfl⟩

def deadlineTag := 101
def okTag := 2^64-2

/-- Blocks 264, 269 and 273, after the cursor store. The Instant
seconds are signed and the subsecond comparison is unsigned. -/
def deadline (now cutoff : Int × Nat) : Nat :=
  let expired := if now.1 = cutoff.1 then decide (now.2 ≥ cutoff.2) else decide (now.1 ≥ cutoff.1)
  if expired then deadlineTag else okTag

def after (o : Observation) (released : Bool) (now cutoff : Int × Nat) : Nat × Option Nat :=
  (cursorAfter o, if decision o = 198 ∧ released then some (deadline now cutoff) else none)

theorem timedOut (o : Observation) (ok : Accepted o) (position : o.cursor < o.count)
    (bound : o.count < 2^64) (now cutoff : Int × Nat)
    (late : cutoff.1 < now.1 ∨ (cutoff.1 = now.1 ∧ cutoff.2 ≤ now.2)) :
    after o true now cutoff = (o.cursor + 1, some 101) ∧
    after o false now cutoff = (o.cursor + 1, none) := by
  have tag : deadline now cutoff = 101 := by
    unfold deadline
    by_cases eq : now.1 = cutoff.1
    · simp [eq, show now.2 ≥ cutoff.2 by omega, deadlineTag]
    · simp [eq, show now.1 ≥ cutoff.1 by omega, deadlineTag]
  simp [after, (advanced o ok position bound).1, (stored o).mpr ok, tag]

#print axioms methods
#print axioms concrete
#print axioms identical
#print axioms preparedBytes
#print axioms verifiedBytes
#print axioms artifactBytes
#print axioms sameWord
#print axioms expectation
#print axioms policies
#print axioms arguments
#print axioms lookupKey
#print axioms locations
#print axioms reaches
#print axioms declined
#print axioms lengths
#print axioms stored
#print axioms advanced
#print axioms unchanged
#print axioms absent
#print axioms wrongLength
#print axioms closed
#print axioms atMostOnce
#print axioms sites
#print axioms timedOut
end Fastpq.Security.DeployRecover
