import ParliamentUpgrade.AttestationRust
import ParliamentUpgrade.ActivationRust

/-! Activation support from native submissions. The journal lists the most recent input
first. Each successful input replaces the signer's earlier payload. Refused inputs leave
the World row untouched. The committee may change between journal entries. -/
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
      (digest : List Nat → Option Nat) (key : a.changeSet = r.changeSet.id)
      (row : s.records a.changeSet = some {r with attestations := xs}) (atIndex : SearchResult a xs i)
      (ok : submit c.verify (digest s.committee) s a i = some result) :
      Journal r initial (.accepted a :: log) (recordAt xs a i)
  | reject {log xs a s i} (prior : Journal r initial log xs) (c : Crypto)
      (digest : List Nat → Option Nat) (key : a.changeSet = r.changeSet.id)
      (row : s.records a.changeSet = some {r with attestations := xs})
      (noWrite : submit c.verify (digest s.committee) s a i = none) :
      Journal r initial (.refused a :: log) xs

theorem native_trace {r initial log xs} (h : Journal r initial log xs) (start : Trace r initial) : Trace r xs := by
  induction h with
  | start => exact start
  | accept _ c d key row idx ok ih => exact .submit ih c d key row idx ok
  | reject _ _ _ _ _ _ ih => exact ih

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
  | @accept log xs x s i result prev c d key row idx ok ih =>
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
  | reject _ _ _ _ _ _ ih => exact ih

/-- Support at block start depends exactly on each current validator's latest successful
submission, checked again against the activation committee, window, and signature. -/
theorem support_iff_latest {r initial log xs} (j : Journal r initial log xs) (b : Upgrade.Block) :
    ActivationRust.committeeSupports b.verify b.digest b.committee xs r.changeSet.id b.height = true ↔
    ∃ d, b.digest = some d ∧ ∀ v ∈ b.committee, ∃ a, Retained initial v a log ∧
      Upgrade.Counted b.verify v r.changeSet.id b.height d a := by
  rw [ActivationRust.support_refines, Upgrade.support_iff]
  constructor <;> rintro ⟨d, hd, all⟩ <;> refine ⟨d, hd, fun v hv => ?_⟩
  · obtain ⟨a, mem, counts⟩ := all v hv
    exact ⟨a, (retained_iff j v a).mpr ⟨mem, counts.signer⟩, counts⟩
  · obtain ⟨a, keep, counts⟩ := all v hv
    exact ⟨a, ((retained_iff j v a).mp keep).1, counts⟩

/-- Newly added members with no submission, or members whose retained payload still
names an earlier digest, prevent unanimous support. -/
theorem missing_current_vote {r initial log xs} (j : Journal r initial log xs) {b : Upgrade.Block}
    {v} (member : v ∈ b.committee)
    (missing : ∀ d, b.digest = some d → ∀ a, Retained initial v a log →
      ¬ Upgrade.Counted b.verify v r.changeSet.id b.height d a) :
    ActivationRust.committeeSupports b.verify b.digest b.committee xs r.changeSet.id b.height = false := by
  apply Bool.eq_false_iff.mpr
  intro ok
  obtain ⟨d, hd, all⟩ := (support_iff_latest j b).mp ok
  obtain ⟨a, keep, counts⟩ := all v member
  exact missing d hd a keep counts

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
    ActivationRust.committeeSupports b.verify b.digest b.committee xs r.changeSet.id b.height = false := by
  apply missing_current_vote j member
  intro _ _ a kept counted
  rcases retained_origin kept with present | submitted
  · exact empty a present counted.signer
  · exact absent a submitted counted.signer

/-- A validator accepted under a different committee must renew its support even
when that validator still belongs to the activation committee. -/
theorem stale_replacement {r initial log xs a} (j : Journal r initial (.accepted a :: log) xs)
    {b : Upgrade.Block} (member : a.validator ∈ b.committee) (stale : b.digest ≠ some a.committee) :
    ActivationRust.committeeSupports b.verify b.digest b.committee xs r.changeSet.id b.height = false := by
  apply missing_current_vote j member
  intro d hd x kept counted
  have same : x = a := by simpa [Retained] using kept
  exact stale (by rw [← same, counted.roster, hd])

/-- Signed inputs for one committee. Every payload names the full native change and
counts at the given block, and every current validator has supplied an input. -/
structure Covers (b : Upgrade.Block) (r : Record) (d : Nat) (inputs : List Attestation) : Prop where
  valid : ∀ a ∈ inputs, BoundTo a r.changeSet ∧ a.validator ∈ b.committee ∧
    Upgrade.Counted b.verify a.validator r.changeSet.id b.height d a
  complete : ∀ v ∈ b.committee, ∃ a ∈ inputs, a.validator = v

