import Sumeragi.CompiledSigning
import Sumeragi.CompiledSigningTraceProgram

/-!
# Honest signing over a reducer trace at one height

`CompiledSigning.follows` composes original signing calls, each with its own
entry projection. This module removes those per-call projection premises for a
whole sequence of reducer writes at one consensus instance, epoch, height and
local signing key, and adds the events the earlier chain left out: retries,
reservations whose first signature was refused, and lock learning.

## The concrete state

`Sig` is the part of `Core` that the signer abstraction reads: the in-memory
`SafetyRecord` image (`Core.safety`), the live timeout fence `Core.timeout_view`,
the live lock `Core.high_pqc` and the own messages of the round `Core.mine`.
`proj` maps it to `Signer.Record`: the lock is the live `high_pqc`, the Prepare
floor is the reserved Prepare view plus one, and the vote floor is the live
timeout fence plus one.

## Design decisions

1. *Event position.* A signed message sits in the abstract stream at the
   instant its reservation is written, because that is when the floors move.
   A Prepare event is emitted by the `try_prepare` call that writes a new
   reservation (`prepareEvent`); a call that finds the identical reservation
   (a cached retry, or a first successful signature after a refused one) emits
   nothing. A Timeout event is emitted by the `sign_timeout` call that moves the
   fence without a matching reservation; a retry through the reservation emits
   nothing. A Commit has no reservation (the lock written by `persist` is its
   record, SR25), so it sits at the `try_commit` call that passes every guard,
   whether or not the signer then succeeds. `Signer.update` leaves the record
   unchanged on a Commit, so an attempted Commit with no signature is harmless.
   The released messages are linked back by `released_seen`: every vote or
   timeout the trace hands to `route` or `broadcast` has an event with the same
   view, value and reported lock at or before its release.
2. *Lock learning.* `Seg.learn` runs the compiled `on_qc` prefix
   (`CompiledSigningTraceProgram.lockExit`, generated from the MIR) and emits
   `Event.learn` exactly when it reaches the store `high_pqc = Some(c)`.
   `store_raises` and `lockHigh_raises` show the store only raises the lock;
   `store_observation` exposes the observation package `justify` needs: a
   current-height PrepareQC that `verify_qc_cached` accepted if it came from
   the wire. The next call's lock premise is `locked`.
3. *Frame.* Writes outside the modeled segments do not change `Sig`. This is
   checked on the MIR, not proved in Lean: `scripts/formal/sumeragi_signing_trace_mir.py`
   computes the call graph of `Core::handle` (cut at `enter_height`), fails
   closed on unclassified callees, inventories every direct write and mutable
   loan of the tracked places, and fails unless each writer it reaches belongs
   to one of the `Seg` families (`CompiledSigningTraceProgram.frameWriters`),
   each joined unit reaches signer writes only through its modeled calls, and
   current-view vote and timeout releases go through `route`, `sign_timeout`
   and `rebroadcast`. The additional release site `replay_prepare` uses a
   previously acknowledged or R4-verified Prepare. Its original and newer
   collectors, dispatch and aggregation conditions are checked separately
   in `PrepareReplay`. No
   new signing event is inferred from that retransmission.
4. *Scope.* Restart (`restore`, `restore_round`, `take_restore`) and the
   durable acknowledgement barrier are excluded. `enter_height` ends the
   sequence: a trace is the prefix of reducer writes before the next height
   entry, including one that `try_commit` triggers in the middle of a call.
   The start state is any state satisfying `Matches`; `fresh_start` discharges
   it for a fresh height entry with an empty history.
-/

namespace Sumeragi.CompiledSigningTrace
open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram
open SigningRefinement (View)

/-- Own messages of the round (`Core.mine`). A timeout is projected to its view and
the view of the QC it carries. -/
structure MineImage where
  prepare : Option OwnVote := none
  commit : Option OwnVote := none
  timeout : Option (Nat × Option Nat) := none

/-- The signer-relevant projection of `Core` at one key and height. -/
structure Sig where
  safety : Option RecordImage
  timeoutView : Option View
  high : Option CommitSelection.Candidate
  mine : MineImage

/-- Live lock, reserved Prepare view and live timeout fence. -/
def proj (σ : Sig) : Signer.Record :=
  ⟨CommitSelection.lockOf σ.high,
    Signer.rank ((σ.safety.bind (·.prepare)).map (·.view.toNat)),
    Signer.rank (σ.timeoutView.map Fin.val)⟩

/-- The abstract message a signed own vote claims. -/
def voteEvent (v : OwnVote) : Event :=
  match v.data.phase with
  | .prepare => .prepare v.data.candidate.view.toNat v.data.candidate.value
  | .commit => .commit v.data.candidate.view.toNat v.data.candidate.value

/-- The views of a reserved timeout, as stored in the record image. -/
def reservedViews (p : View × Option CommitSelection.Candidate) : Nat × Option Nat :=
  (p.1.val, p.2.map fun q => q.view.val)

/-- A Prepare reservation write is an event unless the identical reservation exists. -/
def prepareEvent (previous : Option PrepareReservation.Vote) (c : PrepareReservation.Vote) : Event :=
  if previous = some c then .idle else .prepare c.view.toNat c.value

/-- The timeout effects of `sign_timeout` on `Sig`. `advance` is the `Mine` reset of
`advance_to(w, false)`; its other writes are outside `Sig`. -/
def sigApply (tc : Option Nat) (σ : Sig) : CTEffect → Sig
  | .advance _ => {σ with mine := {timeout := σ.mine.timeout}}
  | .setFloor w => {σ with timeoutView := some w}
  | .store w report => {σ with safety := σ.safety.map fun r =>
      {r with timeout := some (w.val, report.map fun q => q.view.val)}}
  | .persist high => {σ with safety := (persistImage high tc σ.safety).1}
  | .remember (.timeout v reported) => {σ with mine := {σ.mine with timeout := some (v, reported)}}
  | _ => σ

/-- The event of an `on_qc` call: a lock acquisition exactly when the compiled prefix
reaches the lock store. -/
def learnEvent (i : LockInput) : Event :=
  if lockExit i = .store then .learn i.candidate.view.val i.candidate.value else .idle

/-- Timeout votes handed to `broadcast`. -/
def releasedOf : List CTEffect → List Event
  | [] => []
  | .broadcastCall e :: rest => e :: releasedOf rest
  | _ :: rest => releasedOf rest

/-- Timeout event of a `sign_timeout` call: present only for an accepted call that
moves the fence without a matching reservation. -/
def timeoutSegEvent (i : TimeoutInput) (w : View) : Event :=
  if timeoutAccepted i w && (timeoutReserved i w).isNone then timeoutEvent w (timeoutCarry i w) else .idle

