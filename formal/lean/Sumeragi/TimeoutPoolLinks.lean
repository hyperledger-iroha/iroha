import Sumeragi.CompiledRules
import Sumeragi.CompiledTimeoutLink

/-! # The type links of the timeout pool steps

`CompiledRules.Ev.poolOwn`, `Ev.recordedOwn` and `Ev.poolRestored` carry premises about the
Rust that no theorem discharged: `selected`, `asPooled` and `lockView` of the own step,
`lockView` of an own reservation, and `asPooled` and `durable` of the restored step. With
`CompiledTimeoutLink` (the part that does not mention `Ev`), this module derives them from
compiled programs, observations of one call ([obs]) and the run's position, and states the
constructors `poolOwn'`, `recordedOwn'` and `poolRestored'` whose premises are only those.

* **`selected`**, **`asPooled`**, the reservation's view: `CompiledTimeoutLink.ownCarried_selected`,
  `own_pooled`, `restored_pooled`, `ownReserved_view`.
* **The carrier projection** of one `sign_timeout` call (`Observes`, [obs]): the signing
  program's `timeoutCarry` is the projection (`candOf ∘ toQC`) of the compiled carried QC
  (`carry_proj`), and the trace event of the call is the pooled vote's `(view, hq)`
  (`event_proj`).
* **`lockView`** is `TimeoutAt.lockView`: at a state of an evidenced trace from an `Entry`
  (every entry satisfies `Inv`: `entry_inv`) where `EStep.timeout`'s premises hold for the
  call (`TimeoutAt`), with [obs] that the call's argument is the site's and its raw lock
  projects to the input's cell, `vtrace_inv` and `site_ge` bound the lock's view
  (`CompiledTimeoutLink.TimeoutAtV.lockView`).
* **`durable`**: a run entered through `Entry.restored` on the record `restore_round` read
  (`RestartRead`) agrees with the pre-crash stream below the cut (`traced_below`), which gives
  the durable read (`RestartRead.toDurable`) and `CompiledTimeoutLink.restored_durable`.
* **Positions without evidence.** `Ev` is defined before `ETrace`, `Entry` and `Traced`, which
  mention it, so `TimeoutAt` and `RestartRead` cannot be premises of an `Ev` constructor.
  `CompiledTimeoutLink.TimeoutAtV` (a `VTrace` from an `Inv` state) and `DurableRead` (the
  restart's `Summarises` and the history's agreement below the cut) do not mention `Ev`;
  `TimeoutAt.toV` and `RestartRead.toDurable` derive them, and `poolOwnV`, `recordedOwnV`,
  `poolRestoredV` take them. -/
namespace Sumeragi.TimeoutPoolLinks

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant CompiledViewInvariantProgram
open CompiledRules CompiledTimeoutLinkProgram CompiledTimeoutLink
open CompiledJustify (Digests)
open CompiledVerifierProgram (Qc)
open CompiledFormTcProgram (TimeoutVote)
open CompiledRecordCheck (SafetyRecord RecordedTimeout)
open CompiledVerifier (toQC)
open CompiledRestoreView (Rec toView timeoutViewAfter)
open RestoredRecordRules (QcBridge)
open SigningRefinement (View)

variable {C : Committee} {H : History C}

/-! ## 1. The carrier projection of one `sign_timeout` call -/

/-- **The signing program's input observed the compiled call** ([obs]): the record exists iff
`Core.safety` was `Some` at entry, the input's prior reservation is the record's timeout as
the trace program reads it, and the cell `timeoutCellAt i w` (the state where `map_or_else`
runs, after `advance_to`) holds the candidate of the raw lock `Core.high_pqc` read there. -/
structure Observes (i : TimeoutInput) (safety : Option SafetyRecord) (lock : Option Qc) (w : UInt64) :
    Prop where
  record : i.source.hasRecord = safety.isSome
  prior : ∀ x, safety = some x → i.prior = x.timeout.map reservationOf
  lockRead : (timeoutCellAt i (toView w)).high = lock.map fun q => candOf (toQC q)

