import Sumeragi.CompiledSigningProgram

namespace Sumeragi.CompiledSigning
open CompiledSigningProgram

/-- The extracted timeout comparison, reservation comparison, cache rule and stored
digests compute the existing source models on all inputs, including u64::MAX. -/
theorem prepareModels (timeout : Option UInt64) (old c : PrepareReservation.Vote)
    (previous : Option PrepareReservation.Vote) (cache : Option Nat) :
    prepareFence timeout c.view =
        SigningRefinement.voteFenced (timeout.map UInt64.toNat) c.view.toNat ∧
    prepareConflict old c = PrepareReservation.conflict.eval old c ∧
    prepareNextCache previous c cache = PrepareReservation.nextCache previous c cache ∧
    prepareStored c = PrepareReservation.stored c ∧ prepareCastValue c = c := by
  exact ⟨by cases timeout <;> rfl, rfl, rfl, rfl, rfl⟩

private theorem prepareViewFromHeld {i : PrepareInput} {c : PrepareReservation.Vote}
    (selected : prepareCandidate i = some c) : c.view = i.view := by
  obtain ⟨⟨w, bh⟩, _, rest⟩ := Option.bind_eq_some_iff.mp selected
  by_cases stop : (!(w == i.view) || !i.body bh) = true
  · simp [stop] at rest
  simp only [if_neg stop] at rest
  obtain ⟨r, _, eq⟩ := Option.bind_eq_some_iff.mp rest
  exact (congrArg PrepareReservation.Vote.view (Option.some.inj eq)).symm

private theorem preparePrefixFacts {i : PrepareInput} {me : Nat} {c : PrepareReservation.Vote}
    (chosen : preparePrefix i = some (me, c)) :
    prepareFence i.timeout c.view = false ∧ PrepareReservation.permits i.previous c = true := by
  obtain ⟨m, _, rest⟩ := Option.bind_eq_some_iff.mp chosen
  by_cases stop : (prepareFence i.timeout i.view || !i.hasSafety || i.mine) = true
  · simp [stop] at rest
  simp only [if_neg stop] at rest
  obtain ⟨v, candidate, last⟩ := Option.bind_eq_some_iff.mp rest
  by_cases bad : (i.previous.any (fun p => prepareConflict p v) ||
      (i.certified v.value.blockHash).any (fun e => e != v.value.result)) = true
  · simp [bad] at last
  have same : v = c := congrArg Prod.snd (Option.some.inj (by simpa only [if_neg bad] using last))
  subst v
  constructor
  · rw [prepareViewFromHeld candidate]
    cases fence : prepareFence i.timeout i.view <;> simp_all
  · change (!(i.previous.any (fun p => prepareConflict p c))) = true
    cases conflict : i.previous.any (fun p => prepareConflict p c) <;> simp_all

/-- An observed prepare cast gives the exact ordered calls and prepare/cache fields,
and the permission and timeout decisions that precede them. -/
theorem prepareCastFacts {i : PrepareInput} {me : Nat} {c : PrepareReservation.Vote}
    (cast : PrepCall.cast me c ∈ (prepareStep i).calls) :
    (prepareStep i).calls = [.persist, .cast me c] ∧
    (prepareStep i).previous = some (PrepareReservation.stored c) ∧
    (prepareStep i).cached = PrepareReservation.nextCache i.previous c i.cached ∧
    prepareFence i.timeout c.view = false ∧ PrepareReservation.permits i.previous c = true := by
  cases path : preparePrefix i with
  | none => simp [prepareStep, path] at cast
  | some pair =>
    obtain ⟨m, v⟩ := pair
    by_cases stop : (!i.inSetA m && decide (i.stage < 1)) = true
    · simp only [prepareStep, path, if_pos stop] at cast
      contradiction
    have eq : PrepCall.cast me c = PrepCall.cast m v := by
      simp only [prepareStep, path, if_neg stop] at cast
      simpa using cast
    injection eq with hm hv
    subst m
    subst v
    obtain ⟨cleared, permitted⟩ := preparePrefixFacts path
    simp only [prepareStep, path, if_neg stop]
    exact ⟨rfl, rfl, rfl, cleared, permitted⟩

/-- Projection at one installed domain. The lock argument supplies the effective
lock at the persist/cast boundary; neither this method nor this projection proves
the provenance of that lock. -/
def prepareProjection (lock : Option (Nat × Value)) (previous : Option PrepareReservation.Vote)
    (timeout : Option UInt64) : Signer.Record :=
  ⟨lock, Signer.rank (previous.map (fun x => x.view.toNat)), Signer.rank (timeout.map UInt64.toNat)⟩

/-- On a cast, a previous identical reservation is the sole exception to the
strict original-Prepare guard. Both cases give the exact signer-record update
and place persist before cast. A reservation retry needs a publication history
to determine whether this is its first successful signing occurrence. -/
theorem prepareStepRule {i : PrepareInput} {me : Nat} {c : PrepareReservation.Vote}
    (s : Signer.Record) (abstracts : prepareProjection s.lock i.previous i.timeout = s)
    (cast : PrepCall.cast me c ∈ (prepareStep i).calls) :
    (i.previous = some c ∨ Signer.Allowed s (.prepare c.view.toNat c.value)) ∧
    prepareProjection s.lock (prepareStep i).previous i.timeout =
      Signer.update s (.prepare c.view.toNat c.value) ∧
    (prepareStep i).calls = [.persist, .cast me c] := by
  obtain ⟨order, stored, _, fence, permits⟩ := prepareCastFacts cast
  have vf : Signer.rank (i.timeout.map UInt64.toNat) ≤ c.view.toNat := by
    cases old : i.timeout <;> simp [prepareFence, old, Signer.rank] at fence ⊢
    omega
  have prepFloor := congrArg Signer.Record.prepareFloor abstracts
  have voteFloor := congrArg Signer.Record.voteFloor abstracts
  change Signer.rank (i.previous.map (fun a => a.view.toNat)) = s.prepareFloor at prepFloor
  change Signer.rank (i.timeout.map UInt64.toNat) = s.voteFloor at voteFloor
  have retry := PrepareReservation.retryOrOriginal i.previous (i.timeout.map UInt64.toNat) c permits vf
  have guard : i.previous = some c ∨ Signer.Allowed s (.prepare c.view.toNat c.value) := by
    rcases retry with h | h
    · exact Or.inl h
    · exact Or.inr ⟨prepFloor ▸ h.1, voteFloor ▸ h.2⟩
  have bound : s.prepareFloor ≤ c.view.toNat + 1 := by
    rcases guard with h | h
    · rw [← prepFloor, h]
      exact Nat.le_refl _
    · exact Nat.le_trans h.1 (Nat.le_succ _)
  refine ⟨guard, ?_, order⟩
  rw [stored]
  obtain ⟨lk, p, t⟩ := s
  change (⟨lk, c.view.toNat + 1, Signer.rank (i.timeout.map UInt64.toNat)⟩ : Signer.Record) =
    ⟨lk, max p (c.view.toNat + 1), t⟩
  rw [Nat.max_eq_right bound, voteFloor]

