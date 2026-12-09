import Sumeragi.CompiledTimeoutLinkProgram
import Sumeragi.CompiledTimeoutPool
import Sumeragi.CompiledViewInvariant
import Sumeragi.RestoredViewInvariant

/-! # The timeout pool's value links, before the evidence

The part of the type links of the timeout pool steps that does not mention
`CompiledRules.Ev`, so that `CompiledRules` can import it and state `Ev.poolOwn`,
`Ev.recordedOwn` and `Ev.poolRestored` over compiled results and positions
(`TimeoutPoolLinks` derives the positions from the run and builds the evidence).

* **The value flow** (`CompiledTimeoutLinkProgram`, generated from the reducer MIR):
  `sign_timeout(w)`'s reservation `ownReserved`, carried QC `ownCarried` and record write
  `ownRecorded`; `build_timeout`'s vote on the pool's carrier `buildVote` (`built`); the vote
  `timeout_insert` receives, `ownInserted` (own) and `restoreInserted` (restored).
* **`selected`** is `ownCarried_selected`; the reservation's view is `ownReserved_view`.
* **`asPooled`** (`AsPooled`) is `own_pooled` and `restored_pooled`.
* **`lockView`** is `TimeoutAtV.lockView`: at a `sign_timeout(w)` call of a state of a
  `VTrace` from an `Inv` state, whose raw lock projects to the input's cell ([obs]), the lock's
  view is at most `w`.
* **`durable`** is `restored_durable`: the durable prefix the restart read (`DurableRead`)
  summarises the history, and its record image's timeout is the record's.
* **The soundness cases**: `own_step` is the `PoolStep.own` of the own insertion and
  `own_recorded` the `RecordCarried` of the reservation `sign_timeout` writes, from the
  soundness of the lock and of the earlier reservation; they are the cases of `Ev.sound` for the
  constructors stated over this module. -/
namespace Sumeragi.CompiledTimeoutLink

open CompiledSigningProgram CompiledSigning CompiledSigningTraceProgram CompiledSigningTrace
open CompiledViewInvariant CompiledViewInvariantProgram
open CompiledTimeoutLinkProgram CompiledTimeoutPool CompiledTimeoutPoolProgram
open CompiledJustify (Digests QcSound)
open VerifierContracts (QcSetting TcSetting)
open CompiledVerifierProgram (Qc)
open CompiledFormTcProgram (TimeoutVote)
open CompiledRecordCheck (SafetyRecord RecordedTimeout)
open CompiledVerifier (toQC)
open CompiledRestoreView (Rec toView timeoutViewAfter)
open SigningRefinement (View)

variable {C : Committee} {H : History C}

/-! ## 1. Carriers -/

/-- The trace program's candidate of a raw QC (`CompiledRules.candOf ∘ toQC`, definitionally). -/
def lockCand (q : Qc) : CommitSelection.Candidate := ⟨(toQC q).fields.view.toFin, (toQC q).fields.value⟩

/-- A recorded timeout as the pair the evidence carries (`Goal.recorded`). -/
def pairOf (t : RecordedTimeout) : UInt64 × Option Qc := (t.view, t.highPqc)

/-- A recorded timeout as the trace program's reservation (`CompiledRestoreView.Rec.timeout`,
`TimeoutInput.prior`): its view and the candidate of its QC. -/
def reservationOf (t : RecordedTimeout) : View × Option CommitSelection.Candidate :=
  (t.view.toFin, t.highPqc.map lockCand)

/-- A recorded timeout as the record image's reservation (`RecordImage.timeout`). -/
def recordedViews (t : RecordedTimeout) : Nat × Option Nat :=
  (t.view.toNat, t.highPqc.map fun q => q.fields.view.toNat)

/-- `asPooled` of `Ev.poolOwn`/`Ev.poolRestored`: the pooled vote has the built vote's height,
view, QC and member index. -/
def AsPooled (t : TimeoutVote) (vote : BuiltTimeoutVote Qc) : Prop :=
  t.height = vote.height ∧ t.view.toNat = vote.view.val ∧ t.highPqc = vote.highPqc ∧
    t.signer = vote.memberIndex.toNat

