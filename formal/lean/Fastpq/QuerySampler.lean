import Std

/-! Round ten of the q77 fixed SHAKE tape, starting after little-endian word decoding.
The output is the sorted set of the first 77 distinct eligible residues. All 87
canonical candidates must exist even if 77 distinct residues appear earlier. -/
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_COUNT:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_CANDIDATES:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_RAW_WORDS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const LDE_ROWS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/poseidon.rs::const MODULUS: u64
-- Rust: crates/fastpq_isi/src/poseidon.rs::const FIELD_MODULUS:

namespace Fastpq.QuerySampler

def modulus : Nat := 2^64 - 2^32 + 1
def domain : Nat := 8388608
def limit : Nat := modulus - modulus % domain
def candidates : List Nat → List Nat := List.filter (· < modulus)

/-- The 87-word prefix is taken before testing the multiple-of-domain cutoff. -/
def positions (raw : List Nat) : List Nat :=
  (((candidates raw).take 87).filter (· < limit)).map (· % domain)

/-- Take discoveries in arrival order. Removing later copies of a discovery
implements the membership test on subsequent candidates in the Rust loop. -/
def choose : Nat → List Nat → Option (List Nat)
  | 0, _ => some []
  | _ + 1, [] => none
  | n + 1, x :: xs => (choose n (xs.filter (fun y => !(y == x)))).map (x :: ·)

/-- Exact round extent and both exhaustion checks, assuming allocation succeeds.
The Result errors for wrong length and exhaustion both project to `none`. -/
def decode (raw : List Nat) : Option (List Nat) :=
  if raw.length = 93 ∧ 87 ≤ (candidates raw).length then
    (choose 77 (positions raw)).map (·.mergeSort)
  else none

theorem choose_first_distinct (n : Nat) (xs : List Nat) :
    choose n xs = if n ≤ xs.eraseDups.length then some (xs.eraseDups.take n) else none := by
  induction n generalizing xs with
  | zero => simp [choose]
  | succ n ih =>
    cases xs with
    | nil => simp [choose]
    | cons x xs =>
      simp only [choose, List.eraseDups_cons, List.length_cons, Nat.succ_le_succ_iff,
        List.take_succ_cons, ih]
      split <;> simp_all

/-- Every tape terminates. It succeeds exactly when the full candidate quota
exists and the first 87 canonical words contain enough distinct eligible residues. -/
theorem exact_result (raw : List Nat) :
    decode raw =
      if raw.length = 93 ∧ 87 ≤ (candidates raw).length ∧ 77 ≤ (positions raw).eraseDups.length then
        some (((positions raw).eraseDups.take 77).mergeSort)
      else none := by
  simp only [decode, choose_first_distinct]
  split <;> split <;> simp_all

private theorem distinct (xs : List Nat) : xs.eraseDups.Nodup := by
  cases xs with
  | nil => simp
  | cons x xs =>
    rw [List.eraseDups_cons, List.nodup_cons]
    exact ⟨by simp [List.mem_eraseDups], distinct (xs.filter (fun y => !(y == x)))⟩
termination_by xs.length
decreasing_by have := List.length_filter_le (fun y => !(y == x)) xs; simp; omega

/-- Accepted indices are in range, strictly increasing, and exactly 77 in number. -/
theorem accepted_geometry {raw out : List Nat} (h : decode raw = some out) :
    out.length = 77 ∧ out.Pairwise (· < ·) ∧ ∀ i ∈ out, i < domain := by
  rw [exact_result] at h
  split at h
  next ok =>
    cases h
    let first := (positions raw).eraseDups.take 77
    have nodup : first.mergeSort.Nodup :=
      ((distinct _).sublist (List.take_sublist ..)).perm (List.mergeSort_perm first _).symm
    have sorted : first.mergeSort.Pairwise (· ≤ ·) := by
      simpa using List.pairwise_mergeSort (le := fun a b : Nat => decide (a ≤ b))
        (by simp; omega) (by simp; omega) first
    refine ⟨by simp [Nat.min_eq_left ok.2.2], ?_, ?_⟩
    · exact (List.pairwise_and_iff.mpr ⟨sorted, nodup⟩).imp (by intro a b hab; omega)
    · intro i hi
      have mem := (List.take_sublist 77 _).subset (List.mem_mergeSort.mp hi)
      have hm := List.mem_eraseDups.mp mem
      obtain ⟨x, _, rfl⟩ := List.mem_map.mp hm
      exact Nat.mod_lt _ (by decide : 0 < domain)
  next => contradiction

/-! Concrete boundaries from the Rust q77 decoder tests. -/
set_option maxRecDepth 8192 in
example : decode ((List.range 77) ++ List.replicate 16 (2^64 - 1)) = none := by decide

set_option maxRecDepth 8192 in
example : decode (List.replicate 93 0) = none := by decide

set_option maxRecDepth 8192 in
set_option maxHeartbeats 2000000 in
example : decode (List.replicate 6 (2^64 - 1) ++ [limit, limit] ++
    (List.range 77).reverse ++ List.replicate 8 0) = some (List.range 77) := by
  rw [exact_result, if_pos (by decide)]
  congr 1
  have order : ((positions (List.replicate 6 (2^64 - 1) ++ [limit, limit] ++
      (List.range 77).reverse ++ List.replicate 8 0)).eraseDups.take 77) =
      (List.range 77).reverse := by decide
  rw [order]
  apply List.Perm.eq_of_pairwise (le := (· ≤ ·)) (by intros; omega) _ List.pairwise_le_range
    ((List.mergeSort_perm _ _).trans (List.reverse_perm _))
  simpa using List.pairwise_mergeSort (le := fun a b : Nat => decide (a ≤ b))
    (by simp; omega) (by simp; omega) (List.range 77).reverse

end Fastpq.QuerySampler
