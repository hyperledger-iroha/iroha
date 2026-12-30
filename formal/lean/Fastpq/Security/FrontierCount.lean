import Fastpq.QueryPaths
import Fastpq.Security.FiatShamir

/-! Appendix C.3. Count the leaf and parent hashes of the production
multiproof scan. Initial openings share a plan but use separate hash domains.
Each later frame opens exactly the sorted set of incoming residues. -/

-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::pub(super) fn new(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn verify_parallel_with<
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn reconstruct<
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const GROUP_LEAVES:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn maximal_queries()

namespace Fastpq.Security.FrontierCount
open QueryPaths

/-- One output per hash. Consume the sibling if and only if the current
index is even and the next known node is its right child partner. -/
def parents : List Nat → List Nat
  | [] => []
  | [i] => [i/2]
  | i::j::xs => if i % 2 = 0 ∧ j = i+1 then i/2 :: parents xs else i/2 :: parents (j::xs)

theorem scan (xs : List Nat) (sorted : xs.Pairwise (· < ·)) :
    (parents xs).length ≤ xs.length ∧ (parents xs).Pairwise (· < ·) ∧
    ∀ p ∈ parents xs, ∃ i ∈ xs, p = i/2 := by
  fun_induction parents xs with
  | case1 => simp
  | case2 i => simp
  | case3 i j xs paired ih =>
    have after := List.pairwise_cons.mp sorted.tail
    obtain ⟨len,ord,origin⟩ := ih after.2
    refine ⟨by simp only [List.length_cons]; omega,
      List.pairwise_cons.mpr ⟨?_, ord⟩, ?_⟩
    · intro p hp
      obtain ⟨k, hk, rfl⟩ := origin _ hp
      have := after.1 k hk
      omega
    · intro p hp
      rcases List.mem_cons.mp hp with rfl | tail
      · exact ⟨i,.head _,rfl⟩
      · obtain ⟨k,hk,h⟩ := origin _ tail
        exact ⟨k,.tail _ (.tail _ hk),h⟩
  | case4 i j xs single ih =>
    obtain ⟨len,ord,origin⟩ := ih sorted.tail
    refine ⟨Nat.succ_le_succ len, List.pairwise_cons.mpr ⟨?_, ord⟩, ?_⟩
    · intro p hp
      obtain ⟨k, hk, rfl⟩ := origin _ hp
      have ij := (List.pairwise_cons.mp sorted).1 j (.head _)
      rcases List.mem_cons.mp hk with rfl | tail
      · omega
      · have := (List.pairwise_cons.mp sorted.tail).1 k tail
        omega
    · intro p hp
      rcases List.mem_cons.mp hp with rfl | tail
      · exact ⟨i,.head _,rfl⟩
      · obtain ⟨k,hk,h⟩ := origin _ tail
        exact ⟨k,.tail _ hk,h⟩

private theorem width (xs : List Nat) (sorted : xs.Pairwise (· < ·)) {lo hi : Nat}
    (order : lo ≤ hi) (range : ∀ i ∈ xs, lo ≤ i ∧ i < hi) :
    lo + xs.length ≤ hi := by
  induction xs generalizing lo with
  | nil => simpa using order
  | cons i xs ih =>
    have := range i (.head _)
    obtain ⟨after, tail⟩ := List.pairwise_cons.mp sorted
    have room := ih tail (lo := i+1) (by omega) fun k hk =>
      ⟨after k hk,(range k (.tail _ hk)).2⟩
    rw [List.length_cons]
    omega

/-- At a level of height h above the leaves, the scan ascends h times. -/
def hashes : Nat → List Nat → Nat
  | 0, _ => 0
  | h+1, xs => (parents xs).length + hashes h (parents xs)

def cap : Nat → Nat
  | 0 => 0
  | h+1 => min 77 (2^h) + cap h

theorem parent_bound (h : Nat) (xs : List Nat) (sorted : xs.Pairwise (· < ·))
    (count : xs.length ≤ 77) (range : ∀ i ∈ xs, i < 2^h) : hashes h xs ≤ cap h := by
  induction h generalizing xs with
  | zero => exact Nat.le_refl _
  | succ h ih =>
    obtain ⟨len,ord,origin⟩ := scan xs sorted
    have small := Nat.le_trans len count
    have inside (p : Nat) (hp : p ∈ parents xs) : p < 2^h := by
      obtain ⟨k,hk,rfl⟩ := origin _ hp
      have := range k hk
      rw [Nat.pow_succ] at this
      omega
    have room := width _ ord (lo := 0) (hi := 2^h) (Nat.zero_le _)
      (fun p hp => ⟨Nat.zero_le _,inside _ hp⟩)
    rw [Nat.zero_add] at room
    exact Nat.add_le_add (Nat.le_min.mpr ⟨small,room⟩) (ih _ ord small inside)

private theorem unique (xs : List Nat) : xs.eraseDups.Nodup := by
  cases xs with
  | nil => simp
  | cons x xs =>
    rw [List.eraseDups_cons, List.nodup_cons]
    exact ⟨by simp [List.mem_eraseDups], unique (xs.filter (fun y => !(y == x)))⟩
termination_by xs.length
decreasing_by have := List.length_filter_le (fun y => !(y == x)) xs; simp; omega

private theorem subset_length {A : Type} {xs ys : List A} (nd : xs.Nodup)
    (sub : xs ⊆ ys) : xs.length ≤ ys.length := by
  classical
  induction xs generalizing ys with
  | nil => exact Nat.zero_le _
  | cons x xs ih =>
    obtain ⟨fresh,rest⟩ := List.nodup_cons.mp nd
    have present := sub (.head _)
    have count := ih (ys := ys.erase x) rest fun z hz =>
      (List.mem_erase_of_ne (show z ≠ x from fun eq => fresh (eq ▸ hz))).mpr (sub (.tail _ hz))
    rw [List.length_erase_of_mem present] at count
    have := List.length_pos_of_mem present
    rw [List.length_cons]
    omega

variable {F : Type}

theorem group_geometry (known : Samples F) (w : Nat) (pos : 0 < w) :
    (groups w known).length ≤ known.length ∧ (groups w known).Pairwise (· < ·) ∧
    ∀ g ∈ groups w known, g < w := by
  let raw := known.map fun e => e.1 % w
  have nodup : (groups w known).Nodup :=
    (unique raw).perm (List.mergeSort_perm raw.eraseDups _).symm
  have sorted : (groups w known).Pairwise (· ≤ ·) := by
    simpa [groups,raw] using List.pairwise_mergeSort (le := fun a b : Nat => decide (a ≤ b))
      (by simp; omega) (by simp; omega) raw.eraseDups
  refine ⟨?_,(List.pairwise_and_iff.mpr ⟨sorted,nodup⟩).imp (by intro a b hab; omega),?_⟩
  · have bound := subset_length (ys := raw) nodup fun _ h => List.mem_eraseDups.mp
      (List.mem_mergeSort.mp h)
    simpa [raw] using bound
  · intro g hg
    obtain ⟨e,_,rfl⟩ := mem_groups.mp hg
    exact Nat.mod_lt _ pos

def tree (h : Nat) (xs : List Nat) := xs.length + hashes h xs

def rounds : List (Frame F) → Nat
  | [] => 0
  | r :: rs => tree r.width.log2 r.indices + rounds rs

def allowance : List Nat → Nat
  | [] => 0
  | h :: hs => 77 + cap h + allowance hs

theorem rounds_bound [DecidableEq F] {rs : List (Frame F)} {known : Samples F}
    {terminal : List F} (ok : verify terminal rs known = true) (count : known.length ≤ 77)
    (hs : List Nat) (shape : rs.map (fun r => r.width) = hs.map (fun h => 2^h)) :
    rounds rs ≤ allowance hs := by
  induction rs generalizing known hs with
  | nil => exact Nat.zero_le _
  | cons r rs ih =>
    cases hs with
    | nil => simp at shape
    | cons h hs =>
      simp only [List.map_cons,List.cons.injEq] at shape
      simp only [verify, Bool.and_eq_true] at ok
      obtain ⟨valid,tail⟩ := ok
      simp only [roundOK, Bool.and_eq_true, decide_eq_true_eq] at valid
      obtain ⟨⟨⟨⟨pos,_,exactPlan⟩,_⟩,_⟩,_⟩ := valid
      have sizes := group_geometry known r.width pos
      rw [← exactPlan] at sizes
      have len := Nat.le_trans sizes.1 count
      have next := ih tail (by simpa [advance] using len) hs shape.2
      rw [rounds, allowance, shape.1, Nat.log2_two_pow]
      exact Nat.add_le_add (Nat.add_le_add len (parent_bound h _ sizes.2.1 len
        (by rw [← shape.1]; exact sizes.2.2))) next

/-- Both private trees, the five grouped trees, the terminal and its
duplicate-child parent, nine chain links, one answer digest and ten tapes. -/
def work (qs : List Nat) (rs : List (Frame F)) : Nat :=
  2 * tree 23 qs + rounds rs + 2 + 9 + 1 + 10

theorem profile : 2 * (77 + cap 23) + allowance [19,15,12,9,7] = 5971 := by decide +kernel

theorem accepted [DecidableEq F] {tape qs : List Nat} {valueAt : Nat → F}
    {rs : List (Frame F)} {terminal : List F}
    (decoded : QuerySampler.decode tape = some qs)
    (ok : verifyQ77 tape valueAt rs terminal = true) : work qs rs ≤ 5993 := by
  obtain ⟨count,sorted,range⟩ := QuerySampler.accepted_geometry decoded
  have initial := parent_bound 23 qs sorted (Nat.le_of_eq count) range
  simp only [verifyQ77,decoded,Bool.and_eq_true,decide_eq_true_eq] at ok
  have shape := congrArg (List.map Prod.fst) ok.1.1
  have rest := rounds_bound ok.2 (by simp [count]) [19,15,12,9,7]
    (by simpa only [List.map_map, Function.comp_def] using shape)
  have := profile
  unfold work tree
  omega

theorem budget : 2 * (77 + cap 23) + allowance [19,15,12,9,7] + 2 + 9 + 1 + 10 =
    Quantum.calls := by rw [profile,Quantum.calls_eq]

open Lean.Grind CompressedRecord

/-- A verifier record contains a subset of the addresses in the call log.
Its distinct factors fit the readout budget even if the log repeats entries. -/
theorem verified [DecidableEq F] {tape qs : List Nat} {valueAt : Nat → F}
    {rs : List (Frame F)} {terminal : List F}
    (decoded : QuerySampler.decode tape = some qs)
    (ok : verifyQ77 tape valueAt rs terminal = true)
    (log : Fin (work qs rs) → Fastpq.Security.Oracle.Address)
    {K R : Type} [Field K] [CommRing R] {o : Fastpq.Security.Oracle.Alphabet}
    {coins zs D : List K} {p : Fastpq.Security.Oracle.Parser o} {r : Quantum.Record R Index}
    (d : Fastpq.Security.Oracle.Table) (fs : List (Factor R o))
    (distinct : (d.map Prod.fst ++ fs.map Factor.address).Nodup)
    (observed : ∀ f ∈ fs, ∃ i, log i = f.address)
    (row : r = CompressedRecord.record fs r.input (FiatShamir.check p d fs))
    (recovered : FiatShamir.Recovered coins zs D p (FiatShamir.rebuild d fs (selected fs))) :
    FiatShamir.Verified coins zs D p r := by
  have sub : fs.map Factor.address ⊆ List.ofFn log := by
    intro a ha
    obtain ⟨f,hf,rfl⟩ := List.mem_map.mp ha
    exact List.mem_ofFn.mpr (observed f hf)
  have len := subset_length (List.nodup_append.mp distinct).2.1 sub
  rw [List.length_map,List.length_ofFn] at len
  exact ⟨d,fs,distinct,Quantum.calls_eq.symm ▸ Nat.le_trans len (accepted decoded ok),row,recovered⟩

/-- The parity-first, repeated seven-bit pattern from maximal_queries.
Only the index planner runs here. Fold values and hashes are irrelevant
to the number of openings. -/
private def preflight : List Nat :=
  let odd := fun n : Nat => (List.range 7).countP n.testBit % 2 == 1
  let all := List.range 128
  let inputs := ((all.filter odd ++ all.filter fun i => !(odd i)).take 77)
  (inputs.map fun i => (i ||| (i <<< 7) ||| (i <<< 14) ||| (i <<< 21)) &&& (2^23-1)).mergeSort

private def preflightFrames : List (Frame Unit) :=
  let oracles := q77Geometry.map fun (w,a) =>
    ({width := w, arity := a, fold := fun _ _ => (), authenticate := fun _ => false,
      fiber := fun _ => []} : QueryPaths.Oracle Unit)
  encode oracles (preflight.map fun i => (i,()))

-- Executable cross-check of the Rust preflight example, independent of
-- the universal kernel proof of the ceiling above.
#guard tree 23 preflight == 1436
#guard (preflightFrames.map fun r => tree r.width.log2 r.indices) == [1128,820,589,358,204]
#guard work preflight preflightFrames == 5993

end Fastpq.Security.FrontierCount