/-- The identity fields `build_timeout` writes (`Core.instance`, `cfg.epoch.id`), which the
signing program's `BuiltTimeoutVote` carries as opaque numbers. -/
structure PoolIds where
  instanceId : VotePreimage.Hash32
  epoch : UInt64
  epochContext : VotePreimage.Hash32

/-- `build_timeout(me, w, carried, load)` on the pool's carrier, with the signing program's
context read after `sign` (`after.height`) and member index. `signature` is the
`Core::sign(..)?` result ([obs]). -/
def built (ids : PoolIds) (after : TimeoutBuildContext) (member : UInt32) (w : UInt64)
    (carried : Option Qc) (load : List UInt8) (signature : Option Nat) : Option TimeoutVote :=
  buildVote ids.instanceId ids.epoch ids.epochContext after.height member w carried load signature

theorem built_some {ids : PoolIds} {after : TimeoutBuildContext} {member : UInt32} {w : UInt64}
    {carried : Option Qc} {load : List UInt8} {signature : Option Nat} {t : TimeoutVote}
    (h : built ids after member w carried load signature = some t) :
    t.height = after.height ∧ t.view = w ∧ t.highPqc = carried ∧ t.signer = member.toNat ∧ t.load = load := by
  unfold built buildVote at h
  cases signature with
  | none => cases h
  | some sig =>
    cases h
    exact ⟨rfl, rfl, rfl, rfl, rfl⟩

/-- The signing program's `build_timeout` result carries the context height read after
signing, the requested view and certificate, and the member index (as `CompiledRules.built_fields`,
which this module cannot import). -/
theorem emitted_fields {before after : TimeoutBuildContext} {slot : Nat} {member : UInt32} {w : View}
    {carried : Option Qc} {load : List UInt8} {sign : TimeoutSignerArgs → Option Nat}
    {vote : BuiltTimeoutVote Qc}
    (emitted : buildTimeoutNormal qcView before after slot member w carried load sign = some vote) :
    vote.height = after.height ∧ vote.view = w ∧ vote.highPqc = carried ∧ vote.memberIndex = member ∧
      vote.load = load := by
  unfold buildTimeoutNormal at emitted
  split at emitted
  · cases emitted
  · cases emitted
    exact ⟨rfl, rfl, rfl, rfl, rfl⟩

/-! ## 2. The own step: `selected`, the reservation's view, `asPooled` -/

/-- **`selected`**: the compiled carried QC is the reservation's QC, else the lock. -/
theorem ownCarried_selected (reserved : Option RecordedTimeout) (lock : Option Qc) :
    ownCarried reserved lock = ((reserved.map pairOf).map Prod.snd).getD lock := by
  cases reserved with
  | none => cases lock <;> rfl
  | some r =>
    obtain ⟨v, q⟩ := r
    cases q <;> rfl

/-- **The reservation's view** is the timeout's (`reservedView`). -/
theorem ownReserved_view {safety : Option SafetyRecord} {w : UInt64} {r : UInt64 × Option Qc}
    (h : (ownReserved safety w).map pairOf = some r) : r.1 = w := by
  unfold ownReserved at h
  cases hb : safety.bind (·.timeout) with
  | none => rw [hb] at h; cases h
  | some t =>
    rw [hb] at h
    by_cases e : t.view = w
    · have hf : (some t).filter (fun t => decide (t.view = w)) = some t := by simp [Option.filter, e]
      rw [hf] at h
      cases h
      exact e
    · have hf : (some t).filter (fun t => decide (t.view = w)) = none := by simp [Option.filter, e]
      rw [hf] at h
      cases h

theorem ownInserted_some {built : Option TimeoutVote} {t : TimeoutVote} (h : ownInserted built = some t) :
    built = some t := by
  unfold ownInserted at h
  cases built with
  | none => cases h
  | some b => exact h

