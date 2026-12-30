import Iroha.Isi.Governance.AnonRuntime

/-! `SubmitAnonymousParliamentTransitionV1`: facts and intents. No transaction applies a lifecycle
transition of the anonymous family; the positioned pass does. -/

namespace Iroha.Isi.Governance.Anonymous
open Parliament (Body Status Seat quorum)

inductive Transition where
  | escalateRisk (target : Nat)
  | closeQualificationEarly
  | registerInitialSortition
  | registerSortitionRetry
  | recordInvitationResponse (e : Nat) (b : Body) (accept : Bool)
  | closePhaseEarly (inst phase : Nat)
  | recordAttemptAbsence (inst assignment : Nat)
  | endorsePublicFinding (inst root : Nat)

def Transition.manager : Transition → Bool
  | .escalateRisk _ | .closeQualificationEarly | .closePhaseEarly .. => true
  | _ => false

/-- Apply economic recusals to both initial and retry snapshots after checking bonds. -/
def candidates (env : Env) (s : State) (a : Attempt) : List AccountId :=
  let cs := eligible s a.policy.minimumBond
  if (env.economic a.content).isSome then
    match s.economicExclusions a.content with
    | none => []
    | some excluded => cs.filter (fun c => !excluded.contains c)
  else cs

theorem candidate_not_recused {env : Env} {s : State} {a : Attempt} {c : AccountId}
    (economic : (env.economic a.content).isSome = true)
    (member : c ∈ candidates env s a) :
    ∃ excluded, s.economicExclusions a.content = some excluded ∧ c ∉ excluded := by
  cases h : s.economicExclusions a.content with
  | none => simp [candidates, economic, h] at member
  | some excluded =>
    simp [candidates, economic, h] at member
    exact ⟨excluded, rfl, member.2⟩

def dispatch (env : Env) (s : State) (who : AccountId) (id : Nat) (a : Attempt) : Transition → Step
  | .escalateRisk t => escalate a id t
  | .closeQualificationEarly => closeQualification a id s.now
  | .registerInitialSortition =>
    let cs := candidates env s a
    initialSortition env.electionId a id s.height s.now (s.snapshotOk cs) cs
  | .registerSortitionRetry =>
    let cs := candidates env s a
    retrySortition env.electionId a id s.height s.now (s.snapshotOk cs) cs
  | .recordInvitationResponse e b y => respond a id e b who y s.now
  | .closePhaseEarly i p => closePhase a id i p s.now
  | .recordAttemptAbsence i k => absence a id i k who s.now
  | .endorsePublicFinding i r => endorse a id i r who s.now

def canManage : Perm := ⟨"CanManageParliament", []⟩

/-- Deadlines and risk of economic motions are fixed. Each finding must name both
the sealed instance of a public review body and its required record. -/
def economicCheck (env : Env) (a : Attempt) (t : Transition) : Bool :=
  (env.economic a.content).all fun required =>
    !t.manager && match t with
    | .endorsePublicFinding inst root =>
      a.bodies.any fun (body, state) =>
        !binding body && state.instance_ == inst && required body == some root
    | _ => true

def submitChecks (env : Env) (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) (w : World State)
    (a : Attempt) : List (Bool × Err) :=
  [(valid, .malformed), (economicCheck env a t, .policy),
   (!t.manager || w.authz.holds who canManage, .unauthorized)] ++
  (dispatch env w.fam who id a t).1

namespace Submit

def exec (env : Env) (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) : Prog State Unit := do
  let w ← view
  let a ← expect (w.fam.attempts id) .notFound
  checkAll (submitChecks env who id t valid w a)
  setFam (store w.fam id (dispatch env w.fam who id a t).2)

