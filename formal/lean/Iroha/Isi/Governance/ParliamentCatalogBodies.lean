import Iroha.Isi.Governance.ParliamentCatalog

/-! The transition variants, part two: rosters, deliberation and findings. -/

namespace Iroha.Isi.Governance.Parliament

namespace SealBodyRoster

def exec (who : AccountId) (id : Nat) (e : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.sealBodyRoster e) valid

theorem ok_iff (who : AccountId) (id : Nat) (e : Nat) (valid : Bool) (w w' : World State) :
    (exec who id e valid).run w = .ok ((), w') ↔ Accepted who id (.sealBodyRoster e) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (e : Nat) (valid : Bool) :
    (exec who id e valid).Within Effects.tables := Submit.within who id (.sealBodyRoster e) valid

theorem forward {who id e valid w w'} (h : (exec who id e valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {e : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id e valid).run w = .ok ((), w')) :
    (exec b id e valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .sealBodyRoster e) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "SealBodyRoster" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_sortition.rs::pub fn seal_body_roster("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end SealBodyRoster

namespace RecordInvitationResponse

def exec (who : AccountId) (id : Nat) (e : Nat) (b : Body) (y : Bool) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.recordInvitationResponse e b y) valid

theorem ok_iff (who : AccountId) (id : Nat) (e : Nat) (b : Body) (y : Bool) (valid : Bool) (w w' : World State) :
    (exec who id e b y valid).run w = .ok ((), w') ↔ Accepted who id (.recordInvitationResponse e b y) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (e : Nat) (b : Body) (y : Bool) (valid : Bool) :
    (exec who id e b y valid).Within Effects.tables := Submit.within who id (.recordInvitationResponse e b y) valid

theorem forward {who id e b y valid w w'} (h : (exec who id e b y valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- The signer holds a drawn seat (primary or alternate) of the named election. -/
theorem seated {who : AccountId} {id e : Nat} {b : Body} {y : Bool} {valid : Bool} {w w' : World State}
    (h : (exec who id e b y valid).run w = .ok ((), w')) :
    ∃ a x, w.fam.attempts id = some a ∧ a.elections.get e = some x ∧
      ∃ s ∈ x.primary ++ x.alternates, s.member = who := by
  obtain ⟨a, hst, ha, hh, hc, _⟩ := (ok_iff ..).1 h
  cases hx : a.elections.get e with
  | none =>
    have := hc (false, .notFound) (by simp [submitChecks, dispatch, lift, respond, withElection, hx, Step.missing])
    cases this
  | some x =>
    refine ⟨a, x, ha, hx, find_member ?_⟩
    have := hc (((x.primary ++ x.alternates).find? (·.member == who)).isSome, .unauthorized)
      (by simp [submitChecks, dispatch, lift, respond, withElection, hx])
    exact this

isi "iroha.governance.parliament.transition.submit.v1" / "RecordInvitationResponse" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_sortition.rs::pub(crate) fn check_invitation_response("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [seated]
  invariant := [forward]

end RecordInvitationResponse

namespace AdvanceBodyPhase

def exec (who : AccountId) (id : Nat) (i target : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.advanceBodyPhase i target) valid

theorem ok_iff (who : AccountId) (id : Nat) (i target : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i target valid).run w = .ok ((), w') ↔ Accepted who id (.advanceBodyPhase i target) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i target : Nat) (valid : Bool) :
    (exec who id i target valid).Within Effects.tables := Submit.within who id (.advanceBodyPhase i target) valid

theorem forward {who id i target valid w w'} (h : (exec who id i target valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

theorem authority {who id i target valid w w'} (h : (exec who id i target valid).run w = .ok ((), w')) :
    Managed who id w := Submit.authority h rfl

isi "iroha.governance.parliament.transition.submit.v1" / "AdvanceBodyPhase" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_deliberation.rs::pub fn advance_body_phase("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [forward]

end AdvanceBodyPhase

namespace RecordAttemptAbsence

def exec (who : AccountId) (id : Nat) (i k : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.recordAttemptAbsence i k) valid

theorem ok_iff (who : AccountId) (id : Nat) (i k : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i k valid).run w = .ok ((), w') ↔ Accepted who id (.recordAttemptAbsence i k) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i k : Nat) (valid : Bool) :
    (exec who id i k valid).Within Effects.tables := Submit.within who id (.recordAttemptAbsence i k) valid

theorem forward {who id i k valid w w'} (h : (exec who id i k valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- The signer is the member of the seat it recuses itself from. -/
theorem seated {who : AccountId} {id i k : Nat} {valid : Bool} {w w' : World State}
    (h : (exec who id i k valid).run w = .ok ((), w')) :
    ∃ a x, w.fam.attempts id = some a ∧ a.bodies.get i = some x ∧
      ∃ s ∈ x.members, s.assignment = k ∧ s.member = who := by
  obtain ⟨a, hst, ha, hh, hc, _⟩ := (ok_iff ..).1 h
  cases hx : a.bodies.get i with
  | none =>
    have := hc (false, .notFound) (by simp [submitChecks, dispatch, lift, absence, withBody, hx, Step.missing])
    cases this
  | some x =>
    have := hc (x.members.any (fun s => s.assignment == k && s.member == who), .unauthorized)
      (by simp [submitChecks, dispatch, lift, absence, withBody, hx])
    obtain ⟨s, hs, hb⟩ := (List.any_eq_true).1 this
    simp only [Bool.and_eq_true, beq_iff_eq] at hb
    exact ⟨a, x, ha, hx, s, hs, hb.1, hb.2⟩

isi "iroha.governance.parliament.transition.submit.v1" / "RecordAttemptAbsence" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_deliberation.rs::pub fn record_attempt_absence(", "crates/iroha_core/src/governance/parliament/reducer_deliberation.rs::pub(crate) fn check_attempt_absence("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [seated]
  invariant := [forward]

end RecordAttemptAbsence

namespace EndorsePublicFinding

def exec (who : AccountId) (id : Nat) (i root : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.endorsePublicFinding i root) valid

theorem ok_iff (who : AccountId) (id : Nat) (i root : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i root valid).run w = .ok ((), w') ↔ Accepted who id (.endorsePublicFinding i root) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i root : Nat) (valid : Bool) :
    (exec who id i root valid).Within Effects.tables := Submit.within who id (.endorsePublicFinding i root) valid

theorem forward {who id i root valid w w'} (h : (exec who id i root valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- One endorsement per seated, unexcluded member, inside the reflection window. -/
theorem once {who id i root valid w w'} (h : (exec who id i root valid).run w = .ok ((), w')) :
    ∃ (a : Attempt) (x : BodyState) (s : Seat), w.fam.attempts id = some a ∧ a.bodies.get i = some x ∧ s.member = who ∧
      x.excluded.contains s.assignment = false ∧ x.endorsements.get s.assignment = none := by
  obtain ⟨a, ha, _, hg⟩ := SubmitParliamentLifecycleTransition.step_ok h
  have hg' : ∀ g ∈ (endorse w.fam.venv.env a id i root who).1, g.1 = true := hg
  obtain ⟨x, hx⟩ := body_exists hg'
  obtain ⟨s, _, hm, he, hn, _⟩ := endorse_once hx hg'
  exact ⟨a, x, s, ha, hx, hm, he, hn⟩

/-- The signer holds a seat of the body it endorses in. -/
theorem seated {who : AccountId} {id i root : Nat} {valid : Bool} {w w' : World State}
    (h : (exec who id i root valid).run w = .ok ((), w')) :
    ∃ a x, w.fam.attempts id = some a ∧ a.bodies.get i = some x ∧ ∃ s ∈ x.members, s.member = who := by
  obtain ⟨a, hst, ha, hh, hc, _⟩ := (ok_iff ..).1 h
  cases hx : a.bodies.get i with
  | none =>
    have := hc (false, .notFound) (by simp [submitChecks, dispatch, lift, endorse, withBody, hx, Step.missing])
    cases this
  | some x =>
    refine ⟨a, x, ha, hx, find_member ?_⟩
    exact hc ((x.members.find? (·.member == who)).isSome, .unauthorized)
      (by simp [submitChecks, dispatch, lift, endorse, withBody, hx])

isi "iroha.governance.parliament.transition.submit.v1" / "EndorsePublicFinding" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_deliberation.rs::pub fn endorse_public_finding(", "crates/iroha_core/src/governance/parliament/reducer_deliberation.rs::pub(crate) fn check_public_finding_endorsement(", "crates/iroha_core/src/governance/parliament.rs::fn public_finding_quorum_is_unreachable("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [seated]
  invariant := [forward, once]

end EndorsePublicFinding

namespace FailPublicFindingNoResult

def exec (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.failPublicFindingNoResult i) valid

theorem ok_iff (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i valid).run w = .ok ((), w') ↔ Accepted who id (.failPublicFindingNoResult i) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) :
    (exec who id i valid).Within Effects.tables := Submit.within who id (.failPublicFindingNoResult i) valid

theorem forward {who id i valid w w'} (h : (exec who id i valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {i : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id i valid).run w = .ok ((), w')) :
    (exec b id i valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .failPublicFindingNoResult i) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "FailPublicFindingNoResult" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_deliberation.rs::pub fn fail_public_finding_no_result("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end FailPublicFindingNoResult

namespace RegisterBallotAttempt

def exec (who : AccountId) (id : Nat) (body i q tle key b r : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.registerBallotAttempt body i q tle key b r) valid

theorem ok_iff (who : AccountId) (id : Nat) (body i q tle key b r : Nat) (valid : Bool) (w w' : World State) :
    (exec who id body i q tle key b r valid).run w = .ok ((), w') ↔ Accepted who id (.registerBallotAttempt body i q tle key b r) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (body i q tle key b r : Nat) (valid : Bool) :
    (exec who id body i q tle key b r valid).Within Effects.tables := Submit.within who id (.registerBallotAttempt body i q tle key b r) valid

theorem forward {who id body i q tle key b r valid w w'} (h : (exec who id body i q tle key b r valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

theorem authority {who id body i q tle key b r valid w w'} (h : (exec who id body i q tle key b r valid).run w = .ok ((), w')) :
    Managed who id w := Submit.authority h rfl

isi "iroha.governance.parliament.transition.submit.v1" / "RegisterBallotAttempt" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_ballot.rs::pub fn register_ballot_attempt(", "crates/iroha_core/src/governance/parliament.rs::fn timed_ballot_schedule("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [forward]

end RegisterBallotAttempt

end Iroha.Isi.Governance.Parliament