/-- **`asPooled` of the own step**: the vote `sign_timeout` hands to `timeout_insert` and the
signing program's `build_timeout` result for the same call. -/
theorem own_pooled {ids : PoolIds} {ctx : TimeoutBuildContext} {slot : Nat} {member : UInt32}
    {w : UInt64} {carried : Option Qc} {load : List UInt8} {sign : TimeoutSignerArgs → Option Nat}
    {vote : BuiltTimeoutVote Qc} {signature : Option Nat} {t : TimeoutVote}
    (emitted : buildTimeoutNormal qcView ctx ctx slot member (toView w) carried load sign = some vote)
    (inserted : ownInserted (built ids ctx member w carried load signature) = some t) :
    AsPooled t vote ∧ t.view = w := by
  obtain ⟨vh, vv, vq, vm, -⟩ := emitted_fields emitted
  obtain ⟨th, tv, tq, ts, -⟩ := built_some (ownInserted_some inserted)
  refine ⟨⟨th.trans vh.symm, ?_, tq.trans vq.symm, ts.trans (by rw [vm])⟩, tv⟩
  rw [vv, tv]
  rfl

/-- The premises of `own_pooled` are satisfiable for every compiled `build_timeout` result:
when the observed signature is the signing program's, the vote is inserted. -/
theorem own_inserted_of_emitted {ids : PoolIds} {ctx : TimeoutBuildContext} {slot : Nat}
    {member : UInt32} {w : UInt64} {carried : Option Qc} {load : List UInt8}
    {sign : TimeoutSignerArgs → Option Nat} {vote : BuiltTimeoutVote Qc}
    (emitted : buildTimeoutNormal qcView ctx ctx slot member (toView w) carried load sign = some vote) :
    ownInserted (built ids ctx member w
        (carried) load (sign (buildTimeoutRequest qcView ctx slot (toView w) carried load))) =
      some { instanceId := ids.instanceId, epoch := ids.epoch, epochContext := ids.epochContext,
             height := ctx.height, view := w, highPqc := carried, signer := member.toNat,
             sig := vote.signature, load := load } := by
  unfold buildTimeoutNormal at emitted
  split at emitted
  · cases emitted
  · rename_i sig hs
    cases emitted
    simp only [built, buildVote, hs, ownInserted]

/-- **The recorded load is the signed load (§6.7).** The reservation `sign_timeout(w)` writes and
the vote it builds carry the one load `ownLoad`: on a retry (`ownReserved` is `Some r`) it is
`r.load`, so a retried timeout re-signs exactly the reserved `(hq, load)`. -/
theorem own_load_recorded {ids : PoolIds} {ctx : TimeoutBuildContext} {member : UInt32} {w : UInt64}
    {safety : Option SafetyRecord} {lock : Option Qc} {current : List UInt8} {signature : Option Nat}
    {t : TimeoutVote}
    (inserted : ownInserted (built ids ctx member w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current) signature) = some t) :
    t.load = (ownRecorded w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current)).load ∧
      ∀ r, ownReserved safety w = some r → t.load = r.load := by
  obtain ⟨-, -, -, -, tl⟩ := built_some (ownInserted_some inserted)
  refine ⟨tl, fun r hr => ?_⟩
  rw [hr] at tl
  exact tl

/-! ## 3. The position without evidence and `lockView` -/

/-- Every state of a `VTrace` from a state satisfying the view invariant satisfies it (as
`CompiledRules.vtrace_inv`, which this module cannot import). -/
theorem vtrace_view_inv {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat}
    {s : VState} {rel : List (Event × Nat)} (tr : VTrace base cut s₀ h n s rel) (inv₀ : Inv s₀) : Inv s := by
  induction tr with
  | start => exact inv₀
  | step _ st ih => exact (VStep.chain_inv ih st).2

