import Sumeragi.Safety
import Sumeragi.FourValidatorExample

/-! A four-validator execution with a silent faulty member. The active quorum commits
in view 0 and re-proposes the same value in view 1. A CommitQC can be formed and kept
private until the higher-view certificate already exists. -/

namespace Sumeragi.SafetyWitness

open FourValidatorExample

private def value : Value := ⟨17, 29⟩

private def roundEvent : Nat → Event
  | 0 => .prepare 0 value
  | 1 => .learn 0 value
  | 2 => .commit 0 value
  | 3 => .timeout 0 (some 0)
  | 4 => .prepare 1 value
  | 5 => .learn 1 value
  | 6 => .commit 1 value
  | _ => .idle

private def H : History committee where
  events p t := if p < 3 then roundEvent t else .idle

private theorem quorumEvents {p : Nat} (hp : p ∈ quorum) : H.events p = roundEvent := by
  have active : p < 3 := participating.mp hp
  funext t
  simp [H, active]

private theorem certifiedAt (t : Nat) : Certified H (roundEvent t) :=
  ⟨quorum, fun _ hp => ⟨t, congrFun (quorumEvents hp) t⟩⟩

private def tc : TimeoutCert H 0 where
  signers := quorum
  reported _ := some 0
  high := some (0, value)
  signed _ hp := ⟨3, congrFun (quorumEvents hp) 3⟩
  bounded _ _ := Nat.le_refl _
  upper _ _ := Nat.le_refl _
  attained := ⟨0, ⟨by decide, rfl⟩, rfl⟩
  checked v x eq := by
    cases eq
    exact certifiedAt 0

private theorem follows : Signer.Follows roundEvent := by
  intro t
  match t with
  | 0 | 1 | 2 | 3 | 4 | 5 | 6 | _+7 =>
    simp [roundEvent, Signer.Allowed, Signer.before, Signer.update, Signer.rank]

private theorem rules : HonestRules H where
  signing p _ := by
    by_cases active : p < 3
    · simpa [H, active] using follows
    · intro t
      simp [H, active, Signer.Allowed]
  learned p _ t v x event := by
    by_cases active : p < 3
    · simp only [H, active, if_true] at event
      match t with
      | 0 | 1 | 2 | 3 | 4 | 5 | 6 | _+7 =>
        simp [roundEvent] at event
        all_goals obtain ⟨rfl, rfl⟩ := event
        all_goals first | exact certifiedAt 0 | exact certifiedAt 4
    · simp [H, active] at event
  justified p _ t w x event := by
    by_cases active : p < 3
    · simp only [H, active, if_true] at event
      match t with
      | 0 | 1 | 2 | 3 | 4 | 5 | 6 | _+7 =>
        simp [roundEvent] at event
        all_goals obtain ⟨rfl, rfl⟩ := event
        all_goals exact ⟨tc, fun u y eq => Or.inl (by cases eq; rfl)⟩
    · simp [H, active] at event

/-- The cross-view theorem's premises have a concrete witness with one silent key,
two different commit views, and a nonempty preceding-view TC. -/
theorem twoCommitViews :
    ∃ (c : Committee) (h : History c) (x : Value),
      c.members.length = 4 ∧ c.f = 1 ∧ HonestRules h ∧ CommitQC h 0 x ∧ CommitQC h 1 x :=
  ⟨committee, H, value, rfl, rfl, rules, certifiedAt 2, certifiedAt 6⟩

/-- A PrepareQC arriving after an empty-lock timeout can raise the lock, but the original
timeout fence still forbids a Commit at that view (§7.1 S3–S4). -/
theorem lateLockCannotCommit (v : Nat) (x : Value) :
    let timedOut := Signer.update {} (.timeout v none)
    let late := Signer.update timedOut (.learn v x)
    ¬ Signer.Allowed late (.commit v x) := by
  simp [Signer.update, Signer.rank, Signer.Allowed]

end Sumeragi.SafetyWitness