/-- A cached equal-view retry is a concrete admitted cast. Counting it a second
time as an original Prepare would violate the history's strict per-view floor. -/
example : let c : PrepareReservation.Vote := ⟨0, ⟨17, 31⟩⟩
    let i : PrepareInput := {
      view := 0, timeout := none, previous := some c, cached := some 3, signer := some 0
      hasSafety := true, mine := false, proposal := some (0, 17), body := fun _ => true
      execution := fun _ => some 31, certified := fun _ => [], inSetA := fun _ => true
      stage := 0, ready := none, now := 5 }
    let events : Nat → Event := fun t => if t = 0 then .prepare 0 c.value else .idle
    (prepareStep i).calls = [.persist, .cast 0 c] ∧ (prepareStep i).cached = some 3 ∧
    prepareProjection none i.previous i.timeout = Signer.before events 1 ∧
    ¬Signer.Allowed (Signer.before events 1) (.prepare 0 c.value) := by
  exact ⟨rfl, rfl, rfl, fun h => (by decide : ¬1 ≤ 0) h.1⟩

/-- On a present record the queued action contains the new lock and high TC, and
preserves every other projected field. With no record there is no queue push. -/
theorem persistStep (h : Option CommitSelection.Candidate) (tc : Option Nat)
    (r : Option RecordImage) :
    persistImage h tc r = ((r.map fun a => {a with lock := h, highTc := tc}),
      r.toList.map fun a => .persist {a with lock := h, highTc := tc}) := by
  cases r <;> rfl

/-- All three components must match before a cached Prepare signature may be reused. -/
theorem cacheMatches_iff (v c : PrepareReservation.Vote) :
    cacheMatches v c = true ↔ v = c := by
  obtain ⟨w, ⟨b, e⟩⟩ := v
  obtain ⟨z, ⟨d, f⟩⟩ := c
  simp [cacheMatches]

/-- The helper returns exactly the two input commitments, phase, consensus domain
and member index. A fresh Prepare can also update the cached signature and queue its
covering snapshot. Commit and a cache hit have no inner persistence request. -/
theorem recordStep (i : RecordInput) {v : OwnVote} (issued : (recordVote i).vote = some v) :
    v.data = i.data ∧ v.memberIndex = i.memberIndex ∧
    (((recordVote i).safety = i.safety ∧ (recordVote i).effects = []) ∨
      ∃ old, i.safety = some old ∧
        (recordVote i).safety = some {old with signature := some v.signature, lock := i.high, highTc := i.highTc} ∧
        (recordVote i).effects = [.persist {old with signature := some v.signature, lock := i.high, highTc := i.highTc}]) := by
  let good (out : RecordResult) := ∀ v : OwnVote, out.vote = some v →
    v.data = i.data ∧ v.memberIndex = i.memberIndex ∧
    ((out.safety = i.safety ∧ out.effects = []) ∨ ∃ old, i.safety = some old ∧
      out.safety = some {old with signature := some v.signature, lock := i.high, highTc := i.highTc} ∧
      out.effects = [.persist {old with signature := some v.signature, lock := i.high, highTc := i.highTc}])
  have branch {p : Prop} [Decidable p] {yes no : RecordResult}
      (l : good yes) (r : good no) : good (if p then yes else no) := by
    split <;> assumption
  suffices ok : good (recordVote i) from ok v issued
  unfold recordVote
  dsimp only
  repeat' apply branch
  all_goals
    intro returned matchVote
    cases i.safety <;> cases matchVote <;> simp [persistImage, cloneSnapshot]


/-- The returned order of the calls in cast_vote on a successful record_vote. -/
theorem castOrder (recorded : RecordResult) {v : OwnVote} (issued : recorded.vote = some v) :
    castEffects recorded = recorded.effects ++ [.route v, .pool v] := by
  simp [castEffects, issued]

/-- Commit signing uses the supplied signing slot and vote data. record_vote
performs no independent lock, timeout or persistence check on this arm. -/
theorem commitRecord (i : RecordInput) (phase : i.data.phase = .commit) :
    recordVote i = ⟨i.safety, [], (i.signCommit i.slot i.data).map (fun sig =>
      ⟨i.data, i.memberIndex, sig⟩)⟩ := by
  cases h : i.signCommit i.slot i.data <;> simp [recordVote, phase, h]

/-- Concrete input showing the need for the caller contract on record_vote. -/
def uncheckedCommit : RecordInput where
  data := ⟨.commit, 1, 2, 3, ⟨0, ⟨7, 11⟩⟩⟩
  slot := 0
  memberIndex := 0
  safety := some {}
  high := none
  highTc := none
  execution := fun _ => none
  resultOf := fun _ => 0
  certified := fun _ => []
  keyPresent := fun _ => true
  signerPresent := fun _ => true
  signPrepare := fun _ _ _ _ => none
  signCommit := fun _ _ => some 42

theorem uncheckedCommit_counterexample :
    (recordVote uncheckedCommit).vote = some ⟨uncheckedCommit.data, 0, 42⟩ ∧
    (recordVote uncheckedCommit).effects = [] ∧
    ¬ Signer.Allowed (Signer.before (fun _ => .idle) 0) (.commit 0 ⟨7, 11⟩) := by
  refine ⟨rfl, rfl, ?_⟩
  intro h
  have impossible : (none : Option (Nat × Value)) = some (0, ⟨7, 11⟩) := h.2
  cases impossible

/-- The concrete projection writes the assigned timeout view plus one, with
the existing rank encoding. Persist copies the live lock to the record. -/
def ctApply (r : Signer.Record) : CTEffect → Signer.Record
  | .store w _ => { r with voteFloor := w.val + 1 }
  | .persist high => { r with lock := CommitSelection.lockOf high }
  | _ => r

theorem commitFenceModel (floor : Option SigningRefinement.View) (v : SigningRefinement.View) :
    commitFence floor v = SigningRefinement.voteFenced (floor.map Fin.val) v.val := by
  cases floor <;> rfl

