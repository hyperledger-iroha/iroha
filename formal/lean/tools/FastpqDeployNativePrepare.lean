import FastpqDeployPrepare

/-! Native Core unit 29 at e3ab3bf1dc1a. The complete archive-entry
adapter is three arm64 words. Its final B has a zero immediate in the
Mach-O object and an external BRANCH26 relocation. A direct binding is
proved for every aligned, in-range placement of the two symbols.

The incoming ABI uses X0 for the owner, X1 for the statement index,
X8 for the indirect result location, and X30 for the return address.
The interpreter uses mathematical byte PCs with valid code addresses.
TODO: derive the register and placement premises, linker resolution,
instruction fetch and target implementation from the loaded executable.
The archive operation after this tail transfer uses DeployPrepare's
projected lookup, not a native interpretation of the target body. -/

-- Rust: crates/iroha_core/src/fastpq/finalized_source.rs::impl AdmittedFinalizedFastpqSource
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::impl AdmittedQuantityArchive
namespace Fastpq.Security.DeployNativePrepare
open DeployPrepare (Words Lookup Entry archiveLayout)
set_option maxHeartbeats 450000
set_option maxRecDepth 4096

structure Code where
  first : Nat
  second : Nat
  third : Nat
  deriving DecidableEq, Repr

def entry := 0x1487a0
def words : Code := ⟨0x5286f809,0x8b090000,0x14000000⟩
def fixup : Nat × Nat := (0x1487a8,0x2d002028)

def branch26 (start : Nat) (rel : Nat × Nat) (symbol : Nat) :=
  rel.1 = start+8 ∧ rel.2 / 2^28 = 2 ∧ rel.2 / 2^27 % 2 = 1 ∧
  rel.2 / 2^25 % 4 = 2 ∧ rel.2 / 2^24 % 2 = 1 ∧ rel.2 % 2^24 = symbol

theorem external : branch26 entry fixup 8232 := by unfold branch26; decide

inductive Op where
  | movzW (rd immediate : Nat)
  | addX (rd rn rm : Nat)
  | branch (displacement : Int)
  deriving DecidableEq, Repr

def signed (i : Nat) : Int :=
  if i < 33554432 then i else (i : Int) - 67108864

/-- The zero-shift MOVZ W, unshifted ADD X and immediate B encodings.
Exclude register 31 from this subset, since it is not a general register. -/
def decode (w : Nat) : Option Op :=
  let d := w % 32
  let n := w / 32 % 32
  let m := w / 65536 % 32
  if w / 67108864 = 5 then some (.branch (signed (w%67108864)))
  else if w / 2097152 = 0x52800000 / 2097152 ∧ d < 31 then
    some (.movzW d (w / 32 % 65536))
  else if w / 2097152 = 0x8b000000 / 2097152 ∧ w / 1024 % 64 = 0 ∧
      d < 31 ∧ n < 31 ∧ m < 31 then some (.addX d n m)
  else none

theorem decoded : decode words.first = some (.movzW 9 14272) ∧
    decode words.second = some (.addX 0 0 9) ∧ decode words.third = some (.branch 0) := by
  decide

/-- Write only imm26. The displacement k counts instructions from the
address of the branch at offset eight. -/
def patch (w : Nat) (k : Int) : Nat :=
  (w / 67108864) * 67108864 + (k % 67108864).toNat

def fits (k : Int) := -33554432 ≤ k ∧ k < 33554432

theorem relocated (k : Int) (ok : fits k) :
    decode (patch words.third k) = some (.branch k) := by
  unfold fits at ok
  let w := patch words.third k
  have form : w = 335544320 + (k % 67108864).toNat := rfl
  have cls : w / 67108864 = 5 := by omega
  have offset : signed (w % 67108864) = k := by
    unfold signed
    split <;> omega
  change decode w = _
  simp only [decode,cls,ite_true,offset]

structure Machine where
  pc : Int
  x : Nat → Nat

def put (r : Nat → Nat) (dst value : Nat) := fun i => if i = dst then value else r i

def step (s : Machine) : Op → Machine
  | .movzW rd imm => ⟨s.pc+4, put s.x rd (imm % 2^32)⟩
  | .addX rd rn rm => ⟨s.pc+4, put s.x rd ((s.x rn + s.x rm) % 2^64)⟩
  | .branch k => ⟨s.pc + 4*k,s.x⟩

