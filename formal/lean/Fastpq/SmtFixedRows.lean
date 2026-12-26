import Fastpq.AirEvaluator
import Fastpq.SparsePublicTable

/-! Construction of the verifier's 704 ordered public SMT rows from the two transfer
updates. The observation ranges over all physical rows and the 49 public columns. Their values are
computed first by the per-hash sparse writes, then by the two leaf-row amendments.
The public roots are carried into the AIR as 32-bit constants. -/

-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::pub struct PublicStatement {
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::pub struct PublicUpdate {
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::const UPDATE_COUNT:
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::const PATH_LEVELS:
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::const HASHES_PER_LEVEL:
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::const HASH_COUNT:
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::const PHYSICAL_ROW_COUNT:
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::const PHYSICAL_ROWS_PER_UPDATE:
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::const PHYSICAL_HASH_ROWS:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn port_mask(
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn new(statement: &PublicStatement)
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const EXPORT_PHASE:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const LAST_PHASE:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const PORT_MASKS:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const OLD_EXPORT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const NEW_EXPORT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const SIBLING_FREE:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const UPDATE_RESET:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FINAL_ROW:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const LEAF_ROWS:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const OLD_ROOT_ROWS:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FINAL_EXPORT:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const FIRST_ROW:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const OLD_LEAVES:
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::const NEW_LEAVES:

namespace Fastpq.SmtFixedRows

abbrev Digest := Fin 8 → UInt32

structure Update where
  oldLeaf : Digest
  newLeaf : Digest
  path : UInt32

structure Statement where
  roots : AirEvaluator.Statement
  updates : Fin 2 → Update

def marker (d : Digest) : Bool := (d 7).toNat.testBit 24

/-- Rust checks bit 24 of the final limb of both roots and all four leaves before
constructing any rows. Other bits, including bits above the marker, are preserved. -/
def canonical (s : Statement) : Bool :=
  [s.roots.oldRoot, s.roots.newRoot, (s.updates 0).oldLeaf, (s.updates 0).newLeaf,
   (s.updates 1).oldLeaf, (s.updates 1).newLeaf].all marker

structure Checked where
  statement : Statement
  canonical : canonical statement = true

def construct (s : Statement) : Option Checked :=
  if h : canonical s = true then some ⟨s,h⟩ else none

theorem constructor_checks (s : Statement) :
    (construct s).isSome = true ↔ marker s.roots.oldRoot ∧ marker s.roots.newRoot ∧
      marker (s.updates 0).oldLeaf ∧ marker (s.updates 0).newLeaf ∧
      marker (s.updates 1).oldLeaf ∧ marker (s.updates 1).newLeaf := by
  simp only [construct, canonical, List.all_cons, List.all_nil, Bool.and_true,
    Bool.and_eq_true]
  split <;> simp_all

private def updateFor (h : Nat) : Fin 2 := ⟨(h/64)%2, Nat.mod_lt _ (by decide)⟩

/-- The least-significant bit of the unsigned path shifted by the current level. -/
def childPort (s : Statement) (h : Nat) : Nat :=
  ((s.updates (updateFor h)).path.toNat >>> ((h/2)%32)) % 2

def inputSource (s : Statement) (h port : Nat) : Nat :=
  if port = childPort s h then h%2 else 2

def portMask (port phase source : Nat) := 12*port + 3*phase + source

/-- Ordered writes of one to the row created by a hash and phase. An empty list
means this hash does not create the physical row. -/
def flags (s : Statement) (hash phase : Nat) : List Nat :=
  if phase < 4 then
    [portMask 0 phase (inputSource s hash 0), portMask 1 phase (inputSource s hash 1)]
  else if phase = 407 then
    [if hash%2 = 0 then 24 else 25] ++
    (if hash%64 = 63 then [30] else []) ++ (if hash = 127 then [31] else [])
  else if hash%2 = 1 ∧ phase = 511 then
    [26] ++ (if hash%64 = 63 then [30] else []) ++
    (if hash = 63 then [27] else []) ++ (if hash = 127 then [28] else [])
  else []

def supported (hash phase : Nat) : Prop :=
  phase < 4 ∨ phase = 407 ∨ hash%2 = 1 ∧ phase = 511

private theorem flags_present (s : Statement) (hash phase : Nat) :
    flags s hash phase ≠ [] ↔ supported hash phase := by
  unfold flags supported
  repeat' split
  all_goals simp_all

private def setFlags (slots : List Nat) (col initial : Nat) : Nat :=
  slots.foldl (fun value slot => if col = slot then 1 else value) initial

private theorem setFlags_value (slots : List Nat) (col initial : Nat) :
    setFlags slots col initial = if col ∈ slots then 1 else initial := by
  induction slots generalizing initial with
  | nil => simp [setFlags]
  | cons i xs ih =>
    change setFlags xs col (if col=i then 1 else initial) = _
    rw [ih]
    by_cases h : col=i <;> simp [h]

/-- Observation of one BTreeMap key and one column after the given number of hash
iterations. Keys written by a hash all have that hash for their quotient by 512. -/
private def hashLoop (s : Statement) (address col : Nat) : Nat → Option Nat
  | 0 => none
  | h+1 =>
    let writes := flags s h (address%512)
    if address/512 = h ∧ writes ≠ [] then some (setFlags writes col 0)
    else hashLoop s address col h

private theorem hashLoop_at (s : Statement) (address col limit : Nat) :
    hashLoop s address col limit =
      if address/512 < limit ∧ flags s (address/512) (address%512) ≠ [] then
        some (if col ∈ flags s (address/512) (address%512) then 1 else 0)
      else none := by
  induction limit with
  | zero => simp [hashLoop]
  | succ h ih =>
    by_cases eq : address/512 = h
    · simp [hashLoop, eq, setFlags_value, ih]
    · have bound : address/512 < h+1 ↔ address/512 < h := by omega
      simp [hashLoop, eq, ih, bound]

private def limbIndex (i : Nat) : Fin 8 := ⟨i%8,Nat.mod_lt _ (by decide)⟩

/-- Observe both stores to the old and new leaf-limb arrays, in loop order. -/
private def limbWrites (u : Update) (col start : Nat) : Nat → Nat
  | 0 => start
  | k+1 =>
    let old := if col=33+k then (u.oldLeaf (limbIndex k)).toNat else limbWrites u col start k
    if col=41+k then (u.newLeaf (limbIndex k)).toNat else old

private def limbValue (u : Update) (col count start : Nat) : Nat :=
  if 41 ≤ col ∧ col < 41+count then (u.newLeaf (limbIndex (col-41))).toNat
  else if 33 ≤ col ∧ col < 33+count then (u.oldLeaf (limbIndex (col-33))).toNat
  else start

private theorem limbWrites_value (u : Update) (col start k : Nat) (bound : k ≤ 8) :
    limbWrites u col start k = limbValue u col k start := by
  induction k with
  | zero =>
    simp only [limbWrites, limbValue, Nat.add_zero]
    repeat' split
    all_goals first | rfl | omega
  | succ k ih =>
    rw [limbWrites, ih (by omega)]
    by_cases newSlot : col=41+k
    · subst col
      simp [limbValue, (by omega : 41+k < 41+(k+1))]
    · by_cases oldSlot : col=33+k
      · subst col
        simp [limbValue, (by omega : 33+k < 33+(k+1))]
        omega
      · have sameNew : (41 ≤ col ∧ col < 41+(k+1)) ↔ 41 ≤ col ∧ col < 41+k := by omega
        have sameOld : (33 ≤ col ∧ col < 33+(k+1)) ↔ 33 ≤ col ∧ col < 33+k := by omega
        simp [newSlot, oldSlot, limbValue, sameNew, sameOld]

private def amend (s : Statement) (u : Fin 2) (address col : Nat) (base : Option Nat) : Option Nat :=
  if address = u.val*32768 then
    base.map fun old =>
      let leaf := if col=29 then 1 else old
      let first := if u.val=0 ∧ col=32 then 1 else leaf
      limbWrites (s.updates u) col first 8
  else base

/-- The two leaf amendments use get_mut on the already created import row. They
preserve its port mask, and the second update leaves FIRST_ROW clear. -/
def observed (s : Statement) (address col : Nat) : Option Nat :=
  amend s 1 address col (amend s 0 address col (hashLoop s address col 128))

/-- Closed form of all 49 values of a physical row. Use observed to test whether
the constructor actually retains the row at this address. -/
def value (s : Statement) (address col : Nat) : Nat :=
  let bit := if col ∈ flags s (address/512) (address%512) then 1 else 0
  if address=0 ∨ address=32768 then
    let u : Fin 2 := if address=0 then 0 else 1
    limbValue (s.updates u) col 8 (if col=29 ∨ address=0 ∧ col=32 then 1 else bit)
  else bit

theorem observed_value (s : Statement) (address col : Nat) :
    observed s address col =
      if address/512 < 128 ∧ flags s (address/512) (address%512) ≠ []
      then some (value s address col) else none := by
  rw [observed, hashLoop_at]
  by_cases z : address=0
  · subst address
    by_cases a : col=29 <;> by_cases b : col=32 <;>
      simp [amend, value, flags, limbWrites_value, a, b]
  · by_cases second : address=32768
    · subst address
      simp [amend, value, flags, limbWrites_value]
    · simp [amend, value, z, second]

/-- Enumerate the physical addresses visited by the program, before the amendments.
The final two get_mut operations introduce no new map keys. -/
def hashAddresses (h : Nat) : List Nat :=
  ([0,1,2,3,407] ++ (if h%2=1 then [511] else [])).map (512*h+·)

def addresses : List Nat := (List.range 128).flatMap hashAddresses

set_option maxRecDepth 8192 in
set_option maxHeartbeats 1200000 in
theorem generated_positions : addresses = (List.range 704).map SparsePublicTable.position := by decide

private theorem address_supported {a : Nat} (kept : a ∈ addresses) :
    a/512 < 128 ∧ supported (a/512) (a%512) := by
  obtain ⟨h, hh, member⟩ := List.mem_flatMap.mp kept
  have bound := List.mem_range.mp hh
  obtain ⟨phase, hp, rfl⟩ := List.mem_map.mp member
  have phaseProps : phase < 512 ∧ supported h phase := by
    unfold supported
    by_cases odd : h%2=1 <;> simp [odd] at hp <;> omega
  have div : (512*h+phase)/512=h := by omega
  have mod : (512*h+phase)%512=phase := by omega
  rw [div,mod]
  exact ⟨bound,phaseProps.2⟩

private theorem from_supported {a : Nat} (bound : a/512 < 128) (active : supported (a/512) (a%512)) :
    a ∈ addresses := by
  apply List.mem_flatMap.mpr
  refine ⟨a/512, List.mem_range.mpr bound, List.mem_map.mpr ⟨a%512, ?_, by omega⟩⟩
  unfold supported at active
  by_cases odd : a/512%2=1 <;> simp [odd] <;> omega

theorem retained_exactly (s : Statement) (address col : Nat) :
    (observed s address col).isSome = true ↔ address ∈ addresses := by
  rw [observed_value]
  split
  next h =>
    exact iff_of_true rfl (from_supported h.1 ((flags_present ..).mp h.2))
  next h =>
    apply iff_of_false (by decide)
    intro kept
    obtain ⟨bound,active⟩ := address_supported kept
    exact h ⟨bound, (flags_present ..).mpr active⟩

theorem positions_sorted : addresses.Pairwise (· < ·) := by
  rw [generated_positions]
  apply List.pairwise_iff_getElem.mpr
  intro i j _ _ lt
  simp only [List.getElem_map, List.getElem_range]
  unfold SparsePublicTable.position
  dsimp only
  repeat' split
  all_goals omega

theorem roots_bound {s : Statement} {accepted : Checked} (ok : construct s = some accepted) :
    accepted.statement = s := by
  unfold construct at ok
  split at ok
  · obtain rfl := Option.some.inj ok
    rfl
  · contradiction

theorem path_selection (s : Statement) (h : Nat) :
    inputSource s h (childPort s h) = h%2 ∧ inputSource s h (1-childPort s h) = 2 := by
  have bound : childPort s h < 2 := Nat.mod_lt _ (by decide)
  simp [inputSource]
  omega

private theorem source_bound (s : Statement) (h p : Nat) : inputSource s h p ≤ 2 := by
  unfold inputSource
  split <;> omega

/-- Exactly one old-child, new-child or sibling mask is set per physical input port.
The second port contributes a distinct column, including at phase zero on a leaf row. -/
theorem import_masks (s : Statement) {h phase port source : Nat} (ph : phase<4)
    (p : port<2) (v : source<3) :
    portMask port phase source ∈ flags s h phase ↔ source = inputSource s h port := by
  have b₀ := source_bound s h 0
  have b₁ := source_bound s h 1
  have ports : port = 0 ∨ port = 1 := by omega
  rcases ports with rfl|rfl <;> simp [flags, ph, portMask] <;> omega

theorem boundary_flags (s : Statement) :
    flags s 63 407 = [25,30] ∧ flags s 63 511 = [26,30,27] ∧
    flags s 127 407 = [25,30,31] ∧ flags s 127 511 = [26,30,28] ∧
    flags s 126 407 = [24] ∧ flags s 126 511 = [] := by
  simp [flags]

private theorem leaf_limb_values (u : Update) (i : Fin 8) (old new : Nat) :
    limbValue u (33+i.val) 8 old = (u.oldLeaf i).toNat ∧
    limbValue u (41+i.val) 8 new = (u.newLeaf i).toNat := by
  have bound := i.isLt
  have index : limbIndex i.val = i := Fin.ext (Nat.mod_eq_of_lt bound)
  constructor
  · unfold limbValue
    rw [if_neg (by omega), if_pos (by omega), Nat.add_sub_cancel_left, index]
  · unfold limbValue
    rw [if_pos (by omega), Nat.add_sub_cancel_left, index]

/-- These two amendments use the respective public leaves, including each marker
limb unchanged. Both share their row with the hash's first pair of import masks. -/
theorem first_import_leaves (s : Statement) (u : Fin 2) (i : Fin 8) :
    value s (u.val*32768) (33+i.val) = ((s.updates u).oldLeaf i).toNat ∧
    value s (u.val*32768) (41+i.val) = ((s.updates u).newLeaf i).toNat := by
  have casesU : u = 0 ∨ u = 1 := by
    have small := u.isLt
    rcases (by omega : u.val = 0 ∨ u.val = 1) with h|h
    · exact Or.inl (Fin.ext h)
    · exact Or.inr (Fin.ext h)
  have active : u.val*32768 = 0 ∨ u.val*32768 = 32768 := by
    rcases casesU with rfl|rfl <;> decide
  have selected : (if u.val*32768 = 0 then (0 : Fin 2) else 1) = u := by
    rcases casesU with rfl|rfl <;> decide
  simp only [value, if_pos active, selected]
  exact leaf_limb_values (s.updates u) i _ _

theorem first_import_flags (s : Statement) :
    value s 0 29 = 1 ∧ value s 0 32 = 1 ∧
    value s 32768 29 = 1 ∧ value s 32768 32 = 0 := by
  have z := source_bound s 64 0
  have o := source_bound s 64 1
  simp [value, limbValue, flags, portMask]
  omega

/-- All table entries are one-bit selectors or exact u32 public limbs. They fit
strictly below the Goldilocks modulus before any field embedding. -/
theorem value_canonical (s : Statement) (address col : Nat) :
    value s address col < QuerySampler.modulus := by
  have word (u : UInt32) : u.toNat < QuerySampler.modulus := by
    have bound := u.toNat_lt
    change u.toNat < 18446744069414584321
    omega
  unfold value
  dsimp only
  split
  · unfold limbValue
    repeat' split
    all_goals first | apply word | decide
  · split <;> decide

open Lean.Grind
attribute [local instance] Semiring.natCast

def rows (B : Type) [Field B] (s : Checked) (i : Fin 704) (j : Fin 49) : B :=
  (value s.statement (SparsePublicTable.position i.val) j.val : B)

theorem rows_from_writes (B : Type) [Field B] (s : Checked) (i : Fin 704) (j : Fin 49) :
    (observed s.statement (SparsePublicTable.position i.val) j.val).map (fun n => (n:B)) =
      some (rows B s i j) := by
  have kept : SparsePublicTable.position i.val ∈ addresses :=
    generated_positions ▸ List.mem_map.mpr ⟨i.val,List.mem_range.mpr i.isLt,rfl⟩
  have ⟨bound,active⟩ := address_supported kept
  rw [observed_value, if_pos ⟨bound, (flags_present ..).mpr active⟩]
  rfl

end Fastpq.SmtFixedRows