theorem toFin_eq_toView (a w : UInt64) : BEq.beq (α := View) a.toFin (toView w) = decide (a = w) := by
  by_cases e : a = w
  · subst e
    simp only [decide_true]
    exact beq_iff_eq.mpr (Fin.ext rfl)
  · simp only [e, decide_false]
    exact beq_eq_false_iff_ne.mpr fun h => e (UInt64.toNat_inj.mp (congrArg Fin.val h))

/-- **The carried QC, projected**: the signing program's `timeoutCarry` is the candidate of the
compiled carried QC. -/
theorem carry_proj {i : TimeoutInput} {safety : Option SafetyRecord} {lock : Option Qc} {w : UInt64}
    (o : Observes i safety lock w) :
    timeoutCarry i (toView w) = (ownCarried (ownReserved safety w) lock).map fun q => candOf (toQC q) := by
  have fallback : ownCarried none lock = lock := by cases lock <;> rfl
  unfold timeoutCarry timeoutReserved
  cases hs : safety with
  | none =>
    have hr : i.source.hasRecord = false := by rw [o.record, hs]; rfl
    simp only [hr, Bool.false_eq_true, if_false, Option.map_none, Option.getD_none, o.lockRead,
      ownReserved, Option.bind_none, Option.filter_none, fallback]
  | some x =>
    have hr : i.source.hasRecord = true := by rw [o.record, hs]; rfl
    simp only [hr, if_true, o.prior x hs, o.lockRead, ownReserved, Option.bind_some]
    cases ht : x.timeout with
    | none => simp only [Option.map_none, Option.filter_none, Option.getD_none, fallback]
    | some t =>
      simp only [Option.map_some, Option.filter, reservationOf, toFin_eq_toView]
      by_cases e : t.view = w
      · simp only [e, decide_true, if_true, Option.map_some, Option.getD_some, ownCarried]
        cases t.highPqc <;> rfl
      · simp only [e, decide_false, Bool.false_eq_true, if_false, Option.map_none, Option.getD_none,
          fallback]

/-- **The trace event of the call is the pooled vote's**: the signing program's timeout event
for the call has the view and carried-QC view of the vote `timeout_insert` receives. -/
theorem event_proj {i : TimeoutInput} {safety : Option SafetyRecord} {lock : Option Qc} {w : UInt64}
    (o : Observes i safety lock w) {ids : PoolIds} {ctx : TimeoutBuildContext} {member : UInt32}
    {signature : Option Nat} {load : List UInt8} {t : TimeoutVote}
    (inserted : ownInserted (built ids ctx member w (ownCarried (ownReserved safety w) lock) load signature) =
      some t) :
    timeoutEvent (toView w) (timeoutCarry i (toView w)) =
      .timeout t.view.toNat ((CompiledFormTcProgram.hq t).map UInt64.toNat) := by
  obtain ⟨_, tv, tq, _, _⟩ := built_some (ownInserted_some inserted)
  rw [carry_proj o, timeoutEvent, CompiledFormTcProgram.hq, tq, tv, Option.map_map, Option.map_map]
  rfl

/-! ## 2. The run's position and `lockView` -/

/-- **Every entry satisfies the view invariant**: the fresh entry by `unrestored_inv`, the restored
one by `RestoredViewInvariant.restoredEntry_inv`, the general one by its premise. -/
theorem entry_inv {B : Base C H} {D : Digests H} {base : Nat → Event} {cut : Nat} {s₀ : VState}
    (e : Entry B D base cut s₀) : Inv s₀ := by
  cases e with
  | fresh i c t other σ none => exact unrestored_inv i c t other σ none
  | restored pre raw preRun d R i c t env record found core denote slots tipLink setting same topo conflict key
      other σ₀ call before after slot member sign sum reads images =>
    exact RestoredViewInvariant.restoredEntry_inv same topo conflict key other σ₀ call before after slot member
      sign reads images (EntryCases.entrySignals_matches env found) (EntryCases.entrySignals_signer env found)
      (EntryCases.entrySignals_oldView i c t env record)
  | general _ _ _ _ _ inv₀ _ => exact inv₀

