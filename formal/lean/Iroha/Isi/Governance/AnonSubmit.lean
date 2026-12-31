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

/-! ## Economic sortition

Registration uses the current registry at this attempt's own minimum. Its rows are
distinct and in account order. Generations in this projection are newest first,
so the last list entry is the immutable first draw of an attempt. The earliest
such draw fixes the roll across whole-attempt retries. Later stages get the
exact first assembly that passed via the authenticated motion lineage. -/

def EconomicReview.current (e : EconomicReview) (s : State) (a : Attempt) : List AccountId :=
  (eligible s a.policy.minimumBond).filter (fun who => !e.recusals.contains who)

def EconomicReview.first (e : EconomicReview) (s : State) : Option Attempt :=
  e.firstId.bind s.attempts

/-- Later stages look back through the first assembly that passed. The
roster it seated and the voters of the earliest request need not coincide. -/
def EconomicReview.inherited (e : EconomicReview) (env : Env) (s : State) : Option (List AccountId) := do
  let first ← e.first s
  match rollOf env s first with
  | .saved roll => some roll
  | _ => none

/-- A successful roll lookup is distinct from a successful lookup with
no eligible voters. Only the latter can produce capacity evidence. The
first assembly can still have an intact history without a request. -/
def EconomicReview.rollAvailable (e : EconomicReview) (env : Env) (s : State) (a : Attempt) : Bool :=
  match e.stage with
  | .ordinary => true
  | .first => rollOf env s a != .missing
  | .second | .citizens => (e.inherited env s).isSome

def EconomicReview.previouslySeated (e : EconomicReview) (s : State) : List AccountId :=
  if e.stage == .second then
    ((e.first s).map fun first =>
      first.bodies.flatMap (fun row => row.2.seats.map Seat.member)).getD []
  else []

def EconomicReview.inRoll (e : EconomicReview) (env : Env) (s : State) (a : Attempt)
    (who : AccountId) : Bool :=
  match e.stage with
  | .ordinary => true
  | .first =>
    match rollOf env s a with
    | .missing => false
    | .saved roll => roll.contains who
    | .untaken =>
      (s.progress a.id).any (fun p =>
        (s.registeredAt who).any (fun h => decide (h < p.reviewHeight)))
  | .second | .citizens => (e.inherited env s).any (·.contains who)

def EconomicReview.invited (e : EconomicReview) (env : Env) (s : State) (a : Attempt) : List AccountId :=
  (e.current s a).filter (fun who => e.inRoll env s a who && !(e.previouslySeated s).contains who)

def candidates (env : Env) (s : State) (a : Attempt) : List AccountId :=
  match env.economic a.content with
  | none => eligible s a.policy.minimumBond
  | some e => e.invited env s a

theorem disjoint_snapshot {env : Env} {s : State} {a : Attempt} {e : EconomicReview} {who : AccountId}
    (known : env.economic a.content = some e) (member : who ∈ candidates env s a) :
    who ∈ eligible s a.policy.minimumBond ∧ who ∉ e.recusals ∧
    e.inRoll env s a who ∧ who ∉ e.previouslySeated s := by
  simp [candidates, known, EconomicReview.invited, EconomicReview.current, and_assoc] at member
  exact ⟨member.1, member.2.2.2, member.2.1, member.2.2.1⟩

theorem initial_registration_age {env : Env} {s : State} {a : Attempt} {e : EconomicReview}
    {who : AccountId} (known : env.economic a.content = some e) (stage : e.stage = .first)
    (fresh : rollOf env s a = .untaken) (member : who ∈ candidates env s a) :
    ∃ p h, s.progress a.id = some p ∧ s.registeredAt who = some h ∧ h < p.reviewHeight := by
  have valid := (disjoint_snapshot known member).2.2.1
  cases hp : s.progress a.id <;> cases hr : s.registeredAt who <;>
    simp [EconomicReview.inRoll, stage, fresh, hp, hr] at valid ⊢
  exact valid

theorem fixed_roll {env : Env} {s : State} {a : Attempt} {e : EconomicReview} {who : AccountId}
    {roll : List AccountId} (known : env.economic a.content = some e)
    (later : (e.stage = .first ∧ rollOf env s a = .saved roll) ∨
      ((e.stage = .second ∨ e.stage = .citizens) ∧ e.inherited env s = some roll))
    (member : who ∈ candidates env s a) : who ∈ roll := by
  have valid := (disjoint_snapshot known member).2.2.1
  rcases later with ⟨kind, saved⟩ | ⟨kind | kind, saved⟩ <;>
    simpa [EconomicReview.inRoll, kind, saved] using valid

