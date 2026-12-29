import FastpqDeployContext

/-! Core unit 62. prepare_for_verification tail-calls prepare_owned
with the proving switch clear. The projected success route covers source
selection, checked addition of two demands, the reservation and materializer
arguments, the leaf marker and statement digest, and the 784-byte return.
The final reservation is the value after materialization.

TODO: establish the provenance, lifetime and alignment of the input views,
the remaining callees' semantics, and destruction on error and unwind.
The model uses defined scalar loads, non-overflowing addresses and disjoint
local objects. A successful byte projection alone does not authenticate
the owner, effects or computed statement digest. -/

-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::pub(super) fn prepare_for_verification<'a>(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::impl SourceOwner
namespace Fastpq.Security.DeployPrepare

open DeployResult (Image)
open DeployContext (encode read64 readWritten)
set_option maxHeartbeats 2400000
set_option maxRecDepth 8192

abbrev Words := Nat → Nat

structure Entry where
  tag : Nat
  effects : Nat
  leaf : Nat
  pool : Nat
  deriving DecidableEq, Repr

def maxWord : Nat := 18446744073709551615

structure Layout where
  ownerTag : Nat
  missing : Nat
  tapes : Nat
  tapeCount : Nat
  tapeStride : Nat
  leaves : Nat
  leafCount : Nat
  leafStride : Nat
  pool : Nat

def layout : Layout := ⟨2,13648,13768,13776,232,13712,13720,240,13976⟩

/-- Layout offsets are relative to the owner passed as %1. On the
original arm the out-parameter of AdmittedFinalizedFastpqSource::entry
contains the success sentinel and three words. -/
def selectEntry (m : Words) (entry : Nat → Nat → Words) (owner index : Nat) : Option Entry :=
  let p := layout
  if m owner = p.ownerTag then
    let absent := decide (m (owner + p.missing) = maxWord)
    let short := if absent then true else decide (index ≥ m (owner + p.tapeCount))
    let refused := if short then true else decide (index ≥ m (owner + p.leafCount))
    if refused then none else
      some ⟨1, m (owner + p.tapes) + p.tapeStride * index,
        m (owner + p.leaves) + p.leafStride * index, owner + p.pool⟩
  else
    let reply := entry owner index
    if reply 0 = maxWord then some ⟨0,reply 8,reply 16,reply 24⟩ else none

theorem recovered (m : Words) (entry : Nat → Nat → Words) (owner index : Nat)
    (tag : m owner = 2) (e : Entry) :
    selectEntry m entry owner index = some e ↔
      m (owner + 13648) ≠ maxWord ∧ index < m (owner + 13776) ∧ index < m (owner + 13720) ∧
      e = ⟨1,m (owner + 13768) + 232 * index,m (owner + 13712) + 240 * index,owner + 13976⟩ := by
  simp [selectEntry,layout,tag]
  exact ⟨fun ⟨⟨⟨a,b⟩,c⟩,d⟩ => ⟨a,b,c,d.symm⟩, fun ⟨a,b,c,d⟩ => ⟨⟨⟨a,b⟩,c⟩,d.symm⟩⟩

theorem original (m : Words) (entry : Nat → Nat → Words) (owner index : Nat)
    (tag : m owner ≠ 2) (e : Entry) :
    selectEntry m entry owner index = some e ↔ entry owner index 0 = maxWord ∧
      e = ⟨0,entry owner index 8,entry owner index 16,entry owner index 24⟩ := by
  simp [selectEntry,layout,tag]
  exact fun _ => eq_comm

/-- Block 142 adds the two machine words and detects wrapping by
comparing the sum with the first operand. -/
def demand (materialize verify : Nat) : Option Nat :=
  let total := (verify + materialize) % 18446744073709551616
  if total < materialize then none else some total

theorem checkedAddition (x y : Nat) (hx : x ≤ maxWord) (hy : y ≤ maxWord) :
    demand x y = if x + y ≤ maxWord then some (x + y) else none := by
  unfold maxWord at *
  dsimp only [demand]
  split <;> split <;> first | rfl | omega | congr 1; omega

inductive Part where
  | tag | effects | leafPtr | pool | materialized | reservation | leaf | digest
  | verification | proving
  deriving Repr, DecidableEq

/-- A byte transfer records destination offset, source object, source
offset and length. Scalar words use their little-endian representation. -/
abbrev Move := Nat × Part × Nat × Nat

def project (src : Part → Image) (i : Nat) : List Move → Option UInt8
  | [] => none
  | (dst,part,start,len) :: rest =>
    if dst ≤ i ∧ i < dst + len then src part (start + (i - dst)) else project src i rest

/-- Block 175 rebuilds the forty-byte policy. Its middle word is
reused as the maximum byte count in the statement digest call. -/
def policyMoves : List Move :=
  [(0,.verification,56,16), (16,.verification,72,8), (24,.verification,80,16)]

def policy (verification : Image) : Image :=
  fun i => project (fun _ => verification) i policyMoves

