import Sumeragi.CompiledRestoreView

/-!
# The signing trace from a restored entry

`CompiledViewInvariant.fresh_follows` composes a compiled fresh height entry with the
view invariant and `follows`. This module is its counterpart for a node that restarts
inside a height (`restore_round`).

## For package `join`

* `restored_signer_follows`: `Signer.Follows (lost base d)` (the durable prefix of a
  pre-crash history that follows the signer rule).
* `restored_matches`: `Matches (lost base d) d (restoredSig R tv vote bt)` under
  `RestartSigning.entry`'s hypotheses `Summarises` and `Restored`, unchanged.
* `restored_view_inv`: `Inv ⟨restoredSig R tv vote bt, restoredView s old⟩`.
* `restored_follows`: every `VTrace` from that state at `cut = d` over `lost base d`
  extends it to a history that follows the signer rule, ends at the projection of the
  final state, contains every release (`released_seen`), keeps the durable prefix, and
  ends in a state satisfying `Inv`.
* `entered_restored_follows`: the same from the fully compiled restored entry
  (`restoredEntry`: `enter_height`'s operations, then `restore_round`'s, with the own
  Prepare from the compiled `record_vote` and the own Timeout from the compiled
  `build_timeout`). `Restored`, `reset`, the prior view, `oldRead` and `lockRead` are
  discharged; `Summarises` (unchanged; its `fence` field also follows from
  `CompiledRestoreView.fence_program`), `Reads`, `Images`, `agree`, `signs` and
  `entered` remain.

## Item 3: the calls `restore_round` makes after the restoration writes

In program order (`CompiledEnter.restoreRemainder`; the MIR translator checks the set:
`postFrame`, `postSteps`):

| call | covered by | premises at the call |
| --- | --- | --- |
| `record_vote(me, Prepare, …)` (`restart.rs:352`) | a restoration write (`sigWrite`), cached branch | all proved: `CompiledRestoreView.restore_vote`, `resent_call` |
| `want` (unsigned reservation, recorded lock, recorded proposal) | none needed | reaches no writer of the view or the signer state (translator, `postFrame`) |
| `signer_keys` | none needed | as `want` |
| `propose` (no recorded proposal) | `Seg.proposal`/`Seg.persist` (`Neutral`), or any `VStep` of a later handler | no premises on `proposal`/`persist` |
| `pool_insert` (own Prepare) | `VStep.learn` if a PrepareQC forms (`try_form_qc` → `on_qc(formed)`), then `Neutral.commit` (`try_commit`) | `learn.high`: the call-site read of `high_pqc` (first such step: `restored_learn_high`); `learn.route`: the constant formed route. `commit`'s `record`/`lock`/`fence` are call-site reads, `cast` is the compiled run |
| `timeout_insert` (rebuilt Timeout) | `VStep.timeout` at site `timeoutInsert`; `VStep.verifiedTc` if a TC forms | `timeout`: `reach` is the site guard, the rest are call-site reads (first such step: `restored_timeout_premises`). `verifiedTc`: `qcBound` and `finite` **not established** here (as in `CompiledViewInvariant`) |
| `try_commit` | `Neutral.commit` | call-site reads and the compiled run, as above |

All four steps start from states on a `VTrace` from the restored state, so `restored_follows`
covers them; `RestartSigning.order_restore` shows every restoration write precedes them.
-/

namespace Sumeragi.RestoredViewInvariant

open CompiledSigningProgram CompiledSigning CompiledSigningTrace CompiledViewInvariant RestartSigning
open CompiledRestoreView
open SigningRefinement (View)

/-! ## The three facts `join` needs -/

/-- The durable prefix of a history that follows the signer rule follows it. -/
theorem restored_signer_follows {base : Nat → Event} (initial : Signer.Follows base) (d : Nat) :
    Signer.Follows (lost base d) :=
  lost_follows initial d

