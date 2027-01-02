import Iroha.Isi.Governance.ParliamentReach

/-! The transition instruction and its variants, part one. Every variant is the same handler at a
fixed transition; the facts about its reducer step are in `ParliamentLife` and `ParliamentSafety`. -/

namespace Iroha.Isi.Governance.Parliament

namespace Submit
export SubmitParliamentLifecycleTransition (exec ok_iff within authority step_ok inert)
end Submit

/-- Success and exact successor of one transition. -/
def Accepted (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) (w w' : World State) : Prop :=
  ∃ a h, w.fam.attempts id = some a ∧ w.fam.hosts a.content = some h ∧
    (∀ g ∈ submitChecks who id t valid w a h, g.1 = true) ∧
    w' = { w with fam := submitted who id t a h w.fam }

/-- The signer may manage the attempt. -/
def Managed (who : AccountId) (id : Nat) (w : World State) : Prop :=
  ∃ a hst, w.fam.attempts id = some a ∧ w.fam.hosts a.content = some hst ∧
    (hst.sccp = true ∨ w.authz.holds who canManage = true)

/-- The named attempt was active and only moved forward; every other attempt is untouched, and no
value or permission changed. -/
def Forward (id : Nat) (w w' : World State) : Prop :=
  (∃ a b, w.fam.attempts id = some a ∧ w'.fam.attempts id = some b ∧ a.status = .active ∧ Core a b) ∧
  (∀ x, x ≠ id → w'.fam.attempts x = w.fam.attempts x) ∧ w'.ledger = w.ledger ∧ w'.authz = w.authz

theorem forward_of {who id t valid w w'}
    (h : (SubmitParliamentLifecycleTransition.exec who id t valid).run w = .ok ((), w')) :
    Forward id w w' := by
  obtain ⟨a, ha, hb, hg⟩ := SubmitParliamentLifecycleTransition.step_ok h
  obtain ⟨hact, hcore⟩ := dispatch_life hg
  have hs : a.status = .active := by
    simp only [Attempt.isActive, Bool.and_eq_true, beq_iff_eq] at hact; exact hact.2
  refine ⟨⟨a, _, ha, hb, hs, hcore⟩, fun x hx => ?_, SubmitParliamentLifecycleTransition.inert h⟩
  obtain ⟨_, _, _, _, _, rfl⟩ := (SubmitParliamentLifecycleTransition.ok_iff ..).1 h
  simp only [submitted, put_ne _ _ hx]

/-- A transition that is not a manager intent and whose reducer step does not read the signer can be
submitted by any account: success under one signer is success, with the same successor, under every
other. -/
theorem submit_permissionless_of {who b : AccountId} {id : Nat} {t : Transition} {valid : Bool}
    {w w' : World State} (ht : t.manager = false)
    (hd : ∀ s a, dispatch s b id a t = dispatch s who id a t)
    (h : (SubmitParliamentLifecycleTransition.exec who id t valid).run w = .ok ((), w')) :
    (SubmitParliamentLifecycleTransition.exec b id t valid).run w = .ok ((), w') := by
  obtain ⟨a, hst, ha, hh, hc, hw⟩ := (SubmitParliamentLifecycleTransition.ok_iff ..).1 h
  refine (SubmitParliamentLifecycleTransition.ok_iff ..).2 ⟨a, hst, ha, hh, ?_, ?_⟩
  · intro g hg
    simp only [submitChecks, hd, ht, Bool.not_false, Bool.or_true, Bool.true_or] at hg
    apply hc g
    simp only [submitChecks, ht, Bool.not_false, Bool.or_true, Bool.true_or]
    exact hg
  · simpa only [submitted, hd] using hw

/-- A seat found by member is a seat of the list held by that member. -/
theorem find_member {l : List Seat} {who : AccountId} (h : (l.find? (·.member == who)).isSome = true) :
    ∃ s ∈ l, s.member = who := by
  obtain ⟨s, hs⟩ := Option.isSome_iff_exists.1 h
  exact ⟨s, List.mem_of_find?_eq_some hs, by simpa using List.find?_some hs⟩

/-- A seated, not excluded member holds a seat of the body and has not been excluded from it. -/
theorem seated_spec {x : BodyState} {who : AccountId} (h : seated x who = true) :
    ∃ s ∈ x.members, s.member = who ∧ s.assignment ∉ x.excluded := by
  unfold seated at h
  obtain ⟨s, hs, hb⟩ := (Option.any_eq_true ..).1 h
  exact ⟨s, List.mem_of_find?_eq_some hs, by simpa using List.find?_some hs, by simpa using hb⟩

isi "iroha.governance.parliament.transition.submit.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn parliament_transition_requires_manager_v1(", "crates/iroha_core/src/state.rs::pub(crate) fn put_parliament_attempt("]
  model := SubmitParliamentLifecycleTransition.exec
  characterization := [SubmitParliamentLifecycleTransition.ok_iff]
  effects := [SubmitParliamentLifecycleTransition.within]
  authority := [SubmitParliamentLifecycleTransition.authority]
  invariant := [forward_of, SubmitParliamentLifecycleTransition.step_ok, SubmitParliamentLifecycleTransition.inert]

namespace EscalateRisk

def exec (who : AccountId) (id : Nat) (target : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.escalateRisk target) valid

theorem ok_iff (who : AccountId) (id : Nat) (target : Nat) (valid : Bool) (w w' : World State) :
    (exec who id target valid).run w = .ok ((), w') ↔ Accepted who id (.escalateRisk target) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (target : Nat) (valid : Bool) :
    (exec who id target valid).Within Effects.tables := Submit.within who id (.escalateRisk target) valid

theorem forward {who id target valid w w'} (h : (exec who id target valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

theorem authority {who id target valid w w'} (h : (exec who id target valid).run w = .ok ((), w')) :
    Managed who id w := Submit.authority h rfl

isi "iroha.governance.parliament.transition.submit.v1" / "EscalateRisk" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament.rs::pub fn escalate_risk("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [forward]

end EscalateRisk

namespace CompleteQualification

def exec (who : AccountId) (id : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id .completeQualification valid

theorem ok_iff (who : AccountId) (id : Nat) (valid : Bool) (w w' : World State) :
    (exec who id valid).run w = .ok ((), w') ↔ Accepted who id .completeQualification valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (valid : Bool) :
    (exec who id valid).Within Effects.tables := Submit.within who id .completeQualification valid

theorem forward {who id valid w w'} (h : (exec who id valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

theorem authority {who id valid w w'} (h : (exec who id valid).run w = .ok ((), w')) :
    Managed who id w := Submit.authority h rfl

isi "iroha.governance.parliament.transition.submit.v1" / "CompleteQualification" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament.rs::pub fn complete_qualification("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [forward]

end CompleteQualification

namespace RegisterInitialSortition

def exec (who : AccountId) (id : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id .registerInitialSortition valid

theorem ok_iff (who : AccountId) (id : Nat) (valid : Bool) (w w' : World State) :
    (exec who id valid).run w = .ok ((), w') ↔ Accepted who id .registerInitialSortition valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (valid : Bool) :
    (exec who id valid).Within Effects.tables := Submit.within who id .registerInitialSortition valid

theorem forward {who id valid w w'} (h : (exec who id valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

theorem authority {who id valid w w'} (h : (exec who id valid).run w = .ok ((), w')) :
    Managed who id w := Submit.authority h rfl

isi "iroha.governance.parliament.transition.submit.v1" / "RegisterInitialSortition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_sortition.rs::pub fn register_sortition_request_batch(", "crates/iroha_core/src/governance/parliament/reducer_sortition.rs::pub fn record_hidden_sortition_capacity_failure_batch("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [forward]

end RegisterInitialSortition

namespace RegisterSortitionRequest

def exec (who : AccountId) (id : Nat) (rs : List Request) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.registerSortitionRequest rs) valid

theorem ok_iff (who : AccountId) (id : Nat) (rs : List Request) (valid : Bool) (w w' : World State) :
    (exec who id rs valid).run w = .ok ((), w') ↔ Accepted who id (.registerSortitionRequest rs) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (rs : List Request) (valid : Bool) :
    (exec who id rs valid).Within Effects.tables := Submit.within who id (.registerSortitionRequest rs) valid

theorem forward {who id rs valid w w'} (h : (exec who id rs valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

theorem authority {who id rs valid w w'} (h : (exec who id rs valid).run w = .ok ((), w')) :
    Managed who id w := Submit.authority h rfl

isi "iroha.governance.parliament.transition.submit.v1" / "RegisterSortitionRequest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_sortition.rs::pub(crate) fn register_sortition_request(", "crates/iroha_core/src/governance/parliament/reducer_sortition.rs::fn validate_sortition_registration_batch_v1("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [forward]

end RegisterSortitionRequest

namespace ConsumeSortitionPulseBatch

def exec (who : AccountId) (id : Nat) (ids : List Nat) (b h p : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.consumeSortitionPulseBatch ids b h p) valid

theorem ok_iff (who : AccountId) (id : Nat) (ids : List Nat) (b h p : Nat) (valid : Bool) (w w' : World State) :
    (exec who id ids b h p valid).run w = .ok ((), w') ↔ Accepted who id (.consumeSortitionPulseBatch ids b h p) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (ids : List Nat) (b h p : Nat) (valid : Bool) :
    (exec who id ids b h p valid).Within Effects.tables := Submit.within who id (.consumeSortitionPulseBatch ids b h p) valid

theorem forward {who id ids b h p valid w w'} (h : (exec who id ids b h p valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {ids : List Nat} {beacon h pulse : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id ids beacon h pulse valid).run w = .ok ((), w')) :
    (exec b id ids beacon h pulse valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .consumeSortitionPulseBatch ids beacon h pulse) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "ConsumeSortitionPulseBatch" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_sortition.rs::pub fn consume_sortition_pulse_batch(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn parliament_sortition_seed_v1(", "crates/iroha_core/src/beacon.rs::pub(crate) fn verified_pq_governance_pulse_v1("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end ConsumeSortitionPulseBatch

namespace BeginInvitationAcceptance

def exec (who : AccountId) (id : Nat) (e : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.beginInvitationAcceptance e) valid

theorem ok_iff (who : AccountId) (id : Nat) (e : Nat) (valid : Bool) (w w' : World State) :
    (exec who id e valid).run w = .ok ((), w') ↔ Accepted who id (.beginInvitationAcceptance e) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (e : Nat) (valid : Bool) :
    (exec who id e valid).Within Effects.tables := Submit.within who id (.beginInvitationAcceptance e) valid

theorem forward {who id e valid w w'} (h : (exec who id e valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {e : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id e valid).run w = .ok ((), w')) :
    (exec b id e valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .beginInvitationAcceptance e) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "BeginInvitationAcceptance" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_sortition.rs::pub fn begin_invitation_acceptance("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end BeginInvitationAcceptance

namespace FailBodyElectionNoRoster

def exec (who : AccountId) (id : Nat) (e : Nat) (valid : Bool) : Prog State Unit :=
  Submit.exec who id (.failBodyElectionNoRoster e) valid

theorem ok_iff (who : AccountId) (id : Nat) (e : Nat) (valid : Bool) (w w' : World State) :
    (exec who id e valid).run w = .ok ((), w') ↔ Accepted who id (.failBodyElectionNoRoster e) valid w w' := Submit.ok_iff ..

theorem within (who : AccountId) (id : Nat) (e : Nat) (valid : Bool) :
    (exec who id e valid).Within Effects.tables := Submit.within who id (.failBodyElectionNoRoster e) valid

theorem forward {who id e valid w w'} (h : (exec who id e valid).run w = .ok ((), w')) :
    Forward id w w' := forward_of h

/-- Any account may submit it: nothing of the step reads the signer, and no management permission is required. -/
theorem permissionless {who b : AccountId} {id : Nat} {e : Nat} {valid : Bool} {w w' : World State}
    (hr : (exec who id e valid).run w = .ok ((), w')) :
    (exec b id e valid).run w = .ok ((), w') :=
  submit_permissionless_of (who := who) (b := b) (t := .failBodyElectionNoRoster e) rfl (fun _ _ => rfl) hr

isi "iroha.governance.parliament.transition.submit.v1" / "FailBodyElectionNoRoster" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::SubmitParliamentLifecycleTransitionV1", "crates/iroha_core/src/governance/parliament/reducer_sortition.rs::pub fn fail_body_election_no_roster("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [permissionless]
  invariant := [forward]

end FailBodyElectionNoRoster

end Iroha.Isi.Governance.Parliament