theorem publicPolicy (verification : Image) (i : Fin 40) :
    policy verification i.val = verification (56 + i.val) := by
  simp only [policy, policyMoves, project]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- %22, the statement view assembled from %26 in block 197. -/
def statementMoves : List Move :=
  [(0,.materialized,8,8), (8,.materialized,16,8), (16,.materialized,328,8),
   (24,.materialized,336,152), (176,.materialized,488,32)]

def statement (materialized : Image) : Image :=
  fun i => project (fun _ => materialized) i statementMoves

theorem digestInput (materialized : Image) (i : Fin 208) :
    statement materialized i.val =
      if i.val < 16 then materialized (8 + i.val) else materialized (312 + i.val) := by
  simp only [statement, statementMoves, project]
  repeat' first | rfl | omega | split
  all_goals congr 1 <;> omega

/-- The 31-byte leaf prefix comes through %19. The checked final byte
is stored separately at +599 from the exact load tested in block 197. -/
def outputMoves : List Move :=
  [(0,.tag,0,8),(8,.effects,0,8),(16,.leafPtr,0,8),(24,.pool,0,8),
   (32,.materialized,0,520),(552,.reservation,0,8),(560,.reservation,8,8),
   (568,.leaf,120,31),(599,.leaf,151,1),(600,.digest,2,32),(632,.materialized,336,152)]

def inputs (entry : Entry) (leaf materialized reserved digestResult : Image) : Part → Image
  | .tag => encode entry.tag
  | .effects => encode entry.effects
  | .leafPtr => encode entry.leaf
  | .pool => encode entry.pool
  | .materialized => materialized
  | .reservation => reserved
  | .leaf => leaf
  | .digest => digestResult
  | _ => fun _ => none

def assemble (entry : Entry) (leaf materialized reserved digestResult : Image) : Image :=
  fun i => project (inputs entry leaf materialized reserved digestResult) i outputMoves

theorem tag (entry : Entry) (leaf materialized reserved digestResult : Image)
    (h : entry.tag < 2^64) :
    read64 (assemble entry leaf materialized reserved digestResult) 0 = entry.tag := by
  apply readWritten _ _ _ _ _ h
  intro i hi
  simp (disch := omega) [assemble,outputMoves,project,inputs]

theorem pointer (entry : Entry) (leaf materialized reserved digestResult : Image)
    (h : entry.effects < 2^64) :
    read64 (assemble entry leaf materialized reserved digestResult) 8 = entry.effects := by
  apply readWritten _ _ _ _ _ h
  intro i hi
  simp (disch := omega) [assemble,outputMoves,project,inputs]

theorem leafPtr (entry : Entry) (leaf materialized reserved digestResult : Image)
    (h : entry.leaf < 2^64) :
    read64 (assemble entry leaf materialized reserved digestResult) 16 = entry.leaf := by
  apply readWritten _ _ _ _ _ h
  intro i hi
  simp (disch := omega) [assemble,outputMoves,project,inputs]

theorem poolPtr (entry : Entry) (leaf materialized reserved digestResult : Image)
    (h : entry.pool < 2^64) :
    read64 (assemble entry leaf materialized reserved digestResult) 24 = entry.pool := by
  apply readWritten _ _ _ _ _ h
  intro i hi
  simp (disch := omega) [assemble,outputMoves,project,inputs]

theorem ownership (entry : Entry) (leaf materialized reserved digestResult : Image) :
    (∀ i : Fin 520, assemble entry leaf materialized reserved digestResult (32 + i.val) =
      materialized i.val) ∧
    (∀ i : Fin 16, assemble entry leaf materialized reserved digestResult (552 + i.val) =
      reserved i.val) := by
  constructor
  · intro i
    simp (disch := omega) [assemble, outputMoves, project, inputs]
  · intro i
    by_cases lo : i.val < 8
    all_goals simp (disch := omega) [assemble, outputMoves, project, inputs]
    all_goals congr 1 <;> omega

theorem expectations (entry : Entry) (leaf materialized reserved digestResult : Image) :
    (∀ i : Fin 32, assemble entry leaf materialized reserved digestResult (568 + i.val) =
      leaf (120 + i.val)) ∧
    (∀ i : Fin 32, assemble entry leaf materialized reserved digestResult (600 + i.val) =
      digestResult (2 + i.val)) ∧
    (∀ i : Fin 152, assemble entry leaf materialized reserved digestResult (632 + i.val) =
      materialized (336 + i.val)) := by
  refine ⟨?_,?_,?_⟩
  · intro i
    by_cases last : i.val = 31
    all_goals simp (disch := omega) [assemble, outputMoves, project, inputs]
    all_goals congr 1 <;> omega
  · intro i
    simp (disch := omega) [assemble, outputMoves, project, inputs]
  · intro i
    simp (disch := omega) [assemble, outputMoves, project, inputs]

#print axioms recovered
#print axioms original
#print axioms checkedAddition
#print axioms publicPolicy
#print axioms digestInput
#print axioms tag
#print axioms pointer
#print axioms leafPtr
#print axioms poolPtr
#print axioms ownership
#print axioms expectations
end Fastpq.Security.DeployPrepare