/-- **The run's position of one `sign_timeout(w)` call** whose `map_or_else` read the raw lock
`lock`: a state `s` of an evidenced trace from an entry, `EStep.timeout`'s premises at `s` for
the call's site, argument and input `i` (so the trace extends by that step: `TimeoutAt.steps`),
and two [obs] equalities that identify the compiled call with the modelled one: its argument
is the site's (`arg`), and the raw lock projects to the input's cell at the read
(`lockRead`, the projection of `CompiledRules.toLock`). -/
inductive TimeoutAt (B : Base C H) (D : Digests H) (lock : Option Qc) (w : UInt64) : Prop where
  | intro {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat} {s : VState}
      {rel : List (Event × Nat)} (entry : Entry B D base cut s₀) (run : ETrace B D base cut s₀ h n s rel)
      (site : TimeoutSite) (x : View) (i : TimeoutInput)
      (reach : siteReach site s.view x = true) (viewObs : i.view = s.view)
      (floor : i.floor = s.sig.timeoutView) (source : i.source = ⟨s.sig.safety.isSome, s.sig.high⟩)
      (advanced : i.advanced = ⟨s.sig.safety.isSome, s.sig.high⟩)
      (prior : ∀ r, s.sig.safety = some r → i.prior.map reservedViews = r.timeout)
      (arg : toView w = siteArg site s.view x)
      (lockRead : (timeoutCellAt i (toView w)).high = lock.map fun q => candOf (toQC q))

/-- The position is a step of the run: the evidenced trace extends by the `EStep.timeout` of
the call. -/
theorem TimeoutAt.steps {B : Base C H} {D : Digests H} {lock : Option Qc} {w : UInt64}
    (pos : TimeoutAt B D lock w) (tc : Option Nat) (aw : Bool) :
    ∃ (base : Nat → Event) (cut : Nat) (s₀ : VState) (h : Nat → Event) (n : Nat) (s s' : VState)
      (rel : List (Event × Nat)) (segs : List (Event × List Event)),
      Entry B D base cut s₀ ∧ ETrace B D base cut s₀ h n s rel ∧ EStep B D s segs s' ∧
        ETrace B D base cut s₀ (extend h n rel segs).1 (extend h n rel segs).2.1 s' (extend h n rel segs).2.2 := by
  obtain ⟨entry, run, site, x, i, reach, viewObs, floor, source, advanced, prior, _, _⟩ := pos
  have st := EStep.timeout (B := B) (D := D) _ site x i tc aw reach viewObs floor source advanced prior
  exact ⟨_, _, _, _, _, _, _, _, _, entry, run, st, .step run st⟩

theorem TimeoutAt.toV {B : Base C H} {D : Digests H} {lock : Option Qc} {w : UInt64}
    (pos : TimeoutAt B D lock w) : TimeoutAtV lock w := by
  obtain ⟨entry, run, site, x, i, reach, _, _, source, advanced, _, arg, lockRead⟩ := pos
  exact ⟨entry_inv entry, run.vtrace, site, x, i, reach, source, advanced, arg, lockRead⟩

/-- **`lockView`** at the run's position (`entry_inv`, `ETrace.vtrace`). -/
theorem TimeoutAt.lockView {B : Base C H} {D : Digests H} {lock : Option Qc} {w : UInt64}
    (pos : TimeoutAt B D lock w) : ∀ qc, lock = some qc → qc.fields.view ≤ w :=
  pos.toV.lockView

/-! ## 3. The restart and its durable read -/

/-- `ETrace` writes at and after its start index only. -/
theorem extend_below (h : Nat → Event) (n : Nat) (rel : List (Event × Nat)) (segs : List (Event × List Event)) :
    n ≤ (extend h n rel segs).2.1 ∧ ∀ t < n, (extend h n rel segs).1 t = h t := by
  induction segs generalizing h n rel with
  | nil => exact ⟨Nat.le_refl n, fun _ _ => rfl⟩
  | cons seg rest ih =>
    obtain ⟨e, out⟩ := seg
    obtain ⟨le, agree⟩ := ih (appendAt h n e) (n + 1) (rel ++ out.map fun x => (x, n))
    refine ⟨?_, fun t lt => ?_⟩
    · show n ≤ (extend (appendAt h n e) (n + 1) (rel ++ out.map fun x => (x, n)) rest).2.1
      omega
    · show (extend (appendAt h n e) (n + 1) (rel ++ out.map fun x => (x, n)) rest).1 t = h t
      rw [agree t (by omega)]
      simp only [appendAt, if_pos lt]

/-- **An evidenced trace keeps its base below the cut.** -/
theorem etrace_below {B : Base C H} {D : Digests H} {base : Nat → Event} {cut : Nat} {s₀ : VState}
    {h : Nat → Event} {n : Nat} {s : VState} {rel : List (Event × Nat)}
    (tr : ETrace B D base cut s₀ h n s rel) : cut ≤ n ∧ ∀ t < cut, h t = base t := by
  induction tr with
  | start => exact ⟨Nat.le_refl _, fun _ _ => rfl⟩
  | @step h n s s' rel segs _ _ ih =>
    obtain ⟨le, agree⟩ := ih
    obtain ⟨le', agree'⟩ := extend_below h n rel segs
    exact ⟨Nat.le_trans le le', fun t lt => (agree' t (by omega)).trans (agree t lt)⟩