theorem commitSelectIff (high : Option CommitSelection.Candidate) (v : SigningRefinement.View)
    (x : Value) : commitSelect high v = some x ↔ high = some ⟨v, x⟩ := by
  cases high with
  | none => simp [commitSelect]
  | some q =>
    obtain ⟨w, y⟩ := q
    by_cases same : w = v
    · subst w
      simp [commitSelect, Option.filter]
    · simp [commitSelect, Option.filter, same]

theorem commitSelectModel (high : Option CommitSelection.Candidate) (v : SigningRefinement.View) :
    commitSelect high v = CommitSelection.select high v false := by
  cases rhs : CommitSelection.select high v false with
  | some x => exact (commitSelectIff high v x).2 ((CommitSelection.select_iff high v x).1 rhs)
  | none =>
    cases lhs : commitSelect high v with
    | none => rfl
    | some x =>
      have other := (CommitSelection.select_iff high v x).2 ((commitSelectIff high v x).1 lhs)
      rw [rhs] at other
      contradiction

/-- Emission here is the direct call into cast_vote. The signed-vote branch of that
callee and the possibly re-entrant pool callback are distinct observations. -/
theorem commitStep (s : CommitInput) (r : Signer.Record) (e : Event)
    (floor : r.voteFloor = Signer.rank (s.floor.map Fin.val))
    (locked : r.lock = CommitSelection.lockOf s.high)
    (cast : CTEffect.cast e ∈ commitRun s) :
    Signer.Allowed r e ∧ (commitRun s).foldl ctApply r = Signer.update r e ∧
      commitRun s = [.persist s.high, .cast e] := by
  cases selected : commitSelect s.high s.view with
  | none => simp [commitRun, selected] at cast
  | some x =>
    cases ready : commitReady s with
    | false => simp [commitRun, selected, ready] at cast
    | true =>
      have eq : e = .commit s.view.val x := by simpa [commitRun, selected, ready] using cast
      subst e
      have high := (commitSelectIff s.high s.view x).1 selected
      have openFence : commitFence s.floor s.view = false := by
        cases f : commitFence s.floor s.view with
        | false => rfl
        | true => simp [commitReady, f] at ready
      have bound : r.voteFloor ≤ s.view.val := by
        rw [floor]
        cases f : s.floor with
        | none => simp [Signer.rank]
        | some t =>
          have lt : t < s.view := by simpa [commitFence, f] using openFence
          exact lt
      refine ⟨⟨bound, ?_⟩, ?_, by simp [commitRun, selected, ready]⟩
      · simpa [high, CommitSelection.lockOf] using locked
      · simp [commitRun, selected, ready, ctApply, ← locked, Signer.update]

theorem timeoutFreshFloor (s : TimeoutInput) (w : SigningRefinement.View)
    (fresh : timeoutReserved s w = none) (ok : timeoutAccepted s w = true) :
    Signer.rank (s.floor.map Fin.val) ≤ w.val := by
  cases h : s.floor with
  | none => simp [Signer.rank]
  | some t =>
    change t.val + 1 ≤ w.val
    by_cases lt : t.val < w.val
    · exact lt
    · by_cases same : t = w
      · subst t
        simp [timeoutAccepted, timeoutFence, timeoutRetry, h, fresh] at ok
      · have ne : t.val ≠ w.val := fun eq => same (Fin.ext eq)
        have gt : t > w := by change w.val < t.val; omega
        simp [timeoutAccepted, timeoutFence, timeoutRetry, h, fresh, gt] at ok

/-- A fresh timeout enqueued for broadcast is allowed and retains the current
lock projection. A successful equal-view retry belongs to its old reservation. -/
theorem timeoutStep (s : TimeoutInput) (w : SigningRefinement.View) (r : Signer.Record) (e : Event)
    (floor : r.voteFloor = Signer.rank (s.floor.map Fin.val))
    (fresh : timeoutReserved s w = none)
    (present : (timeoutCellAt s w).hasRecord = true)
    (locked : r.lock = CommitSelection.lockOf (timeoutCellAt s w).high)
    (bounded : ∀ q, (timeoutCellAt s w).high = some q → q.view.val ≤ w.val)
    (broadcast : CTEffect.broadcastCall e ∈ timeoutRun s w) :
    Signer.Allowed r e ∧ (timeoutRun s w).foldl ctApply r = Signer.update r e ∧
    timeoutRun s w = (if timeoutAdvances s w then [.advance w] else []) ++
      [.setFloor w, .store w (timeoutCellAt s w).high, .persist (timeoutCellAt s w).high,
       .build e, .remember e, .broadcastCall e, .poolCall e] := by
  have facts : timeoutAccepted s w = true ∧ s.signed = true ∧ e = timeoutEvent w (timeoutCarry s w) := by
    cases a : timeoutAccepted s w <;> cases sign : s.signed <;> cases adv : timeoutAdvances s w <;>
      simp_all [timeoutRun]
  obtain ⟨accepted, signed, he⟩ := facts
  have carry : timeoutCarry s w = (timeoutCellAt s w).high := by simp [timeoutCarry, fresh]
  rw [carry] at he
  subst e
  have bound : r.voteFloor ≤ w.val := by
    rw [floor]
    exact timeoutFreshFloor s w fresh accepted
  have order : timeoutRun s w = (if timeoutAdvances s w then [.advance w] else []) ++
      [.setFloor w, .store w (timeoutCellAt s w).high, .persist (timeoutCellAt s w).high,
       .build (timeoutEvent w (timeoutCellAt s w).high), .remember (timeoutEvent w (timeoutCellAt s w).high),
       .broadcastCall (timeoutEvent w (timeoutCellAt s w).high), .poolCall (timeoutEvent w (timeoutCellAt s w).high)] := by
    simp [timeoutRun, accepted, signed, present, carry]
  refine ⟨⟨bound, ?_, ?_⟩, ?_, order⟩
  · rw [locked]
    cases h : (timeoutCellAt s w).high <;> simp [CommitSelection.lockOf]
  · cases h : (timeoutCellAt s w).high with
    | none => simp [Signer.rank]
    | some q => simpa [Signer.rank] using bounded q h
  · have maxFloor : max r.voteFloor (w.val + 1) = w.val + 1 := Nat.max_eq_right (by omega)
    rw [order]
    cases h : timeoutAdvances s w <;>
      simp [ctApply, ← locked, Signer.update, timeoutEvent, maxFloor]

/-- Same-view recovery rebuilds the originally reserved report, even when a
different high QC is now present. This statement concerns the build input. -/
theorem timeoutRetryCarry (s : TimeoutInput) (w : SigningRefinement.View)
    (lock : Option CommitSelection.Candidate) (reserved : timeoutReserved s w = some (w, lock)) :
    timeoutCarry s w = lock := by simp [timeoutCarry, reserved]

