import FastpqDeployTapeMagnitude

/-! Quantity fields in the pinned 512-byte effect layout. The address
search consults the operation at the start of the containing slot. The
five adjacent 40-byte fields fit inside its 440-byte operation area.
Tables with other strides never supply an operation.

The argument concerns the offsets of DeployTapeMagnitude and
DeployTapeSlots. External digit buffers still require distinct storage. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub enum FastpqExecutionEffectKindV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionEffectV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl<'a> From<&'a FastpqExecutionEffectV1> for FastpqExecutionEffectRefV1<'a> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
namespace Fastpq.Security.DeployTapeLocations
open DeployTapeStorage (Region apart Separate array valid)
open DeployTapeSlots (find part located)
open DeployTapeMagnitude (starts active five found locations fields)
open DeployTapeHeap (State regions)
open DeployArchiveRead (Full)
open FundedTape (Op Quantity)
set_option maxRecDepth 8192
set_option maxHeartbeats 450000

def Whole (rs : List Region) :=
  ∀ r ∈ rs, (∀ i, r.content.operation i = none) ∨ r.size % 512 = 0

private theorem blank {α : Type} (a stride : Nat) (xs : List α)
    (code : Nat → α → DeployResult.Image) :
    ∀ i, (array a stride xs code).content.operation i = none := by
  intro i
  simp only [array]
  split
  · cases xs[i/stride]? <;> rfl
  · rfl

theorem heap (s : State) (r : Full) : Whole (regions s r) := by
  intro t mem
  simp only [regions,List.mem_cons] at mem
  rcases mem with rfl | rfl | rfl | rfl | tail
  · exact .inl (fun _ => rfl)
  · unfold DeployTapeHeap.entryTable
    exact .inl (blank _ _ _ _)
  · unfold DeployTapeHeap.leafTable
    exact .inl (blank _ _ _ _)
  · unfold DeployTapeHeap.tapeTable
    exact .inl (blank _ _ _ _)
  · obtain ⟨p,_,rfl⟩ := List.mem_map.mp tail
    exact .inr (Nat.mul_mod_right 512 _)

variable {rs : List Region} {a b i : Nat} {op : Op}

theorem geometry (start : i ∈ starts op) :
    i % 8 = 0 ∧ i + 40 ≤ 440 ∧ ∀ j ∈ starts op, i < j → i + 40 ≤ j := by
  cases op <;> simp [starts,five] at start ⊢ <;> omega

theorem startsAt (on : active rs a = true) :
    ∃ op i, find a rs = some (op,i) ∧ i ∈ starts op := by
  unfold active at on
  cases hit : find a rs with
  | none => simp [hit] at on
  | some p =>
    rcases p with ⟨op,i⟩
    exact ⟨op,i,rfl,by simpa [hit] using on⟩

/-- The effect slot and its operation remain the same for every byte
of a Quantity. The index returned by find advances by the byte offset. -/
theorem extent (ok : rs.Pairwise apart) (whole : Whole rs)
    (hit : find a rs = some (op,i)) (start : i ∈ starts op) :
    ∃ t ∈ rs, t.base ≤ a ∧ a + 40 ≤ t.base + t.size ∧
      (a-t.base) % 512 = i ∧
      ∀ j, j < 40 → find (a+j) rs = some (op,i+j) := by
  obtain ⟨t,mem,lo,hi⟩ := found hit
  have base : t.base + (a-t.base) = a := by omega
  have whereAt := located ok mem (i := a-t.base) (by omega)
  rw [base,hit] at whereAt
  have p : part t (a-t.base) = some (op,i) := whereAt.symm
  unfold part at p
  split at p
  · obtain ⟨u,entry,eq⟩ := Option.map_eq_some_iff.mp p
    obtain ⟨rfl,pos⟩ := Prod.mk.inj eq
    have full : t.size % 512 = 0 := by
      rcases whole t mem with absent | size
      · rw [absent] at entry
        contradiction
      · exact size
    have limit := (geometry start).2.1
    have room : a + 40 ≤ t.base + t.size := by omega
    refine ⟨t,mem,lo,room,pos,?_⟩
    intro j lt
    have index : (a-t.base+j) / 512 = (a-t.base)/512 := by omega
    have offset : (a-t.base+j) % 512 = i+j := by omega
    have same := located ok mem (i := a-t.base+j) (by omega)
    rw [← Nat.add_assoc,base,part,index,offset,entry] at same
    exact same.trans (by simp only [show i+j < 440 by omega,↓reduceIte,Option.map_some])
  · contradiction