/-- **A traced stream agrees with its base below the cut.** -/
theorem traced_below {B : Base C H} {D : Digests H} {base : Nat → Event} {cut : Nat} {s₀ : VState}
    {g : Nat → Event} (tr : Traced B D base cut s₀ g) : ∀ t < cut, g t = base t := by
  intro t lt
  obtain ⟨h, n, s, rel, run, agree⟩ := tr (t + 1)
  exact (agree t (by omega)).symm.trans ((etrace_below run).2 t lt)

/-- **A run that entered through `Entry.restored` on a decoded record `x`**: the premises of
`Entry.restored` (the pre-crash run `raw` from an entry, the record `take_restore` returned,
which names `x`, the store's `Summarises` of its durable prefix `d`, the restore program's
reads and images), and the stream `g` traced from the restored entry (`run`). The restore
program reads `x` through `EntryCases.recOf`, so its timeout is `x`'s
(`RestartRead.toDurable`'s `record` is `rfl`). `RestartRead.run`: it is a `Run`. -/
inductive RestartRead (B : Base C H) (D : Digests H) (g : Nat → Event) : SafetyRecord → Prop where
  | intro {base₀ : Nat → Event} {cut₀ : Nat} {s₀₀ : VState} (pre : Entry B D base₀ cut₀ s₀₀)
      (raw : Nat → Event) (preRun : Traced B D base₀ cut₀ s₀₀ raw)
      (d : Nat) (R : RecordImage) (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64)
      {α : Type} (env : CompiledEnter.Recovery α) (record : CompiledEnter.Record)
      (found : (CompiledEnter.taken i c t).2.2 = some record)
      (core : CompiledRestore.CoreView SafetyRecord) (denote : CompiledEnter.Record → SafetyRecord)
      (slots : ∀ k ∈ i.probe.rawKeys, ∀ r, k.restore = some r → EntryCases.Slot denote r)
      (tipLink : i.matchesTip record = CompiledRestore.matchesTip core (CompiledRecordCheck.toRestore (denote record)))
      (setting : core.height = B.height)
      (same topo conflict : Bool) (key : Option Nat) (other : Nat) (σ₀ : Sig) (call : RecordInput)
      (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
      (sign : TimeoutSignerArgs → Option Nat)
      (sum : RestartSigning.Summarises raw d R (timeoutViewAfter (EntryCases.recOf (denote record))))
      (reads : CompiledRestoreView.Reads (EntryCases.recOf (denote record)) (EntryCases.entrySignals i c t env record))
      (images : CompiledRestoreView.Images R (EntryCases.recOf (denote record)))
      (run : Traced B D (RestartSigning.lost raw d) d
        (RestoredViewInvariant.restoredEntry same topo conflict key other σ₀ call before after slot member
          sign R (EntryCases.recOf (denote record)) (EntryCases.entrySignals i c t env record)) g) :
      RestartRead B D g (denote record)

/-- The restart is the run's entry. -/
theorem RestartRead.run {B : Base C H} {D : Digests H} {g : Nat → Event} {x : SafetyRecord}
    (rr : RestartRead B D g x) : Run B D g := by
  obtain ⟨pre, raw, preRun, d, R, i, c, t, env, record, found, core, denote, slots, tipLink, setting, same, topo,
    conflict, key, other, σ₀, call, before, after, slot, member, sign, sum, reads, images, run⟩ := rr
  exact ⟨_, _, _, Entry.restored pre raw preRun d R i c t env record found core denote slots tipLink setting same
    topo conflict key other σ₀ call before after slot member sign sum reads images, run⟩

/-- **The restarted history agrees with the pre-crash stream below the cut** (`traced_below`). -/
theorem RestartRead.toDurable {B : Base C H} {D : Digests H} {g : Nat → Event} {x : SafetyRecord}
    (rr : RestartRead B D g x) : DurableRead g x := by
  obtain ⟨_, raw, _, d, R, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, sum, _, images,
    run⟩ := rr
  have below := traced_below run
  refine ⟨raw, d, R, _, sum, images, fun t lt => ?_, rfl⟩
  rw [below t lt]
  unfold RestartSigning.lost
  rw [if_pos lt]

/-! ## 4. The derived constructors

Each comes in two forms: `poolOwnV`, `recordedOwnV`, `poolRestoredV` take the positions without
evidence (`TimeoutAtV`, `DurableRead`), which an `Ev` constructor can take as premises;
`poolOwn'`, `recordedOwn'`, `poolRestored'` take the run's position (`TimeoutAt`,
`RestartRead`). -/

/-- **`Ev.poolOwn` from the compiled call**, position without evidence. Premises: the compiled
`build_timeout` result (`emitted`) and the vote `timeout_insert` received (`inserted`), both of
the compiled carried QC; [obs] the call's reads (`w`, `safety`, `lock`, `ids`, `signature`),
`ctxHeight`, `signer` and `logged` as in `Ev.poolOwn`; the position (`pos`); evidence for the
lock and the reservation (`lockEv`, `reservedEv`). -/
theorem poolOwnV {B : Base C H} {D : Digests H} (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool)
    (t : TimeoutVote) (w : UInt64) (safety : Option SafetyRecord) (lock : Option Qc) (ids : PoolIds)
    (signature : Option Nat) (ctx : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) (vote : BuiltTimeoutVote Qc) {current : List UInt8}
    (emitted : buildTimeoutNormal CompiledTimeoutPool.qcView ctx ctx slot member (toView w)
      (ownCarried (ownReserved safety w) lock) (ownLoad (ownReserved safety w) current) sign = some vote)
    (inserted : ownInserted (built ids ctx member w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current) signature) = some t)
    (ctxHeight : ctx.height = B.height) (signer : member.toNat = me)
    (logged : ∀ k, C.members[me]? = some k → C.Honest k → ∀ (a : TimeoutSignerArgs) sig, sign a = some sig →
      ∃ s, timeoutLog C H k s = some (a.view.val, a.message.hq.map Fin.val))
    (pos : TimeoutAtV lock w)
    (lockEv : ∀ qc, lock = some qc → Ev B D (.lock qc))
    (reservedEv : ∀ r, (ownReserved safety w).map pairOf = some r → Ev B D (.recorded r)) :
    Ev B D (.poolStep me pool (CompiledTimeoutPoolProgram.timeoutInsert pool t)) := by
  obtain ⟨pooled, tv⟩ := own_pooled emitted inserted
  exact Ev.poolOwn me pool t ctx slot member (toView w) lock ((ownReserved safety w).map pairOf)
    (ownCarried (ownReserved safety w) lock) sign vote emitted (ownCarried_selected _ _) pooled ctxHeight signer
    logged (fun qc h => tv ▸ pos.lockView qc h) lockEv (fun r h => tv ▸ ownReserved_view h) reservedEv