example : let x : Value := ⟨11, 13⟩
    let s : CommitInput := ⟨0, none, some ⟨0, x⟩, true, false, true, true, 0⟩
    CTEffect.cast (.commit 0 x) ∈ commitRun s := by decide

example : let cell : TimeoutCell := ⟨true, none⟩
    let s : TimeoutInput := ⟨0, none, none, none, cell, cell, true, true⟩
    CTEffect.broadcastCall (.timeout 0 none) ∈ timeoutRun s 0 := by decide

example : let cell : TimeoutCell := ⟨true, none⟩
    let s : TimeoutInput := ⟨0, some 0, some (0, none), none, cell, cell, true, true⟩
    CTEffect.broadcastCall (.timeout 0 none) ∈ timeoutRun s 0 ∧
      ¬Signer.Allowed ({voteFloor := 1} : Signer.Record) (.timeout 0 none) := by
  constructor
  · decide
  · intro allowed
    exact (by decide : ¬ (1 : Nat) ≤ 0) allowed.1

/-- No queued write can be deduced from signer eligibility alone at this helper.
Whole-Core reachability must connect signer eligibility to a live record. -/
example : let cell : TimeoutCell := ⟨false, none⟩
    let s : TimeoutInput := ⟨0, none, none, none, cell, cell, true, true⟩
    timeoutRun s 0 = [.setFloor 0, .build (.timeout 0 none), .remember (.timeout 0 none),
      .broadcastCall (.timeout 0 none), .poolCall (.timeout 0 none)] := by rfl