def Accepted (env : Env) (who : AccountId) (id : Nat) (t : Transition) (valid : Bool)
    (w w' : World State) : Prop :=
  ∃ a, w.fam.attempts id = some a ∧ (∀ g ∈ submitChecks env who id t valid w a, g.1 = true) ∧
    w' = { w with fam := store w.fam id (dispatch env w.fam who id a t).2 }

theorem ok_iff (env : Env) (who : AccountId) (id : Nat) (t : Transition) (valid : Bool)
    (w w' : World State) :
    (exec env who id t valid).run w = .ok ((), w') ↔ Accepted env who id t valid w w' := by
  unfold exec Accepted
  simp only [bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, a, _, ⟨ha, rfl⟩, _, _, ⟨hc, rfl⟩, rfl⟩
    exact ⟨a, ha, hc, rfl⟩
  · rintro ⟨a, ha, hc, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, a, _, ⟨ha, rfl⟩, (), _, ⟨hc, rfl⟩, rfl⟩

theorem within (env : Env) (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) :
    (exec env who id t valid).Within Effects.tables := by
  unfold exec; effects [checkAll_within]

theorem step_ok {env who id t valid w w'} (h : (exec env who id t valid).run w = .ok ((), w')) :
    ∃ a, w.fam.attempts id = some a ∧ w'.fam.attempts id = some (dispatch env w.fam who id a t).2 ∧
      ∀ g ∈ (dispatch env w.fam who id a t).1, g.1 = true := by
  obtain ⟨a, ha, hc, rfl⟩ := (ok_iff ..).1 h
  exact ⟨a, ha, by simp [store], fun g hg => hc g (List.mem_append_right _ hg)⟩

/-- Risk escalation and both early closes need the exact management permission. -/
theorem authority {env who id t valid w w'} (h : (exec env who id t valid).run w = .ok ((), w'))
    (ht : t.manager = true) : w.authz.holds who canManage = true := by
  obtain ⟨a, _, hc, _⟩ := (ok_iff ..).1 h
  have := hc (!t.manager || w.authz.holds who canManage, .unauthorized) (by simp [submitChecks])
  simpa [ht] using this

theorem economic_check {env who id t valid w w'} (h : (exec env who id t valid).run w = .ok ((), w'))
    {a : Attempt} (ha : w.fam.attempts id = some a) : economicCheck env a t = true := by
  obtain ⟨x, hx, hc, _⟩ := (ok_iff ..).1 h
  rw [ha] at hx
  cases hx
  exact hc (economicCheck env a t, .policy) (by simp [submitChecks])

/-- The two sortition registrations are permissionless: their whole input is committed State. -/
theorem sortition_permissionless {env : Env} {a b : AccountId} {id t} {w w' : World State}
    (ht : t = .registerInitialSortition ∨ t = .registerSortitionRetry)
    (h : (exec env a id t true).run w = .ok ((), w')) : (exec env b id t true).run w = .ok ((), w') := by
  rw [ok_iff] at h ⊢
  obtain ⟨x, hx, hc, hw⟩ := h
  rcases ht with rfl | rfl
  · exact ⟨x, hx, hc, hw⟩
  · exact ⟨x, hx, hc, hw⟩

end Submit

/-! ## Every registration validates all retained snapshots, then charges the new one -/

def Reserved (a b : Attempt) : Prop :=
  ∃ g before after, b.generations = g :: a.generations ∧ b.policy = a.policy ∧
    b.proposalBytes = a.proposalBytes ∧ a.reservation = some before ∧ b.reservation = some after ∧
    before.spent + Capacity.requiredFor a.policy before g ≤ Capacity.maxBytes ∧
    g.candidates.length ≤ Capacity.maxCandidates ∧
    after.spent = before.spent + Capacity.charge a.policy g ∧ after.spent ≤ Capacity.maxBytes ∧
    after.required = Capacity.requiredFor a.policy before g ∧ b.redraws ≤ u32Max

theorem generation_reserved {f a bs h n s cs}
    (ok : ∀ guard ∈ (registerGeneration f a bs h n s cs).1, guard.1 = true) :
    Reserved a (registerGeneration f a bs h n s cs).2 := by
  let b := (registerGeneration f a bs h n s cs).2
  have finite : b.exhaustionSequence.isSome = true :=
    ok (b.exhaustionSequence.isSome, .policy) (by simp [b, registerGeneration])
  cases budget : b.reservation with
  | none => simp [Attempt.exhaustionSequence, budget] at finite
  | some current =>
    simp only [Attempt.exhaustionSequence, budget, bind, Option.bind] at finite
    split at finite
    · rename_i draws
      obtain ⟨g, gen⟩ : ∃ g, b.generations = g :: a.generations := ⟨_, rfl⟩
      have charge : Capacity.reserve a.policy a.proposalBytes (g :: a.generations) = some current := by
        rw [← gen]
        exact budget
      obtain ⟨prev, old, room, count, cost, bound, window⟩ := Capacity.reserved_prefix charge
      exact ⟨g, prev, current, gen, rfl, rfl, old, budget, room, count, cost, bound, window, draws⟩
    · contradiction

theorem Submit.sortition_capacity {env who id t valid w w'}
    (ht : t = .registerInitialSortition ∨ t = .registerSortitionRetry)
    (h : (Submit.exec env who id t valid).run w = .ok ((), w')) :
    ∃ a b, w.fam.attempts id = some a ∧ w'.fam.attempts id = some b ∧ Reserved a b := by
  obtain ⟨a, ha, hb, hg⟩ := Submit.step_ok h
  refine ⟨a, _, ha, hb, ?_⟩
  rcases ht with rfl | rfl
  · simp only [dispatch, initialSortition] at hg ⊢
    exact generation_reserved fun g mem => hg g (List.mem_append_right _ mem)
  · simp only [dispatch, retrySortition] at hg ⊢
    exact generation_reserved fun g mem => hg g (List.mem_append_right _ mem)

/-- Every candidate retained by either draw passed the committed economic exclusions.
A retry for a Confirmation Jury can narrow this pool further. -/
theorem Submit.sortition_excludes {env who id t valid w w'} {a b : Attempt} {g : Generation}
    {c : AccountId} (ht : t = .registerInitialSortition ∨ t = .registerSortitionRetry)
    (h : (Submit.exec env who id t valid).run w = .ok ((), w'))
    (prior : w.fam.attempts id = some a) (next : w'.fam.attempts id = some b)
    (gen : b.generations = g :: a.generations) (member : c ∈ g.candidates)
    (economic : (env.economic a.content).isSome = true) :
    ∃ excluded, w.fam.economicExclusions a.content = some excluded ∧ c ∉ excluded := by
  obtain ⟨x, hx, hb, _⟩ := Submit.step_ok h
  rw [prior] at hx
  cases hx
  rw [next] at hb
  cases hb
  apply candidate_not_recused economic
  rcases ht with rfl | rfl
  · simp only [dispatch, initialSortition, registerGeneration, List.cons.injEq] at gen
    rw [← gen.1] at member
    exact member
  · simp only [dispatch, retrySortition, registerGeneration, List.cons.injEq] at gen
    rw [← gen.1] at member
    change c ∈ (if _ then _ else _) at member
    split at member
    · exact (List.mem_filter.mp member).1
    · exact member

/-- Losing room for a future full snapshot exhausts even a sequence-zero failure.
The evidence stays committed for the block-start pass, with no further retries. -/
theorem capacity_exhausts {a : Attempt} {g gs e es now budget}
    (status : a.status = .active) (gen : a.generations = g :: gs)
    (evidence : g.status = .evidence now) (elections : g.elections = e :: es)
    (reserved : a.reservation = some budget) (draws : a.redraws ≤ u32Max)
    (spent : budget.room = false) : a.exhausted = true := by
  simp [Attempt.exhausted, status, gen, evidence, elections,
    Attempt.exhaustionSequence, reserved, draws, spent]

theorem Submit.no_exhausted_retry {w : World State} {id a} (stored : w.fam.attempts id = some a)
    (spent : a.exhausted = true) (env who valid w') :
    (Submit.exec env who id .registerSortitionRetry valid).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨x, hx, _, checks⟩ := Submit.step_ok h
  rw [stored] at hx
  cases hx
  have guard := checks (!a.exhausted, .policy) (by simp [dispatch, retrySortition])
  simp [spent] at guard

theorem Submit.no_capacity_retry {w : World State} {id a g gs e es now budget}
    (stored : w.fam.attempts id = some a)
    (status : a.status = .active) (gen : a.generations = g :: gs)
    (evidence : g.status = .evidence now) (elections : g.elections = e :: es)
    (reserved : a.reservation = some budget) (draws : a.redraws ≤ u32Max)
    (spent : budget.room = false) (env who valid w') :
    (Submit.exec env who id .registerSortitionRetry valid).run w ≠ .ok ((), w') :=
  Submit.no_exhausted_retry stored
    (capacity_exhausts status gen evidence elections reserved draws spent) env who valid w'

/-! ## Every step needs the active attempt and leaves its identity and status alone -/

structure Core (a b : Attempt) : Prop where
  id : b.id = a.id
  content : b.content = a.content
  sequence : b.sequence = a.sequence
  operator : b.operator = a.operator
  status : b.status = a.status
  stage : b.stage = a.stage
  risk : a.risk ≤ b.risk
  locked : a.riskLocked = true → b.riskLocked = true ∧ b.risk = a.risk

theorem core_generation (f a bs h n s cs) : Core a (registerGeneration f a bs h n s cs).2 :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _, fun hl => ⟨by simp [registerGeneration, hl], rfl⟩⟩

theorem body_step {a : Attempt} {id inst : Nat} {f : Body → BodyState → Step}
    (h : ∀ b x, ((∀ g ∈ (f b x).1, g.1 = true) → a.isActive id = true) ∧ Core a (f b x).2) :
    ((∀ g ∈ (withBody a inst f).1, g.1 = true) → a.isActive id = true) ∧ Core a (withBody a inst f).2 := by
  unfold withBody
  cases a.current inst with
  | none =>
    refine ⟨fun hc => ?_, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _, fun h => ⟨h, rfl⟩⟩
    have := hc (false, .notFound) (by simp [Step.missing]); cases this
  | some x => exact h x.1 x.2

theorem dispatch_core {env s who id a t} (h : ∀ g ∈ (dispatch env s who id a t).1, g.1 = true) :
    a.isActive id = true ∧ Core a (dispatch env s who id a t).2 := by
  have refl : ∀ {b : Attempt}, b.id = a.id → b.content = a.content → b.sequence = a.sequence →
      b.operator = a.operator → b.status = a.status → b.stage = a.stage → b.risk = a.risk →
      b.riskLocked = a.riskLocked → Core a b := fun h₁ h₂ h₃ h₄ h₅ h₆ h₇ h₈ =>
    ⟨h₁, h₂, h₃, h₄, h₅, h₆, Nat.le_of_eq h₇.symm, fun hl => ⟨h₈.trans hl, h₇⟩⟩
  have body : ∀ {inst : Nat} {f : Body → BodyState → Step},
      (∀ b x, ((∀ g ∈ (f b x).1, g.1 = true) → a.isActive id = true) ∧ Core a (f b x).2) →
      (∀ g ∈ (withBody a inst f).1, g.1 = true) → a.isActive id = true ∧ Core a (withBody a inst f).2 :=
    fun hf hc => ⟨(body_step hf).1 hc, (body_step hf).2⟩
  cases t with
  | escalateRisk t =>
    have h₁ := h (a.isActive id, .policy) (by simp [dispatch, escalate])
    have h₂ := of_decide_eq_true (h (decide (a.risk ≤ t ∧ t ≤ 3), .policy) (by simp [dispatch, escalate]))
    have h₃ := h (!a.riskLocked, .policy) (by simp [dispatch, escalate])
    refine ⟨h₁, rfl, rfl, rfl, rfl, rfl, rfl, h₂.1, fun hl => ?_⟩
    rw [hl] at h₃; cases h₃
  | closeQualificationEarly =>
    exact ⟨h (a.isActive id, .policy) (by simp [dispatch, closeQualification]), refl rfl rfl rfl rfl rfl rfl rfl rfl⟩
  | registerInitialSortition =>
    exact ⟨h (a.isActive id, .policy) (by simp [dispatch, initialSortition]),
      core_generation _ a _ _ _ (s.snapshotOk (candidates env s a)) _⟩
  | registerSortitionRetry =>
    exact ⟨h (a.isActive id, .policy) (by simp [dispatch, retrySortition]),
      core_generation _ a _ _ _ (s.snapshotOk (candidates env s a)) _⟩
  | recordInvitationResponse e b y =>
    exact ⟨h (a.isActive id, .policy) (by simp [dispatch, respond, invitation]), refl rfl rfl rfl rfl rfl rfl rfl rfl⟩
  | closePhaseEarly i p =>
    exact body (fun b x => ⟨fun hc => hc (a.isActive id, .policy) (by simp), refl rfl rfl rfl rfl rfl rfl rfl rfl⟩) h
  | recordAttemptAbsence i k =>
    exact body (fun b x => ⟨fun hc => hc (a.isActive id, .policy) (by simp), refl rfl rfl rfl rfl rfl rfl rfl rfl⟩) h
  | endorsePublicFinding i r =>
    exact body (fun b x => ⟨fun hc => hc (a.isActive id, .policy) (by simp), refl rfl rfl rfl rfl rfl rfl rfl rfl⟩) h

/-- A transaction never decides or ends an attempt: it records a fact on an active one. -/
theorem submit_core {env who id t valid w w'} (h : (Submit.exec env who id t valid).run w = .ok ((), w')) :
    ∃ a b, w.fam.attempts id = some a ∧ w'.fam.attempts id = some b ∧ a.status = .active ∧ Core a b ∧
      ∀ x, x ≠ id → w'.fam.attempts x = w.fam.attempts x := by
  obtain ⟨a, ha, hb, hg⟩ := Submit.step_ok h
  obtain ⟨hact, hcore⟩ := dispatch_core hg
  have hs : a.status = .active := by
    simp only [Attempt.isActive, Bool.and_eq_true, beq_iff_eq] at hact; exact hact.2
  refine ⟨a, _, ha, hb, hs, hcore, fun x hx => ?_⟩
  obtain ⟨_, _, _, rfl⟩ := (Submit.ok_iff ..).1 h
  simp only [store, put_ne _ _ hx]

isi "iroha.governance.parliament.anonymous.transition.submit.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn escalate_risk(", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn close_qualification_early(", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn close_phase_early(", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn record_absence(", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn endorse_public_finding(", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn register_initial_sortition(", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn register_sortition_retry(", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn register_generation(", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn record_invitation_response(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn redraws_with(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(super) fn exhaustion_sequence(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(super) fn pending_exhaustion(",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::pub(super) fn generation_room(",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::const ATTEMPT_BYTES:",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::const BODY_BYTES:",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::const BINDING_SEAT_BYTES:",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::const PUBLIC_SEAT_BYTES:",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::const GENERATION_BYTES:",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::const CANDIDATE_BYTES:",
    "crates/iroha_core/src/governance/parliament_anonymous/capacity.rs::const INVITATION_BYTES:",
    "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn filter_candidates(",
    "crates/iroha_core/src/governance/economic_authority.rs::fn assembly(",
    "crates/iroha_data_model/src/governance/types.rs::pub const MAX_PARLIAMENT_CITIZENS_V1:",
    "crates/iroha_data_model/src/governance/types.rs::pub const MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1:"]
  model := Submit.exec
  characterization := [Submit.ok_iff]
  effects := [Submit.within]
  authority := [Submit.authority, Submit.sortition_permissionless]
  invariant := [submit_core, Submit.step_ok, Submit.sortition_capacity, Submit.no_capacity_retry,
    Submit.no_exhausted_retry, Submit.sortition_excludes]

end Iroha.Isi.Governance.Anonymous