/-- A failed vote can never open a replacement electorate. The new
attempt still checks the current minimum bond and its own exclusions. -/
theorem retry_electorate {env : Env} {s : State} {a : Attempt} {e : EconomicReview}
    {who n prior g}
    (known : env.economic a.content = some e) (stage : e.stage = .first)
    (earlier : taken env s a.content n = .untaken)
    (stored : s.attempts (env.attemptId a.content n) = some prior)
    (requested : prior.generations.getLast? = some g) (later : n < a.sequence)
    (member : who ∈ candidates env s a) :
    who ∈ g.candidates ∧ who ∈ eligible s a.policy.minimumBond ∧ who ∉ e.recusals := by
  have current := disjoint_snapshot known member
  have saved := retry_keeps_earliest a earlier stored requested rfl later
  exact ⟨fixed_roll known (.inl ⟨stage, saved⟩) member, current.1, current.2.1⟩

/-- Confirmation is drawn from the same pool, then stripped of the Policy
Jury in the election reducer. Citizen assent never draws a confirmation. -/
def confirmationPool (env : Env) (s : State) (a : Attempt) : List AccountId :=
  if (env.economic a.content).any (fun e => e.stage == .citizens) then []
  else (candidates env s a).filter (fun who => !a.jury.contains who)

/-- Only the two assemblies of a constitutional motion require four
members for a binding jury. Other proposals keep the existing floor. -/
def leastJury (env : Env) (a : Attempt) : Nat :=
  if (env.economic a.content).any (fun e => e.stage == .first || e.stage == .second)
  then 4 else Parliament.floor

/-- Capacity after the positioned pass has read the voters successfully
and found a narrow Policy Jury approval.
A first confirmation below the minimum ends the attempt without recording
capacity evidence. On a retry, registerGeneration can record such evidence. -/
def confirmationAvailable (env : Env) (s : State) (a : Attempt) : Bool :=
  let pool := confirmationPool env s a
  (a.bodies.get .policy).isSome && leastJury env a ≤ pool.length &&
    s.snapshotOk pool && a.redrawOk

/-- The confirmation branch of apply_close. A local read deferral stays
an error. Missing history yields no decision. Only some false denotes
actual lack of capacity. Citizen assent skips the lookup of earlier rolls
because confirmation_voters returns an empty pool directly for that vote. -/
def confirmationDecision {ε : Type} (env : Env) (id : Nat) (rows : Except ε State) :
    Except ε (Option Bool) :=
  rows.map fun s => do
    let a ← s.attempts id
    if (env.economic a.content).all (fun e => e.stage == .citizens || e.rollAvailable env s a)
      then some (confirmationAvailable env s a) else none

theorem confirmation_deferred {ε : Type} (env : Env) (id : Nat) (reason : ε) :
    confirmationDecision env id (.error reason) = .error reason := rfl

theorem confirmation_missing {ε : Type} {env : Env} {s : State} {id a e}
    (stored : s.attempts id = some a) (known : env.economic a.content = some e)
    (assembly : e.stage = .first ∨ e.stage = .second)
    (missing : e.rollAvailable env s a = false) :
    confirmationDecision (ε := ε) env id (.ok s) = .ok none := by
  rcases assembly with h | h <;>
    simp [confirmationDecision, Except.map, stored, known, h, missing]

theorem confirmation_read {ε : Type} {env : Env} {s : State} {id a e}
    (stored : s.attempts id = some a) (known : env.economic a.content = some e)
    (read : e.rollAvailable env s a) :
    confirmationDecision (ε := ε) env id (.ok s) = .ok (some (confirmationAvailable env s a)) := by
  simp [confirmationDecision, Except.map, stored, known, read]

/-- The stored narrow verdict supplies the Policy Jury result height.
The surrounding restore verifies that the generation elects only Confirmation
and that its sequence is the next one. -/
def restoredConfirmation (env : Env) (a : Attempt) (resultHeight sequence : Nat)
    (g : Generation) : Bool :=
  (a.bodies.get .policy).isSome &&
    (if sequence == 0 then
      g.requestHeight == resultHeight && leastJury env a ≤ g.candidates.length
    else decide (resultHeight < g.requestHeight)) &&
    g.candidates.all (fun who => !a.jury.contains who) && restoredCapacity (leastJury env a) g

theorem confirmation_minimum {env s a} (ok : confirmationAvailable env s a) :
    leastJury env a ≤ (confirmationPool env s a).length ∧
    ∀ who ∈ confirmationPool env s a, who ∉ a.jury := by
  simp only [confirmationAvailable, Bool.and_eq_true, decide_eq_true_eq] at ok
  refine ⟨ok.1.1.2, ?_⟩
  unfold confirmationPool
  split <;> simp

/-- The first confirmation has to be part of the Policy closure block
and cannot be represented by a capacity-evidence row. -/
theorem confirmation_restored_minimum {env a height g}
    (ok : restoredConfirmation env a height 0 g) :
    g.requestHeight = height ∧ leastJury env a ≤ g.candidates.length ∧
    ∀ t, g.status ≠ .evidence t := by
  simp [restoredConfirmation] at ok
  refine ⟨ok.1.1.2.1, ok.1.1.2.2, ?_⟩
  intro t bad
  have checked := ok.2
  simp [restoredCapacity, capacityEvidence, bad, Nat.not_lt.mpr ok.1.1.2.2] at checked