/-- One maximal stretch of reducer writes to `Sig`, with its event and released messages.
Each premise is an observation of the compiled call at the stretch start `σ`. -/
inductive Seg : Sig → Event → List Event → Sig → Prop where
  /-- `try_prepare` through `persist`, `cast_vote`, `record_vote` and `route`, ending at
  the `pool_insert` call. Covers a fresh reservation, a refused first signature, a
  cached retry and a first signature after an earlier refusal. -/
  | prepare (σ : Sig) (controls : PrepareInput) (base : RecordInput) (me : Nat)
      (c : PrepareReservation.Vote) (out : RecordResult) (log : List VoteEffect)
      (record : base.safety = σ.safety) (lock : base.high = σ.high)
      (fence : controls.timeout.map UInt64.toNat = σ.timeoutView.map Fin.val)
      (calls : (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c])
      (run : runPrepareCast controls base = some (out, log)) :
      Seg σ (prepareEvent (σ.safety.bind (·.prepare)) c) (out.vote.toList.map voteEvent)
        {σ with safety := out.safety, mine := {σ.mine with prepare := out.vote.or σ.mine.prepare}}
  /-- `try_commit` through `persist`, `cast_vote`, `record_vote` and `route`, whether or
  not the signer succeeds. -/
  | commit (σ : Sig) (controls : CommitInput) (base : RecordInput) (x : Value)
      (record : base.safety = σ.safety) (lock : base.high = σ.high)
      (fence : controls.floor = σ.timeoutView)
      (cast : CTEffect.cast (.commit controls.view.val x) ∈ commitRun (commitSite controls base)) :
      Seg σ (.commit controls.view.val x)
        ((recordVote (commitCallee base controls.view x)).vote.toList.map voteEvent)
        {σ with safety := (recordVote (commitCallee base controls.view x)).safety,
                mine := {σ.mine with commit :=
                  (recordVote (commitCallee base controls.view x)).vote.or σ.mine.commit}}
  /-- `sign_timeout(w)` up to the `timeout_insert` call, including the `Mine` reset of
  `advance_to(w, false)`. `advanced` is the frame of that call on the record presence
  and the lock; `bounded` is the Core invariant that the lock view does not exceed `w`. -/
  | timeout (σ : Sig) (i : TimeoutInput) (w : View) (tc : Option Nat)
      (floor : i.floor = σ.timeoutView)
      (source : i.source = ⟨σ.safety.isSome, σ.high⟩)
      (advanced : i.advanced = ⟨σ.safety.isSome, σ.high⟩)
      (prior : ∀ r, σ.safety = some r → i.prior.map reservedViews = r.timeout)
      (bounded : timeoutReserved i w = none → ∀ q, σ.high = some q → q.view.val ≤ w.val) :
      Seg σ (timeoutSegEvent i w) (releasedOf (timeoutRun i w)) ((timeoutRun i w).foldl (sigApply tc) σ)
  /-- The `on_qc(c, via)` prefix up to and including `self.high_pqc = Some(c.clone())`.
  `high` is the frame of the calls before the store (`verify_qc_cached`, `signer_keys`,
  `my_index`, `proxy_tail_of`), which the translator checks never reach a signer write. -/
  | learn (σ : Sig) (i : LockInput) (high : i.high = σ.high) :
      Seg σ (learnEvent i) [] {σ with high := lockHigh i}
  /-- A standalone `persist` call (from `propose_block`, `send_proposal` and others):
  it copies the live lock and an observed `high_tc` into the record. -/
  | persist (σ : Sig) (tc : Option Nat) :
      Seg σ .idle [] {σ with safety := (persistImage σ.high tc σ.safety).1}
  /-- `propose_block` and `send_proposal` write only the proposal fields, which the
  image collects in `other`. -/
  | proposal (σ : Sig) (o : Nat) :
      Seg σ .idle [] {σ with safety := σ.safety.map fun r => {r with other := o}}
  /-- `advance_to` resets the round's own Prepare and Commit and keeps the timeout. -/
  | advance (σ : Sig) : Seg σ .idle [] {σ with mine := {timeout := σ.mine.timeout}}
  /-- `raise_stage` and `retransmit_tick` route the round's own Prepare. -/
  | resendPrepare (σ : Sig) (v : OwnVote) (held : σ.mine.prepare = some v) :
      Seg σ .idle [voteEvent v] σ
  /-- `raise_stage` and `retransmit_tick` route the round's own Commit. -/
  | resendCommit (σ : Sig) (v : OwnVote) (held : σ.mine.commit = some v) :
      Seg σ .idle [voteEvent v] σ
  /-- `rebroadcast` re-sends the round's own timeout. -/
  | rebroadcast (σ : Sig) (p : Nat × Option Nat) (held : σ.mine.timeout = some p) :
      Seg σ .idle [.timeout p.1 p.2] σ

/-- Facts about the concrete state relative to the events seen so far. -/
structure Facts (seen : Event → Prop) (σ : Sig) : Prop where
  fence : ∀ r, σ.safety = some r → r.timeout.map Prod.fst = σ.timeoutView.map Fin.val
  prepared : ∀ r c, σ.safety = some r → r.prepare = some c → seen (.prepare c.view.toNat c.value)
  timedOut : ∀ r p, σ.safety = some r → r.timeout = some p → seen (.timeout p.1 p.2)
  minePrepare : ∀ v, σ.mine.prepare = some v → seen (voteEvent v)
  mineCommit : ∀ v, σ.mine.commit = some v → seen (voteEvent v)
  mineTimeout : ∀ p, σ.mine.timeout = some p → seen (.timeout p.1 p.2)