/-- The restored signer state matches the durable prefix (`RestartSigning.entry`). -/
theorem restored_matches {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    {vote : Option OwnVote} {bt : Option (Nat × Option Nat)}
    (sum : Summarises base d R tv) (res : Restored R vote bt) :
    Matches (lost base d) d (restoredSig R tv vote bt) :=
  entry sum res

/-- The restored lock's view is at most the restored view. -/
theorem restored_view_inv {R : RecordImage} {s : CompiledEnter.RestoreSignals} {old : View}
    (agree : s.«matches» = true) (signs : s.signer = true) (oldRead : s.oldView = u64 old)
    (lockRead : s.lock = R.lock.map fun q => u64 q.view)
    (tv : Option View) (vote : Option OwnVote) (bt : Option (Nat × Option Nat)) :
    Inv ⟨restoredSig R tv vote bt, restoredView s old⟩ :=
  CompiledRestoreView.restored_inv agree signs oldRead lockRead tv vote bt

/-! ## Item 2: `restored_follows` -/

/-- **Restored entry, view invariant and `follows`, composed.** -/
theorem restored_follows {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    {vote : Option OwnVote} {bt : Option (Nat × Option Nat)} {s : CompiledEnter.RestoreSignals}
    {old : View} {h : Nat → Event} {n : Nat} {st : VState} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (sum : Summarises base d R tv) (res : Restored R vote bt)
    (agree : s.«matches» = true) (signs : s.signer = true) (oldRead : s.oldView = u64 old)
    (lockRead : s.lock = R.lock.map fun q => u64 q.view)
    (vt : VTrace (lost base d) d ⟨restoredSig R tv vote bt, restoredView s old⟩ h n st rel) :
    Signer.Follows h ∧ Signer.before h n = proj st.sig ∧
      (∀ x k, (x, k) ∈ rel → ∃ u ≤ k, h u = x) ∧ (∀ u < d, h u = base u) ∧ Inv st := by
  have inv₀ := restored_view_inv agree signs oldRead lockRead tv vote bt
  have run := follows' (restored_signer_follows initial d) (restored_matches sum res) inv₀ vt
  refine ⟨run.1, run.2.1, run.2.2.1, fun u lt => ?_, (project inv₀ vt).2⟩
  rw [run.2.2.2 u lt]
  simp [lost, lt]

/-- With persist-before-send, every pre-crash release (at its pre-crash index) and every
post-restart release is an event of the one history. -/
theorem restored_allReleased {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    {vote : Option OwnVote} {bt : Option (Nat × Option Nat)} {s : CompiledEnter.RestoreSignals}
    {old : View} {h : Nat → Event} {n : Nat} {st : VState} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (sum : Summarises base d R tv) (res : Restored R vote bt)
    (agree : s.«matches» = true) (signs : s.signer = true) (oldRead : s.oldView = u64 old)
    (lockRead : s.lock = R.lock.map fun q => u64 q.view)
    (vt : VTrace (lost base d) d ⟨restoredSig R tv vote bt, restoredView s old⟩ h n st rel)
    (rel₀ : List (Event × Nat)) (persistBeforeSend : ∀ x k, (x, k) ∈ rel₀ → k < d ∧ base k = x) :
    Signer.Follows h ∧ Inv st ∧ ∀ x k, (x, k) ∈ rel₀ ++ rel → ∃ t ≤ k, h t = x := by
  obtain ⟨fol, -, post, keep, inv⟩ := restored_follows initial sum res agree signs oldRead lockRead vt
  refine ⟨fol, inv, fun x k mem => ?_⟩
  rcases List.mem_append.mp mem with old | new
  · obtain ⟨lt, hb⟩ := persistBeforeSend x k old
    exact ⟨k, Nat.le_refl _, by rw [keep k lt, hb]⟩
  · exact post x k new

/-- The same from the compiled fold of `restore_round`'s operations, from the state
`enter_height` leaves (`reset`). -/
theorem compiled_restored_follows {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    {vote : Option OwnVote} {bt : Option (Nat × Option Nat)} {σ : Sig} {s : CompiledEnter.RestoreSignals}
    {old : View} {h : Nat → Event} {n : Nat} {st : VState} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (sum : Summarises base d R tv)
    (res : Restored R (if resent s then vote else none) bt)
    (agree : s.«matches» = true) (signs : s.signer = true) (reset : σ.mine = {})
    (oldRead : s.oldView = u64 old) (lockRead : s.lock = R.lock.map fun q => u64 q.view)
    (vt : VTrace (lost base d) d (restoredState R tv vote bt σ s old) h n st rel) :
    Signer.Follows h ∧ Signer.before h n = proj st.sig ∧
      (∀ x k, (x, k) ∈ rel → ∃ u ≤ k, h u = x) ∧ (∀ u < d, h u = base u) ∧ Inv st := by
  rw [restoredState_eq R tv vote bt σ s old agree signs reset] at vt
  exact restored_follows initial sum res agree signs oldRead lockRead vt

/-! ## The fully compiled restored entry -/

/-- The state after the compiled restored entry: `enter_height`'s operations on the restore
branch (`SigningTraceEntry.entered`, which resets `mine`; the view is zero by `entry_view`),
then `restore_round`'s operations, with the own Prepare `record_vote` returns
(`compiledVote`), the own Timeout the compiled `build_timeout` returns (`rebuilt`) and the
fence `timeout_view()` returns (`timeoutViewAfter`). -/
def restoredEntry (same topo conflict : Bool) (key : Option Nat) (other : Nat) (σ₀ : Sig)
    (call : RecordInput) (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) (R : RecordImage) (r : Rec)
    (s : CompiledEnter.RestoreSignals) : VState :=
  restoredState R (timeoutViewAfter r)
    (compiledVote call R (timeoutViewAfter r) ((rebuilt before after slot member sign r).map builtImage)
      (SigningTraceEntry.entered same topo false true conflict key other σ₀) s r)
    ((rebuilt before after slot member sign r).map builtImage)
    (SigningTraceEntry.entered same topo false true conflict key other σ₀) s 0

theorem restoredEntry_eq (same topo conflict : Bool) (key : Option Nat) (other : Nat) (σ₀ : Sig)
    (call : RecordInput) (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) {R : RecordImage} {r : Rec} {s : CompiledEnter.RestoreSignals}
    (reads : Reads r s) (agree : s.«matches» = true) (signs : s.signer = true) (entered : s.oldView = 0) :
    restoredEntry same topo conflict key other σ₀ call before after slot member sign R r s =
      ⟨restoredSig R (timeoutViewAfter r)
        (compiledVote call R (timeoutViewAfter r) ((rebuilt before after slot member sign r).map builtImage)
          (SigningTraceEntry.entered same topo false true conflict key other σ₀) s r)
        ((rebuilt before after slot member sign r).map builtImage),
       viewAfter 0 r⟩ := by
  unfold restoredEntry
  rw [restoredState_eq _ _ _ _ _ s 0 agree signs (entered_reset same topo false conflict key other σ₀),
    compiledVote_resent, restoredView_program reads agree signs (by rw [entered]; rfl)]

/-- `Inv` after the fully compiled restored entry. -/
theorem restoredEntry_inv (same topo conflict : Bool) (key : Option Nat) (other : Nat) (σ₀ : Sig)
    (call : RecordInput) (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) {R : RecordImage} {r : Rec} {s : CompiledEnter.RestoreSignals}
    (reads : Reads r s) (images : Images R r) (agree : s.«matches» = true) (signs : s.signer = true)
    (entered : s.oldView = 0) :
    Inv (restoredEntry same topo conflict key other σ₀ call before after slot member sign R r s) := by
  rw [restoredEntry_eq same topo conflict key other σ₀ call before after slot member sign reads agree signs
    entered]
  exact program_inv images.lock 0 _ _ _

/-- **The fully compiled restored entry, composed.** The remaining hypotheses: the pre-crash
history follows the signer rule (`initial`), the store's record summarises its durable
prefix (`sum`), the two programs read one record (`reads`, `images`), the record passes
`record_matches_tip` and the node has a signing key (`agree`, `signs`), and the guard reads
the view `enter_height` left (`entered`). -/
theorem entered_restored_follows {base : Nat → Event} {d : Nat} {R : RecordImage} {r : Rec}
    {s : CompiledEnter.RestoreSignals} (same topo conflict : Bool) (key : Option Nat) (other : Nat)
    (σ₀ : Sig) (call : RecordInput) (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) {h : Nat → Event} {n : Nat} {st : VState}
    {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (sum : Summarises base d R (timeoutViewAfter r))
    (reads : Reads r s) (images : Images R r) (agree : s.«matches» = true) (signs : s.signer = true)
    (entered : s.oldView = 0)
    (vt : VTrace (lost base d) d
      (restoredEntry same topo conflict key other σ₀ call before after slot member sign R r s) h n st rel) :
    Signer.Follows h ∧ Signer.before h n = proj st.sig ∧
      (∀ x k, (x, k) ∈ rel → ∃ u ≤ k, h u = x) ∧ (∀ u < d, h u = base u) ∧ Inv st := by
  have inv₀ := restoredEntry_inv same topo conflict key other σ₀ call before after slot member sign reads
    images agree signs entered
  rw [restoredEntry_eq same topo conflict key other σ₀ call before after slot member sign reads agree signs
    entered] at vt inv₀
  have res := compiled_restored call reads images (timeoutViewAfter r)
    (SigningTraceEntry.entered same topo false true conflict key other σ₀) before after slot member sign
  have run := follows' (restored_signer_follows initial d) (restored_matches sum res) inv₀ vt
  refine ⟨run.1, run.2.1, run.2.2.1, fun u lt => ?_, (project inv₀ vt).2⟩
  rw [run.2.2.2 u lt]
  simp [lost, lt]

/-! ## Item 3: premises of the first post-restoration steps -/

/-- The re-signed Prepare can be re-sent from the restored state (`Neutral.resendPrepare`). -/
theorem restored_resend {R : RecordImage} {tv : Option View} {vote : Option OwnVote}
    {bt : Option (Nat × Option Nat)} (v : OwnVote) (held : vote = some v) (view : View) :
    VStep ⟨restoredSig R tv vote bt, view⟩ [(.idle, [voteEvent v])] ⟨restoredSig R tv vote bt, view⟩ :=
  VStep.neutral (Neutral.resendPrepare _ v held)

/-- The rebuilt Timeout can be re-broadcast from the restored state (`Neutral.rebroadcast`). -/
theorem restored_rebroadcast {R : RecordImage} {tv : Option View} {vote : Option OwnVote}
    {bt : Option (Nat × Option Nat)} (p : Nat × Option Nat) (held : bt = some p) (view : View) :
    VStep ⟨restoredSig R tv vote bt, view⟩ [(.idle, [.timeout p.1 p.2])] ⟨restoredSig R tv vote bt, view⟩ :=
  VStep.neutral (Neutral.rebroadcast _ p held)

/-- `VStep.learn.high` for an `on_qc` that is the first `Sig`-changing step after the
restoration: the lock it reads is the record lock (`highAfter`). -/
theorem restored_learn_high {R : RecordImage} {r : Rec} (images : Images R r) (tv : Option View)
    (vote : Option OwnVote) (bt : Option (Nat × Option Nat)) (i : CompiledSigningTraceProgram.LockInput)
    (read : i.high = highAfter r) :
    i.high = (restoredSig R tv vote bt).high := by
  rw [read]; exact images.lock.symm

/-- The state premises of `VStep.timeout` for a `sign_timeout` that is the first
`Sig`-changing step after the restoration, from the call-site reads of `timeout_view`,
`safety`, `high_pqc` and the record's timeout reservation. -/
theorem restored_timeout_premises {R : RecordImage} {r : Rec} (images : Images R r)
    (vote : Option OwnVote) (bt : Option (Nat × Option Nat)) (i : TimeoutInput)
    (floorRead : i.floor = timeoutViewAfter r) (sourceRead : i.source = ⟨true, highAfter r⟩)
    (advancedRead : i.advanced = ⟨true, highAfter r⟩) (priorRead : i.prior = r.timeout) :
    i.floor = (restoredSig R (timeoutViewAfter r) vote bt).timeoutView ∧
      i.source = ⟨(restoredSig R (timeoutViewAfter r) vote bt).safety.isSome,
        (restoredSig R (timeoutViewAfter r) vote bt).high⟩ ∧
      i.advanced = ⟨(restoredSig R (timeoutViewAfter r) vote bt).safety.isSome,
        (restoredSig R (timeoutViewAfter r) vote bt).high⟩ ∧
      ∀ R', (restoredSig R (timeoutViewAfter r) vote bt).safety = some R' →
        i.prior.map reservedViews = R'.timeout := by
  refine ⟨floorRead, ?_, ?_, ?_⟩
  · rw [sourceRead]; simp [restoredSig, highAfter, images.lock]
  · rw [advancedRead]; simp [restoredSig, highAfter, images.lock]
  · intro R' hR
    simp only [restoredSig, Option.some.injEq] at hR
    subst hR
    rw [priorRead, images.timeout]

end Sumeragi.RestoredViewInvariant