/-- **The position of one `sign_timeout(w)` call whose `map_or_else` read the raw lock `lock`,
without evidence**: a state `s` of a `VTrace` (which does not mention `Ev`) from a state
satisfying `Inv`, `EStep.timeout`'s `reach`, `source` and `advanced` at `s` for the call's site,
argument and input `i`, and two [obs] equalities that identify the compiled call with the
modelled one: its argument is the site's (`arg`), and the raw lock projects to the input's cell
at the read (`lockRead`). `TimeoutPoolLinks.TimeoutAt.toV` derives it from the run's position. -/
inductive TimeoutAtV (lock : Option Qc) (w : UInt64) : Prop where
  | intro {base : Nat → Event} {cut : Nat} {s₀ : VState} {h : Nat → Event} {n : Nat} {s : VState}
      {rel : List (Event × Nat)} (inv₀ : Inv s₀) (run : VTrace base cut s₀ h n s rel)
      (site : TimeoutSite) (x : View) (i : TimeoutInput)
      (reach : siteReach site s.view x = true)
      (source : i.source = ⟨s.sig.safety.isSome, s.sig.high⟩)
      (advanced : i.advanced = ⟨s.sig.safety.isSome, s.sig.high⟩)
      (arg : toView w = siteArg site s.view x)
      (lockRead : (timeoutCellAt i (toView w)).high = lock.map lockCand)

/-- **`lockView`**: at a `sign_timeout(w)` call of a trace state with the view invariant, the raw
lock's view is at most `w` (`vtrace_view_inv`, then `site_ge`). -/
theorem TimeoutAtV.lockView {lock : Option Qc} {w : UInt64} (pos : TimeoutAtV lock w) :
    ∀ qc, lock = some qc → qc.fields.view ≤ w := by
  cases pos with
  | @intro _ _ _ _ _ s _ inv₀ run site x i reach source advanced arg lockRead =>
  have inv := vtrace_view_inv run inv₀
  have high : s.sig.high = lock.map lockCand := by
    rw [← lockRead]
    unfold timeoutCellAt
    split
    · rw [advanced]
    · rw [source]
  intro qc held
  have le := Fin.le_trans (inv (lockCand qc) (by rw [high, held]; rfl)) (site_ge site s.view x reach)
  rw [← arg] at le
  have le' : qc.fields.view.toNat ≤ w.toNat := le
  exact UInt64.le_iff_toNat_le.mpr le'

/-! ## 4. The restored step: `asPooled` and `durable` -/

/-- **`asPooled` of the restored step**: the vote `restore_round` hands to `timeout_insert` and
the signing program's `build_timeout` result for the record's timeout. -/
theorem restored_pooled {ids : PoolIds} {before after : TimeoutBuildContext} {slot : Nat}
    {member : UInt32} {sign : TimeoutSignerArgs → Option Nat} {vote : BuiltTimeoutVote Qc}
    {signature : Option Nat} {same : Bool} {x : SafetyRecord} {rt : RecordedTimeout} {t : TimeoutVote}
    (held : x.timeout = some rt)
    (emitted : buildTimeoutNormal qcView before after slot member (toView rt.view) rt.highPqc rt.load sign =
      some vote)
    (inserted : restoreInserted x.timeout (fun v q l => built ids after member v q l signature) same = some t) :
    AsPooled t vote ∧ t.view = rt.view ∧ t.highPqc = rt.highPqc ∧ t.signer = member.toNat := by
  obtain ⟨vh, vv, vq, vm, -⟩ := emitted_fields emitted
  have hb : built ids after member rt.view rt.highPqc rt.load signature = some t := by
    unfold restoreInserted at inserted
    rw [held, Option.bind_some] at inserted
    dsimp only at inserted
    cases hb : built ids after member rt.view rt.highPqc rt.load signature with
    | none => rw [hb] at inserted; cases inserted
    | some u =>
      rw [hb] at inserted
      cases same
      · cases inserted
      · cases inserted
        rfl
  obtain ⟨th, tv, tq, ts, -⟩ := built_some hb
  refine ⟨⟨th.trans vh.symm, ?_, tq.trans vq.symm, ts.trans (by rw [vm])⟩, tv, tq, ts⟩
  rw [vv, tv]
  rfl

