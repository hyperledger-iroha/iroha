import ParliamentUpgrade.AttestationRust
import ParliamentUpgrade.ActivationRust

/-! Activation support from native submissions. The journal lists the most recent input
first. An accepted replacement preserves or increases the signer's evidence rank. Refusals leave
the World row untouched. The committee may change between journal entries, and between the
last entry and activation: a vote names its validator, never a committee. -/
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn attest(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn check_attestation(
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn record_attestation(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn committee_supports(

namespace ParliamentUpgrade.AttestationCoverage
open Iroha.Isi.Runtime.ChangeSets
open AttestationRust (Trace SearchResult)
open ActivationRust (recordAt submit)

inductive Entry | accepted (vote : Attestation) | refused (vote : Attestation)

/-- History of attempts on one row, with each call observing its own World and committee. -/
inductive Journal (r : Record) (initial : List Attestation) : List Entry → List Attestation → Prop
  | start : Journal r initial [] initial
  | accept {log xs a s i result} (prior : Journal r initial log xs) (c : Crypto)
      (key : a.changeSet = r.changeSet.id)
      (row : s.records a.changeSet = some {r with attestations := xs}) (atIndex : SearchResult a xs i)
      (ok : submit c.verify s a i = some result) :
      Journal r initial (.accepted a :: log) (recordAt xs a i)
  | reject {log xs a s i} (prior : Journal r initial log xs) (c : Crypto)
      (key : a.changeSet = r.changeSet.id)
      (row : s.records a.changeSet = some {r with attestations := xs})
      (noWrite : submit c.verify s a i = none) :
      Journal r initial (.refused a :: log) xs

theorem native_trace {r initial log xs} (h : Journal r initial log xs) (start : Trace r initial) : Trace r xs := by
  induction h with
  | start => exact start
  | accept _ c key row idx ok ih => exact .submit ih c key row idx ok
  | reject _ _ _ _ _ ih => exact ih

/-- Search back to the latest successful input for this validator. If the journal has
none, the initial World row supplies the retained vote. -/
def Retained (initial : List Attestation) (v : Nat) (a : Attestation) : List Entry → Prop
  | [] => a ∈ initial ∧ a.validator = v
  | .accepted x :: rest => if x.validator = v then a = x else Retained initial v a rest
  | .refused _ :: rest => Retained initial v a rest

private theorem recorded_iff {x a : Attestation} {xs : List Attestation} :
    a ∈ recordAtt x xs ↔ a = x ∨ (a ∈ xs ∧ a.validator ≠ x.validator) := by
  refine ⟨mem_recordAtt, ?_⟩
  rintro (rfl | ⟨mem, ne⟩)
  · simp [recordAtt]
  · rcases Nat.lt_or_gt_of_ne ne with lo | hi
    · simp [recordAtt, mem, lo]
    · simp [recordAtt, mem, hi]

theorem retained_iff {r initial log xs} (j : Journal r initial log xs) (v a) :
    Retained initial v a log ↔ a ∈ xs ∧ a.validator = v := by
  induction j with
  | start => rfl
  | @accept log xs x s i result prev c key row idx ok ih =>
    rw [AttestationRust.record_at_refines idx, recorded_iff]
    by_cases eq : x.validator = v
    · simp only [Retained, eq, if_true]
      constructor
      · rintro rfl; exact ⟨Or.inl rfl, eq⟩
      · rintro ⟨e | ⟨_, ne⟩, av⟩
        · exact e
        · exact False.elim (ne av)
    · simp only [Retained, if_neg eq, ih]
      constructor
      · rintro ⟨m, av⟩; exact ⟨Or.inr ⟨m, fun h => eq (h.symm.trans av)⟩, av⟩
      · rintro ⟨e | ⟨m, _⟩, av⟩
        · subst a; contradiction
        · exact ⟨m, av⟩
  | reject _ _ _ _ _ ih => exact ih

/-- Support at block start depends exactly on each current validator's latest successful
submission, checked again against the activation committee, window, and signature. -/
theorem support_iff_latest {r initial log xs} (j : Journal r initial log xs) (b : Upgrade.Block) :
    ActivationRust.committeeSupports b.verify b.committee xs r.changeSet.id b.height = true ↔
    ∀ v ∈ b.committee, ∃ a, Retained initial v a log ∧
      Upgrade.Counted b.verify v r.changeSet.id b.height a := by
  rw [ActivationRust.support_refines, Upgrade.support_iff]
  constructor <;> intro all v hv
  · obtain ⟨a, mem, counts⟩ := all v hv
    exact ⟨a, (retained_iff j v a).mpr ⟨mem, counts.signer⟩, counts⟩
  · obtain ⟨a, keep, counts⟩ := all v hv
    exact ⟨a, ((retained_iff j v a).mp keep).1, counts⟩

/-- Newly added members with no submission, or members whose retained payload does not
count at the activation height, prevent unanimous support. -/
theorem missing_current_vote {r initial log xs} (j : Journal r initial log xs) {b : Upgrade.Block}
    {v} (member : v ∈ b.committee)
    (missing : ∀ a, Retained initial v a log →
      ¬ Upgrade.Counted b.verify v r.changeSet.id b.height a) :
    ActivationRust.committeeSupports b.verify b.committee xs r.changeSet.id b.height = false := by
  apply Bool.eq_false_iff.mpr
  intro ok
  obtain ⟨a, keep, counts⟩ := (support_iff_latest j b).mp ok v member
  exact missing a keep counts

private theorem retained_origin {initial v a} {log : List Entry} (kept : Retained initial v a log) :
    a ∈ initial ∨ Entry.accepted a ∈ log := by
  induction log with
  | nil => exact Or.inl kept.1
  | cons entry rest ih =>
    cases entry with
    | accepted x =>
      by_cases signer : x.validator = v
      · have same : a = x := by simpa [Retained, signer] using kept
        exact Or.inr (by simp [same])
      · exact (ih (by simpa [Retained, signer] using kept)).imp_right (List.mem_cons_of_mem _)
    | refused x => exact (ih kept).imp_right (List.mem_cons_of_mem _)

/-- Refusals and former validators' submissions cannot make up for a missing current member. -/
theorem absent_validator {r initial log xs} (j : Journal r initial log xs) {b : Upgrade.Block}
    {v} (member : v ∈ b.committee) (empty : ∀ a ∈ initial, a.validator ≠ v)
    (absent : ∀ a, Entry.accepted a ∈ log → a.validator ≠ v) :
    ActivationRust.committeeSupports b.verify b.committee xs r.changeSet.id b.height = false := by
  apply missing_current_vote j member
  intro a kept counted
  rcases retained_origin kept with present | submitted
  · exact empty a present counted.signer
  · exact absent a submitted counted.signer

/-- A committee change voids no continuing member's support. The latest accepted vote was
admitted under whatever committee sat then (the journal's own State); it still supplies its
validator's support for any later activation committee, at any height where it counts. -/
theorem retained_across_rotation {r initial log xs a} (j : Journal r initial (.accepted a :: log) xs)
    {b : Upgrade.Block} (counted : Upgrade.Counted b.verify a.validator r.changeSet.id b.height a) :
    ∃ x ∈ xs, Upgrade.Counted b.verify a.validator r.changeSet.id b.height x :=
  ⟨a, ((retained_iff j a.validator a).mp (by simp [Retained])).1, counted⟩

/-- Unanimity over the activation committee from votes accepted under earlier committees:
every member's latest retained vote counts, whichever committee admitted it. -/
theorem rotated_support {r initial log xs} (j : Journal r initial log xs) {b : Upgrade.Block}
    (latest : ∀ v ∈ b.committee, ∃ a, Retained initial v a log ∧
      Upgrade.Counted b.verify v r.changeSet.id b.height a) :
    ActivationRust.committeeSupports b.verify b.committee xs r.changeSet.id b.height = true :=
  (support_iff_latest j b).mpr latest

/-- Every admitted input covers the complete nonempty interval, including its last height. -/
structure FullWindow (r : Record) (a : Attestation) : Prop where
  valid : validWindow r.changeSet.effective r.window = true
  starts : a.validFrom ≤ r.changeSet.effective
  ends : r.changeSet.effective + r.window ≤ a.validUntil

/-- Signed inputs for one committee. Every payload names the full native change and
counts at the given block, and every current validator has supplied an input. -/
structure Covers (b : Upgrade.Block) (r : Record) (inputs : List Attestation) : Prop where
  valid : ∀ a ∈ inputs, BoundTo a r.changeSet ∧ a.validator ∈ b.committee ∧ FullWindow r a ∧
    Upgrade.Counted b.verify a.validator r.changeSet.id b.height a
  complete : ∀ v ∈ b.committee, ∃ a ∈ inputs, a.validator = v

private theorem latest_covered {b r inputs} (covers : Covers b r inputs) (initial : List Attestation) :
    ∀ v ∈ b.committee, ∃ a, Retained initial v a (inputs.map Entry.accepted) ∧
      Upgrade.Counted b.verify v r.changeSet.id b.height a := by
  intro v hv
  obtain ⟨x, mem, fromV⟩ := covers.complete v hv
  have get (inputs : List Attestation) (member : x ∈ inputs) (valid : ∀ a ∈ inputs,
      Upgrade.Counted b.verify a.validator r.changeSet.id b.height a) :
      ∃ a, Retained initial v a (inputs.map Entry.accepted) ∧ Upgrade.Counted b.verify v r.changeSet.id b.height a := by
    induction inputs with
    | nil => cases member
    | cons a as ih =>
      by_cases eq : a.validator = v
      · exact ⟨a, by simp [Retained, eq], eq ▸ valid a (.head _)⟩
      · have tail : x ∈ as := (List.mem_cons.mp member).resolve_left (fun h => eq (h ▸ fromV))
        obtain ⟨p, keep, counted⟩ := ih tail (fun x m => valid x (.tail _ m))
        exact ⟨p, by simpa [Retained, eq] using keep, counted⟩
  exact get inputs mem (fun a m => (covers.valid a m).2.2.2)

/-- Both successful and refused calls correspond to a concrete submission. -/
def Entry.input : Entry → Attestation
  | .accepted a | .refused a => a

private theorem origin {r initial log xs a} (j : Journal r initial log xs) (m : a ∈ xs) :
    a ∈ initial ++ log.map Entry.input := by
  apply List.mem_append.mpr
  rcases retained_origin ((retained_iff j a.validator a).mpr ⟨m, rfl⟩) with old | accepted
  · exact Or.inl old
  · exact Or.inr (List.mem_map.mpr ⟨_, accepted, rfl⟩)

/-- For each older statement a statement of at least its rank remains for its signer. -/
def Dominates (votes earlier : List Attestation) : Prop :=
  ∀ old ∈ earlier, ∃ a ∈ votes, a.validator = old.validator ∧ AtLeast a old

private theorem after_write {xs a i} (idx : SearchResult a xs i)
    (rank : ∀ old ∈ xs, old.validator = a.validator → AtLeast a old) :
    Dominates (recordAt xs a i) xs := by
  rw [AttestationRust.record_at_refines idx]
  intro old m
  by_cases same : old.validator = a.validator
  · exact ⟨a, recorded_iff.mpr (.inl rfl), same.symm, rank old m same⟩
  · exact ⟨old, recorded_iff.mpr (.inr ⟨m, same⟩), rfl, .inr ⟨rfl, Nat.le_refl _⟩⟩

private theorem chain {xs ys zs} (newer : Dominates zs ys) (older : Dominates ys xs) :
    Dominates zs xs := by
  intro old m
  obtain ⟨y, ym, signer, rank⟩ := older old m
  obtain ⟨z, zm, signer', rank'⟩ := newer y ym
  exact ⟨z, zm, signer'.trans signer, atLeast_trans rank' rank⟩

/-- Monotonicity holds for any journal, including refusals and changes of committee. -/
theorem journal_monotone {r initial log xs} (j : Journal r initial log xs) : Dominates xs initial := by
  induction j with
  | start => exact fun x m => ⟨x, m, rfl, .inr ⟨rfl, Nat.le_refl _⟩⟩
  | accept _ c _ row idx ok ih =>
    exact chain (after_write idx (AttestationRust.submission_monotone c row ok)) ih
  | reject _ _ _ _ _ ih => exact ih

/-- A regressing relay has an actual earlier statement with a higher rank. -/
private theorem blocker {a xs} (denied : noRegression a xs ≠ true) :
    ∃ old ∈ xs, old.validator = a.validator ∧ AtLeast old a := by
  have failed := Bool.eq_false_iff.mpr denied
  simp only [noRegression, List.all_eq_false, decide_eq_true_eq] at failed
  obtain ⟨old, m, h⟩ := failed
  refine ⟨old, m, ?_, ?_⟩
  · by_cases eq : old.validator = a.validator
    · exact eq
    · exact False.elim (h fun same => False.elim (eq same))
  · have older : ¬ AtLeast a old := fun rank => h fun _ => rank
    unfold AtLeast at older ⊢
    omega

/-- Inputs and journals are newest first. Only an all-accepted journal needs
each input to match or improve on all preceding evidence for the same signer. -/
def InOrder (initial : List Attestation) : List Attestation → Prop
  | [] => True
  | a :: tail =>
    (∀ old ∈ initial ++ tail, old.validator = a.validator → AtLeast a old) ∧ InOrder initial tail

/-- Every input was attempted in order and the retained row dominates all inputs.
With nondecreasing inputs every attempt also has a successful publication. -/
structure Delivery (r : Record) (initial inputs votes : List Attestation) : Prop where
  attempts : ∃ log, Journal r initial log votes ∧ log.map Entry.input = inputs
  strongest : Dominates votes inputs
  accepted : InOrder initial inputs → Journal r initial (inputs.map Entry.accepted) votes

/-- Run authentic inputs in arbitrary order. A stale input produces a refusal
and the next submission observes the unchanged row. -/
theorem relay {b : Upgrade.Block} {r : Record} {initial inputs : List Attestation}
    (c : Crypto) (s : State)
    (start : Trace r initial) (row : s.records r.changeSet.id = some {r with attestations := initial})
    (committee : s.committee = b.committee) (verify : c.verify = b.verify)
    (scheduled : r.status = .scheduled)
    (valid : ∀ a ∈ inputs, BoundTo a r.changeSet ∧ a.validator ∈ b.committee ∧ FullWindow r a ∧
      Upgrade.Counted b.verify a.validator r.changeSet.id b.height a) :
    ∃ (s' : State) (votes : List Attestation), s'.committee = b.committee ∧ s'.records r.changeSet.id = some {r with attestations := votes} ∧
      Delivery r initial inputs votes := by
  induction inputs with
  | nil =>
    exact ⟨s, initial, committee, row, ⟨⟨[], .start, rfl⟩, by simp [Dominates], fun _ => .start⟩⟩
  | cons a tail ih =>
    obtain ⟨w, xs, wc, wr, delivery⟩ := ih (fun x m => valid x (.tail _ m))
    obtain ⟨log, prior, attempted⟩ := delivery.attempts
    obtain ⟨⟨key, pred, succ, net, root⟩, member, window, counts⟩ := valid a (.head _)
    obtain ⟨i, idx⟩ := AttestationRust.search_total a (AttestationRust.reachable_sorted
      (AttestationRust.trace_recorded (native_trace prior start)))
    have original : w.records a.changeSet = some {r with attestations := xs} := key ▸ wr
    by_cases rank : noRegression a xs = true
    · have admitted : ActivationRust.admits c.verify w.committee
          {r with attestations := xs} a.changeSet a = true := by
        have positive : 0 < r.window := (of_decide_eq_true window.valid).1
        simp [ActivationRust.admits, ActivationRust.covers, scheduled, verify, wc,
          window.valid, window.starts, window.ends, positive,
          key, pred, succ, net, root, member, rank, counts.signature]
      let votes := recordAt xs a i
      let newRows := Iroha.Isi.Runtime.put w.records a.changeSet (some {r with attestations := votes})
      have step : submit c.verify w a i = some ⟨newRows, (a.changeSet, a.validator)⟩ := by
        simp [submit, original, scheduled, newRows, votes]
        simpa only [scheduled] using admitted
      refine ⟨{w with records := newRows}, votes, wc, by simp [newRows, key],
        ⟨⟨.accepted a :: log, .accept prior c key original idx step, by simp [Entry.input, attempted]⟩, ?_, ?_⟩⟩
      · intro old m
        rcases List.mem_cons.mp m with same | earlier
        · subst old
          have kept : a ∈ votes := by
            rw [show votes = recordAtt a xs from AttestationRust.record_at_refines idx]
            exact recorded_iff.mpr (.inl rfl)
          exact ⟨a, kept, rfl, .inr ⟨rfl, Nat.le_refl _⟩⟩
        · exact chain (after_write idx (noRegression_iff.mp rank)) delivery.strongest old earlier
      · intro order
        exact .accept (delivery.accepted order.2) c key original idx step
    · have failed : submit c.verify w a i = none := by
        simp [submit, original, ActivationRust.admits, Bool.eq_false_iff.mpr rank]
      refine ⟨w, xs, wc, wr,
        ⟨⟨.refused a :: log, .reject prior c key original failed, by simp [Entry.input, attempted]⟩, ?_, ?_⟩⟩
      · intro old m
        rcases List.mem_cons.mp m with same | earlier
        · subst old
          exact blocker rank
        · exact delivery.strongest old earlier
      · intro order
        apply False.elim
        apply rank
        apply noRegression_iff.mpr
        intro old m
        exact order.1 old (by simpa only [attempted] using origin prior m)

/-- In nondecreasing order every authentic input is accepted, even on equal ranks. -/
theorem deliver {b : Upgrade.Block} {r : Record} {initial inputs : List Attestation}
    (c : Crypto) (s : State)
    (start : Trace r initial) (row : s.records r.changeSet.id = some {r with attestations := initial})
    (committee : s.committee = b.committee) (verify : c.verify = b.verify)
    (scheduled : r.status = .scheduled)
    (valid : ∀ a ∈ inputs, BoundTo a r.changeSet ∧ a.validator ∈ b.committee ∧ FullWindow r a ∧
      Upgrade.Counted b.verify a.validator r.changeSet.id b.height a)
    (order : InOrder initial inputs) :
    ∃ (s' : State) (votes : List Attestation), s'.committee = b.committee ∧ s'.records r.changeSet.id = some {r with attestations := votes} ∧
      Journal r initial (inputs.map Entry.accepted) votes := by
  obtain ⟨next, votes, roster, stored, delivery⟩ := relay c s start row committee verify scheduled valid
  exact ⟨next, votes, roster, stored, delivery.accepted order⟩

/-- Ordered inputs yield the exact all-accepted journal and complete support. -/
theorem covered_submissions {b : Upgrade.Block} {r : Record} {initial inputs : List Attestation}
    (c : Crypto) (s : State)
    (start : Trace r initial) (row : s.records r.changeSet.id = some {r with attestations := initial})
    (committee : s.committee = b.committee) (verify : c.verify = b.verify)
    (scheduled : r.status = .scheduled)
    (covers : Covers b r inputs)
    (order : InOrder initial inputs) :
    ∃ (next : State) (votes : List Attestation), next.committee = b.committee ∧ next.records r.changeSet.id = some {r with attestations := votes} ∧
      Journal r initial (inputs.map Entry.accepted) votes ∧ Trace r votes ∧
      ∀ v ∈ b.committee, ∃ a ∈ votes, Upgrade.Counted b.verify v r.changeSet.id b.height a := by
  obtain ⟨next, votes, roster, stored, log⟩ := deliver c s start row committee verify scheduled covers.valid order
  refine ⟨next, votes, roster, stored, log, native_trace log start, fun v member => ?_⟩
  obtain ⟨a, latest, counted⟩ := latest_covered covers initial v member
  exact ⟨a, ((retained_iff log v a).mp latest).1, counted⟩

private theorem recorded_interval {r xs} (history : Recorded r xs) :
    ∀ a ∈ xs, a.validFrom ≤ r.changeSet.effective ∧ r.changeSet.effective + r.window ≤ a.validUntil := by
  induction history with
  | empty => simp
  | attest prior crypto state id row checks ih =>
    obtain ⟨rec, lookup, support⟩ := attestGuards_ok.mp checks
    rw [row] at lookup
    cases lookup
    intro a m
    rcases mem_recordAtt m with rfl | ⟨old, _⟩
    · exact support.window
    · exact ih a old

/-- Arbitrary relay order suffices for unanimous support, even with earlier votes.
Trace permits different verifiers at different heights. Only retained evidence
from before the relay must still verify under the activation verifier. -/
theorem covered_relay {b : Upgrade.Block} {r : Record} {initial inputs : List Attestation}
    (c : Crypto) (s : State)
    (start : Trace r initial) (row : s.records r.changeSet.id = some {r with attestations := initial})
    (committee : s.committee = b.committee) (verify : c.verify = b.verify)
    (scheduled : r.status = .scheduled)
    (started : r.changeSet.effective ≤ b.height) (inside : b.height < Upgrade.windowEnd r)
    (covers : Covers b r inputs)
    (stable : ∀ old ∈ initial, ∀ a ∈ inputs, old.validator = a.validator →
      AtLeast old a → b.verify old = true) :
    ∃ (next : State) (votes : List Attestation), next.committee = b.committee ∧
      next.records r.changeSet.id = some {r with attestations := votes} ∧
      Delivery r initial inputs votes ∧ Trace r votes ∧
      ∀ v ∈ b.committee, ∃ a ∈ votes, Upgrade.Counted b.verify v r.changeSet.id b.height a := by
  obtain ⟨next, votes, roster, stored, delivery⟩ :=
    relay c s start row committee verify scheduled covers.valid
  obtain ⟨log, j, attempted⟩ := delivery.attempts
  have trace := native_trace j start
  have history := AttestationRust.trace_recorded trace
  refine ⟨next, votes, roster, stored, delivery, trace, fun v member => ?_⟩
  obtain ⟨a, m, signer⟩ := covers.complete v member
  obtain ⟨vote, kept, same, rank⟩ := delivery.strongest a m
  obtain ⟨lo, hi⟩ := recorded_interval history vote kept
  unfold Upgrade.windowEnd at inside
  split at inside
  case isFalse => omega
  refine ⟨vote, kept, ⟨same.trans signer, (recorded_binding history vote kept).1, by omega, by omega, ?_⟩⟩
  have fromInput := origin j kept
  rw [attempted] at fromInput
  rcases List.mem_append.mp fromInput with old | submitted
  · exact stable vote old a m same rank
  · exact (covers.valid vote submitted).2.2.2.signature

end ParliamentUpgrade.AttestationCoverage