/-- **`Ev.poolOwn` from the compiled call at the run's position.** -/
theorem poolOwn' {B : Base C H} {D : Digests H} (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool)
    (t : TimeoutVote) (w : UInt64) (safety : Option SafetyRecord) (lock : Option Qc) (ids : PoolIds)
    (signature : Option Nat) (ctx : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) (vote : BuiltTimeoutVote Qc) {current : List UInt8}
    (emitted : buildTimeoutNormal CompiledTimeoutPool.qcView ctx ctx slot member (toView w)
      (ownCarried (ownReserved safety w) lock) (ownLoad (ownReserved safety w) current) sign = some vote)
    (inserted : ownInserted (built ids ctx member w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current) signature) = some t)
    (ctxHeight : ctx.height = B.height) (signer : member.toNat = me)
    (logged : ∀ k, C.members[me]? = some k → C.Honest k → ∀ (a : TimeoutSignerArgs) sig, sign a = some sig →
      ∃ s, timeoutLog C H k s = some (a.view.val, a.message.hq.map Fin.val))
    (pos : TimeoutAt B D lock w)
    (lockEv : ∀ qc, lock = some qc → Ev B D (.lock qc))
    (reservedEv : ∀ r, (ownReserved safety w).map pairOf = some r → Ev B D (.recorded r)) :
    Ev B D (.poolStep me pool (CompiledTimeoutPoolProgram.timeoutInsert pool t)) :=
  poolOwnV me pool t w safety lock ids signature ctx slot member sign vote emitted inserted ctxHeight signer logged
    pos.toV lockEv reservedEv

