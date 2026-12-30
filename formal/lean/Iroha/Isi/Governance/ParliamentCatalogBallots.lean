import Iroha.Isi.Governance.ParliamentCatalogBodies

/-! The transition variants, part three: hidden ballots. -/

namespace Iroha.Isi.Governance.Parliament

namespace RegisterBallotParticipant

def exec (who : AccountId) (id : Nat) (i record : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.registerBallotParticipant i record) valid

theorem ok_iff (who : AccountId) (id : Nat) (i record : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i record valid).run w = .ok ((), w') ↔ Accepted who id (.registerBallotParticipant i record) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i record : Nat) (valid : Bool) :
    (exec who id i record valid).Within Effects.tables := Submit.within who id (.registerBallotParticipant i record) valid

theorem forward {who id i record valid w w'} (h : (exec who id i record valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- One registration per seated, unexcluded member, before the frozen close. -/
theorem once {who id i record valid w w'} (h : (exec who id i record valid).run w = .ok ((), w')) :
    ∃ (a : Attempt) (l : Lifecycle) (b : Ballot) (x : BodyState), w.fam.attempts id = some a ∧ w.fam.lifecycles i = some l ∧ a.ballots.get i = some b ∧
      a.bodies.get b.body = some x ∧ seated x who = true ∧
      l.participants.contains (w.fam.venv.crypto.participant i who) = false ∧
      w.fam.venv.env.height < b.closeAt := by
  obtain ⟨a, ha, _, hg⟩ := SubmitParliamentLifecycleTransition.step_ok h
  simp only [dispatch, withLife] at hg
  cases hl : w.fam.lifecycles i with
  | none => rw [hl] at hg; exact absurd (hg (false, .notFound) (by simp [VStep.missing])) (by simp)
  | some l =>
    rw [hl] at hg
    obtain ⟨b, x, hb, hx, hs, hp, hh⟩ := join_once hg
    exact ⟨a, l, b, x, ha, rfl, hb, hx, hs, hp, hh⟩

/-- The signer holds a seat of the ballot's body and is not excluded from it. -/
theorem seated {who : AccountId} {id i r : Nat} {valid : Bool} {w w' : World State}
    (h : (exec who id i r valid).run w = .ok ((), w')) :
    ∃ a b x, w.fam.attempts id = some a ∧ a.ballots.get i = some b ∧ a.bodies.get b.body = some x ∧
      ∃ s ∈ x.members, s.member = who ∧ s.assignment ∉ x.excluded := by
  obtain ⟨a, hst, ha, hh, hc, _⟩ := (ok_iff ..).1 h
  cases hl : w.fam.lifecycles i with
  | none =>
    have := hc (false, .notFound) (by simp [submitChecks, dispatch, withLife, hl, VStep.missing])
    cases this
  | some l =>
    cases hb : a.ballots.get i with
    | none =>
      have := hc (false, .notFound) (by simp [submitChecks, dispatch, withLife, hl, joinBallot, withBallot, hb, VStep.missing])
      cases this
    | some b =>
      cases hx : a.bodies.get b.body with
      | none =>
        have := hc (false, .notFound) (by simp [submitChecks, dispatch, withLife, hl, joinBallot, withBallot, hb, hx, VStep.missing])
        cases this
      | some x =>
        refine ⟨a, b, x, ha, hb, hx, seated_spec ?_⟩
        exact hc (Parliament.seated x who, .unauthorized)
          (by simp [submitChecks, dispatch, withLife, hl, joinBallot, withBallot, hb, hx])

isi "iroha.governance.parliament.transition.submit.v1" / "RegisterBallotParticipant" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament.rs::fn validate_ballot_member_action(", "crates/iroha_core_timed_ovn/src/evidence.rs::pub fn register_participant("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [seated]
  invariant := [forward, once]

end RegisterBallotParticipant

namespace CloseBallotRegistration

def exec (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.closeBallotRegistration i) valid

theorem ok_iff (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i valid).run w = .ok ((), w') ↔ Accepted who id (.closeBallotRegistration i) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) :
    (exec who id i valid).Within Effects.tables := Submit.within who id (.closeBallotRegistration i) valid

theorem forward {who id i valid w w'} (h : (exec who id i valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {i : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id i valid).run w = .ok ((), w')) :
    (exec b id i valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .closeBallotRegistration i) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "CloseBallotRegistration" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_ballot.rs::pub fn close_ballot_registration("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end CloseBallotRegistration

namespace RecordBallotDropout

def exec (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.recordBallotDropout i) valid

theorem ok_iff (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i valid).run w = .ok ((), w') ↔ Accepted who id (.recordBallotDropout i) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) :
    (exec who id i valid).Within Effects.tables := Submit.within who id (.recordBallotDropout i) valid

theorem forward {who id i valid w w'} (h : (exec who id i valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- The signer holds a seat of the ballot's body and is not excluded from it. -/
theorem seated {who : AccountId} {id i : Nat} {valid : Bool} {w w' : World State}
    (h : (exec who id i valid).run w = .ok ((), w')) :
    ∃ a b x, w.fam.attempts id = some a ∧ a.ballots.get i = some b ∧ a.bodies.get b.body = some x ∧
      ∃ s ∈ x.members, s.member = who ∧ s.assignment ∉ x.excluded := by
  obtain ⟨a, hst, ha, hh, hc, _⟩ := (ok_iff ..).1 h
  cases hl : w.fam.lifecycles i with
  | none =>
    have := hc (false, .notFound) (by simp [submitChecks, dispatch, withLife, hl, VStep.missing])
    cases this
  | some l =>
    cases hb : a.ballots.get i with
    | none =>
      have := hc (false, .notFound) (by simp [submitChecks, dispatch, withLife, hl, dropBallot, withBallot, hb, VStep.missing])
      cases this
    | some b =>
      cases hx : a.bodies.get b.body with
      | none =>
        have := hc (false, .notFound) (by simp [submitChecks, dispatch, withLife, hl, dropBallot, withBallot, hb, hx, VStep.missing])
        cases this
      | some x =>
        refine ⟨a, b, x, ha, hb, hx, seated_spec ?_⟩
        exact hc (Parliament.seated x who, .unauthorized)
          (by simp [submitChecks, dispatch, withLife, hl, dropBallot, withBallot, hb, hx])

isi "iroha.governance.parliament.transition.submit.v1" / "RecordBallotDropout" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core_timed_ovn/src/evidence.rs::pub fn record_dropout("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [seated]
  invariant := [forward]

end RecordBallotDropout

namespace FreezeBallotSurvivors

def exec (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.freezeBallotSurvivors i) valid

theorem ok_iff (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i valid).run w = .ok ((), w') ↔ Accepted who id (.freezeBallotSurvivors i) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) :
    (exec who id i valid).Within Effects.tables := Submit.within who id (.freezeBallotSurvivors i) valid

theorem forward {who id i valid w w'} (h : (exec who id i valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {i : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id i valid).run w = .ok ((), w')) :
    (exec b id i valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .freezeBallotSurvivors i) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "FreezeBallotSurvivors" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_ballot.rs::pub fn freeze_ballot_survivors("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end FreezeBallotSurvivors

namespace FreezeTimedOvnCorpus

def exec (who : AccountId) (id : Nat) (i : Nat) (records : List Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.freezeTimedOvnCorpus i records) valid

theorem ok_iff (who : AccountId) (id : Nat) (i : Nat) (records : List Nat) (valid : Bool) (w w' : World State) :
    (exec who id i records valid).run w = .ok ((), w') ↔ Accepted who id (.freezeTimedOvnCorpus i records) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i : Nat) (records : List Nat) (valid : Bool) :
    (exec who id i records valid).Within Effects.tables := Submit.within who id (.freezeTimedOvnCorpus i records) valid

theorem forward {who id i records valid w w'} (h : (exec who id i records valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {i : Nat} {records : List Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id i records valid).run w = .ok ((), w')) :
    (exec b id i records valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .freezeTimedOvnCorpus i records) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "FreezeTimedOvnCorpus" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_ballot.rs::pub fn freeze_timed_ovn_corpus(", "crates/iroha_core_timed_ovn/src/evidence.rs::pub fn seal_ballots("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end FreezeTimedOvnCorpus

namespace BeginBallotOpeningBatch

def exec (who : AccountId) (id : Nat) (ids : List Nat) (b r p : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.beginBallotOpeningBatch ids b r p) valid

theorem ok_iff (who : AccountId) (id : Nat) (ids : List Nat) (b r p : Nat) (valid : Bool) (w w' : World State) :
    (exec who id ids b r p valid).run w = .ok ((), w') ↔ Accepted who id (.beginBallotOpeningBatch ids b r p) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (ids : List Nat) (b r p : Nat) (valid : Bool) :
    (exec who id ids b r p valid).Within Effects.tables := Submit.within who id (.beginBallotOpeningBatch ids b r p) valid

theorem forward {who id ids b r p valid w w'} (h : (exec who id ids b r p valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {ids : List Nat} {beacon release pulse : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id ids beacon release pulse valid).run w = .ok ((), w')) :
    (exec b id ids beacon release pulse valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .beginBallotOpeningBatch ids beacon release pulse) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "BeginBallotOpeningBatch" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_ballot.rs::pub fn begin_ballot_opening_batch("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end BeginBallotOpeningBatch

namespace FailBallotNoResult

def exec (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.failBallotNoResult i) valid

theorem ok_iff (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i valid).run w = .ok ((), w') ↔ Accepted who id (.failBallotNoResult i) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i : Nat) (valid : Bool) :
    (exec who id i valid).Within Effects.tables := Submit.within who id (.failBallotNoResult i) valid

theorem forward {who id i valid w w'} (h : (exec who id i valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {i : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id i valid).run w = .ok ((), w')) :
    (exec b id i valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .failBallotNoResult i) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "FailBallotNoResult" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_ballot.rs::pub fn fail_ballot_no_result(", "crates/iroha_core/src/governance/parliament.rs::fn classify_ballot_failure("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end FailBallotNoResult

namespace FinalizeOpenedBallot

def exec (who : AccountId) (id : Nat) (i g : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.finalizeOpenedBallot i g) valid

theorem ok_iff (who : AccountId) (id : Nat) (i g : Nat) (valid : Bool) (w w' : World State) :
    (exec who id i g valid).run w = .ok ((), w') ↔ Accepted who id (.finalizeOpenedBallot i g) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (i g : Nat) (valid : Bool) :
    (exec who id i g valid).Within Effects.tables := Submit.within who id (.finalizeOpenedBallot i g) valid

theorem forward {who id i g valid w w'} (h : (exec who id i g valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {i g : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id i g valid).run w = .ok ((), w')) :
    (exec b id i g valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .finalizeOpenedBallot i g) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "FinalizeOpenedBallot" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_ballot.rs::pub fn finalize_opened_ballot(", "crates/iroha_core/src/governance/parliament/reducer_ballot.rs::pub fn construct_certificate("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end FinalizeOpenedBallot

end Iroha.Isi.Governance.Parliament
