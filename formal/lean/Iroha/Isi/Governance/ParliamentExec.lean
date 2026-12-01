import Iroha.Isi.Governance.ParliamentOpen

/-!
# `SubmitParliamentLifecycleTransitionV1`

The handler loads the attempt, runs exactly one reducer step, and stores the attempt, the status of
its proposal and, for a ballot step, the timed-OVN lifecycle. `stores` is
`put_parliament_attempt`'s re-validation of the produced record, the retained attempt lineage and
the SoraFS authority budget; the derived read indexes it maintains are functions of the attempts.
-/

namespace Iroha.Isi.Governance.Parliament

/-- A retained proposal that hosts attempts (baseline or SoraFS authority). -/
structure Host where
  /-- The proposal is an SCCP route proposal. -/
  sccp : Bool
  /-- The storage key is the typed fingerprint. -/
  bound : Bool
  status : Status
  deriving DecidableEq

structure State where
  venv : VEnv
  attempts : Nat → Option Attempt
  hosts : Nat → Option Host
  lifecycles : Nat → Option Lifecycle
  stores : Attempt → Bool
  /-- The canonical initial batch and Confirmation request of an attempt. -/
  makeInitial : Attempt → List AccountId → List Request
  makeConfirmation : Attempt → List AccountId → Request

inductive Transition where
  | escalateRisk (target : Nat)
  | completeQualification
  | registerInitialSortition
  | registerSortitionRequest (rs : List Request)
  | consumeSortitionPulseBatch (ids : List Nat) (beacon h pulse : Nat)
  | beginInvitationAcceptance (e : Nat)
  | failBodyElectionNoRoster (e : Nat)
  | sealBodyRoster (e : Nat)
  | recordInvitationResponse (e : Nat) (b : Body) (accept : Bool)
  | advanceBodyPhase (i target : Nat)
  | recordAttemptAbsence (i assignment : Nat)
  | endorsePublicFinding (i root : Nat)
  | failPublicFindingNoResult (i : Nat)
  | registerBallotAttempt (body i seq tle key beacon release : Nat)
  | registerBallotParticipant (i record : Nat)
  | closeBallotRegistration (i : Nat)
  | recordBallotDropout (i : Nat)
  | freezeBallotSurvivors (i : Nat)
  | freezeTimedOvnCorpus (i : Nat) (records : List Nat)
  | beginBallotOpeningBatch (ids : List Nat) (beacon release pulse : Nat)
  | failBallotNoResult (i : Nat)
  | finalizeOpenedBallot (i signature : Nat)

/-- `parliament_transition_requires_manager_v1` for a non-SCCP proposal. -/
def Transition.manager : Transition → Bool
  | .escalateRisk _ | .completeQualification | .registerInitialSortition
  | .registerSortitionRequest _ | .advanceBodyPhase .. | .registerBallotAttempt .. => true
  | _ => false

def Transition.escalates : Transition → Bool
  | .escalateRisk _ => true
  | _ => false

def withLife (s : State) (a : Attempt) (i : Nat) (f : Lifecycle → VStep) : VStep :=
  match s.lifecycles i with
  | some l => f l
  | none => VStep.missing a

/-- The one reducer step of a transition. -/
def dispatch (s : State) (who : AccountId) (id : Nat) (a : Attempt) : Transition → VStep
  | .escalateRisk t => lift (escalate a id t)
  | .completeQualification => lift (qualify a id)
  | .registerInitialSortition => lift (initialSortition s.venv.env s.makeInitial a id)
  | .registerSortitionRequest rs => lift (retrySortition s.venv.env a id rs)
  | .consumeSortitionPulseBatch ids b h p => lift (consumePulse s.venv.env a id ids b h p)
  | .beginInvitationAcceptance e => lift (beginInvitations s.venv.env a id e)
  | .failBodyElectionNoRoster e => lift (failElection s.venv.env a id e)
  | .sealBodyRoster e => lift (sealRoster s.venv.env a id e)
  | .recordInvitationResponse e b y => lift (respond s.venv.env a id e b who y)
  | .advanceBodyPhase i t => lift (advancePhase s.venv.env a id i t)
  | .recordAttemptAbsence i k => lift (absence s.venv.env a id i k who)
  | .endorsePublicFinding i r => lift (endorse s.venv.env a id i r who)
  | .failPublicFindingNoResult i => lift (failFinding s.venv.env a id i)
  | .registerBallotAttempt body i q t k b r => registerBallot s.venv a id body i q t k b r
  | .registerBallotParticipant i r => withLife s a i fun l => joinBallot s.venv a l id i who r
  | .closeBallotRegistration i => withLife s a i fun l => closeBallot s.venv a l id i
  | .recordBallotDropout i => withLife s a i fun l => dropBallot s.venv a l id i who
  | .freezeBallotSurvivors i => withLife s a i fun l => freezeBallot s.venv a l id i
  | .freezeTimedOvnCorpus i rs => withLife s a i fun l => sealChunk s.venv a l id i rs
  | .beginBallotOpeningBatch ids b r p => beginOpening s.venv a id ids b r p
  | .failBallotNoResult i => failBallot s.venv a id i
  | .finalizeOpenedBallot i g => withLife s a i fun l => finalize s.venv s.makeConfirmation a l id i g