/-- The target is frozen by the request. Accepted primaries precede
accepted alternates, in original rank order. -/
def Election.seated (e : Election) (p : Policy) : List Seat :=
  ((e.primaries ++ e.alternates).filter (fun seat => e.accepted.contains seat.assignment))
    |>.take (p.target e.body)

inductive Seating where
  | empty | insufficient | sealed
  deriving DecidableEq

/-- Project the live decision once a feasible election is due to close.
The check uses actual seated assignments, never the invitation count. -/
def seating (env : Env) (a : Attempt) (e : Election) : Seating :=
  let seats := e.seated a.policy
  if seats.isEmpty then .empty
  else if binding e.body && seats.length < leastJury env a then .insufficient
  else .sealed

/-- The stored close has a reason as well as the no-roster bit used by
the transaction model. A successful close must match the exact seats of
the retained body. A failed close may be followed by a successful redraw.
Restore verifies the draw, invitation deadline and roster binding separately. -/
def restoredClose (env : Env) (a : Attempt) (e : Election) (reason : Seating) : Bool :=
  e.closed == some (reason != .sealed) && reason == seating env a e &&
    (reason != .sealed || (a.bodies.get e.body).any (fun b => b.seats == e.seated a.policy))

theorem seated_minimum {env a e} (jury : binding e.body) (ok : seating env a e = .sealed) :
    leastJury env a ≤ (e.seated a.policy).length := by
  simp [seating, jury] at ok
  split at ok
  · contradiction
  · split at ok
    · contradiction
    · omega

theorem restored_seated_minimum {env a e} (jury : binding e.body)
    (ok : restoredClose env a e .sealed) :
    ∃ b, a.bodies.get e.body = some b ∧ b.seats = e.seated a.policy ∧
      leastJury env a ≤ b.seats.length := by
  cases row : a.bodies.get e.body with
  | none => simp [restoredClose, row] at ok
  | some b =>
    simp [restoredClose, row] at ok
    exact ⟨b, rfl, ok.2, by rw [ok.2]; exact seated_minimum jury ok.1.2.symm⟩

def weekMs : Nat := 604800000
def motionMs : Nat := 7776000000

def validSize (n : Nat) := decide (24 ≤ n ∧ n ≤ 1000)

def representative (roll present current : Nat) : Bool :=
  decide (roll - roll / 3 ≤ present ∧ present ≤ current ∧ 2 * current ≤ 3 * present)

theorem representative_iff (roll present current : Nat) :
    representative roll present current ↔
      quorum roll ≤ present ∧ present ≤ current ∧ 2 * current ≤ 3 * present := by
  simp [representative, quorum]
  omega

/-- The committed targets are ceilings. A policy that offers only three
seats in either assembly jury cannot be fitted by raising its target. -/
def robustTargets (p : Policy) : Bool :=
  p.required.contains .policy && p.required.contains .confirmation &&
    4 ≤ p.target .policy && 4 ≤ p.target .confirmation

/-- First-assembly sizing uses the actual first snapshot. The two common
public-body ceilings and the validated cross-body assignment cap are host
observations. Jury counts and the final per-body caps are computed here. -/
def jurySizes (p : Policy) (n : Nat) : Nat × Nat :=
  let most := n / 3
  let confirm := min (max 4 (most / 3)) (p.target .confirmation)
  let policy := min (most - confirm) (p.target .policy)
  (policy, confirm)

theorem assembly_bound {n : Nat} (size : validSize n) {p : Policy} (targets : robustTargets p) :
    let seats := jurySizes p n
    4 ≤ seats.1 ∧ seats.1 ≤ p.target .policy ∧ 4 ≤ seats.2 ∧
      seats.2 ≤ p.target .confirmation ∧ seats.1 + seats.2 ≤ n / 3 := by
  simp only [validSize, decide_eq_true_eq] at size
  simp only [robustTargets, Bool.and_eq_true, decide_eq_true_eq] at targets
  simp only [jurySizes]
  omega

def fittedAssembly (s : State) (p : Policy) (n : Nat) : Policy :=
  let (policy, confirm) := jurySizes p n
  let people := policy + confirm
  let (seats, alternates) := (s.publicFit p n).getD (0, 0)
  let target := fun (b : Body) => match b with
    | .policy => policy
    | .confirmation => confirm
    | _ => min seats (p.target b)
  { p with
    target := target
    alternateCap := fun b =>
      let remaining := people - target b
      if b == .confirmation then min (p.alternateCap b) remaining
      else min (min (p.alternateCap b) alternates) remaining }

def firstPolicy (env : Env) (s : State) (a : Attempt) : Policy :=
  match env.economic a.content with
  | some e =>
    if e.stage == .first && rollOf env s a == .untaken then
      fittedAssembly s a.policy (e.invited env s a).length
    else a.policy
  | none => a.policy

