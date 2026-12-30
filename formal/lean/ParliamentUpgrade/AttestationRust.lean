import ParliamentUpgrade.ActivationRustSource
import ParliamentUpgrade.CertifiedActivation

/-! Successful Rust attestation submissions build the exact evidence consumed by certified
activation. The standard library's binary search on a strictly sorted vector returns an
equal-key position or the insertion position. Both possibilities use the actual Vec write. -/

-- Rust: crates/iroha_core/src/runtime/change_set.rs::fn scheduled(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn attest(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn check_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn record_attestation(

namespace ParliamentUpgrade.AttestationRust
open Iroha.Isi.Runtime.ChangeSets
open ActivationRust (Search recordAt admits submit Submission)

/-- The Rust library's search result together with its specified ordering partition. This
covers arbitrary insertion indexes and both empty ends. On a reachable row keys are unique. -/
inductive SearchResult (a : Attestation) : List Attestation → Search → Prop
  | found (left right : List Attestation) (old : Attestation)
      (below : ∀ x ∈ left, x.validator < a.validator) (equal : old.validator = a.validator)
      (above : ∀ x ∈ right, a.validator < x.validator) :
      SearchResult a (left ++ old :: right) (.found left.length)
  | vacant (left right : List Attestation)
      (below : ∀ x ∈ left, x.validator < a.validator) (above : ∀ x ∈ right, a.validator < x.validator) :
      SearchResult a (left ++ right) (.vacant left.length)

/-- Every reachable sorted row admits a partition at the submitted validator key. -/
theorem search_total (a : Attestation) {xs} (h : Sorted xs) : ∃ i, SearchResult a xs i := by
  induction xs with
  | nil => exact ⟨_, .vacant [] [] (by simp) (by simp)⟩
  | cons x xs ih =>
    by_cases lo : x.validator < a.validator
    · obtain ⟨i, sr⟩ := ih h.2
      cases sr with
      | found l r old hl he hr =>
        exact ⟨_, .found (x :: l) r old (by simpa using And.intro lo hl) he hr⟩
      | vacant l r hl hr =>
        exact ⟨_, .vacant (x :: l) r (by simpa using And.intro lo hl) hr⟩
    · by_cases eq : x.validator = a.validator
      · exact ⟨_, .found [] xs x (by simp) eq (by simpa [← eq] using h.1)⟩
      · have lt : a.validator < x.validator := by omega
        exact ⟨_, .vacant [] (x :: xs) (by simp) (by
          simp only [List.forall_mem_cons]
          exact ⟨lt, fun k hk => Nat.lt_trans lt (h.1 k hk)⟩)⟩

private theorem insert_at_split (l r : List Attestation) (a : Attestation) :
    (l ++ r).insertIdx l.length a = l ++ a :: r := by
  induction l with
  | nil => simp
  | cons h l ih => simpa using ih

/-- Both Vec operations at the returned index implement latest-per-validator replacement.
The equality is on the whole ordered payload vector, including every other signature. -/
theorem record_at_refines {a xs i} (h : SearchResult a xs i) : recordAt xs a i = recordAtt a xs := by
  cases h with
  | found l r old below equal above | vacant l r below above =>
    have leftKeep : l.filter (fun x => decide (x.validator < a.validator)) = l :=
      List.filter_eq_self.mpr (by simpa using below)
    have rightKeep : r.filter (fun x => decide (a.validator < x.validator)) = r :=
      List.filter_eq_self.mpr (by simpa using above)
    have leftDrop : l.filter (fun x => decide (a.validator < x.validator)) = [] :=
      List.filter_eq_nil_iff.mpr (fun x m => by simpa using Nat.not_lt_of_ge (Nat.le_of_lt (below x m)))
    have rightDrop : r.filter (fun x => decide (x.validator < a.validator)) = [] :=
      List.filter_eq_nil_iff.mpr (fun x m => by simpa using Nat.not_lt_of_ge (Nat.le_of_lt (above x m)))
    first
    | simp [recordAt, recordAtt, leftDrop, rightDrop, leftKeep, rightKeep, equal]
    | simp [recordAt, recordAtt, insert_at_split, leftDrop, rightDrop, leftKeep, rightKeep]

theorem reachable_sorted {r xs} (h : Recorded r xs) : Sorted xs := by
  induction h with
  | empty => trivial
  | attest _ _ _ _ _ _ ih => exact recordAtt_sorted ih

/-- The abstract model checks both the current membership and the evidence
already recorded for this validator before verifying the signed payload. -/
theorem admits_supports {c : Crypto} {s : State} {r a}
    (ok : admits c.verify s.committee r a.changeSet a = true) : Supports c s a r := by
  simp [admits, bne, ActivationRust.covers, and_assoc] at ok
  obtain ⟨scheduled, pred, succ, network, root, mem, valid, _, from_, until_, rank, sig⟩ := ok
  exact ⟨scheduled, pred, succ, network, root, mem, valid, ⟨from_, until_⟩, rank, sig⟩

/-- Successful publication can never shorten the retained validity horizon
or move the tested checkpoint backwards at equal expiry. -/
theorem submission_monotone {s : State} {a r i result} (c : Crypto)
    (row : s.records a.changeSet = some r)
    (ok : submit c.verify s a i = some result) :
    ∀ old ∈ r.attestations, old.validator = a.validator → AtLeast a old := by
  unfold submit at ok
  simp only [row, bind, Option.bind] at ok
  split at ok
  · cases ok
  · rename_i hs
    simp only [Bool.or_eq_true, Bool.not_eq_true', not_or, Bool.not_eq_false] at hs
    exact noRegression_iff.mp (admits_supports (s := s) (c := c) (a := a) (r := r) hs.2).monotone

/-- A successful publication uses a member of the validated slot at this transaction's
height. It can be fed directly into submission_recorded with that committee. -/
theorem submission_at {s : State} {a search result} (c : Crypto)
    (committeeAt : Nat → Option (List Nat))
    (ok : ActivationRust.submitAt c.verify committeeAt s a search = some result) :
    ∃ members, committeeAt s.height = some members ∧ a.validator ∈ members ∧
      submit c.verify {s with committee := members} a search = some result := by
  cases slot : committeeAt s.height with
  | none => simp [ActivationRust.submitAt, slot] at ok
  | some members =>
    simp only [ActivationRust.submitAt, slot, bind, Option.bind] at ok
    refine ⟨members, rfl, ?_, ok⟩
    unfold submit at ok
    cases row : s.records a.changeSet with
    | none => simp [row] at ok
    | some r =>
      simp only [row, bind, Option.bind] at ok
      split at ok
      · cases ok
      · rename_i hs
        simp only [Bool.or_eq_true, Bool.not_eq_true', not_or, Bool.not_eq_false] at hs
        exact (admits_supports (c := c)
          (s := {s with committee := members}) (a := a) (r := r) hs.2).member

/-- Starting from the row stored under its change-set identity, every successful Rust
submission publishes model-recorded evidence under that same key and emits its signer. -/
theorem submission_recorded {r : Record} {xs a s result search} (c : Crypto)
    (prior : Recorded r xs) (id : a.changeSet = r.changeSet.id)
    (row : s.records a.changeSet = some {r with attestations := xs})
    (index : SearchResult a xs search)
    (ok : submit c.verify s a search = some result) :
    Recorded r (recordAt xs a search) ∧
    result.records = (attestAfter a s).records ∧ result.event = (a.changeSet, a.validator) := by
  unfold submit at ok
  simp only [row, bind, Option.bind] at ok
  split at ok
  · cases ok
  · rename_i hs
    have admit : admits c.verify s.committee {r with attestations := xs} a.changeSet a = true := by
      simp only [Bool.or_eq_true, Bool.not_eq_true', not_or, Bool.not_eq_false] at hs
      exact hs.2
    have support := admits_supports (s := s) admit
    cases ok
    rw [record_at_refines index]
    exact ⟨.attest prior c s id row (attestGuards_ok.mpr ⟨_, row, support⟩),
      by simp [attestAfter, row], rfl⟩

/-- A history of successful Rust submissions uses each iteration's own committee, signature
verification, search result and retrieved World row. -/
inductive Trace (r : Record) : List Attestation → Prop
  | empty : Trace r []
  | submit {xs a s result i} (previous : Trace r xs) (c : Crypto)
      (id : a.changeSet = r.changeSet.id) (row : s.records a.changeSet = some {r with attestations := xs})
      (search : SearchResult a xs i) (ok : ActivationRust.submit c.verify s a i = some result) :
      Trace r (recordAt xs a i)

theorem trace_recorded {r xs} (h : Trace r xs) : Recorded r xs := by
  induction h with
  | empty => exact .empty
  | submit _ c id row search ok ih => exact (submission_recorded c ih id row search ok).1

end ParliamentUpgrade.AttestationRust