private theorem latest_covered {b r d inputs} (covers : Covers b r d inputs) (initial : List Attestation) :
    ∀ v ∈ b.committee, ∃ a, Retained initial v a (inputs.map Entry.accepted) ∧
      Upgrade.Counted b.verify v r.changeSet.id b.height d a := by
  intro v hv
  obtain ⟨x, mem, fromV⟩ := covers.complete v hv
  have get (inputs : List Attestation) (member : x ∈ inputs) (valid : ∀ a ∈ inputs,
      Upgrade.Counted b.verify a.validator r.changeSet.id b.height d a) :
      ∃ a, Retained initial v a (inputs.map Entry.accepted) ∧ Upgrade.Counted b.verify v r.changeSet.id b.height d a := by
    induction inputs with
    | nil => cases member
    | cons a as ih =>
      by_cases eq : a.validator = v
      · exact ⟨a, by simp [Retained, eq], eq ▸ valid a (.head _)⟩
      · have tail : x ∈ as := (List.mem_cons.mp member).resolve_left (fun h => eq (h ▸ fromV))
        obtain ⟨p, keep, counted⟩ := ih tail (fun x m => valid x (.tail _ m))
        exact ⟨p, by simpa [Retained, eq] using keep, counted⟩
  exact get inputs mem (fun a m => (covers.valid a m).2.2)

/-- Run a finite list of authentic inputs against the actual World row. The returned
record table of each native submission is the input table for the next submission. -/
theorem deliver {b : Upgrade.Block} {r : Record} {initial inputs : List Attestation} {d : Nat}
    (c : Crypto) (digest : List Nat → Option Nat) (s : State)
    (start : Trace r initial) (row : s.records r.changeSet.id = some {r with attestations := initial})
    (committee : s.committee = b.committee) (verify : c.verify = b.verify)
    (encoded : digest b.committee = some d) (scheduled : r.status = .scheduled)
    (effective : r.changeSet.effective = b.height)
    (valid : ∀ a ∈ inputs, BoundTo a r.changeSet ∧ a.validator ∈ b.committee ∧
      Upgrade.Counted b.verify a.validator r.changeSet.id b.height d a) :
    ∃ (s' : State) (votes : List Attestation), s'.committee = b.committee ∧ s'.records r.changeSet.id = some {r with attestations := votes} ∧
      Journal r initial (inputs.map Entry.accepted) votes := by
  induction inputs with
  | nil => exact ⟨s, initial, committee, row, .start⟩
  | cons a tail ih =>
    obtain ⟨w, xs, wc, wr, prior⟩ := ih (fun x m => valid x (.tail _ m))
    obtain ⟨⟨key, pred, succ, net, root⟩, member, counts⟩ := valid a (.head _)
    obtain ⟨i, idx⟩ := AttestationRust.search_total a (AttestationRust.reachable_sorted
      (AttestationRust.trace_recorded (native_trace prior start)))
    have original : w.records a.changeSet = some {r with attestations := xs} := key ▸ wr
    have admitted : ActivationRust.admits c.verify (digest w.committee) w.committee
        {r with attestations := xs} a.changeSet a = true := by
      simp [ActivationRust.admits, ActivationRust.countsFor, scheduled, effective, verify, wc, encoded,
        key, pred, succ, net, root, member, counts.roster, counts.started, counts.unexpired, counts.signature]
    let votes := recordAt xs a i
    let newRows := Iroha.Isi.Runtime.put w.records a.changeSet (some {r with attestations := votes})
    have step : submit c.verify (digest w.committee) w a i = some ⟨newRows, (a.changeSet, a.validator)⟩ := by
      simp [submit, original, scheduled, newRows, votes]
      simpa only [scheduled] using admitted
    exact ⟨{w with records := newRows}, votes, wc, by simp [newRows, key], .accept prior c digest key original idx step⟩

/-- Once all current validators' signed inputs have been delivered, their retained
signatures give complete support, regardless of initial votes or submission order. -/
theorem covered_submissions {b : Upgrade.Block} {r : Record} {initial inputs : List Attestation} {d : Nat}
    (c : Crypto) (digest : List Nat → Option Nat) (s : State)
    (start : Trace r initial) (row : s.records r.changeSet.id = some {r with attestations := initial})
    (committee : s.committee = b.committee) (verify : c.verify = b.verify)
    (encoded : digest b.committee = some d) (scheduled : r.status = .scheduled)
    (effective : r.changeSet.effective = b.height) (covers : Covers b r d inputs) :
    ∃ (next : State) (votes : List Attestation), next.committee = b.committee ∧ next.records r.changeSet.id = some {r with attestations := votes} ∧
      Journal r initial (inputs.map Entry.accepted) votes ∧ Trace r votes ∧
      ∀ v ∈ b.committee, ∃ a ∈ votes, Upgrade.Counted b.verify v r.changeSet.id b.height d a := by
  obtain ⟨next, votes, roster, stored, log⟩ := deliver c digest s start row committee verify encoded scheduled effective covers.valid
  refine ⟨next, votes, roster, stored, log, native_trace log start, fun v member => ?_⟩
  obtain ⟨a, latest, counted⟩ := latest_covered covers initial v member
  exact ⟨a, ((retained_iff log v a).mp latest).1, counted⟩

end ParliamentUpgrade.AttestationCoverage