def firstRequest (env : Env) (s : State) (a : Attempt) : Attempt :=
  { a with policy := firstPolicy env s a }

def closedGeneration (g : Generation) : Bool :=
  g.elections.all fun e => e.closed.isSome || noRoster g e

def generationEnd : GStatus → Nat
  | .evidence t | .drawn t false => t
  | _ => 0

def waitStart (p : RequestProgress) (a : Attempt) : Nat :=
  a.generations.foldl (fun last g => max last (generationEnd g.status))
    (max p.currentSince p.failedAt)

/-- The same historical predicate serves request admission, the G2a item and
restore. On a rejected row we must still test exhaustion as on its active
predecessor. A current sealed body cannot lapse while debating or voting. -/
def requestDeadline (env : Env) (s : State) (a : Attempt) : Option (Body × Nat) := do
  let _ ← env.economic a.content
  let p ← s.progress a.id
  let b ← a.policy.required.find? (fun b => b.stage == a.stage)
  if (a.bodies.get b).isSome || ({ a with status := .active } : Attempt).exhausted ||
      !(a.generations.all closedGeneration) then none
  else some (b, waitStart p a + weekMs)

/-- Request admission at the cutoff fails even if the pass is delayed.
Overflow is a schedule error and cannot authorize a request. -/
def inTime (env : Env) (s : State) (a : Attempt) : Bool :=
  (requestDeadline env s a).all (fun d => decide (s.now < d.2 ∧ d.2 ≤ u64Max))

structure RequestLapsed where
  body : Body
  height : Nat
  atMs : Nat

/-- Projection of the positioned lifecycle step, not a signed transition.
The pass supplies a checked block anchor. A terminal row is removed from
the due index by the existing store rule. -/
def lapseRequest (env : Env) (s : State) (a : Attempt) : Option (Attempt × RequestLapsed) := do
  let (body, deadline) ← requestDeadline env s a
  if a.status == .active && deadline ≤ s.now && s.now ≤ u64Max &&
      a.generations.head?.all (fun g => decide (g.requestHeight < s.height)) then
    some ({ a with status := .rejected }, ⟨body, s.height, s.now⟩)
  else none

def restoredLapse (env : Env) (s : State) (a : Attempt) (why : RequestLapsed) : Bool :=
  a.status == .rejected &&
    (requestDeadline env s a).any (fun d => d.1 == why.body && d.2 ≤ why.atMs)

theorem lapse_replays {env s a next why} (ok : lapseRequest env s a = some (next, why)) :
    next.status = .rejected ∧ restoredLapse env s next why ∧ inTime env s a = false := by
  cases hd : requestDeadline env s a with
  | none => simp [lapseRequest, hd] at ok
  | some pair =>
    rcases pair with ⟨body, due⟩
    simp only [lapseRequest, hd, bind, Option.bind] at ok
    split at ok
    · rename_i checks
      cases ok
      have replay : requestDeadline env s { a with status := .rejected } = some (body, due) := hd
      simp only [Bool.and_eq_true, decide_eq_true_eq] at checks
      simp [restoredLapse, inTime, hd, replay, checks.1.1.2, Nat.not_lt.mpr checks.1.1.2]
    · contradiction

/-- Posture of the all-citizen Policy Jury. The canonical ballot reducer
supplies a valid closure and its approved and narrow flags. The number of
accepted ballots includes abstentions. The clock is the scheduled closing
time and the opening of the first assembly that passed, never the late
execution or retry time. -/
def citizenApproval (p : Policy) (opening closing accepted : Nat) (approved narrow : Bool) : Bool :=
  let n := p.target .policy
  validSize n && approved && !narrow && decide (n - n / 3 ≤ accepted) &&
    decide (opening + motionMs ≤ u64Max ∧ closing ≤ opening + motionMs)