/-- `Signer.before` reads only the prefix (as `CompiledRules.before_agree`, which this module
cannot import). -/
theorem signer_before_agree {g h : Nat → Event} {N : Nat} (agree : ∀ t < N, h t = g t) :
    ∀ t, t ≤ N → Signer.before h t = Signer.before g t
  | 0, _ => rfl
  | t + 1, le => by
    simp only [Signer.before]
    rw [signer_before_agree agree t (by omega), agree t (by omega)]

/-- `Summarises` reads only the prefix below `d`. -/
theorem summarises_agree {raw g : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    (agree : ∀ t < d, g t = raw t) (sum : RestartSigning.Summarises raw d R tv) :
    RestartSigning.Summarises g d R tv where
  record := sum.record.trans (signer_before_agree (fun t lt => (agree t lt).symm) d (Nat.le_refl d))
  fence := sum.fence
  prepared c hc := by
    obtain ⟨t, lt, ev⟩ := sum.prepared c hc
    exact ⟨t, lt, (agree t lt).trans ev⟩
  timedOut p hp := by
    obtain ⟨t, lt, ev⟩ := sum.timedOut p hp
    exact ⟨t, lt, (agree t lt).trans ev⟩

/-- **The durable prefix the restart read, without evidence**: the store's record image `R`
summarises a stream `raw` below `d` with the fence of the restore program's record `r`, `R`
is `r`'s image, the history `g` agrees with `raw` below `d`, and [obs] `r` read the timeout of
the raw record `x` (`record`; definitional for `EntryCases.recOf x`). It does not mention `Ev`;
`TimeoutPoolLinks.RestartRead.toDurable` derives it from the run's position. -/
inductive DurableRead (g : Nat → Event) (x : SafetyRecord) : Prop where
  | intro (raw : Nat → Event) (d : Nat) (R : RecordImage) (r : Rec)
      (sum : RestartSigning.Summarises raw d R (timeoutViewAfter r)) (images : CompiledRestoreView.Images R r)
      (agree : ∀ t < d, g t = raw t) (record : r.timeout = x.timeout.map reservationOf)

/-- **The durable summary of the history**: the store's record image summarises `g` below the
cut, and its timeout is the raw record's. -/
theorem DurableRead.durable {g : Nat → Event} {x : SafetyRecord} (dr : DurableRead g x) :
    ∃ d R tv, RestartSigning.Summarises g d R tv ∧ R.timeout = x.timeout.map recordedViews := by
  obtain ⟨raw, d, R, r, sum, images, agree, record⟩ := dr
  refine ⟨d, R, _, summarises_agree agree sum, ?_⟩
  rw [images.timeout, record]
  cases x.timeout with
  | none => rfl
  | some t =>
    simp only [Option.map_some, reservedViews, reservationOf, recordedViews, Option.map_map, Function.comp_def]
    rfl

/-- **`durable` of the restored step**: if the honest key at the pooled vote's signer index
read the record whose timeout the vote rebuilds, the vote's event is in the durable prefix of
its history. -/
theorem restored_durable {me : Nat} {x : SafetyRecord} {rt : RecordedTimeout} {t : TimeoutVote}
    (restart : ∀ k, C.members[me]? = some k → C.Honest k → DurableRead (H.events k) x)
    (held : x.timeout = some rt) (view : t.view = rt.view) (high : t.highPqc = rt.highPqc)
    (signer : t.signer = me) : RestoredDurable C H t := by
  intro k mem honest
  rw [signer] at mem
  obtain ⟨d, R, tv, sum, timeout⟩ := (restart k mem honest).durable
  refine ⟨d, R, tv, none, sum, ⟨fun _ h => (by cases h), fun p hp => ?_⟩⟩
  rw [timeout, held, ← Option.some.inj hp]
  simp only [Option.map_some, recordedViews, CompiledFormTcProgram.hq, view, high, Option.map_map,
    Function.comp_def]

/-! ## 5. The soundness cases -/

/-- **The own insertion is a `PoolStep.own`**, from the compiled call, the position, and the
soundness of the lock (`Goal.lock`'s statement) and of the earlier reservation (`Goal.recorded`'s):
the case of `Ev.sound` for `Ev.poolOwn` stated over this module. -/
theorem own_step {S : QcSetting C H} {T : TcSetting C H S} {D : Digests H} {verify : CompiledFormTcProgram.Verify}
    {vreached : Nat → List UInt8 → Nat → Prop} {me : Nat} (pool : Pool) (t : TimeoutVote) (w : UInt64)
    (safety : Option SafetyRecord) (lock : Option Qc) (ids : PoolIds) (signature : Option Nat)
    (ctx : TimeoutBuildContext) (slot : Nat) (member : UInt32) (sign : TimeoutSignerArgs → Option Nat)
    (vote : BuiltTimeoutVote Qc) {current : List UInt8}
    (emitted : buildTimeoutNormal qcView ctx ctx slot member (toView w) (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current) sign = some vote)
    (inserted : ownInserted (built ids ctx member w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current) signature) = some t)
    (ctxHeight : ctx.height = T.height) (signer : member.toNat = me)
    (logged : ∀ k, C.members[me]? = some k → C.Honest k → ∀ (a : TimeoutSignerArgs) sig, sign a = some sig →
      ∃ s, T.tlog k s = some (a.view.val, a.message.hq.map Fin.val))
    (pos : TimeoutAtV lock w)
    (lockSound : ∀ qc, lock = some qc → QcSound H (toQC qc) ∧ qc.fields.kind = .prepare)
    (reservedSound : ∀ r, (ownReserved safety w).map pairOf = some r → RecordCarried H r) :
    PoolStep S T D verify vreached me pool (timeoutInsert pool t) := by
  obtain ⟨pooled, tv⟩ := own_pooled emitted inserted
  exact .own pool t ctx slot member (toView w) lock ((ownReserved safety w).map pairOf)
    (ownCarried (ownReserved safety w) lock) sign vote emitted (ownCarried_selected _ _) pooled ctxHeight signer
    logged (fun qc h => ⟨(lockSound qc h).2, tv ▸ pos.lockView qc h, (lockSound qc h).1⟩)
    (fun r h => ⟨tv ▸ ownReserved_view h, reservedSound r h⟩)