/-- **`Ev.recordedOwn` from the compiled call**, position without evidence: the reservation
`sign_timeout(w)` writes (`ownRecorded`), with evidence for the lock and the earlier
reservation. -/
theorem recordedOwnV {B : Base C H} {D : Digests H} (w : UInt64) (safety : Option SafetyRecord)
    (lock : Option Qc) (pos : TimeoutAtV lock w)
    (lockEv : ∀ qc, lock = some qc → Ev B D (.lock qc))
    (reservedEv : ∀ r, (ownReserved safety w).map pairOf = some r → Ev B D (.recorded r))
    (current : List UInt8) :
    Ev B D (.recorded (pairOf (ownRecorded w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current)))) := by
  have e := Ev.recordedOwn w lock ((ownReserved safety w).map pairOf) pos.lockView lockEv
    (fun _ h => ownReserved_view h) reservedEv
  rw [← ownCarried_selected] at e
  exact e

/-- **`Ev.recordedOwn` from the compiled call at the run's position.** -/
theorem recordedOwn' {B : Base C H} {D : Digests H} (w : UInt64) (safety : Option SafetyRecord)
    (lock : Option Qc) (pos : TimeoutAt B D lock w)
    (lockEv : ∀ qc, lock = some qc → Ev B D (.lock qc))
    (reservedEv : ∀ r, (ownReserved safety w).map pairOf = some r → Ev B D (.recorded r))
    (current : List UInt8) :
    Ev B D (.recorded (pairOf (ownRecorded w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current)))) :=
  recordedOwnV w safety lock pos.toV lockEv reservedEv current