/-- What one stretch establishes, with `seen` the events before it and `e` its event. -/
structure StepResult (seen : Event → Prop) (σ : Sig) (e : Event) (out : List Event) (σ' : Sig) : Prop where
  allowed : Signer.Allowed (proj σ) e
  updated : proj σ' = Signer.update (proj σ) e
  facts : Facts (fun x => x = e ∨ seen x) σ'
  released : ∀ x ∈ out, x = e ∨ seen x

/-- Two record images agree on the reservation fields. -/
def Keeps (r r' : RecordImage) : Prop := r'.prepare = r.prepare ∧ r'.timeout = r.timeout

theorem persistImage_fst (high : Option CommitSelection.Candidate) (tc : Option Nat)
    (s : Option RecordImage) :
    (persistImage high tc s).1 = s.map fun r => {r with lock := high, highTc := tc} := by
  cases s <;> rfl

/-- `record_vote` keeps both reservations: it can only write the cached signature
and re-persist the lock and `high_tc`. -/
theorem recordVote_keeps (j : RecordInput) :
    (recordVote j).safety = j.safety ∨
      ∃ r r', j.safety = some r ∧ (recordVote j).safety = some r' ∧ Keeps r r' := by
  let good (out : RecordResult) :=
    out.safety = j.safety ∨ ∃ r r', j.safety = some r ∧ out.safety = some r' ∧ Keeps r r'
  have branch {p : Prop} [Decidable p] {yes no : RecordResult}
      (l : good yes) (r : good no) : good (if p then yes else no) := by
    split <;> assumption
  suffices ok : good (recordVote j) from ok
  unfold recordVote
  dsimp only
  repeat' apply branch
  all_goals
    first
    | exact Or.inl rfl
    | (cases hs : j.safety <;> simp [good, persistImage, Keeps, hs])

private theorem factsKeep {seen : Event → Prop} {σ σ' : Sig} (old : Facts seen σ)
    (fence : σ'.timeoutView = σ.timeoutView)
    (kept : ∀ r', σ'.safety = some r' → ∃ r, σ.safety = some r ∧ Keeps r r')
    (mp : ∀ v, σ'.mine.prepare = some v → seen (voteEvent v))
    (mc : ∀ v, σ'.mine.commit = some v → seen (voteEvent v))
    (mt : ∀ p, σ'.mine.timeout = some p → seen (.timeout p.1 p.2)) :
    Facts seen σ' where
  fence r' h := by
    obtain ⟨r, hr, _, kt⟩ := kept r' h
    rw [kt, fence]
    exact old.fence r hr
  prepared r' c h hc := by
    obtain ⟨r, hr, kp, _⟩ := kept r' h
    exact old.prepared r c hr (kp ▸ hc)
  timedOut r' p h hp := by
    obtain ⟨r, hr, _, kt⟩ := kept r' h
    exact old.timedOut r p hr (kt ▸ hp)
  minePrepare := mp
  mineCommit := mc
  mineTimeout := mt

private theorem Facts.mono {s s' : Event → Prop} {σ : Sig} (sub : ∀ x, s x → s' x) (f : Facts s σ) :
    Facts s' σ where
  fence := f.fence
  prepared r c h hc := sub _ (f.prepared r c h hc)
  timedOut r p h hp := sub _ (f.timedOut r p h hp)
  minePrepare v h := sub _ (f.minePrepare v h)
  mineCommit v h := sub _ (f.mineCommit v h)
  mineTimeout p h := sub _ (f.mineTimeout p h)

/-- A cast from `try_prepare` writes the candidate as the reservation and keeps the
timeout reservation. A changed reservation passes the strict Prepare guard. -/
theorem prepareSeg {σ : Sig} {controls : PrepareInput} {base : RecordInput} {me : Nat}
    {c : PrepareReservation.Vote} {out : RecordResult} {log : List VoteEffect}
    (record : base.safety = σ.safety)
    (fence : controls.timeout.map UInt64.toNat = σ.timeoutView.map Fin.val)
    (calls : (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c])
    (run : runPrepareCast controls base = some (out, log)) :
    ∃ old r', σ.safety = some old ∧ out.safety = some r' ∧ r'.prepare = some c ∧
      r'.timeout = old.timeout ∧
      (old.prepare = some c ∨ Signer.Allowed (proj σ) (.prepare c.view.toNat c.value)) ∧
      (∀ v, out.vote = some v → voteEvent v = .prepare c.view.toNat c.value) := by
  let i := prepareFromRecord controls base
  have cast : PrepCall.cast me c ∈ (prepareStep i).calls := by
    change PrepCall.cast me c ∈ (prepareStep (prepareFromRecord controls base)).calls
    rw [calls]
    simp
  obtain ⟨_, stored, _, fenceOpen, permits⟩ := prepareCastFacts cast
  cases original : base.safety with
  | none =>
    simp [runPrepareCast, calls, original] at run
  | some old =>
    let snapshot : RecordImage := {old with
      prepare := (prepareStep (prepareFromRecord controls base)).previous
      signature := (prepareStep (prepareFromRecord controls base)).cached
      lock := base.high
      highTc := base.highTc}
    let j : RecordInput :=
      {base with data := {base.data with phase := .prepare, candidate := c}, safety := some snapshot}
    have observation : (recordVote j, [.persist snapshot] ++ castEffects (recordVote j)) = (out, log) :=
      Option.some.inj (by simpa only [runPrepareCast, calls, original, persistImage, j, snapshot] using run)
    have outEq : recordVote j = out := congrArg Prod.fst observation
    have snapPrepare : snapshot.prepare = some c := stored
    have vf : Signer.rank (controls.timeout.map UInt64.toNat) ≤ c.view.toNat := by
      change prepareFence controls.timeout c.view = false at fenceOpen
      cases t : controls.timeout <;> simp [prepareFence, t, Signer.rank] at fenceOpen ⊢
      omega
    have retry := PrepareReservation.retryOrOriginal (base.safety.bind (·.prepare))
      (controls.timeout.map UInt64.toNat) c permits vf
    rw [original] at retry
    have sigma : σ.safety = some old := record ▸ original
    have guard : old.prepare = some c ∨ Signer.Allowed (proj σ) (.prepare c.view.toNat c.value) := by
      rcases retry with same | allowed
      · exact Or.inl same
      · refine Or.inr ⟨?_, ?_⟩
        · simpa [proj, sigma] using allowed.1
        · simpa [proj, ← fence] using allowed.2
    have voteFacts : ∀ v, out.vote = some v → voteEvent v = .prepare c.view.toNat c.value := by
      intro v issued
      rw [← outEq] at issued
      have data := (recordStep j issued).1
      simp [voteEvent, data, j]
    rcases recordVote_keeps j with unchanged | ⟨r, r', hr, hr', keeps⟩
    · refine ⟨old, snapshot, sigma, ?_, snapPrepare, rfl, guard, voteFacts⟩
      rw [← outEq, unchanged]
    · have rs : r = snapshot := (Option.some.inj hr).symm
      subst rs
      refine ⟨old, r', sigma, outEq ▸ hr', keeps.1.trans snapPrepare, keeps.2, guard, voteFacts⟩

theorem prepareStepResult {seen : Event → Prop} {σ : Sig} {controls : PrepareInput}
    {base : RecordInput} {me : Nat} {c : PrepareReservation.Vote} {out : RecordResult}
    {log : List VoteEffect} (old : Facts seen σ)
    (record : base.safety = σ.safety)
    (fence : controls.timeout.map UInt64.toNat = σ.timeoutView.map Fin.val)
    (calls : (prepareStep (prepareFromRecord controls base)).calls = [.persist, .cast me c])
    (run : runPrepareCast controls base = some (out, log)) :
    StepResult seen σ (prepareEvent (σ.safety.bind (·.prepare)) c) (out.vote.toList.map voteEvent)
      {σ with safety := out.safety, mine := {σ.mine with prepare := out.vote.or σ.mine.prepare}} := by
  obtain ⟨prev, r', sigma, outSafety, reserved, timeoutKept, guard, voteFacts⟩ :=
    prepareSeg record fence calls run
  have candidateSeen : Event.prepare c.view.toNat c.value = prepareEvent (σ.safety.bind (·.prepare)) c ∨
      seen (.prepare c.view.toNat c.value) := by
    by_cases same : prev.prepare = some c
    · exact Or.inr (old.prepared prev c sigma same)
    · left
      simp [prepareEvent, sigma, same]
  have newProj : proj {σ with safety := out.safety, mine := {σ.mine with prepare := out.vote.or σ.mine.prepare}} =
      ⟨CommitSelection.lockOf σ.high, c.view.toNat + 1, Signer.rank (σ.timeoutView.map Fin.val)⟩ := by
    simp [proj, outSafety, reserved, Signer.rank]
  refine ⟨?_, ?_, ?_, ?_⟩
  · by_cases same : prev.prepare = some c
    · simp [prepareEvent, sigma, same, Signer.Allowed]
    · have allowed := guard.resolve_left same
      simpa [prepareEvent, sigma, same] using allowed
  · rw [newProj]
    by_cases same : prev.prepare = some c
    · simp [prepareEvent, sigma, same, Signer.update, proj, Signer.rank]
    · have allowed := guard.resolve_left same
      have le : Signer.rank (prev.prepare.map (·.view.toNat)) ≤ c.view.toNat := by
        simpa [proj, sigma] using allowed.1
      have mx : max (Signer.rank (prev.prepare.map (·.view.toNat))) (c.view.toNat + 1) =
          c.view.toNat + 1 := Nat.max_eq_right (Nat.le_succ_of_le le)
      simp [prepareEvent, sigma, same, Signer.update, proj, mx]
  · refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro r'' h''
      have : r'' = r' := Option.some.inj (h''.symm.trans outSafety)
      subst this
      rw [timeoutKept]
      exact old.fence prev sigma
    · intro r'' c' h'' hc
      have : r'' = r' := Option.some.inj (h''.symm.trans outSafety)
      subst this
      have : c' = c := Option.some.inj (hc.symm.trans reserved)
      subst this
      exact candidateSeen
    · intro r'' p h'' hp
      have : r'' = r' := Option.some.inj (h''.symm.trans outSafety)
      subst this
      exact Or.inr (old.timedOut prev p sigma (timeoutKept ▸ hp))
    · intro v hv
      cases issued : out.vote with
      | none =>
        simp [issued] at hv
        exact Or.inr (old.minePrepare v hv)
      | some u =>
        simp [issued] at hv
        subst hv
        rw [voteFacts u issued]
        exact candidateSeen
    · intro v hv
      exact Or.inr (old.mineCommit v hv)
    · intro p hp
      exact Or.inr (old.mineTimeout p hp)
  · intro x hx
    cases issued : out.vote with
    | none => simp [issued] at hx
    | some u =>
      simp [issued] at hx
      subst hx
      rw [voteFacts u issued]
      exact candidateSeen

private theorem mapKeeps {s : Option RecordImage} {f : RecordImage → RecordImage}
    (k : ∀ r, Keeps r (f r)) : ∀ r', s.map f = some r' → ∃ r, s = some r ∧ Keeps r r' := by
  intro r' h
  cases s with
  | none => cases h
  | some r => exact ⟨r, rfl, (Option.some.inj h) ▸ k r⟩

private theorem projMap {σ : Sig} {f : RecordImage → RecordImage} (k : ∀ r, Keeps r (f r))
    (mine : MineImage) : proj {σ with safety := σ.safety.map f, mine := mine} = proj σ := by
  cases hs : σ.safety with
  | none => simp [proj, hs]
  | some r => simp [proj, hs, (k r).1]

/-- A `try_commit` cast passes the strict Commit guard on the live projection. Its
`persist` keeps both reservations and the returned vote claims exactly that event. -/
theorem commitStepResult {seen : Event → Prop} {σ : Sig} {controls : CommitInput}
    {base : RecordInput} {x : Value} (old : Facts seen σ)
    (record : base.safety = σ.safety) (lock : base.high = σ.high)
    (fence : controls.floor = σ.timeoutView)
    (cast : CTEffect.cast (.commit controls.view.val x) ∈ commitRun (commitSite controls base)) :
    StepResult seen σ (.commit controls.view.val x)
      ((recordVote (commitCallee base controls.view x)).vote.toList.map voteEvent)
      {σ with safety := (recordVote (commitCallee base controls.view x)).safety,
              mine := {σ.mine with commit :=
                (recordVote (commitCallee base controls.view x)).vote.or σ.mine.commit}} := by
  let j := commitCallee base controls.view x
  have ok := commitStep (commitSite controls base) (proj σ) (.commit controls.view.val x)
    (by simp [proj, commitSite, fence]) (by simp [proj, commitSite, lock]) cast
  have normalized := commitRecord j rfl
  let f : RecordImage → RecordImage := fun r => {r with lock := base.high, highTc := base.highTc}
  have safetyEq : (recordVote j).safety = σ.safety.map f := by
    rw [normalized]
    simp [j, commitCallee, persistImage_fst, record, f]
  have keepsF : ∀ r, Keeps r (f r) := fun _ => ⟨rfl, rfl⟩
  have voteFacts : ∀ v, (recordVote j).vote = some v → voteEvent v = .commit controls.view.val x := by
    intro v issued
    have data := (recordStep j issued).1
    simp [voteEvent, data, j, commitCallee, commitData]
  have newProj : proj {σ with
      safety := (recordVote j).safety
      mine := {σ.mine with commit := (recordVote j).vote.or σ.mine.commit}} = proj σ := by
    rw [safetyEq]
    exact projMap keepsF _
  refine ⟨ok.1, ?_, ?_, ?_⟩
  · change proj {σ with
      safety := (recordVote j).safety
      mine := {σ.mine with commit := (recordVote j).vote.or σ.mine.commit}} = _
    rw [newProj]
    rfl
  · refine factsKeep (old.mono fun _ h => Or.inr h) rfl ?_ ?_ ?_ ?_
    · intro r' h'
      exact mapKeeps keepsF r' (safetyEq ▸ h')
    · intro v hv
      exact Or.inr (old.minePrepare v hv)
    · intro v hv
      change ((recordVote j).vote.or σ.mine.commit) = some v at hv
      cases issued : (recordVote j).vote with
      | none =>
        simp [issued] at hv
        exact Or.inr (old.mineCommit v hv)
      | some u =>
        simp [issued] at hv
        subst hv
        exact Or.inl (voteFacts u issued)
    · intro p hp
      exact Or.inr (old.mineTimeout p hp)
  · intro y hy
    change y ∈ ((recordVote j).vote.toList.map voteEvent) at hy
    cases issued : (recordVote j).vote with
    | none => simp [issued] at hy
    | some u =>
      simp [issued] at hy
      subst hy
      exact Or.inl (voteFacts u issued)

/-- Folding the compiled effects of an accepted `sign_timeout` call. The cell is the
observation after the optional `advance_to`. -/
theorem timeoutFold (i : TimeoutInput) (w : View) (tc : Option Nat) (σ : Sig)
    (cell : timeoutCellAt i w = ⟨σ.safety.isSome, σ.high⟩) (acc : timeoutAccepted i w = true) :
    (timeoutRun i w).foldl (sigApply tc) σ =
      {σ with
        timeoutView := some w
        safety := σ.safety.map fun r => {r with
          timeout := some (w.val, (timeoutCarry i w).map fun q => q.view.val)
          lock := σ.high
          highTc := tc}
        mine := {
          prepare := if timeoutAdvances i w then none else σ.mine.prepare
          commit := if timeoutAdvances i w then none else σ.mine.commit
          timeout := if i.signed then some (w.val, (timeoutCarry i w).map fun q => q.view.val)
            else σ.mine.timeout}} ∧
    releasedOf (timeoutRun i w) = if i.signed then [timeoutEvent w (timeoutCarry i w)] else [] := by
  cases hs : σ.safety <;> cases adv : timeoutAdvances i w <;> cases sg : i.signed <;>
    simp [timeoutRun, acc, cell, adv, sg, hs, sigApply, releasedOf, timeoutEvent, persistImage]

/-- An accepted fresh `sign_timeout` is the original Timeout event with the live lock;
a retry through the reservation is no event and re-sends the reserved report. -/
theorem timeoutStepResult {seen : Event → Prop} {σ : Sig} {i : TimeoutInput} {w : View}
    {tc : Option Nat} (old : Facts seen σ)
    (floor : i.floor = σ.timeoutView)
    (source : i.source = ⟨σ.safety.isSome, σ.high⟩)
    (advanced : i.advanced = ⟨σ.safety.isSome, σ.high⟩)
    (prior : ∀ r, σ.safety = some r → i.prior.map reservedViews = r.timeout)
    (bounded : timeoutReserved i w = none → ∀ q, σ.high = some q → q.view.val ≤ w.val) :
    StepResult seen σ (timeoutSegEvent i w) (releasedOf (timeoutRun i w))
      ((timeoutRun i w).foldl (sigApply tc) σ) := by
  by_cases acc : timeoutAccepted i w = true
  case neg =>
    have empty : timeoutRun i w = [] := by simp [timeoutRun, acc]
    have idle : timeoutSegEvent i w = .idle := by simp [timeoutSegEvent, acc]
    rw [empty, idle]
    exact ⟨trivial, rfl, old.mono fun _ h => Or.inr h, by simp [releasedOf]⟩
  have cell : timeoutCellAt i w = ⟨σ.safety.isSome, σ.high⟩ := by
    unfold timeoutCellAt
    split <;> assumption
  obtain ⟨foldEq, relEq⟩ := timeoutFold i w tc σ cell acc
  rw [foldEq, relEq]
  cases res : timeoutReserved i w with
  | none =>
    have carry : timeoutCarry i w = σ.high := by simp [timeoutCarry, res, cell]
    have event : timeoutSegEvent i w = .timeout w.val (σ.high.map fun q => q.view.val) := by
      simp [timeoutSegEvent, acc, res, carry, timeoutEvent]
    rw [event, carry]
    have vf : (proj σ).voteFloor ≤ w.val := by
      have := timeoutFreshFloor i w res acc
      simpa [proj, floor] using this
    have reported : σ.high.map (fun q => q.view.val) = (proj σ).lock.map Prod.fst := by
      show σ.high.map (fun q => q.view.val) = (CommitSelection.lockOf σ.high).map Prod.fst
      cases σ.high <;> rfl
    have bound : Signer.rank (σ.high.map fun q => q.view.val) ≤ w.val + 1 := by
      cases hq : σ.high with
      | none => simp [Signer.rank]
      | some q => simpa [Signer.rank] using bounded res q hq
    let e : Event := .timeout w.val (σ.high.map fun q => q.view.val)
    refine ⟨⟨vf, reported, bound⟩, ?_, ?_, ?_⟩
    · have mx : max (proj σ).voteFloor (w.val + 1) = w.val + 1 := Nat.max_eq_right (Nat.le_succ_of_le vf)
      simp only [Signer.update]
      rw [mx]
      cases hs : σ.safety <;> simp [proj, hs, Signer.rank]
    · refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
      · intro r' h'
        obtain ⟨r0, hr0, eq⟩ := Option.map_eq_some_iff.mp h'
        subst eq
        rfl
      · intro r' c h' hc
        obtain ⟨r0, hr0, eq⟩ := Option.map_eq_some_iff.mp h'
        subst eq
        exact Or.inr (old.prepared r0 c hr0 hc)
      · intro r' p h' hp
        obtain ⟨r0, hr0, eq⟩ := Option.map_eq_some_iff.mp h'
        subst eq
        cases hp
        exact Or.inl rfl
      · intro v hv
        cases adv : timeoutAdvances i w <;> simp [adv] at hv
        exact Or.inr (old.minePrepare v hv)
      · intro v hv
        cases adv : timeoutAdvances i w <;> simp [adv] at hv
        exact Or.inr (old.mineCommit v hv)
      · intro p hp
        cases sg : i.signed <;> simp [sg] at hp
        · exact Or.inr (old.mineTimeout p hp)
        · subst hp
          exact Or.inl rfl
    · intro y hy
      cases sg : i.signed <;> simp [sg, timeoutEvent] at hy
      exact Or.inl hy
  | some p =>
    have hasRecord : i.source.hasRecord = true := by
      cases h : i.source.hasRecord <;> simp [timeoutReserved, h] at res
      rfl
    obtain ⟨r, hr⟩ : ∃ r, σ.safety = some r := by
      rw [source] at hasRecord
      cases hs : σ.safety with
      | none => simp [hs] at hasRecord
      | some r => exact ⟨r, rfl⟩
    obtain ⟨priorEq, sameView⟩ : i.prior = some p ∧ p.1 = w := by
      unfold timeoutReserved at res
      rw [if_pos hasRecord] at res
      cases hp : i.prior with
      | none =>
        rw [hp] at res
        cases res
      | some q =>
        rw [hp] at res
        by_cases same : q.1 = w
        · have keep : Option.filter (fun r => r.1 == w) (some q) = some q := by
            simp [Option.filter, same]
          rw [keep] at res
          cases res
          exact ⟨rfl, same⟩
        · have drop : Option.filter (fun r => r.1 == w) (some q) = none := by
            simp [Option.filter, same]
          rw [drop] at res
          cases res
    have recorded : r.timeout = some (w.val, p.2.map fun q => q.view.val) := by
      rw [← prior r hr, priorEq, ← sameView]
      rfl
    have liveFence : σ.timeoutView = some w := by
      have := old.fence r hr
      rw [recorded] at this
      cases ht : σ.timeoutView with
      | none =>
        rw [ht] at this
        simp at this
      | some t =>
        rw [ht] at this
        have same : w.val = t.val := Option.some.inj this
        exact congrArg some (Fin.ext same.symm)
    have carry : timeoutCarry i w = p.2 := by simp [timeoutCarry, res]
    have event : timeoutSegEvent i w = .idle := by simp [timeoutSegEvent, res]
    rw [event, carry]
    have seenReserved : seen (.timeout w.val (p.2.map fun q => q.view.val)) :=
      old.timedOut r _ hr recorded
    refine ⟨trivial, ?_, ?_, ?_⟩
    · simp [proj, hr, liveFence, Signer.update]
    · refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
      · intro r' h'
        obtain ⟨r0, hr0, eq⟩ := Option.map_eq_some_iff.mp h'
        subst eq
        rfl
      · intro r' c h' hc
        obtain ⟨r0, hr0, eq⟩ := Option.map_eq_some_iff.mp h'
        subst eq
        exact Or.inr (old.prepared r0 c hr0 hc)
      · intro r' q h' hq
        obtain ⟨r0, hr0, eq⟩ := Option.map_eq_some_iff.mp h'
        subst eq
        cases hq
        exact Or.inr seenReserved
      · intro v hv
        cases adv : timeoutAdvances i w <;> simp [adv] at hv
        exact Or.inr (old.minePrepare v hv)
      · intro v hv
        cases adv : timeoutAdvances i w <;> simp [adv] at hv
        exact Or.inr (old.mineCommit v hv)
      · intro q hq
        cases sg : i.signed <;> simp [sg] at hq
        · exact Or.inr (old.mineTimeout q hq)
        · subst hq
          exact Or.inr seenReserved
    · intro y hy
      cases sg : i.signed <;> simp [sg, timeoutEvent] at hy
      subst hy
      exact Or.inr seenReserved

/-- A lock store happens only on a raise. -/
theorem store_raises {i : LockInput} (h : lockExit i = .store) :
    i.high.all (fun q => decide (i.candidate.view > q.view)) = true := by
  unfold lockExit at h
  repeat' split at h
  all_goals first | assumption | (cases h; done) | simp_all

/-- The observation a lock acquisition exposes for package `justify`: a current-height
PrepareQC, accepted by `verify_qc_cached` when it came from the wire. Certificates carried
by a timeout or TC were verified with their container; formed ones are local. -/
theorem store_observation {i : LockInput} (h : lockExit i = .store) :
    i.commit = false ∧ i.awaiting = false ∧ i.qcHeight = i.height ∧
      (i.via = .wire → i.verified = true) := by
  unfold lockExit at h
  repeat' split at h
  all_goals first | (cases h; done) | simp_all

/-- `on_qc` never lowers the lock. -/
theorem lockHigh_raises (i : LockInput) (q : CommitSelection.Candidate) (held : i.high = some q) :
    ∃ q', lockHigh i = some q' ∧ q.view ≤ q'.view := by
  by_cases st : lockExit i = .store
  · have raise := store_raises st
    rw [held] at raise
    refine ⟨i.candidate, by simp [lockHigh, st], ?_⟩
    simp at raise
    exact Fin.le_of_lt raise
  · exact ⟨q, by simp [lockHigh, st, held], Fin.le_refl _⟩

theorem learnStepResult {seen : Event → Prop} {σ : Sig} {i : LockInput} (old : Facts seen σ)
    (high : i.high = σ.high) :
    StepResult seen σ (learnEvent i) [] {σ with high := lockHigh i} := by
  have o : Facts (fun x => x = learnEvent i ∨ seen x) σ := old.mono fun _ h => Or.inr h
  have facts : Facts (fun x => x = learnEvent i ∨ seen x) {σ with high := lockHigh i} :=
    ⟨o.1, o.2, o.3, o.4, o.5, o.6⟩
  by_cases st : lockExit i = .store
  · have raise := store_raises st
    have hh : lockHigh i = some i.candidate := by simp [lockHigh, st]
    have he : learnEvent i = .learn i.candidate.view.val i.candidate.value := by simp [learnEvent, st]
    refine ⟨by rw [he]; trivial, ?_, facts, by simp⟩
    rw [he, hh]
    cases hq : σ.high with
    | none => simp [proj, hq, Signer.update, Signer.rank, CommitSelection.lockOf]
    | some q =>
      rw [high, hq] at raise
      simp [Fin.lt_def] at raise
      simp [proj, hq, Signer.update, Signer.rank, CommitSelection.lockOf]
      omega
  · have hh : lockHigh i = σ.high := by simp [lockHigh, st, high]
    have he : learnEvent i = .idle := by simp [learnEvent, st]
    refine ⟨by rw [he]; trivial, ?_, facts, by simp⟩
    rw [he, hh]
    rfl

/-- Every stretch obeys the signer rule, moves the projection by its event, and keeps
the reservation and release facts. -/
theorem segStep {seen : Event → Prop} {σ : Sig} {e : Event} {out : List Event} {σ' : Sig}
    (old : Facts seen σ) (seg : Seg σ e out σ') : StepResult seen σ e out σ' := by
  cases seg with
  | prepare controls base me c out log record lock fence calls run =>
    exact prepareStepResult old record fence calls run
  | commit controls base x record lock fence cast =>
    exact commitStepResult old record lock fence cast
  | timeout i w tc floor source advanced prior bounded =>
    exact timeoutStepResult old floor source advanced prior bounded
  | learn i high =>
    exact learnStepResult old high
  | persist tc =>
    have k : ∀ r, Keeps r ({r with lock := σ.high, highTc := tc}) := fun _ => ⟨rfl, rfl⟩
    refine ⟨trivial, ?_, ?_, by simp⟩
    · rw [persistImage_fst]
      exact projMap k σ.mine
    · refine factsKeep (old.mono fun _ h => Or.inr h) rfl ?_ ?_ ?_ ?_
      · intro r' h'
        exact mapKeeps k r' (persistImage_fst σ.high tc σ.safety ▸ h')
      · exact fun v hv => Or.inr (old.minePrepare v hv)
      · exact fun v hv => Or.inr (old.mineCommit v hv)
      · exact fun p hp => Or.inr (old.mineTimeout p hp)
  | proposal o =>
    have k : ∀ r, Keeps r ({r with other := o}) := fun _ => ⟨rfl, rfl⟩
    refine ⟨trivial, projMap k σ.mine, ?_, by simp⟩
    refine factsKeep (old.mono fun _ h => Or.inr h) rfl (mapKeeps k) ?_ ?_ ?_
    · exact fun v hv => Or.inr (old.minePrepare v hv)
    · exact fun v hv => Or.inr (old.mineCommit v hv)
    · exact fun p hp => Or.inr (old.mineTimeout p hp)
  | advance =>
    refine ⟨trivial, rfl, ?_, by simp⟩
    refine factsKeep (old.mono fun _ h => Or.inr h) rfl ?_ ?_ ?_ ?_
    · intro r' h'
      exact ⟨r', h', rfl, rfl⟩
    · intro v hv; cases hv
    · intro v hv; cases hv
    · exact fun p hp => Or.inr (old.mineTimeout p hp)
  | resendPrepare v held =>
    refine ⟨trivial, rfl, old.mono fun _ h => Or.inr h, ?_⟩
    intro y hy
    simp at hy
    subst hy
    exact Or.inr (old.minePrepare v held)
  | resendCommit v held =>
    refine ⟨trivial, rfl, old.mono fun _ h => Or.inr h, ?_⟩
    intro y hy
    simp at hy
    subst hy
    exact Or.inr (old.mineCommit v held)
  | rebroadcast p held =>
    refine ⟨trivial, rfl, old.mono fun _ h => Or.inr h, ?_⟩
    intro y hy
    simp at hy
    subst hy
    exact Or.inr (old.mineTimeout p held)

/-- Event `x` occurs before index `n`. -/
def Seen (h : Nat → Event) (n : Nat) (x : Event) : Prop := ∃ t < n, h t = x

/-- The concrete state matches the history prefix of length `n`. -/
structure Matches (h : Nat → Event) (n : Nat) (σ : Sig) : Prop where
  record : proj σ = Signer.before h n
  facts : Facts (Seen h n) σ

private theorem beforeAppend' (h : Nat → Event) (cut : Nat) (e : Event) (t : Nat) (le : t ≤ cut) :
    Signer.before (appendAt h cut e) t = Signer.before h t := by
  induction t with
  | zero => rfl
  | succ t ih =>
    have lt : t < cut := le
    simp only [Signer.before, ih (Nat.le_of_lt lt), appendAt, if_pos lt]

private theorem seenStep {h : Nat → Event} {n : Nat} {e x : Event} (s : x = e ∨ Seen h n x) :
    Seen (appendAt h n e) (n + 1) x := by
  rcases s with rfl | ⟨t, lt, ht⟩
  · exact ⟨n, Nat.lt_succ_self _, by simp [appendAt]⟩
  · exact ⟨t, Nat.lt_succ_of_lt lt, by simp [appendAt, lt, ht]⟩

/-- A finite sequence of stretches from `σ₀` at stream index `cut`. Each stretch writes
its event at the next index; the released messages carry the index of their stretch. -/
inductive Trace (base : Nat → Event) (cut : Nat) (σ₀ : Sig) :
    (Nat → Event) → Nat → Sig → List (Event × Nat) → Prop where
  | start : Trace base cut σ₀ base cut σ₀ []
  | step {h n σ rel e out σ'} (prefixRun : Trace base cut σ₀ h n σ rel) (seg : Seg σ e out σ') :
      Trace base cut σ₀ (appendAt h n e) (n + 1) σ' (rel ++ out.map fun x => (x, n))

/-- Main result. From any state that matches a `Follows` history at `cut`, every finite
sequence of compiled reducer stretches extends the history so that it still follows the
signer rule, ends with the projection of the final state, keeps the earlier prefix, and
gives every released vote or timeout an event at or before its release. -/
theorem follows {base : Nat → Event} {cut : Nat} {σ₀ : Sig} {h : Nat → Event} {n : Nat}
    {σ : Sig} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (entry : Matches base cut σ₀)
    (trace : Trace base cut σ₀ h n σ rel) :
    Signer.Follows h ∧ Signer.before h n = proj σ ∧
      (∀ x k, (x, k) ∈ rel → ∃ t ≤ k, h t = x) ∧ (∀ t < cut, h t = base t) := by
  suffices strong : Signer.Follows h ∧ Matches h n σ ∧ cut ≤ n ∧
      (∀ x k, (x, k) ∈ rel → k < n ∧ ∃ t ≤ k, h t = x) ∧ (∀ t < cut, h t = base t) from
    ⟨strong.1, strong.2.1.record.symm, fun x k mem => (strong.2.2.2.1 x k mem).2, strong.2.2.2.2⟩
  induction trace with
  | start => exact ⟨initial, entry, Nat.le_refl _, by simp, fun _ _ => rfl⟩
  | @step h n σ rel e out σ' _ seg ih =>
    obtain ⟨fol, ⟨rec, facts⟩, le, relOk, ext⟩ := ih
    have r := segStep facts seg
    refine ⟨?_, ⟨?_, r.facts.mono fun _ hx => seenStep hx⟩, Nat.le_succ_of_le le, ?_, ?_⟩
    · intro k
      rcases Nat.lt_trichotomy k n with lt | eq | gt
      · rw [beforeAppend' h n e k (Nat.le_of_lt lt)]
        simpa [appendAt, lt] using fol k
      · subst eq
        rw [beforeAppend' h k e k (Nat.le_refl _)]
        simpa [appendAt, ← rec] using r.allowed
      · simp [appendAt, Nat.not_lt_of_ge (Nat.le_of_lt gt), Nat.ne_of_gt gt, Signer.Allowed]
    · rw [r.updated, rec]
      simp [Signer.before, beforeAppend', appendAt]
    · intro x k mem
      rcases List.mem_append.mp mem with old | new
      · obtain ⟨lt, t, tle, ht⟩ := relOk x k old
        exact ⟨Nat.lt_succ_of_lt lt, t, tle, by simp [appendAt, show t < n by omega, ht]⟩
      · obtain ⟨y, hy, eqy⟩ := List.mem_map.mp new
        simp only [Prod.mk.injEq] at eqy
        obtain ⟨rfl, rfl⟩ := eqy
        refine ⟨Nat.lt_succ_self _, ?_⟩
        rcases r.released _ hy with he | ⟨t, tlt, ht⟩
        · exact ⟨_, Nat.le_refl _, by simp [appendAt, he]⟩
        · exact ⟨t, Nat.le_of_lt tlt, by simp [appendAt, tlt, ht]⟩
    · intro t tlt
      simp [appendAt, show t < n by omega, ext t tlt]

/-- Faithfulness: every vote or timeout the trace hands to `route` or `broadcast` is an
event of the extended stream at or before its release, with the same view, value and
reported lock. -/
theorem released_seen {base : Nat → Event} {cut : Nat} {σ₀ : Sig} {h : Nat → Event} {n : Nat}
    {σ : Sig} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (entry : Matches base cut σ₀)
    (trace : Trace base cut σ₀ h n σ rel) :
    ∀ x k, (x, k) ∈ rel → ∃ t ≤ k, h t = x :=
  (follows initial entry trace).2.2.1

/-- The lock premise of the next signing call: after any trace, the live lock projects
to the lock of the abstract history. -/
theorem locked {base : Nat → Event} {cut : Nat} {σ₀ : Sig} {h : Nat → Event} {n : Nat}
    {σ : Sig} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (entry : Matches base cut σ₀)
    (trace : Trace base cut σ₀ h n σ rel) :
    CommitSelection.lockOf σ.high = (Signer.before h n).lock := by
  rw [(follows initial entry trace).2.1]
  rfl

/-- The state right after a fresh height entry: no lock, no fence, no reservation in the
record (if any) and no own message. -/
def freshSig (record : Option RecordImage) : Sig := ⟨record, none, none, {}⟩

theorem fresh_start (record : Option RecordImage)
    (clean : ∀ r, record = some r → r.prepare = none ∧ r.timeout = none) :
    Matches (fun _ => .idle) 0 (freshSig record) := by
  refine ⟨?_, ⟨?_, ?_, ?_, ?_, ?_, ?_⟩⟩
  · cases hr : record with
    | none => rfl
    | some r =>
      show (⟨CommitSelection.lockOf none, Signer.rank (r.prepare.map (·.view.toNat)),
        Signer.rank none⟩ : Signer.Record) = {}
      rw [(clean r hr).1]
      rfl
  · intro r h
    simp [freshSig] at h
    subst h
    simp [(clean r rfl).2, freshSig]
  · intro r c h hc
    simp [freshSig] at h
    subst h
    simp [(clean r rfl).1] at hc
  · intro r p h hp
    simp [freshSig] at h
    subst h
    simp [(clean r rfl).2] at hp
  · intro v hv; cases hv
  · intro v hv; cases hv
  · intro p hp; cases hp


/-! ## A satisfiable instance

One key of a four-validator committee (member index 0) at height 3: it prepares
`x` at view 0, learns the formed PrepareQC for `x`, commits, reserves a Timeout for
view 1 whose signature is refused, learns a PrepareQC for `y` at view 1 from the wire,
then retries the Timeout. The retry carries the report reserved before the second lock
(the situation of `CompiledSigning.timeoutRetry_changedLock`) and is not a new event:
its released message is the event written at the reservation. Every premise is
discharged by `rfl` or `decide`. The committee size enters only through the
certificates, which this layer takes as observations. -/
namespace Instance

def x : Value := ⟨7, 11⟩
def y : Value := ⟨9, 13⟩

def σ₀ : Sig := freshSig (some {})

def prepareControls : PrepareInput := {
  view := 0, timeout := none, previous := none, cached := none, signer := some 0
  hasSafety := true, mine := false, proposal := some (0, 7), body := fun _ => true
  execution := fun _ => none, certified := fun _ => [], inSetA := fun _ => true
  stage := 0, ready := none, now := 5 }

def prepareBase : RecordInput := {uncheckedCommit with
  execution := fun _ => some (some 8)
  resultOf := fun _ => 11
  signPrepare := fun _ _ _ _ => some 42}

def prepared : RecordResult × List VoteEffect :=
  (runPrepareCast prepareControls prepareBase).getD (⟨none, [], none⟩, [])

def σ₁ : Sig := {σ₀ with
  safety := prepared.1.safety
  mine := {σ₀.mine with prepare := prepared.1.vote.or σ₀.mine.prepare}}

def formedLock : LockInput :=
  ⟨false, .formed, false, 3, 3, ⟨0, x⟩, none, false⟩

def σ₂ : Sig := {σ₁ with high := lockHigh formedLock}

def commitControls : CommitInput := ⟨0, none, some ⟨0, x⟩, true, false, true, true, 0⟩

def commitBase : RecordInput := {uncheckedCommit with safety := σ₂.safety, high := σ₂.high}

def σ₃ : Sig := {σ₂ with
  safety := (recordVote (commitCallee commitBase commitControls.view x)).safety
  mine := {σ₂.mine with commit :=
    (recordVote (commitCallee commitBase commitControls.view x)).vote.or σ₂.mine.commit}}

def refused : TimeoutInput :=
  ⟨0, none, none, none, ⟨true, some ⟨0, x⟩⟩, ⟨true, some ⟨0, x⟩⟩, true, false⟩

def σ₄ : Sig := (timeoutRun refused 1).foldl (sigApply none) σ₃

def wireLock : LockInput :=
  ⟨false, .wire, false, 3, 3, ⟨1, y⟩, some ⟨0, x⟩, true⟩

def σ₅ : Sig := {σ₄ with high := lockHigh wireLock}

def retry : TimeoutInput :=
  ⟨1, some 1, some (1, some ⟨0, x⟩), none, ⟨true, some ⟨1, y⟩⟩, ⟨true, some ⟨1, y⟩⟩, true, true⟩

def σ₆ : Sig := (timeoutRun retry 1).foldl (sigApply none) σ₅

/-- The trace above follows the signer rule and ends with the projection of the final
state. Its events are the five original messages and lock acquisitions, then an idle
slot for the retry, whose released Timeout is the event of the refused reservation. -/
theorem fourValidators :
    ∃ h rel, Trace (fun _ => .idle) 0 σ₀ h 6 σ₆ rel ∧
      Signer.Follows h ∧ Signer.before h 6 = proj σ₆ ∧
      h 0 = .prepare 0 x ∧ h 1 = .learn 0 x ∧ h 2 = .commit 0 x ∧
      h 3 = .timeout 1 (some 0) ∧ h 4 = .learn 1 y ∧ h 5 = .idle ∧
      (Event.timeout 1 (some 0), 5) ∈ rel ∧ σ₆.high = some ⟨1, y⟩ ∧
      (σ₆.safety.bind (·.timeout)) = some (1, some 0) := by
  have tr := Trace.step (Trace.step (Trace.step (Trace.step (Trace.step (Trace.step
    (Trace.start (base := fun _ => .idle) (cut := 0) (σ₀ := σ₀))
    (Seg.prepare σ₀ prepareControls prepareBase 0 ⟨0, x⟩ prepared.1 prepared.2 rfl rfl rfl
      (by decide) rfl))
    (Seg.learn σ₁ formedLock rfl))
    (Seg.commit σ₂ commitControls commitBase x rfl rfl rfl (by decide)))
    (Seg.timeout σ₃ refused 1 none rfl rfl rfl
      (fun r h => by cases h; rfl) (fun _ q h => by cases h; decide)))
    (Seg.learn σ₄ wireLock rfl))
    (Seg.timeout σ₅ retry 1 none rfl rfl rfl
      (fun r h => by cases h; rfl) (fun reserved => by cases reserved))
  have idle : Signer.Follows (fun _ => Event.idle) := fun _ => trivial
  have run := follows idle
    (fresh_start (some {}) (fun r h => by cases h; exact ⟨rfl, rfl⟩)) tr
  exact ⟨_, _, tr, run.1, run.2.1, by decide, by decide, by decide, by decide, by decide, by decide,
    by decide, by decide, by decide⟩

end Instance

end Sumeragi.CompiledSigningTrace