theorem whole_roll {p opening closing accepted approved narrow}
    (ok : citizenApproval p opening closing accepted approved narrow) :
    approved ∧ narrow = false ∧ quorum (p.target .policy) ≤ accepted ∧
    2 * p.target .policy ≤ 3 * accepted ∧ closing ≤ opening + motionMs := by
  simp only [citizenApproval, Bool.and_eq_true, Bool.not_eq_true', decide_eq_true_eq] at ok
  unfold quorum
  exact ⟨ok.1.1.1.2, ok.1.1.2, by omega, by omega, ok.2.2⟩

/-- Population for restore comes from the first generation only, even
after subsequent generations have been appended to the transcript. -/
def restoredCount (s : State) (a : Attempt) : Bool :=
  match a.generations.getLast?, s.citizenCounts a.id with
  | some g, some n => validSize (a.policy.target .policy) &&
      representative (a.policy.target .policy) g.candidates.length n
  | none, none => true
  | _, _ => false

def firstFits (e : EconomicReview) (env : Env) (s : State) (a : Attempt) : Bool :=
  let present := (e.invited env s a).length
  let enough := decide (a.policy.target .policy + a.policy.target .confirmation ≤ present)
  match e.stage with
  | .ordinary => true
  | .first =>
    robustTargets a.policy && match rollOf env s a with
    | .missing => false
    | .untaken => validSize present && (s.publicFit a.policy present).isSome
    | .saved _ => enough
  | .second => robustTargets a.policy && (e.inherited env s).isSome && enough
  | .citizens =>
    (e.inherited env s).any (fun roll => a.policy.target .policy == roll.length) &&
    validSize (a.policy.target .policy) &&
    representative (a.policy.target .policy) present (e.current s a).length

def requestCheck (env : Env) (s : State) (a : Attempt) (t : Transition) : Bool :=
  match env.economic a.content with
  | none => true
  | some e =>
    (e.stage != .citizens || (a.policy.invitationMs == weekMs && a.policy.alternateCap .policy == 0)) &&
    match t with
    | .registerInitialSortition => inTime env s a && firstFits e env s a
    | .registerSortitionRetry =>
      e.rollAvailable env s a && inTime env s a && ((e.stage != .first && e.stage != .second) ||
        a.generations.all closedGeneration)
    | _ => true

theorem other_kinds {env : Env} {a : Attempt} (ordinary : env.economic a.content = none)
    (s : State) (t : Transition) :
    requestCheck env s a t ∧ requestDeadline env s a = none ∧
    candidates env s a = eligible s a.policy.minimumBond ∧ firstRequest env s a = a := by
  simp [requestCheck, requestDeadline, candidates, firstRequest, firstPolicy, ordinary]

def economicCheck (env : Env) (a : Attempt) (t : Transition) : Bool :=
  match env.economic a.content with
  | none => true
  | some e => !t.manager && match t with
    | .endorsePublicFinding i r => e.requiredFinding i == some r
    | _ => true

def dispatch (env : Env) (s : State) (who : AccountId) (id : Nat) (a : Attempt) : Transition → Step
  | .escalateRisk t => escalate a id t
  | .closeQualificationEarly => closeQualification a id s.now
  | .registerInitialSortition =>
    let cs := candidates env s a
    initialSortition (leastJury env a) env.electionId (firstRequest env s a)
      id s.height s.now (s.snapshotOk cs) cs
  | .registerSortitionRetry =>
    let cs := candidates env s a
    retrySortition (leastJury env a) env.electionId a id s.height s.now s.snapshotOk cs
  | .recordInvitationResponse e b y => respond a id e b who y s.now
  | .closePhaseEarly i p => closePhase a id i p s.now
  | .recordAttemptAbsence i k => absence a id i k who s.now
  | .endorsePublicFinding i r => endorse a id i r who s.now

def canManage : Perm := ⟨"CanManageParliament", []⟩

def submitChecks (env : Env) (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) (w : World State)
    (a : Attempt) : List (Bool × Err) :=
  [(valid, .malformed), (economicCheck env a t, .policy), (requestCheck env w.fam a t, .policy),
   (!t.manager || w.authz.holds who canManage, .unauthorized)] ++
  (dispatch env w.fam who id a t).1

namespace Submit

/-- Only an initial citizen request records the eligible population.
Subsequent redraws and the draw's transition to AssentDrawn preserve it. -/
def record (env : Env) (s : State) (id : Nat) (a : Attempt) (t : Transition)
    (next : Attempt) : State :=
  { store s id next with citizenCounts :=
    match t, env.economic a.content with
    | .registerInitialSortition, some e =>
      if e.stage == .citizens then put s.citizenCounts id (some (e.current s a).length)
      else s.citizenCounts
    | _, _ => s.citizenCounts }

def exec (env : Env) (who : AccountId) (id : Nat) (t : Transition) (valid : Bool) : Prog State Unit := do
  let w ← view
  let a ← expect (w.fam.attempts id) .notFound
  checkAll (submitChecks env who id t valid w a)
  setFam (record env w.fam id a t (dispatch env w.fam who id a t).2)

def Accepted (env : Env) (who : AccountId) (id : Nat) (t : Transition) (valid : Bool)
    (w w' : World State) : Prop :=
  ∃ a, w.fam.attempts id = some a ∧ (∀ g ∈ submitChecks env who id t valid w a, g.1 = true) ∧
    w' = { w with fam := record env w.fam id a t (dispatch env w.fam who id a t).2 }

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
  exact ⟨a, ha, by simp [record, store], fun g hg => hc g (List.mem_append_right _ hg)⟩

/-- The same cutoff is enforced at transaction execution, regardless of whether
the G2a item has yet run. Neither the proposer nor the relayer can extend it. -/
theorem request_before_expiry {env who id t valid w w' a body deadline}
    (h : (exec env who id t valid).run w = .ok ((), w'))
    (kind : t = .registerInitialSortition ∨ t = .registerSortitionRetry)
    (stored : w.fam.attempts id = some a)
    (waiting : requestDeadline env w.fam a = some (body, deadline)) :
    w.fam.now < deadline := by
  obtain ⟨b, hb, hc, _⟩ := (ok_iff ..).1 h
  rw [stored] at hb
  cases hb
  have check := hc (requestCheck env w.fam a t, .policy) (by simp [submitChecks])
  cases known : env.economic a.content with
  | none => simp [requestDeadline, known] at waiting
  | some e =>
    rcases kind with rfl | rfl <;>
      simp [requestCheck, known, inTime, waiting] at check <;> grind

/-- An unreadable prefix must not be mistaken for an empty pool. This
applies even to a binding jury whose retry with a genuinely empty pool
would have recorded evidence and spent one redraw. -/
theorem retry_requires_history {env who id valid w w' a e}
    (h : (exec env who id .registerSortitionRetry valid).run w = .ok ((), w'))
    (stored : w.fam.attempts id = some a) (known : env.economic a.content = some e) :
    (e.stage = .first → rollOf env w.fam a ≠ .missing) ∧
      (e.stage = .second ∨ e.stage = .citizens → ∃ roll, e.inherited env w.fam = some roll) := by
  obtain ⟨b, hb, hc, _⟩ := (ok_iff ..).1 h
  rw [stored] at hb
  cases hb
  have check := hc (requestCheck env w.fam a .registerSortitionRetry, .policy)
    (by simp [submitChecks])
  simp only [requestCheck, known, Bool.and_eq_true] at check
  have read := check.2.1.1
  cases stage : e.stage <;> simp [EconomicReview.rollAvailable, stage] at read ⊢
  all_goals first | exact read | exact Option.isSome_iff_exists.mp read

/-- Missing prefix evidence cannot make a new roll. A previously fixed
roll keeps the policy fitted at opening, even if only enough members
remain to fill both juries and no longer enough to establish a fresh roll. -/
theorem first_assembly_request {env who id valid w w' a e}
    (h : (exec env who id .registerInitialSortition valid).run w = .ok ((), w'))
    (stored : w.fam.attempts id = some a) (known : env.economic a.content = some e)
    (kind : e.stage = .first) :
    rollOf env w.fam a ≠ .missing ∧
    (∀ members, rollOf env w.fam a = .saved members →
      firstPolicy env w.fam a = a.policy ∧
      a.policy.target .policy + a.policy.target .confirmation ≤ (candidates env w.fam a).length) := by
  obtain ⟨b, hb, hc, _⟩ := (ok_iff ..).1 h
  rw [stored] at hb
  cases hb
  have check := hc (requestCheck env w.fam a .registerInitialSortition, .policy)
    (by simp [submitChecks])
  constructor
  · intro missing
    simp [requestCheck, firstFits, known, kind, missing] at check
  · intro members saved
    simp [requestCheck, firstFits, known, kind, saved] at check
    simpa [firstPolicy, known, kind, saved, candidates] using check.2.2

/-- The first citizen request uses the whole roll as the denominator. The
retained count comes from this same transaction's eligible registry. -/
theorem citizen_request {env who id valid w w' a e}
    (h : (exec env who id .registerInitialSortition valid).run w = .ok ((), w'))
    (stored : w.fam.attempts id = some a) (known : env.economic a.content = some e)
    (kind : e.stage = .citizens) :
    let present := (e.invited env w.fam a).length
    let count := (e.current w.fam a).length
    a.policy.invitationMs = weekMs ∧ a.policy.alternateCap .policy = 0 ∧
      quorum (a.policy.target .policy) ≤ present ∧ 2 * count ≤ 3 * present ∧
      w'.fam.citizenCounts id = some count := by
  obtain ⟨b, hb, hc, rfl⟩ := (ok_iff ..).1 h
  rw [stored] at hb
  cases hb
  have check := hc (requestCheck env w.fam a .registerInitialSortition, .policy)
    (by simp [submitChecks])
  simp [requestCheck, firstFits, known, kind, representative_iff] at check
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  · grind
  · grind
  · grind
  · grind
  · simp [record, known, kind]

theorem retry_keeps_count {env who id valid w w'}
    (h : (exec env who id .registerSortitionRetry valid).run w = .ok ((), w')) :
    w'.fam.citizenCounts = w.fam.citizenCounts := by
  obtain ⟨_, _, _, rfl⟩ := (ok_iff ..).1 h
  rfl

/-- Immediately after the first accepted assent request, the retained
generation and its population independently satisfy the restore predicate.
That predicate reads no later citizenship or bond information. -/
theorem citizen_count_replays {env who id valid w w' a e}
    (h : (exec env who id .registerInitialSortition valid).run w = .ok ((), w'))
    (stored : w.fam.attempts id = some a) (known : env.economic a.content = some e)
    (kind : e.stage = .citizens) :
    ∃ next, w'.fam.attempts id = some next ∧ restoredCount w'.fam next := by
  have count := (citizen_request h stored known kind).2.2.2.2
  obtain ⟨b, hb, hc, hw⟩ := (ok_iff ..).1 h
  rw [stored] at hb
  cases hb
  have check := hc (requestCheck env w.fam a .registerInitialSortition, .policy)
    (by simp [submitChecks])
  have idOk := hc ((firstRequest env w.fam a).isActive id, .policy)
    (by simp [submitChecks, dispatch, initialSortition])
  have fresh := hc ((firstRequest env w.fam a).generations.isEmpty, .alreadyExists)
    (by simp [submitChecks, dispatch, initialSortition])
  simp [Attempt.isActive, firstRequest] at idOk
  simp [firstRequest] at fresh
  simp [requestCheck, firstFits, known, kind] at check
  let next := (dispatch env w.fam who id a .registerInitialSortition).2
  have nextId : next.id = id := idOk.1
  refine ⟨next, by simp [hw, record, store, next], ?_⟩
  unfold restoredCount
  rw [nextId, count]
  simp [next, dispatch, initialSortition, registerGeneration, firstRequest, firstPolicy,
    known, kind, fresh, candidates]
  exact ⟨check.2.2.1.2, check.2.2.2⟩

/-- Risk escalation and both early closes need the exact management permission. -/
theorem authority {env who id t valid w w'} (h : (exec env who id t valid).run w = .ok ((), w'))
    (ht : t.manager = true) : w.authz.holds who canManage = true := by
  obtain ⟨a, _, hc, _⟩ := (ok_iff ..).1 h
  have := hc (!t.manager || w.authz.holds who canManage, .unauthorized) (by simp [submitChecks])
  simpa [ht] using this

/-- Even an authorized manager cannot change risk or shorten economic deliberation. -/
theorem economic_authority {env who id t valid w w' a e}
    (h : (exec env who id t valid).run w = .ok ((), w'))
    (stored : w.fam.attempts id = some a) (known : env.economic a.content = some e) :
    t.manager = false ∧ ∀ i r, t = .endorsePublicFinding i r → e.requiredFinding i = some r := by
  obtain ⟨b, hb, hc, _⟩ := (ok_iff ..).1 h
  rw [stored] at hb
  cases hb
  have check := hc (economicCheck env a t, .policy) (by simp [submitChecks])
  simp only [economicCheck, known, Bool.and_eq_true, Bool.not_eq_true'] at check
  refine ⟨check.1, ?_⟩
  rintro i r rfl
  exact beq_iff_eq.mp check.2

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

theorem generation_reserved {least f a bs h n s cs}
    (ok : ∀ guard ∈ (registerGeneration least f a bs h n s cs).1, guard.1 = true) :
    Reserved a (registerGeneration least f a bs h n s cs).2 := by
  let b := (registerGeneration least f a bs h n s cs).2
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
    ∃ a b, w.fam.attempts id = some a ∧ w'.fam.attempts id = some b ∧
      Reserved (match t with
        | .registerInitialSortition => firstRequest env w.fam a
        | _ => a) b := by
  obtain ⟨a, ha, hb, hg⟩ := Submit.step_ok h
  refine ⟨a, _, ha, hb, ?_⟩
  rcases ht with rfl | rfl
  · simp only [dispatch, initialSortition] at hg ⊢
    exact generation_reserved fun g mem => hg g (List.mem_append_right _ mem)
  · simp only [dispatch, retrySortition] at hg ⊢
    exact generation_reserved fun g mem => hg g (List.mem_append_right _ mem)

/-- The registration written by either signed sortition request satisfies
restore's capacity-evidence classification for its actual proposal. -/
theorem Submit.capacity_replays {env who id t valid w w'}
    (ht : t = .registerInitialSortition ∨ t = .registerSortitionRetry)
    (h : (Submit.exec env who id t valid).run w = .ok ((), w')) :
    ∃ a b, w.fam.attempts id = some a ∧ w'.fam.attempts id = some b ∧
      ∃ g, b.generations = g :: a.generations ∧ restoredCapacity (leastJury env b) g := by
  obtain ⟨a, ha, hb, hg⟩ := Submit.step_ok h
  refine ⟨a, _, ha, hb, ?_⟩
  rcases ht with rfl | rfl
  · simp only [dispatch, initialSortition] at hg ⊢
    exact registered_capacity_replays (a := firstRequest env w.fam a)
      (least := leastJury env a) fun g mem => hg g (List.mem_append_right _ mem)
  · simp only [dispatch, retrySortition] at hg ⊢
    exact registered_capacity_replays (a := a) (least := leastJury env a)
      fun g mem => hg g (List.mem_append_right _ mem)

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

theorem core_generation (least f a bs h n s cs) : Core a (registerGeneration least f a bs h n s cs).2 :=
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
    have active := h ((firstRequest env s a).isActive id, .policy)
      (by simp [dispatch, initialSortition])
    refine ⟨active, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _, fun locked => ?_⟩
    exact ⟨by simp [dispatch, initialSortition, registerGeneration, firstRequest, locked], rfl⟩
  | registerSortitionRetry =>
    exact ⟨h (a.isActive id, .policy) (by simp [dispatch, retrySortition]),
      core_generation _ _ a _ _ _ (s.snapshotOk (a.retryPool (candidates env s a))) _⟩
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
  simp only [Submit.record, store, put_ne _ _ hx]

isi "iroha.governance.parliament.anonymous.transition.submit.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/parliament_anonymous.rs::impl Execute for SubmitAnonymousParliamentTransitionV1", "crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn escalate_risk(", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn close_qualification_early(", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn close_phase_early(", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn record_absence(", "crates/iroha_core/src/governance/parliament_anonymous/deliberation.rs::pub fn endorse_public_finding(", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn register_initial_sortition(", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn register_sortition_retry(", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn register_generation(", "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn record_invitation_response(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn redraws_with(",
    "crates/iroha_core/src/governance/parliament_anonymous.rs::fn is_binding(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::fn is_constitutional_assembly(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn least_jury(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn redraw_available(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn exclude_policy_jury(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(super) fn register_confirmation(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(super) fn seated(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub fn seating(",
    "crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(super) fn close_invitations(",
    "crates/iroha_core/src/governance/parliament_anonymous/restore.rs::fn validate_restored_generations(",
    "crates/iroha_core/src/governance/parliament_anonymous/restore.rs::fn validate_restored_confirmation_request(",
    "crates/iroha_core/src/governance/parliament_anonymous/restore.rs::fn validate_restored_close(",
    "crates/iroha_data_model/src/governance/anonymous_ballot.rs::pub const MIN_SEALED_SEATS_V1:",
    "crates/iroha_data_model/src/governance/economics/roll.rs::pub const ROBUST_JURY_SEATS_V1:",
    "crates/iroha_data_model/src/governance/economics/roll.rs::fn robust_target(",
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
    "crates/iroha_core/src/governance/economic_authority/roll.rs::pub(crate) fn voters(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::pub(crate) fn register_first_draw(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::pub(crate) fn confirmation_voters(",
    "crates/iroha_core/src/governance/parliament_anonymous/world_pass.rs::fn apply_close(",
    "crates/iroha_core/src/governance/economic_authority/lineage.rs::pub(super) fn attempt_of<'a>(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::pub(super) fn first_assembly<'a>(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::fn taken<'a>(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::fn roll_of<'a>(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::pub(super) fn fit_opening(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::fn fit(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::pub(super) fn check_retained(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::fn assembly(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::fn check_left(",
    "crates/iroha_core/src/governance/economic_authority/roll.rs::pub(super) fn ballots_needed(",
    "crates/iroha_core/src/governance/economic_authority.rs::fn validate_approval(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(crate) fn fit_assembly_to_roll(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(crate) fn register_assent_sortition(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn validate_restored_assent(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn ensure_assembly_elections_closed(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn request_deadline(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn ensure_request_in_time(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn lapse_request(",
    "crates/iroha_core/src/governance/parliament_anonymous/economic.rs::pub(super) fn validate_restored_lapse(",
    "crates/iroha_data_model/src/governance/economics/roll.rs::impl RollSizeV1",
    "crates/iroha_data_model/src/governance/economics/roll.rs::fn fit_bodies(",
    "crates/iroha_data_model/src/governance/economics/roll.rs::pub const REQUEST_WINDOW_MS_V1:",
    "crates/iroha_data_model/src/governance/economics/roll.rs::pub const SEAT_WINDOW_MS_V1:",
    "crates/iroha_data_model/src/governance/economics/roll.rs::pub const MOTION_WINDOW_MS_V1:",
    "crates/iroha_core/src/governance/economic_authority.rs::pub(crate) fn finding_matches(",
    "crates/iroha_data_model/src/governance/types.rs::pub const MAX_PARLIAMENT_CITIZENS_V1:",
    "crates/iroha_data_model/src/governance/types.rs::pub const MAX_PARLIAMENT_ATTEMPT_STATE_BYTES_V1:"]
  model := Submit.exec
  characterization := [Submit.ok_iff]
  effects := [Submit.within]
  authority := [Submit.authority, Submit.economic_authority, Submit.sortition_permissionless]
  invariant := [submit_core, Submit.step_ok, Submit.sortition_capacity, Submit.no_capacity_retry,
    Submit.no_exhausted_retry, Submit.request_before_expiry, Submit.retry_requires_history,
    Submit.first_assembly_request,
    Submit.citizen_request, Submit.capacity_replays,
    Submit.retry_keeps_count, Submit.citizen_count_replays]

end Iroha.Isi.Governance.Anonymous