/-- **`Ev.poolRestored` from the compiled call**, position without evidence. Premises: the
record `restore_round` received (`rin`, `rt`, `held`, `bridge` as in `Ev.poolRestored`), the
compiled `build_timeout` result for its timeout (`emitted`) and the vote `timeout_insert`
received (`inserted`); [obs] `ids`, `signature`, `same`, `ctxHeight`, `signer`; the durable
prefix the honest key at index `me` read (`restart`). -/
theorem poolRestoredV {B : Base C H} {D : Digests H} (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool)
    (t : TimeoutVote) {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord} (rin : RecordIn B core x)
    (rt : RecordedTimeout) (held : x.timeout = some rt)
    (bridge : ∀ qc, rt.highPqc = some qc → QcBridge (qcSetting B) core qc)
    (ids : PoolIds) (signature : Option Nat) (same : Bool)
    (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) (vote : BuiltTimeoutVote Qc)
    (emitted : buildTimeoutNormal CompiledTimeoutPool.qcView before after slot member (toView rt.view) rt.highPqc
      rt.load sign = some vote)
    (inserted : restoreInserted x.timeout (fun v q l => built ids after member v q l signature) same = some t)
    (ctxHeight : after.height = core.height) (signer : member.toNat = me)
    (restart : ∀ k, C.members[me]? = some k → C.Honest k → DurableRead (H.events k) x) :
    Ev B D (.poolStep me pool (CompiledTimeoutPoolProgram.timeoutInsert pool t)) := by
  obtain ⟨pooled, tv, tq, ts⟩ := restored_pooled held emitted inserted
  exact Ev.poolRestored me pool t rin rt held bridge before after slot member (toView rt.view) sign vote emitted
    rfl pooled ctxHeight signer (restored_durable restart held tv tq (ts.trans signer))

/-- **`Ev.poolRestored` from the compiled call at the run's position**: the honest key at
index `me` restarted on `x` (`restart`). -/
theorem poolRestored' {B : Base C H} {D : Digests H} (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool)
    (t : TimeoutVote) {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord} (rin : RecordIn B core x)
    (rt : RecordedTimeout) (held : x.timeout = some rt)
    (bridge : ∀ qc, rt.highPqc = some qc → QcBridge (qcSetting B) core qc)
    (ids : PoolIds) (signature : Option Nat) (same : Bool)
    (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) (vote : BuiltTimeoutVote Qc)
    (emitted : buildTimeoutNormal CompiledTimeoutPool.qcView before after slot member (toView rt.view) rt.highPqc
      rt.load sign = some vote)
    (inserted : restoreInserted x.timeout (fun v q l => built ids after member v q l signature) same = some t)
    (ctxHeight : after.height = core.height) (signer : member.toNat = me)
    (restart : ∀ k, C.members[me]? = some k → C.Honest k → RestartRead B D (H.events k) x) :
    Ev B D (.poolStep me pool (CompiledTimeoutPoolProgram.timeoutInsert pool t)) :=
  poolRestoredV me pool t rin rt held bridge ids signature same before after slot member sign vote emitted inserted
    ctxHeight signer (fun k mem honest => (restart k mem honest).toDurable)

/-! ## 5. The soundness cases over `Goal.Sound`

The bodies of `Ev.sound`'s cases for `Ev.poolOwn`, `Ev.recordedOwn` and `Ev.poolRestored` if
their premises are those of `poolOwnV`, `recordedOwnV` and `poolRestoredV` (the induction
hypotheses of the nested evidence are `lockSound` and `reservedSound`). -/