def canManage : Perm := ⟨"CanManageParliament", []⟩

/-- `valid` is `validate_static`, a pure check of the instruction. -/
def submitChecks (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) (w : World State)
    (a : Attempt) (h : Host) : List (Bool × Err) :=
  [(h.sccp || !t.manager || w.authz.holds who canManage, .unauthorized),
   (!(h.sccp && t.escalates), .policy), (valid, .malformed)] ++ (dispatch w.fam who id a t).1 ++
  [(h.bound, .malformed), (w.fam.stores (dispatch w.fam who id a t).2.1, .policy)]

def submitted (who : AccountId) (id : Nat) (t : Transition) (a : Attempt) (h : Host) (s : State) :
    State :=
  let r := dispatch s who id a t
  { s with
    attempts := put s.attempts id (some r.2.1)
    hosts := put s.hosts a.content (some { h with status := r.2.1.status })
    lifecycles := (match r.2.2 with
      | some l => put s.lifecycles l.ballot (some l)
      | none => s.lifecycles) }

namespace SubmitParliamentLifecycleTransition

def exec (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) : Prog State Unit := do
  let w ← view
  let a ← expect (w.fam.attempts id) .notFound
  let h ← expect (w.fam.hosts a.content) .notFound
  checkAll (submitChecks who id t valid w a h)
  setFam (submitted who id t a h w.fam)

theorem ok_iff (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) (w w' : World State) :
    (exec who id t valid).run w = .ok ((), w') ↔
      ∃ a h, w.fam.attempts id = some a ∧ w.fam.hosts a.content = some h ∧
        (∀ g ∈ submitChecks who id t valid w a h, g.1 = true) ∧
        w' = { w with fam := submitted who id t a h w.fam } := by
  unfold exec
  simp only [bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, setFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, a, _, ⟨ha, rfl⟩, h, _, ⟨hh, rfl⟩, _, _, ⟨hc, rfl⟩, rfl⟩
    exact ⟨a, h, ha, hh, hc, rfl⟩
  · rintro ⟨a, h, ha, hh, hc, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, a, _, ⟨ha, rfl⟩, h, _, ⟨hh, rfl⟩, (), _, ⟨hc, rfl⟩, rfl⟩

theorem within (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) :
    (exec who id t valid).Within Effects.tables := by
  unfold exec; effects [checkAll_within]

/-- The step's own checks held. -/
theorem step_ok {who id t valid w w'} (h : (exec who id t valid).run w = .ok ((), w')) :
    ∃ a, w.fam.attempts id = some a ∧ w'.fam.attempts id = some (dispatch w.fam who id a t).2.1 ∧
      ∀ g ∈ (dispatch w.fam who id a t).1, g.1 = true := by
  obtain ⟨a, h, ha, _, hc, rfl⟩ := (ok_iff ..).1 h
  refine ⟨a, ha, by simp [submitted], fun g hg => hc g ?_⟩
  simp only [submitChecks, List.mem_append]
  exact .inl (.inr hg)

/-- Intent transitions of an ordinary proposal need the exact Parliament management permission. -/
theorem authority {who id t valid w w'} (h : (exec who id t valid).run w = .ok ((), w'))
    (ht : t.manager = true) : ∃ a hst, w.fam.attempts id = some a ∧
      w.fam.hosts a.content = some hst ∧ (hst.sccp = true ∨ w.authz.holds who canManage = true) := by
  obtain ⟨a, hst, ha, hh, hc, _⟩ := (ok_iff ..).1 h
  have := hc (hst.sccp || !t.manager || w.authz.holds who canManage, .unauthorized)
    (by simp [submitChecks])
  refine ⟨a, hst, ha, hh, ?_⟩
  simpa [ht] using this

/-- No value and no permission changes. -/
theorem inert {who id t valid w w'} (h : (exec who id t valid).run w = .ok ((), w')) :
    w'.ledger = w.ledger ∧ w'.authz = w.authz := by
  obtain ⟨a, hst, _, _, _, rfl⟩ := (ok_iff ..).1 h; exact ⟨rfl, rfl⟩

end SubmitParliamentLifecycleTransition
end Iroha.Isi.Governance.Parliament