/-- Normal return of the compiled timeout constructor for both primitive outcomes.
The signature request reads the pre-call domain. The returned vote reads the
post-call domain. This equality needs no frame assumption. -/
theorem buildTimeout_result {Q : Type} (qcView : Q → SigningRefinement.View)
    (beforeSign afterSign : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (w : SigningRefinement.View) (carried : Option Q) (load : List UInt8)
    (sign : TimeoutSignerArgs → Option Nat) :
    buildTimeoutNormal qcView beforeSign afterSign slot member w carried load sign =
      (sign ⟨slot, .timeout, beforeSign.height, w,
        ⟨beforeSign.instanceId, beforeSign.epoch, beforeSign.height, w, carried.map qcView, load⟩⟩).map
          (fun sig => (⟨afterSign.instanceId, afterSign.epoch, afterSign.height, w,
                        carried, member, sig, load⟩ : BuiltTimeoutVote Q)) := by
  change buildTimeoutNormal qcView beforeSign afterSign slot member w carried load sign =
    (sign (buildTimeoutRequest qcView beforeSign slot w carried load)).map _
  unfold buildTimeoutNormal
  cases sign (buildTimeoutRequest qcView beforeSign slot w carried load) <;> rfl

/-- When the external signing call preserves the domain fields reread by Core,
every returned vote carries the original optional QC, the selected member and the
load it was given. Its own fields reconstruct the successful signature request. -/
theorem buildTimeout_emitted {Q : Type} (qcView : Q → SigningRefinement.View)
    {beforeSign afterSign : TimeoutBuildContext} {slot : Nat} {member : UInt32}
    {w : SigningRefinement.View} {carried : Option Q} {load : List UInt8}
    {sign : TimeoutSignerArgs → Option Nat}
    {vote : BuiltTimeoutVote Q} (frame : beforeSign = afterSign)
    (emitted : buildTimeoutNormal qcView beforeSign afterSign slot member w carried load sign = some vote) :
    vote.view = w ∧ vote.highPqc = carried ∧ vote.memberIndex = member ∧
    vote.instanceId = beforeSign.instanceId ∧ vote.epoch = beforeSign.epoch ∧
    vote.height = beforeSign.height ∧ vote.load = load ∧
    sign ⟨slot, .timeout, vote.height, vote.view,
      ⟨vote.instanceId, vote.epoch, vote.height, vote.view, vote.highPqc.map qcView, vote.load⟩⟩ =
        some vote.signature := by
  cases frame
  cases got : sign (buildTimeoutRequest qcView beforeSign slot w carried load) with
  | none => simp [buildTimeoutNormal, got] at emitted
  | some sig =>
    have eq : (⟨beforeSign.instanceId, beforeSign.epoch, beforeSign.height, w, carried,
      member, sig, load⟩ : BuiltTimeoutVote Q) = vote := by
      apply Option.some.inj
      simpa only [buildTimeoutNormal, got] using emitted
    cases eq
    exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, got⟩

/-- **A retry re-signs the reserved load.** When `sign_timeout(w)` finds its own reservation for
`w`, the load it records and signs is the reserved record's (closure #5), not `current_load()`;
a fresh call signs `current_load()`. With the carried QC (`timeoutCarry`), a retry therefore
re-signs exactly the reserved `(hq, load)`: one signer never signs two timeout payloads at one
view through `sign_timeout` (§6.7, S4). -/
theorem timeoutLoad_reserved (reservedLoad current : List UInt8) (i : TimeoutInput) (w : SigningRefinement.View)
    (held : (timeoutReserved i w).isSome = true) : timeoutLoad reservedLoad current i w = reservedLoad := by
  simp [timeoutLoad, held]

theorem timeoutLoad_fresh (reservedLoad current : List UInt8) (i : TimeoutInput) (w : SigningRefinement.View)
    (free : timeoutReserved i w = none) : timeoutLoad reservedLoad current i w = current := by
  simp [timeoutLoad, free]

/-- The caller's abstract event has exactly the view and QC view of a
successfully built vote, even if the Core domain changes during signing. -/
theorem buildTimeout_event {beforeSign afterSign : TimeoutBuildContext}
    {slot : Nat} {member : UInt32} {w : SigningRefinement.View}
    {carried : Option CommitSelection.Candidate} {load : List UInt8}
    {sign : TimeoutSignerArgs → Option Nat}
    {vote : BuiltTimeoutVote CommitSelection.Candidate}
    (emitted : buildTimeoutNormal CommitSelection.Candidate.view beforeSign afterSign
      slot member w carried load sign = some vote) :
    timeoutEvent w carried =
      Event.timeout vote.view.val (vote.highPqc.map fun q => q.view.val) := by
  cases got : sign (buildTimeoutRequest CommitSelection.Candidate.view beforeSign slot w carried load) with
  | none => simp [buildTimeoutNormal, got] at emitted
  | some sig =>
    have eq : (⟨afterSign.instanceId, afterSign.epoch, afterSign.height, w, carried,
      member, sig, load⟩ : BuiltTimeoutVote CommitSelection.Candidate) = vote := by
      apply Option.some.inj
      simpa only [buildTimeoutNormal, got] using emitted
    cases eq
    rfl

/-- Observations shared between try_prepare and its call to record_vote. The
signer primitive selects this slot/index or returns None. The volatile timeout,
phase/stage and proposal observations come from the prepare call. -/
def prepareFromRecord (controls : PrepareInput) (base : RecordInput) : PrepareInput :=
  {controls with
    view := base.data.candidate.view
    previous := base.safety.bind (·.prepare)
    cached := base.safety.bind (·.signature)
    hasSafety := base.safety.isSome
    signer := controls.signer.map (fun _ => base.memberIndex.toNat)
    execution := fun bh => ((base.execution bh).join).map base.resultOf
    certified := base.certified}

/-- Compose the calls with the actual reservation and cleared/retained signature
from try_prepare. The return observes the route/pool call boundary. A rejected
outer call yields None and a refused signer yields a result with an absent vote. -/
def runPrepareCast (controls : PrepareInput) (base : RecordInput) :
    Option (RecordResult × List VoteEffect) :=
  let step := prepareStep (prepareFromRecord controls base)
  match step.calls, base.safety with
  | [.persist, .cast _ c], some old =>
    let reserved := {old with prepare := step.previous, signature := step.cached}
    let (written, requests) := persistImage base.high base.highTc (some reserved)
    let input := {base with data := {base.data with phase := .prepare, candidate := c}, safety := written}
    let result := recordVote input
    some (result, requests ++ castEffects result)
  | _, _ => none

/-- Project a concrete safety-record image, including the stored timeout view
and lock. Signatures, telemetry, and high TC have no field in Signer.Record. -/
def signingImage (r : RecordImage) : Signer.Record :=
  ⟨CommitSelection.lockOf r.lock, Signer.rank (r.prepare.map (fun c => c.view.toNat)),
    Signer.rank (r.timeout.map Prod.fst)⟩

private theorem prepareCallCases (i : PrepareInput) :
    (prepareStep i).calls = [] ∨ ∃ me c, (prepareStep i).calls = [.persist, .cast me c] := by
  cases path : preparePrefix i with
  | none => exact Or.inl (by simp [prepareStep, path])
  | some pair =>
    obtain ⟨me, c⟩ := pair
    by_cases stop : (!i.inSetA me && decide (i.stage < 1)) = true
    · exact Or.inl (by simp only [prepareStep, path, if_pos stop])
    · exact Or.inr ⟨me, prepareCastValue c, by simp only [prepareStep, path, if_neg stop]⟩

/-- A successful joined invocation returns the exact data and member at this
Prepare site, its final record projects to the update, and the first snapshot
precedes both route and pool, even if recording adds its own persist. The
hypotheses tie the live floors and current high QC to the effective history.
An identical reservation remains a separate retry case. -/
theorem routedPrepareStep (controls : PrepareInput) (base : RecordInput)
    (s : Signer.Record)
    (abstracts : prepareProjection s.lock (base.safety.bind (·.prepare)) controls.timeout = s)
    (locked : CommitSelection.lockOf base.high = s.lock)
    (timed : (base.safety.bind (·.timeout)).map Prod.fst = controls.timeout.map UInt64.toNat)
    {recorded : RecordResult} {log : List VoteEffect} {v : OwnVote}
    (ran : runPrepareCast controls base = some (recorded, log)) (issued : recorded.vote = some v) :
    ∃ (c : PrepareReservation.Vote) (snapshot finalRecord : RecordImage),
      v.data = {base.data with phase := .prepare, candidate := c} ∧
      v.memberIndex = base.memberIndex ∧
      ((base.safety.bind (·.prepare)) = some c ∨ Signer.Allowed s (.prepare c.view.toNat c.value)) ∧
      recorded.safety = some finalRecord ∧ signingImage finalRecord = Signer.update s (.prepare c.view.toNat c.value) ∧
      log = [.persist snapshot] ++ recorded.effects ++ [.route v, .pool v] ∧
      prepareFence controls.timeout c.view = false ∧
      (recorded.effects ≠ [] → (base.safety.bind (·.prepare)) = some c →
        (base.safety.bind (·.signature)) = none) := by
  let i := prepareFromRecord controls base
  rcases prepareCallCases i with none | ⟨me, c, path⟩
  · simp [runPrepareCast, ← show i = prepareFromRecord controls base from rfl, none] at ran
  have cast : PrepCall.cast me c ∈ (prepareStep i).calls := by simp [path]
  obtain ⟨permitted, updated, _⟩ := prepareStepRule s (i := i) abstracts cast
  have fence := (prepareCastFacts cast).2.2.2.1
  cases original : base.safety with
  | none => simp [runPrepareCast, ← show i = prepareFromRecord controls base from rfl, path, original] at ran
  | some old =>
    have permittedOld : old.prepare = some c ∨ Signer.Allowed s (.prepare c.view.toNat c.value) := by
      simpa [i, prepareFromRecord, original] using permitted
    let snapshot : RecordImage := {old with
      prepare := (prepareStep i).previous
      signature := (prepareStep i).cached
      lock := base.high
      highTc := base.highTc}
    let j : RecordInput := {base with data := {base.data with phase := .prepare, candidate := c}, safety := some snapshot}
    have observation : (recordVote j, [.persist snapshot] ++ castEffects (recordVote j)) = (recorded, log) :=
      Option.some.inj (by simpa only [runPrepareCast, ← show i = prepareFromRecord controls base from rfl,
        path, original, persistImage, j, snapshot] using ran)
    have resultEq : recordVote j = recorded := congrArg Prod.fst observation
    have effectsEq : [.persist snapshot] ++ castEffects (recordVote j) = log := congrArg Prod.snd observation
    subst recorded
    obtain ⟨data, member, possibilities⟩ := recordStep j issued
    have order : log = [.persist snapshot] ++ (recordVote j).effects ++ [.route v, .pool v] := by
      rw [← effectsEq, castOrder _ issued, List.append_assoc]
    have proj (r : RecordImage) (p : r.prepare = (prepareStep i).previous)
        (k : r.lock = base.high) (t : r.timeout = old.timeout) :
        signingImage r = Signer.update s (.prepare c.view.toNat c.value) := by
      rw [← updated]
      unfold signingImage prepareProjection
      simp only [p, k, t, locked]
      have ht : old.timeout.map Prod.fst = controls.timeout.map UInt64.toNat := by simpa [original] using timed
      simp only [ht, i, prepareFromRecord]
    have fresh (emitted : (recordVote j).effects ≠ []) (same : old.prepare = some c) :
        old.signature = none := by
      cases sig : old.signature with
      | none => rfl
      | some bytes =>
        have before : i.previous = some c := by simp [i, prepareFromRecord, original, same]
        have cache : i.cached = some bytes := by simp [i, prepareFromRecord, original, sig]
        obtain ⟨_, reserved, preserved, _, _⟩ := prepareCastFacts cast
        have prev : snapshot.prepare = some c := reserved
        have kept : snapshot.signature = some bytes := by
          change (prepareStep i).cached = some bytes
          rw [preserved, before, cache]
          change (if (some c).all (fun old => old.view != c.view) then none else some bytes) = _
          simp
        have retainedSig : retained j = some bytes := by
          simp [retained, j, prev, kept, cacheMatches, guard]
        have phase : j.data.phase = .prepare := rfl
        exact False.elim (emitted (by simp [recordVote, phase, retainedSig]))
    rcases possibilities with unchanged | ⟨prior, priorEq, afterEq, _⟩
    · refine ⟨c, snapshot, snapshot, data, member, permittedOld, unchanged.1, proj snapshot rfl rfl rfl, order, fence, fresh⟩
    · have priorIs : snapshot = prior := Option.some.inj priorEq
      subst prior
      refine ⟨c, snapshot, _, data, member, permittedOld, afterEq, proj _ rfl rfl rfl, order, fence, fresh⟩

/-- The original-signature path can queue both writes before the vote is routed. -/
example : let c : PrepareReservation.Vote := ⟨0, ⟨17, 31⟩⟩
    let controls : PrepareInput := {
      view := 0, timeout := none, previous := none, cached := none, signer := some 0
      hasSafety := true, mine := false, proposal := some (0, 17), body := fun _ => true
      execution := fun _ => none, certified := fun _ => [], inSetA := fun _ => true
      stage := 0, ready := none, now := 5 }
    let b : RecordInput := {uncheckedCommit with
      execution := fun _ => some (some 8)
      resultOf := fun _ => 31
      signPrepare := fun _ _ _ _ => some 42}
    let v : OwnVote := ⟨{b.data with phase := .prepare, candidate := c}, b.memberIndex, 42⟩
    let reserved : RecordImage := {prepare := some c}
    (runPrepareCast controls b).map Prod.snd =
      some [.persist reserved, .persist {reserved with signature := some 42}, .route v, .pool v] := by
  rfl

/-- A prior unsigned reservation permits an original successful retry at the
same view. A cached reservation may already represent an original signature. -/
def publishedPrepareCeiling (previous : Option PrepareReservation.Vote) (cache : Option Nat) : Nat :=
  match previous with
  | none => 0
  | some p => if cache.isSome then p.view.toNat + 1 else p.view.toNat

/-- Strict Allowed for every freshly signed Prepare on the joined path. A
nonempty inner effect list on successful return is the write of the new signature.
The initial history may be behind an unsigned durable reservation, including a
reservation at the same view whose previous signing attempt failed. -/
theorem freshPrepareStep (controls : PrepareInput) (base : RecordInput) (s : Signer.Record)
    (floor : s.prepareFloor ≤ publishedPrepareCeiling
      (base.safety.bind (·.prepare)) (base.safety.bind (·.signature)))
    (live : Signer.rank (controls.timeout.map UInt64.toNat) = s.voteFloor)
    (locked : CommitSelection.lockOf base.high = s.lock)
    (timed : (base.safety.bind (·.timeout)).map Prod.fst = controls.timeout.map UInt64.toNat)
    {r : RecordResult} {log : List VoteEffect} {v : OwnVote}
    (ran : runPrepareCast controls base = some (r, log)) (issued : r.vote = some v)
    (fresh : r.effects ≠ []) :
    ∃ c snapshot finalRecord,
      v.data = {base.data with phase := .prepare, candidate := c} ∧
      v.memberIndex = base.memberIndex ∧ Signer.Allowed s (.prepare c.view.toNat c.value) ∧
      r.safety = some finalRecord ∧ signingImage finalRecord = Signer.update s (.prepare c.view.toNat c.value) ∧
      log = [.persist snapshot] ++ r.effects ++ [.route v, .pool v] := by
  let old := base.safety.bind (·.prepare)
  let cache := base.safety.bind (·.signature)
  let upper := prepareProjection s.lock old controls.timeout
  obtain ⟨c, snap, last, data, who, admissible, state, upd, order, clear, origin⟩ :=
    routedPrepareStep controls base upper rfl locked timed ran issued
  have prepared : s.prepareFloor ≤ c.view.toNat := by
    change s.prepareFloor ≤ publishedPrepareCeiling old cache at floor
    rcases admissible with same | allowed
    · have empty : cache = none := origin fresh same
      change old = some c at same
      simpa [publishedPrepareCeiling, same, empty] using floor
    · have ceiling : publishedPrepareCeiling old cache ≤ upper.prepareFloor := by
        change publishedPrepareCeiling old cache ≤ Signer.rank (old.map (fun v => v.view.toNat))
        cases old <;> cases cache <;> simp [publishedPrepareCeiling, Signer.rank]
      exact Nat.le_trans floor (Nat.le_trans ceiling allowed.1)
  have fence : s.voteFloor ≤ c.view.toNat := by
    rw [← live]
    cases t : controls.timeout <;> simp [prepareFence, t, Signer.rank] at clear ⊢
    omega
  have upperLe : upper.prepareFloor ≤ c.view.toNat + 1 := by
    rcases admissible with same | allowed
    · change Signer.rank (old.map (fun v => v.view.toNat)) ≤ c.view.toNat + 1
      change old = some c at same
      rw [same]
      exact Nat.le_refl _
    · exact Nat.le_trans allowed.1 (Nat.le_succ _)
  refine ⟨c, snap, last, data, who, ⟨prepared, fence⟩, state, upd.trans ?_, order⟩
  change (⟨s.lock, max upper.prepareFloor (c.view.toNat + 1), Signer.rank (controls.timeout.map UInt64.toNat)⟩ :
    Signer.Record) = ⟨s.lock, max s.prepareFloor (c.view.toNat + 1), s.voteFloor⟩
  rw [Nat.max_eq_right upperLe, Nat.max_eq_right (Nat.le_trans prepared (Nat.le_succ _)), live]

/-- Use the same live QC and record presence in the decision and the persist call. -/
def commitSite (controls : CommitInput) (base : RecordInput) : CommitInput :=
  {controls with high := base.high, hasRecord := base.safety.isSome}

def commitData (base : RecordInput) (v : SigningRefinement.View) (x : Value) : VoteData :=
  {base.data with phase := .commit, candidate := ⟨UInt64.ofNat v.val, x⟩}

/-- The argument of the cast is the selected value. record_vote observes the
post-persist image, including the two fields copied by Core::persist. -/
def commitCallee (base : RecordInput) (v : SigningRefinement.View) (x : Value) : RecordInput :=
  {base with data := commitData base v x, safety := (persistImage base.high base.highTc base.safety).1}

/-- Refine a reached Commit cast with its actual boxed snapshot, signed vote,
and ordered route/pool callbacks. The normal-return record is measured before
the pool callback re-enters the reducer. -/
theorem commitEmittedStep (controls : CommitInput) (base : RecordInput) (old : RecordImage)
    (x : Value) (vote : OwnVote) (original : base.safety = some old)
    (floor : old.timeout.map Prod.fst = controls.floor.map Fin.val) (locked : old.lock = base.high)
    (cast : CTEffect.cast (.commit controls.view.val x) ∈ commitRun (commitSite controls base))
    (issued : (recordVote (commitCallee base controls.view x)).vote = some vote) :
    vote.data = commitData base controls.view x ∧ vote.memberIndex = base.memberIndex ∧
    Signer.Allowed (signingImage old) (.commit controls.view.val x) ∧
    ∃ snapshot, (recordVote (commitCallee base controls.view x)).safety = some snapshot ∧
      signingImage snapshot = Signer.update (signingImage old) (.commit controls.view.val x) ∧
      (persistImage base.high base.highTc base.safety).2 ++
        castEffects (recordVote (commitCallee base controls.view x)) =
        [.persist snapshot, .route vote, .pool vote] := by
  let site := commitSite controls base
  let j := commitCallee base controls.view x
  let snap : RecordImage := {old with lock := base.high, highTc := base.highTc}
  have ok := commitStep site (signingImage old) (.commit controls.view.val x)
    (by simp [site, commitSite, signingImage, floor]) (by simp [site, commitSite, signingImage, locked]) cast
  have data := recordStep j issued
  have normalized := commitRecord j (by rfl)
  have oldState : (recordVote j).safety = some snap := by
    rw [normalized]
    simp [j, commitCallee, original, persistImage, snap]
  have effects : (recordVote j).effects = [] := by rw [normalized]
  refine ⟨data.1, data.2.1, ok.1, snap, oldState, ?_, ?_⟩
  · simp [snap, signingImage, locked, Signer.update]
  · change (persistImage base.high base.highTc base.safety).2 ++ castEffects (recordVote j) = _
    rw [castOrder _ issued, effects]
    simp [persistImage, original, snap]

example : let s : CommitInput := ⟨0, none, none, true, false, true, true, 0⟩
    let x : Value := ⟨7, 11⟩
    let base : RecordInput := {uncheckedCommit with
      safety := some {lock := some ⟨0, x⟩}, high := some ⟨0, x⟩}
    CTEffect.cast (.commit 0 x) ∈ commitRun (commitSite s base) ∧
    (recordVote (commitCallee base 0 x)).vote = some ⟨commitData base 0 x, 0, 42⟩ := by decide

/-- Replay the direct effects on a present record at the signing boundary.
The record image keeps the timeout view and optional reported QC view. -/
def ctImageApply (highTc : Option Nat) (r : RecordImage) : CTEffect → RecordImage
  | .store w report => {r with timeout := some (w.val, report.map fun q => q.view.val)}
  | .persist high => (persistImage high highTc (some r)).1.getD r
  | _ => r

theorem ctImageFold (ops : List CTEffect) (highTc : Option Nat) (r : RecordImage) :
    signingImage (ops.foldl (ctImageApply highTc) r) = ops.foldl ctApply (signingImage r) := by
  induction ops generalizing r with
  | nil => rfl
  | cons op tail ih =>
    rw [List.foldl_cons, List.foldl_cons, ih]
    cases op <;> rfl

/-- Identifiers fixed throughout one finite signing run. The configured key behind
this slot/index and the interpretation of the two domain identifiers are external. -/
structure SigningSite where
  domain : TimeoutBuildContext
  slot : Nat
  member : UInt32

def recordSite (b : RecordInput) : SigningSite :=
  ⟨⟨b.data.instanceId, b.data.epoch, b.data.height⟩, b.slot, b.memberIndex⟩

/-- Observations at the local signing/publication boundary of a single key and height.
An exact reservation retry needs a separate occurrence attribution. Callback effects,
receipt of certificates and post-crash reconstruction are outside these constructors. -/
inductive OriginalStep : SigningSite → Signer.Record → Event → Signer.Record → Prop where
  | prepare (i : PrepareInput) (b : RecordInput) (s : Signer.Record)
      (out : RecordResult) (log : List VoteEffect) (v : OwnVote)
      (entry : s.prepareFloor ≤ publishedPrepareCeiling (b.safety.bind (·.prepare)) (b.safety.bind (·.signature)))
      (live : Signer.rank (i.timeout.map UInt64.toNat) = s.voteFloor)
      (locked : CommitSelection.lockOf b.high = s.lock)
      (floor : (b.safety.bind (·.timeout)).map Prod.fst = i.timeout.map UInt64.toNat)
      (run : runPrepareCast i b = some (out, log)) (issued : out.vote = some v)
      (fresh : out.effects ≠ []) :
      OriginalStep (recordSite b) s (.prepare v.data.candidate.view.toNat v.data.candidate.value)
        (signingImage (out.safety.getD {}))
  | commit (i : CommitInput) (b : RecordInput) (old : RecordImage) (x : Value) (v : OwnVote)
      (entry : b.safety = some old) (floor : old.timeout.map Prod.fst = i.floor.map Fin.val)
      (locked : old.lock = b.high)
      (cast : CTEffect.cast (.commit i.view.val x) ∈ commitRun (commitSite i b))
      (issued : (recordVote (commitCallee b i.view x)).vote = some v) :
      OriginalStep (recordSite b) (signingImage old) (.commit i.view.val x)
        (signingImage ((recordVote (commitCallee b i.view x)).safety.getD {}))
  | timeout (i : TimeoutInput) (w : SigningRefinement.View) (old : RecordImage) (tc : Option Nat)
      (domain : TimeoutBuildContext) (slot : Nat) (member : UInt32)
      (sign : TimeoutSignerArgs → Option Nat) (v : BuiltTimeoutVote CommitSelection.Candidate)
      (reservedLoad current : List UInt8)
      (issued : buildTimeoutNormal CommitSelection.Candidate.view domain domain slot member w
        (timeoutCarry i w) (timeoutLoad reservedLoad current i w) sign = some v)
      (floor : (signingImage old).voteFloor = Signer.rank (i.floor.map Fin.val)) (fresh : timeoutReserved i w = none)
      (record : (timeoutCellAt i w).hasRecord = true)
      (locked : (signingImage old).lock = CommitSelection.lockOf (timeoutCellAt i w).high)
      (bound : ∀ q, (timeoutCellAt i w).high = some q → q.view.val ≤ w.val)
      (broadcast : CTEffect.broadcastCall (timeoutEvent w (timeoutCarry i w)) ∈ timeoutRun i w) :
      OriginalStep ⟨domain, slot, member⟩ (signingImage old) (.timeout v.view.val (v.highPqc.map fun q => q.view.val))
        (signingImage ((timeoutRun i w).foldl (ctImageApply tc) old))

/-- A single original call produces both the permitted event and its actual projected successor. -/
theorem originalStep {site s e s'} (step : OriginalStep site s e s') :
    Signer.Allowed s e ∧ s' = Signer.update s e := by
  cases step with
  | prepare i b s out log v entry live locked floor run issued fresh =>
    obtain ⟨c, _, finalRec, data, _, allowed, image, updated, _⟩ :=
      freshPrepareStep i b s entry live locked floor run issued fresh
    have cand : v.data.candidate = c := congrArg VoteData.candidate data
    simpa [cand, image] using And.intro allowed updated
  | commit i b old x v entry floor locked cast issued =>
    obtain ⟨_, _, allowed, snap, saved, updated, _⟩ :=
      commitEmittedStep i b old x v entry floor locked cast issued
    simpa [saved] using And.intro allowed updated
  | timeout i w old tc d slot member sign v _ _ issued floor fresh record locked bound broadcast =>
    rw [← buildTimeout_event issued, ctImageFold]
    obtain ⟨allowed, state, _⟩ := timeoutStep i w (signingImage old) _ floor fresh record locked bound broadcast
    exact ⟨allowed, state⟩

/-- Replace the suffix at the cut by one observed event followed by idle slots. -/
def appendAt (h : Nat → Event) (cut : Nat) (e : Event) (n : Nat) : Event :=
  if n < cut then h n else if n = cut then e else .idle

private theorem beforeAppend (h : Nat → Event) (cut : Nat) (e : Event) (t : Nat) (le : t ≤ cut) :
    Signer.before (appendAt h cut e) t = Signer.before h t := by
  induction t with
  | zero => rfl
  | succ t ih =>
    have lt : t < cut := le
    simp only [Signer.before, ih (Nat.le_of_lt lt), appendAt, if_pos lt]

/-- Sequence composition identifies the previous projected record with the next input. -/
inductive Calls (site : SigningSite) (base : Nat → Event) (cut : Nat) : (Nat → Event) → Nat → Signer.Record → Prop where
  | start : Calls site base cut base cut (Signer.before base cut)
  | next {h n s e s'} (prefixRun : Calls site base cut h n s) (call : OriginalStep site s e s') :
      Calls site base cut (appendAt h n e) (n + 1) s'

/-- Every finite chain of original signing observations extending a Follows prefix
obeys the same signer rule. The final compiled projection equals the folded history. -/
theorem follows {site base cut h n s} (initial : Signer.Follows base) (calls : Calls site base cut h n s) :
    Signer.Follows h ∧ Signer.before h n = s := by
  induction calls with
  | start => exact ⟨initial, rfl⟩
  | @next prev t pre event post _ step ih =>
    obtain ⟨permitted, updated⟩ := originalStep step
    obtain ⟨prior, state⟩ := ih
    constructor
    · intro k
      rcases Nat.lt_trichotomy k t with earlier | same | later
      · rw [beforeAppend prev t event k (Nat.le_of_lt earlier)]
        simpa [appendAt, earlier] using prior k
      · subst k
        simpa [beforeAppend, appendAt, state] using permitted
      · simp [appendAt, Nat.not_lt_of_ge (Nat.le_of_lt later), Nat.ne_of_gt later, Signer.Allowed]
    · simp [Signer.before, beforeAppend, appendAt, state, updated]

/-- An actual zero-view Timeout broadcast extends an idle history by one original
event with no held lock. All primitive observations and both frame premises are concrete. -/
example : let cell : TimeoutCell := ⟨true, none⟩
    let i : TimeoutInput := ⟨0, none, none, none, cell, cell, true, true⟩
    let h : Nat → Event := fun _ => .idle
    Calls ⟨⟨1, 2, 3⟩, 0, 0⟩ h 0 (appendAt h 0 (.timeout 0 none)) 1 (signingImage ((timeoutRun i 0).foldl (ctImageApply none) {})) := by
  dsimp only
  apply Calls.next Calls.start
  exact OriginalStep.timeout _ 0 {} none ⟨1, 2, 3⟩ 0 0 (fun _ => some 42)
    ⟨1, 2, 3, 0, none, 0, 42, [1]⟩ [] [1] rfl rfl rfl rfl rfl (fun q bad => by cases bad) (by decide)

/-- Appending the bare helper's unchecked output really falsifies Follows, even
when the starting record is the fold of a valid, empty history. -/
theorem rawCalls_counterexample :
    let h : Nat → Event := fun _ => .idle
    let v : OwnVote := ⟨uncheckedCommit.data, 0, 42⟩
    let event := Event.commit v.data.candidate.view.toNat v.data.candidate.value
    Signer.Follows h ∧ (recordVote uncheckedCommit).vote = some v ∧
      ¬ Signer.Follows (appendAt h 0 event) := by
  refine ⟨fun _ => True.intro, rfl, ?_⟩
  intro following
  exact uncheckedCommit_counterexample.2.2 (following 0)

/-- The retry can emit a different report from the lock at publication, even
with a history that contains no previous original Timeout and a zero vote floor. -/
theorem timeoutRetry_changedLock :
    let x : Value := ⟨7, 11⟩
    let cell : TimeoutCell := ⟨true, some ⟨0, x⟩⟩
    let i : TimeoutInput := ⟨0, some 0, some (0, none), none, cell, cell, true, true⟩
    let h : Nat → Event := fun n => if n = 0 then .learn 0 x else .idle
    CTEffect.broadcastCall (.timeout 0 none) ∈ timeoutRun i 0 ∧
      (Signer.before h 1).voteFloor = 0 ∧
      ¬ Signer.Allowed (Signer.before h 1) (.timeout 0 none) := by
  refine ⟨by decide, rfl, ?_⟩
  intro allowed
  have wrong : (none : Option Nat) = some 0 := allowed.2.1
  cases wrong

end Sumeragi.CompiledSigning