theorem own_case {B : Base C H} {D : Digests H} (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool)
    (t : TimeoutVote) (w : UInt64) (safety : Option SafetyRecord) (lock : Option Qc) (ids : PoolIds)
    (signature : Option Nat) (ctx : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) (vote : BuiltTimeoutVote Qc) {current : List UInt8}
    (emitted : buildTimeoutNormal CompiledTimeoutPool.qcView ctx ctx slot member (toView w)
      (ownCarried (ownReserved safety w) lock) (ownLoad (ownReserved safety w) current) sign = some vote)
    (inserted : ownInserted (built ids ctx member w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current) signature) = some t)
    (ctxHeight : ctx.height = B.height) (signer : member.toNat = me)
    (logged : ∀ k, C.members[me]? = some k → C.Honest k → ∀ (a : TimeoutSignerArgs) sig, sign a = some sig →
      ∃ s, timeoutLog C H k s = some (a.view.val, a.message.hq.map Fin.val))
    (pos : TimeoutAtV lock w)
    (lockSound : ∀ qc, lock = some qc → Goal.Sound B D (.lock qc))
    (reservedSound : ∀ r, (ownReserved safety w).map pairOf = some r → Goal.Sound B D (.recorded r)) :
    Goal.Sound B D (.poolStep me pool (CompiledTimeoutPoolProgram.timeoutInsert pool t)) :=
  own_step pool t w safety lock ids signature ctx slot member sign vote emitted inserted ctxHeight signer logged pos
    lockSound reservedSound

theorem recorded_case {B : Base C H} {D : Digests H} (w : UInt64) (safety : Option SafetyRecord)
    (lock : Option Qc) (pos : TimeoutAtV lock w)
    (lockSound : ∀ qc, lock = some qc → Goal.Sound B D (.lock qc))
    (reservedSound : ∀ r, (ownReserved safety w).map pairOf = some r → Goal.Sound B D (.recorded r))
    (current : List UInt8) :
    Goal.Sound B D (.recorded (pairOf (ownRecorded w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current)))) :=
  own_recorded w safety lock pos lockSound reservedSound current

theorem restored_case {B : Base C H} {D : Digests H} (me : Nat) (pool : CompiledTimeoutPoolProgram.Pool)
    (t : TimeoutVote) {core : CompiledRestore.CoreView SafetyRecord} {x : SafetyRecord} (rin : RecordIn B core x)
    (rt : RecordedTimeout) (held : x.timeout = some rt)
    (bridge : ∀ qc, rt.highPqc = some qc → QcBridge (qcSetting B) core qc)
    (ids : PoolIds) (signature : Option Nat) (same : Bool)
    (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) (vote : BuiltTimeoutVote Qc)
    (emitted : buildTimeoutNormal CompiledTimeoutPool.qcView before after slot member (toView rt.view) rt.highPqc
      rt.load sign = some vote)
    (inserted : restoreInserted x.timeout (fun v q l => built ids after member v q l signature) same = some t)
    (ctxHeight : after.height = core.height) (signer : member.toNat = me)
    (restart : ∀ k, C.members[me]? = some k → C.Honest k → DurableRead (H.events k) x) :
    Goal.Sound B D (.poolStep me pool (CompiledTimeoutPoolProgram.timeoutInsert pool t)) := by
  obtain ⟨⟨chk, frame, pOk, qOk, bytes, decoded⟩, tip, setting⟩ := rin
  obtain ⟨pooled, tv, tq, ts⟩ := restored_pooled held emitted inserted
  exact RestoredRecordRules.restoredStep decoded tip pool t held bridge ⟨tv, tq, ts.trans signer⟩
    (pooled.1.trans ((emitted_fields emitted).1.trans ctxHeight)) setting
    (restored_durable restart held tv tq (ts.trans signer))

end Sumeragi.TimeoutPoolLinks
