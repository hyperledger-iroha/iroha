import Iroha.Isi.Governance.AnonReach

/-! The anonymous transition variants: the same handler at a fixed transition. -/

namespace Iroha.Isi.Governance.Anonymous

/-- The named attempt stays active with its identity, stage and status; every other attempt and
all permissions and value are untouched. -/
def Recorded (id : Nat) (w w' : World State) : Prop :=
  ∃ a b, w.fam.attempts id = some a ∧ w'.fam.attempts id = some b ∧ a.status = .active ∧ Core a b ∧
    ∀ x, x ≠ id → w'.fam.attempts x = w.fam.attempts x

/-- A seat found by member is a seat of the list held by that member. -/
theorem find_member {l : List Parliament.Seat} {who : AccountId}
    (h : (l.find? (·.member == who)).isSome = true) : ∃ s ∈ l, s.member = who := by
  obtain ⟨s, hs⟩ := Option.isSome_iff_exists.1 h
  exact ⟨s, List.mem_of_find?_eq_some hs, by simpa using List.find?_some hs⟩

namespace EscalateRisk

def exec (env : Env) (who : AccountId) (id : Nat) (target : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec env who id (.escalateRisk target) valid

theorem ok_iff (env : Env) (who : AccountId) (id : Nat) (target : Nat) (valid : Bool) (w w' : World State) :
    (exec env who id target valid).run w = .ok ((), w') ↔ Submit.Accepted env who id (.escalateRisk target) valid w w' := Submit.ok_iff ..

theorem within (env : Env) (who : AccountId) (id : Nat) (target : Nat) (valid : Bool) :
    (exec env who id target valid).Within Effects.tables := Submit.within env who id (.escalateRisk target) valid

theorem recorded {env who id target valid w w'} (h : (exec env who id target valid).run w = .ok ((), w')) :
    Recorded id w w' := submit_core h

theorem authority {env who id target valid w w'} (h : (exec env who id target valid).run w = .ok ((), w')) :
    w.authz.holds who canManage = true := Submit.authority h rfl

isi "iroha.governance.parliament.anonymous.transition.submit.v1" / "EscalateRisk" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn escalate_risk("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [recorded]

end EscalateRisk

namespace CloseQualificationEarly

def exec (env : Env) (who : AccountId) (id : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec env who id .closeQualificationEarly valid

theorem ok_iff (env : Env) (who : AccountId) (id : Nat) (valid : Bool) (w w' : World State) :
    (exec env who id valid).run w = .ok ((), w') ↔ Submit.Accepted env who id .closeQualificationEarly valid w w' := Submit.ok_iff ..

theorem within (env : Env) (who : AccountId) (id : Nat) (valid : Bool) :
    (exec env who id valid).Within Effects.tables := Submit.within env who id .closeQualificationEarly valid

theorem recorded {env who id valid w w'} (h : (exec env who id valid).run w = .ok ((), w')) :
    Recorded id w w' := submit_core h

theorem authority {env who id valid w w'} (h : (exec env who id valid).run w = .ok ((), w')) :
    w.authz.holds who canManage = true := Submit.authority h rfl

isi "iroha.governance.parliament.anonymous.transition.submit.v1" / "CloseQualificationEarly" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn close_qualification_early("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [recorded]

end CloseQualificationEarly

namespace RegisterInitialSortition

def exec (env : Env) (who : AccountId) (id : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec env who id .registerInitialSortition valid

theorem ok_iff (env : Env) (who : AccountId) (id : Nat) (valid : Bool) (w w' : World State) :
    (exec env who id valid).run w = .ok ((), w') ↔ Submit.Accepted env who id .registerInitialSortition valid w w' := Submit.ok_iff ..

theorem within (env : Env) (who : AccountId) (id : Nat) (valid : Bool) :
    (exec env who id valid).Within Effects.tables := Submit.within env who id .registerInitialSortition valid

theorem recorded {env who id valid w w'} (h : (exec env who id valid).run w = .ok ((), w')) :
    Recorded id w w' := submit_core h

/-- Any account may register it: its whole input is committed state. -/
theorem permissionless {env : Env} {who b : AccountId} {id : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec env who id valid).run w = .ok ((), w')) : (exec env b id valid).run w = .ok ((), w') := by
  obtain ⟨x, hx, hc, hw⟩ := (ok_iff ..).1 hr
  exact (ok_iff ..).2 ⟨x, hx, hc, hw⟩

isi "iroha.governance.parliament.anonymous.transition.submit.v1" / "RegisterInitialSortition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn register_initial_sortition("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [recorded]

end RegisterInitialSortition

namespace RegisterSortitionRetry

def exec (env : Env) (who : AccountId) (id : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec env who id .registerSortitionRetry valid

theorem ok_iff (env : Env) (who : AccountId) (id : Nat) (valid : Bool) (w w' : World State) :
    (exec env who id valid).run w = .ok ((), w') ↔ Submit.Accepted env who id .registerSortitionRetry valid w w' := Submit.ok_iff ..

theorem within (env : Env) (who : AccountId) (id : Nat) (valid : Bool) :
    (exec env who id valid).Within Effects.tables := Submit.within env who id .registerSortitionRetry valid

theorem recorded {env who id valid w w'} (h : (exec env who id valid).run w = .ok ((), w')) :
    Recorded id w w' := submit_core h

/-- Any account may register it: its whole input is committed state. -/
theorem permissionless {env : Env} {who b : AccountId} {id : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec env who id valid).run w = .ok ((), w')) : (exec env b id valid).run w = .ok ((), w') := by
  obtain ⟨x, hx, hc, hw⟩ := (ok_iff ..).1 hr
  exact (ok_iff ..).2 ⟨x, hx, hc, hw⟩

isi "iroha.governance.parliament.anonymous.transition.submit.v1" / "RegisterSortitionRetry" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn register_sortition_retry("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [recorded]

end RegisterSortitionRetry

namespace RecordInvitationResponse

def exec (env : Env) (who : AccountId) (id : Nat) (e : Nat) (b : Parliament.Body) (y : Bool) (valid : Bool) : Prog State Unit :=
  Submit.exec env who id (.recordInvitationResponse e b y) valid

theorem ok_iff (env : Env) (who : AccountId) (id : Nat) (e : Nat) (b : Parliament.Body) (y : Bool) (valid : Bool) (w w' : World State) :
    (exec env who id e b y valid).run w = .ok ((), w') ↔ Submit.Accepted env who id (.recordInvitationResponse e b y) valid w w' := Submit.ok_iff ..

theorem within (env : Env) (who : AccountId) (id : Nat) (e : Nat) (b : Parliament.Body) (y : Bool) (valid : Bool) :
    (exec env who id e b y valid).Within Effects.tables := Submit.within env who id (.recordInvitationResponse e b y) valid

theorem recorded {env who id e b y valid w w'} (h : (exec env who id e b y valid).run w = .ok ((), w')) :
    Recorded id w w' := submit_core h

/-- The signer holds a drawn seat (primary or alternate) of the active election of the body. -/
theorem seated {env : Env} {who : AccountId} {id e : Nat} {b : Parliament.Body} {y valid : Bool}
    {w w' : World State} (h : (exec env who id e b y valid).run w = .ok ((), w')) :
    ∃ a g x, w.fam.attempts id = some a ∧ a.active b = some (g, x) ∧
      ∃ s ∈ x.primaries ++ x.alternates, s.member = who := by
  obtain ⟨a, ha, hc, _⟩ := (ok_iff ..).1 h
  cases hx : a.active b with
  | none =>
    have := hc (((a.active b).bind fun x => (x.2.primaries ++ x.2.alternates).find? (·.member == who)).isSome,
      .unauthorized) (by simp [submitChecks, dispatch, respond, invitation])
    simp [hx] at this
  | some gx =>
    refine ⟨a, gx.1, gx.2, ha, hx, find_member ?_⟩
    have := hc (((a.active b).bind fun x => (x.2.primaries ++ x.2.alternates).find? (·.member == who)).isSome,
      .unauthorized) (by simp [submitChecks, dispatch, respond, invitation])
    simpa [hx] using this

isi "iroha.governance.parliament.anonymous.transition.submit.v1" / "RecordInvitationResponse" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn record_invitation_response("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [seated]
  invariant := [recorded]

end RecordInvitationResponse

namespace ClosePhaseEarly

def exec (env : Env) (who : AccountId) (id : Nat) (i p : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec env who id (.closePhaseEarly i p) valid

theorem ok_iff (env : Env) (who : AccountId) (id : Nat) (i p : Nat) (valid : Bool) (w w' : World State) :
    (exec env who id i p valid).run w = .ok ((), w') ↔ Submit.Accepted env who id (.closePhaseEarly i p) valid w w' := Submit.ok_iff ..

theorem within (env : Env) (who : AccountId) (id : Nat) (i p : Nat) (valid : Bool) :
    (exec env who id i p valid).Within Effects.tables := Submit.within env who id (.closePhaseEarly i p) valid

theorem recorded {env who id i p valid w w'} (h : (exec env who id i p valid).run w = .ok ((), w')) :
    Recorded id w w' := submit_core h

theorem authority {env who id i p valid w w'} (h : (exec env who id i p valid).run w = .ok ((), w')) :
    w.authz.holds who canManage = true := Submit.authority h rfl

isi "iroha.governance.parliament.anonymous.transition.submit.v1" / "ClosePhaseEarly" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn close_phase_early("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [recorded]

end ClosePhaseEarly

namespace RecordAttemptAbsence

def exec (env : Env) (who : AccountId) (id : Nat) (i k : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec env who id (.recordAttemptAbsence i k) valid

theorem ok_iff (env : Env) (who : AccountId) (id : Nat) (i k : Nat) (valid : Bool) (w w' : World State) :
    (exec env who id i k valid).run w = .ok ((), w') ↔ Submit.Accepted env who id (.recordAttemptAbsence i k) valid w w' := Submit.ok_iff ..

theorem within (env : Env) (who : AccountId) (id : Nat) (i k : Nat) (valid : Bool) :
    (exec env who id i k valid).Within Effects.tables := Submit.within env who id (.recordAttemptAbsence i k) valid

theorem recorded {env who id i k valid w w'} (h : (exec env who id i k valid).run w = .ok ((), w')) :
    Recorded id w w' := submit_core h

/-- The signer is the member of the seat it recuses itself from. -/
theorem seated {env : Env} {who : AccountId} {id i k : Nat} {valid : Bool} {w w' : World State}
    (h : (exec env who id i k valid).run w = .ok ((), w')) :
    ∃ a b x, w.fam.attempts id = some a ∧ a.current i = some (b, x) ∧
      ∃ s ∈ x.seats, s.assignment = k ∧ s.member = who := by
  obtain ⟨a, ha, hc, _⟩ := (ok_iff ..).1 h
  cases hx : a.current i with
  | none =>
    have := hc (false, .notFound) (by simp [submitChecks, dispatch, absence, withBody, hx, Step.missing])
    cases this
  | some bx =>
    have := hc (bx.2.seats.any (fun s => s.assignment == k && s.member == who), .unauthorized)
      (by simp [submitChecks, dispatch, absence, withBody, hx])
    obtain ⟨s, hs, hb⟩ := (List.any_eq_true).1 this
    simp only [Bool.and_eq_true, beq_iff_eq] at hb
    exact ⟨a, bx.1, bx.2, ha, hx, s, hs, hb.1, hb.2⟩

isi "iroha.governance.parliament.anonymous.transition.submit.v1" / "RecordAttemptAbsence" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn record_absence("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [seated]
  invariant := [recorded]

end RecordAttemptAbsence

namespace EndorsePublicFinding

def exec (env : Env) (who : AccountId) (id : Nat) (i root : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec env who id (.endorsePublicFinding i root) valid

theorem ok_iff (env : Env) (who : AccountId) (id : Nat) (i root : Nat) (valid : Bool) (w w' : World State) :
    (exec env who id i root valid).run w = .ok ((), w') ↔ Submit.Accepted env who id (.endorsePublicFinding i root) valid w w' := Submit.ok_iff ..

theorem within (env : Env) (who : AccountId) (id : Nat) (i root : Nat) (valid : Bool) :
    (exec env who id i root valid).Within Effects.tables := Submit.within env who id (.endorsePublicFinding i root) valid

theorem recorded {env who id i root valid w w'} (h : (exec env who id i root valid).run w = .ok ((), w')) :
    Recorded id w w' := submit_core h

/-- The signer holds a seat of the body it endorses in. -/
theorem seated {env : Env} {who : AccountId} {id i root : Nat} {valid : Bool} {w w' : World State}
    (h : (exec env who id i root valid).run w = .ok ((), w')) :
    ∃ a b x, w.fam.attempts id = some a ∧ a.current i = some (b, x) ∧ ∃ s ∈ x.seats, s.member = who := by
  obtain ⟨a, ha, hc, _⟩ := (ok_iff ..).1 h
  cases hx : a.current i with
  | none =>
    have := hc (false, .notFound) (by simp [submitChecks, dispatch, endorse, withBody, hx, Step.missing])
    cases this
  | some bx =>
    refine ⟨a, bx.1, bx.2, ha, hx, find_member ?_⟩
    exact hc ((bx.2.seats.find? (·.member == who)).isSome, .unauthorized)
      (by simp [submitChecks, dispatch, endorse, withBody, hx])

isi "iroha.governance.parliament.anonymous.transition.submit.v1" / "EndorsePublicFinding" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn endorse_public_finding(",
    "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn finding_matches(",
    "crates/iroha_data_model/src/governance/economics/authority.rs::pub const ECONOMIC_REVIEW_BODIES_V1:"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [seated]
  invariant := [recorded]

end EndorsePublicFinding

end Iroha.Isi.Governance.Anonymous