def execute (s : Machine) (c : Code) : Option Machine := do
  let a ← decode c.first
  let b ← decode c.second
  let j ← decode c.third
  pure (step (step (step s a) b) j)

def bindDirect (k : Int) : Code := {words with third := patch words.third k}

def called (s : Machine) (target : Int) : Machine :=
  ⟨target, put (put s.x 9 14272) 0 (s.x 0 + archiveLayout.archive)⟩

theorem transfer (s : Machine) (k target : Int) (span : fits k)
    (placed : s.pc+8+4*k = target) (ptr : s.x 0 + 14272 < 2^64) :
    execute s (bindDirect k) = some (called s target) := by
  have pc : s.pc + 4 + 4 + 4*k = target := by omega
  simp only [execute,bindDirect,decoded.1,decoded.2.1,relocated k span,
    Option.pure_def,step]
  change some (Machine.mk (s.pc+4+4+4*k)
    (put (put s.x 9 14272) 0 ((s.x 0+14272)%2^64))) = _
  rw [pc,Nat.mod_eq_of_lt ptr]
  rfl

theorem preserved (s : Machine) (t : Int) :
    (called s t).x 0 = s.x 0 + 14272 ∧ (called s t).x 1 = s.x 1 ∧
    (called s t).x 8 = s.x 8 ∧ (called s t).x 30 = s.x 30 ∧
    (∀ i, i ≠ 0 → i ≠ 9 → (called s t).x i = s.x i) :=
  ⟨rfl,rfl,rfl,rfl,fun i a b => by simp [called,put,a,b]⟩

/-- Unit 36's lookup uses the two words at the receiver, and X1 as
the index. This models the argument after the adjustment, without
assuming a relationship between these registers and any storage key. -/
def atArchive (m : Words) (bytes : Nat → UInt8) (r : Machine) : Lookup :=
  let p := archiveLayout
  let source := m (r.x 0)
  let archive := m (r.x 0 + p.other)
  let leaf := m (source + p.ptr) + p.leafStride * r.x 1
  let rows := m (archive + p.ptr)
  let count := m (archive + p.len)
  let greater := fun j =>
    decide (DeployPrepare.byteCompare bytes (rows + p.rowStride*j) (leaf+p.hash) p.hashLen = .gt)
  ⟨source,archive,leaf,rows,count,DeployPrepare.search greater count 0⟩

theorem lookup (m : Words) (bytes : Nat → UInt8) (s : Machine) (t : Int) :
    atArchive m bytes (called s t) = DeployPrepare.lookup m bytes (s.x 0) (s.x 1) := rfl

/-- Combine the decoded instructions and the original-source arm of
the projected selection. The hit is on the same indexed leaf and the
same row at which the archive comparison succeeded. -/
theorem selection (m : Words) (bytes : Nat → UInt8) (s r : Machine) (k target : Int)
    (span : fits k) (placed : s.pc+8+4*k = target) (ptr : s.x 0 + 14272 < 2^64)
    (ran : execute s (bindDirect k) = some r) (tag : m (s.x 0) ≠ 2) (e : Entry)
    (hit : DeployPrepare.selectEntry m (DeployPrepare.archiveEntry m bytes)
      (s.x 0) (s.x 1) = some e) :
    let a := atArchive m bytes r
    r.pc = target ∧ r.x 8 = s.x 8 ∧ r.x 30 = s.x 30 ∧
    r.x 1 < m (a.source+24) ∧ a.position < a.count ∧
    e = ⟨0,a.rows + 328*a.position + 32,a.leaf,a.source+288⟩ ∧
    ∀ i, i < 32 → bytes (a.rows + 328*a.position + i) = bytes (a.leaf+80+i) := by
  have eq := Option.some.inj (ran.symm.trans (transfer s k target span placed ptr))
  subst r
  obtain ⟨idx,_,_,pos,fields,same⟩ := DeployPrepare.originalMatch m bytes _ _ tag e hit
  exact ⟨rfl,rfl,rfl,idx,pos,fields,same⟩

#print axioms external
#print axioms decoded
#print axioms relocated
#print axioms transfer
#print axioms preserved
#print axioms lookup
#print axioms selection
end Fastpq.Security.DeployNativePrepare