/-- **The reservation `sign_timeout(w)` writes carries a sound Prepare QC not above `w`**: the
case of `Ev.sound` for `Ev.recordedOwn` stated over this module. -/
theorem own_recorded (w : UInt64) (safety : Option SafetyRecord) (lock : Option Qc) (pos : TimeoutAtV lock w)
    (lockSound : ∀ qc, lock = some qc → QcSound H (toQC qc) ∧ qc.fields.kind = .prepare)
    (reservedSound : ∀ r, (ownReserved safety w).map pairOf = some r → RecordCarried H r)
    (current : List UInt8) :
    RecordCarried H (pairOf (ownRecorded w (ownCarried (ownReserved safety w) lock)
      (ownLoad (ownReserved safety w) current))) := by
  intro qc carried
  show CarriedSound H w qc
  change ownCarried (ownReserved safety w) lock = some qc at carried
  rw [ownCarried_selected] at carried
  cases hr : ownReserved safety w with
  | none =>
    rw [hr] at carried
    exact ⟨(lockSound qc carried).2, pos.lockView qc carried, (lockSound qc carried).1⟩
  | some t =>
    rw [hr] at carried
    have view : t.view = w := ownReserved_view (r := pairOf t) (by rw [hr]; rfl)
    have sound := reservedSound (pairOf t) (by rw [hr]; rfl) qc carried
    rw [← view]
    exact sound

end Sumeragi.CompiledTimeoutLink