theorem extend (ok : rs.Pairwise apart) (whole : Whole rs) (on : active rs a = true) :
    ∃ op i, find a rs = some (op,i) ∧ i ∈ starts op ∧
      ∀ j, j < 40 → find (a+j) rs = some (op,i+j) := by
  obtain ⟨op,i,hit,start⟩ := startsAt on
  obtain ⟨_,_,_,_,_,inside⟩ := extent ok whole hit start
  exact ⟨op,i,hit,start,inside⟩

theorem owned (ok : Separate rs) (whole : Whole rs) (on : active rs a = true) :
    ∃ t ∈ rs, t.base ≤ a ∧ a + 40 ≤ t.base + t.size := by
  obtain ⟨_,_,hit,start⟩ := startsAt on
  obtain ⟨t,mem,lo,hi,_⟩ := extent ok.1 whole hit start
  exact ⟨t,mem,lo,hi⟩

theorem validField (ok : Separate rs) (whole : Whole rs) (on : active rs a = true)
    (ptr : Nat) (q : Quantity) : valid (fields a ptr q) := by
  obtain ⟨_,_,hit,start⟩ := startsAt on
  obtain ⟨t,mem,lo,hi,pos,_⟩ := extent ok.1 whole hit start
  obtain ⟨positive,aligned,limit,_⟩ := ok.2 t mem
  have multiple := (geometry start).1
  change 0 < a ∧ a % 8 = 0 ∧ a + 40 ≤ 2^64 ∧ 40 < 2^63
  omega

theorem ordered (ok : rs.Pairwise apart) (whole : Whole rs)
    (onA : active rs a = true) (onB : active rs b = true) (lt : a < b) : a+40 ≤ b := by
  by_cases far : a+40 ≤ b
  · exact far
  obtain ⟨op,i,_,start,inside⟩ := extend ok whole onA
  have hit := inside (b-a) (by omega)
  rw [Nat.add_sub_of_le (by omega : a ≤ b)] at hit
  have other : i+(b-a) ∈ starts op := by simpa [active,hit] using onB
  have := (geometry start).2.2 _ other (by omega)
  omega

theorem disjoint (ok : rs.Pairwise apart) (whole : Whole rs)
    (onA : active rs a = true) (onB : active rs b = true) (ne : a ≠ b) :
    a+40 ≤ b ∨ b+40 ≤ a := by
  rcases Nat.lt_or_gt_of_ne ne with lt | gt
  · exact .inl (ordered ok whole onA onB lt)
  · exact .inr (ordered ok whole onB onA gt)

theorem nodup (ok : rs.Pairwise apart) : (locations rs).Nodup := by
  unfold locations List.Nodup
  apply List.Pairwise.filter
  rw [List.pairwise_flatMap]
  constructor
  · intro t _
    rw [List.pairwise_map]
    exact List.Pairwise.imp (fun neq same => neq (Nat.add_left_cancel same)) List.nodup_range
  · apply ok.imp
    intro t u disj x hx y hy
    obtain ⟨i,hi,rfl⟩ := List.mem_map.mp hx
    obtain ⟨j,hj,rfl⟩ := List.mem_map.mp hy
    rw [List.mem_range] at hi hj
    unfold apart at disj
    omega

#print axioms heap
#print axioms geometry
#print axioms extent
#print axioms extend
#print axioms owned
#print axioms validField
#print axioms disjoint
#print axioms nodup
end Fastpq.Security.DeployTapeLocations
