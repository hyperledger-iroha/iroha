import Sumeragi.CompiledRestoreViewProgram
import Sumeragi.RestartSigning
import Sumeragi.CompiledViewInvariant

/-!
# The view, the re-signed Prepare and the rebuilt Timeout after `restore_round`

`RestartSigning` reads `restore_round`'s generated operation list
(`CompiledEnter.restoreOps`) for the signer state (`sigWrite`, `restoredSig`).
`CompiledViewInvariant.follows'` also needs the view invariant `Inv` at the start
state. This module adds `Core.view` and closes three gaps of the restored entry.

* **View (item 1).** `viewWrite` reads the one `.write "view" "resumed"` of
  `restoreOps`. The generated program (`CompiledRestoreViewProgram`, from
  `restore_round`'s MIR) gives its meaning: `resumed` is `SafetyRecord::resume_view`
  of the moved record, and the write runs only under `resumed > Core.view`
  (`viewAfter`). `restoredView_program` shows both readings agree. Since
  `resumeView` takes the maximum over a list that contains the lock view
  (`lock_le_resumeView`), the restored lock never exceeds the restored view:
  `restored_inv` and `compiled_inv`. `Inv` holds for **every** record and every
  prior view; no record makes it fail.
* **The re-signed Prepare (item 3, `restart.rs:352`).** `state_at_vote`: at any
  occurrence of `.call "record_vote"` in `restoreOps`, the signer state is
  `atVote` (record installed, lock, fence and rebuilt Timeout written) and the
  view is the restored one. With the view `enter_height` leaves (zero,
  `entered_oldView`, `entry_view`), the call's `RecordInput` (`voteInput`: phase
  from the generated `votePhase`, value from `voteValue`, view `Core.view`, record
  `Core.safety`) has `safety = some R`, phase `prepare` and candidate the kept
  reservation: `restore_vote`. These are the three `R` hypotheses of
  `RestartSigning.resentVote`. `compiledVote_restored` then gives
  `Restored.vote` for the vote the call returns.
* **The rebuilt Timeout (item 4, `machine/timeout.rs:65`).** `rebuilt` applies the
  compiled `build_timeout` (`CompiledSigningProgram.buildTimeoutNormal`) to the
  generated arguments (`buildArgs`). `rebuilt_built` is `Restored.built`;
  `rebuilt_preimage` shows the signer request equals that of any original timeout
  with the recorded views, except possibly for the slot.

What the MIR translator `scripts/formal/sumeragi_restore_view_mir.py` checks, and
what remains a hypothesis, is listed in the program module and in
`reports/reentry.md`. Two hypotheses tie the two generated programs to one Rust
value: `Reads` (the `RestoreSignals` fields project the same moved record) and
`Images` (the `RecordImage` that `sigWrite` installs projects it too).
-/

namespace Sumeragi.CompiledRestoreView

open CompiledSigningProgram CompiledSigning CompiledSigningTrace CompiledViewInvariant RestartSigning
open SigningRefinement (View)

/-! ## `u64` and `View` -/

theorem toNat_u64 (v : View) : (u64 v).toNat = v.val := by
  unfold u64
  exact UInt64.toNat_ofNat_of_lt' v.isLt

theorem toView_u64 (v : View) : toView (u64 v) = v := Fin.ext (toNat_u64 v)

theorem u64_toView (x : UInt64) : u64 (toView x) = x := UInt64.toNat_inj.mp (toNat_u64 (toView x))

theorem toView_le {x : UInt64} {v : View} : v ≤ toView x ↔ u64 v ≤ x := by
  rw [UInt64.le_iff_toNat_le, toNat_u64]; exact Iff.rfl

private theorem le_foldl_max : ∀ (xs : List UInt64) (a : UInt64),
    a ≤ xs.foldl max a ∧ ∀ x ∈ xs, x ≤ xs.foldl max a
  | [], a => ⟨UInt64.le_refl a, by simp⟩
  | y :: ys, a => by
      obtain ⟨h1, h2⟩ := le_foldl_max ys (max a y)
      have ma : a ≤ max a y := by
        simp only [max]; split <;> simp_all [UInt64.le_iff_toNat_le] <;> omega
      have my : y ≤ max a y := by
        simp only [max]; split <;> simp_all [UInt64.le_iff_toNat_le] <;> omega
      refine ⟨UInt64.le_trans ma h1, fun x hx => ?_⟩
      simp only [List.foldl_cons]
      rcases List.mem_cons.mp hx with rfl | hx
      · exact UInt64.le_trans my h1
      · exact h2 x hx

/-- Every element is at most `max().unwrap_or(0)`. -/
theorem le_maxD (xs : List UInt64) (x : UInt64) (mem : x ∈ xs) : x ≤ xs.max?.getD 0 := by
  cases xs with
  | nil => cases mem
  | cons y ys =>
    simp only [List.max?, Option.getD_some]
    rcases List.mem_cons.mp mem with rfl | hx
    · exact (le_foldl_max ys x).1
    · exact (le_foldl_max ys y).2 x hx

/-- `SafetyRecord::resume_view` is at least the lock view (`CompiledEnter.resumeView`, the
compiled `resume_view`). -/
theorem lock_le_resumeView (proposal prepare timeout lock highTc : Option UInt64) (v : UInt64)
    (held : lock = some v) : v ≤ CompiledEnter.resumeView proposal prepare timeout lock highTc := by
  unfold CompiledEnter.resumeView
  apply le_maxD
  simp [held]

/-- The guarded write `if x > view { view = x }` never ends below `x`. -/
theorem le_raise (x : UInt64) (old v : View) (hv : u64 v ≤ x) :
    v ≤ (if decide (x > u64 old) then toView x else old) := by
  by_cases g : x > u64 old
  · simp only [g, decide_true, ite_true]; exact toView_le.mpr hv
  · simp only [g, decide_false, Bool.false_eq_true, ite_false]
    have : x ≤ u64 old := by
      rw [UInt64.le_iff_toNat_le]; simp only [gt_iff_lt, UInt64.lt_iff_toNat_lt] at g; omega
    have := UInt64.le_trans hv this
    rw [UInt64.le_iff_toNat_le, toNat_u64, toNat_u64] at this
    exact this

/-- From view zero the guarded write always ends at `x`. -/
theorem raise_zero (x : UInt64) : (if decide (x > u64 0) then toView x else 0) = toView x := by
  by_cases g : x > u64 0
  · simp [g]
  · simp only [g, decide_false, Bool.false_eq_true, ite_false]
    apply Fin.ext
    have z : (0 : View).val = 0 := rfl
    simp only [gt_iff_lt, UInt64.lt_iff_toNat_lt, toNat_u64, z] at g
    show (0 : View).val = x.toNat
    rw [z]; omega

/-! ## Item 1: the view after the restoration writes -/

abbrev Op := CompiledEnter.Op
abbrev Signals := CompiledEnter.RestoreSignals

/-- The operations that write `Core.view`. -/
def viewRelevant (op : Op) : Bool := op == .write "view" "resumed"

/-- The `Core.view` reading of `restore_round`'s compiled operations. The one view write
stores the resumed view (`CompiledEnter.resolved`, the compiled `resume_view`). -/
def viewWrite (s : Signals) (v : View) (op : Op) : View :=
  if op = .write "view" "resumed" then toView (CompiledEnter.resolved s) else v

/-- The operations that write `Sig` or `Core.view`. -/
def restoreRel (op : Op) : Bool := sigRelevant op || viewRelevant op

/-- `RestartSigning.sigWrite` and `viewWrite` together, on `VState`. -/
def restoreWrite (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) (s : Signals) (st : VState) (op : Op) : VState :=
  ⟨sigWrite R tv vote bt st.sig op, viewWrite s st.view op⟩

/-- `Core.view` after `restore_round`'s operations, from the view `old` at its call. -/
def restoredView (s : Signals) (old : View) : View :=
  (CompiledEnter.restoreOps s).foldl (viewWrite s) old

/-- The compiled restored state: signer state and view after `restore_round`'s operations. -/
def restoredState (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) (σ : Sig) (s : Signals) (old : View) : VState :=
  (CompiledEnter.restoreOps s).foldl (restoreWrite R tv vote bt s) ⟨σ, old⟩

/-- The view guard of `restore_round` (`CompiledEnter.restoreCheckpointWith`). -/
def raised (s : Signals) : Bool := decide (CompiledEnter.resolved s > s.oldView)

section
variable (R : RecordImage) (tv : Option View) (vote : Option OwnVote) (bt : Option (Nat × Option Nat))
  (s : Signals)

theorem fold_sig : ∀ (ops : List Op) (st : VState),
    (ops.foldl (restoreWrite R tv vote bt s) st).sig = ops.foldl (sigWrite R tv vote bt) st.sig
  | [], _ => rfl
  | _ :: ops, _ => fold_sig ops _

theorem fold_view : ∀ (ops : List Op) (st : VState),
    (ops.foldl (restoreWrite R tv vote bt s) st).view = ops.foldl (viewWrite s) st.view
  | [], _ => rfl
  | _ :: ops, _ => fold_view ops _

theorem restoreWrite_irrelevant (st : VState) (op : Op) (h : restoreRel op = false) :
    restoreWrite R tv vote bt s st op = st := by
  simp only [restoreRel, Bool.or_eq_false_iff] at h
  have hv : op ≠ .write "view" "resumed" := by
    intro e; simp [viewRelevant, e] at h
  simp [restoreWrite, sigWrite_irrelevant R tv vote bt st.sig op h.1, viewWrite, hv]

theorem foldl_restoreRel : ∀ (ops : List Op) (st : VState),
    ops.foldl (restoreWrite R tv vote bt s) st =
      (ops.filter restoreRel).foldl (restoreWrite R tv vote bt s) st
  | [], _ => rfl
  | op :: ops, st => by
      cases h : restoreRel op
      · simp [h, restoreWrite_irrelevant R tv vote bt s st op h, foldl_restoreRel ops]
      · simp [h, foldl_restoreRel ops]
end

theorem filter_rel_checkpoint (s : Signals) (agree : s.«matches» = true) (signs : s.signer = true)
    (tail : List Op) :
    (CompiledEnter.restoreCheckpointWith s tail).filter restoreRel =
      [.write "high_pqc" "record.lock", .write "timeout_view" "timeoutView"] ++
        (if raised s then [.write "view" "resumed"] else []) ++ tail.filter restoreRel := by
  unfold CompiledEnter.restoreCheckpointWith raised CompiledEnter.resolved
  by_cases g : CompiledEnter.resumeView s.proposal s.prepare s.timeout s.lock s.highTc > s.oldView <;>
    simp [agree, signs, g, restoreRel, sigRelevant, viewRelevant, apply_ite (List.filter restoreRel)]

theorem filter_rel_remainder (s : Signals) :
    (CompiledEnter.restoreRemainder s).filter restoreRel =
      [.write "safety" "some(record)", .write "mine.timeout" "builtTimeout"] ++
        (if resent s then [.call "record_vote"] else []) := by
  unfold CompiledEnter.restoreRemainder resent
  simp [restoreRel, sigRelevant, viewRelevant, List.filter_append, apply_ite (List.filter restoreRel)]
  by_cases h : s.signedPrepare = true <;> simp [h]

/-- The writes of `Sig` and `Core.view` in `restore_round`, in program order, on a normal
return past `record_matches_tip` with a signing key. The view write (when the guard holds)
lies between the `timeout_view` write and the `safety` store. -/
theorem filter_rel (s : Signals) (agree : s.«matches» = true) (signs : s.signer = true) :
    (CompiledEnter.restoreOps s).filter restoreRel =
      [.write "high_pqc" "record.lock", .write "timeout_view" "timeoutView"] ++
        (if raised s then [.write "view" "resumed"] else []) ++
        [.write "safety" "some(record)", .write "mine.timeout" "builtTimeout"] ++
        (if resent s then [.call "record_vote"] else []) := by
  rw [CompiledEnter.restoreOps, filter_rel_checkpoint s agree signs, filter_rel_remainder]
  simp

/-- The restored view is the resumed view when it is above the view at the call, and the
view at the call otherwise. -/
theorem restoredView_eq (s : Signals) (old : View) (agree : s.«matches» = true) (signs : s.signer = true) :
    restoredView s old = if raised s then toView (CompiledEnter.resolved s) else old := by
  have e := fold_view {} none none none s (CompiledEnter.restoreOps s) ⟨⟨none, none, none, {}⟩, old⟩
  rw [restoredView, ← e, foldl_restoreRel, filter_rel s agree signs]
  cases raised s <;> cases resent s <;> simp [restoreWrite, viewWrite]

theorem restoredState_sig (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) (σ : Sig) (s : Signals) (old : View) :
    (restoredState R tv vote bt σ s old).sig = (CompiledEnter.restoreOps s).foldl (sigWrite R tv vote bt) σ :=
  fold_sig R tv vote bt s _ _

theorem restoredState_view (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) (σ : Sig) (s : Signals) (old : View) :
    (restoredState R tv vote bt σ s old).view = restoredView s old :=
  fold_view R tv vote bt s _ _

/-- From the state `enter_height` leaves (`mine` reset), the compiled restored state is
`RestartSigning.restoredSig` with the restored view. -/
theorem restoredState_eq (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) (σ : Sig) (s : Signals) (old : View)
    (agree : s.«matches» = true) (signs : s.signer = true) (reset : σ.mine = {}) :
    restoredState R tv vote bt σ s old =
      ⟨restoredSig R tv (if resent s then vote else none) bt, restoredView s old⟩ := by
  rw [← restore_from_entry R tv vote bt σ s agree signs reset, ← restoredState_sig, ← restoredState_view]

/-- The restored lock's view is at most the restored view. `oldRead`: the guard reads the
view at the call (`CompiledEnter.readRestore`). `lockRead`: the lock view `resume_view`
reads is the view of the lock installed in `high_pqc`; both come from `record.lock`. -/
theorem lock_le_restoredView {R : RecordImage} {s : Signals} {old : View}
    (agree : s.«matches» = true) (signs : s.signer = true) (oldRead : s.oldView = u64 old)
    (lockRead : s.lock = R.lock.map fun q => u64 q.view) :
    ∀ q, R.lock = some q → q.view ≤ restoredView s old := by
  intro q hq
  have hv : u64 q.view ≤ CompiledEnter.resolved s :=
    lock_le_resumeView _ _ _ _ _ _ (by rw [lockRead, hq]; rfl)
  rw [restoredView_eq s old agree signs, raised, oldRead]
  exact le_raise _ old q.view hv

/-- **`Inv` after a restored entry**, for `RestartSigning`'s restored signer state. -/
theorem restored_inv {R : RecordImage} {s : Signals} {old : View}
    (agree : s.«matches» = true) (signs : s.signer = true) (oldRead : s.oldView = u64 old)
    (lockRead : s.lock = R.lock.map fun q => u64 q.view)
    (tv : Option View) (vote : Option OwnVote) (bt : Option (Nat × Option Nat)) :
    Inv ⟨restoredSig R tv vote bt, restoredView s old⟩ :=
  lock_le_restoredView agree signs oldRead lockRead

/-- **`Inv` after a restored entry**, for the compiled fold from any prior signer state. -/
theorem compiled_inv {R : RecordImage} {s : Signals} {old : View}
    (agree : s.«matches» = true) (signs : s.signer = true) (oldRead : s.oldView = u64 old)
    (lockRead : s.lock = R.lock.map fun q => u64 q.view)
    (tv : Option View) (vote : Option OwnVote) (bt : Option (Nat × Option Nat)) (σ : Sig) :
    Inv (restoredState R tv vote bt σ s old) := by
  intro q hq
  rw [restoredState_sig, restore_sig R tv vote bt σ s agree signs] at hq
  rw [restoredState_view]
  exact lock_le_restoredView agree signs oldRead lockRead q hq

/-! ## The generated program and the op-list reading agree -/

/-- `CompiledEnter`'s `RestoreSignals` project the record `r` that the generated program
reads (one Rust value, `restore_round`'s `record`). -/
structure Reads (r : Rec) (s : Signals) : Prop where
  proposal : s.proposal = r.proposal
  prepare : s.prepare = r.prepare.map (·.view)
  timeout : s.timeout = r.timeout.map fun t => u64 t.1
  lock : s.lock = r.lock.map fun q => u64 q.view
  highTc : s.highTc = r.highTc
  signed : s.signedPrepare = r.signature.isSome

/-- The signals read from `r`, other fields from `base`. -/
def signalsOf (r : Rec) (base : Signals) : Signals :=
  {base with proposal := r.proposal, prepare := r.prepare.map (·.view),
             timeout := r.timeout.map fun t => u64 t.1, lock := r.lock.map fun q => u64 q.view,
             highTc := r.highTc, signedPrepare := r.signature.isSome}

theorem reads_signalsOf (r : Rec) (base : Signals) : Reads r (signalsOf r base) :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- The `RecordImage` that `sigWrite` installs (`safety := some R`) projects `r`. -/
structure Images (R : RecordImage) (r : Rec) : Prop where
  prepare : R.prepare = r.prepare
  signature : R.signature = r.signature
  lock : R.lock = r.lock
  timeout : R.timeout = r.timeout.map reservedViews

/-- The image of `r` with the remaining fields given. -/
def imageOf (r : Rec) (highTc : Option Nat) (other : Nat) : RecordImage :=
  ⟨r.prepare, r.signature, r.lock, r.timeout.map reservedViews, highTc, other⟩

theorem images_imageOf (r : Rec) (highTc : Option Nat) (other : Nat) :
    Images (imageOf r highTc other) r := ⟨rfl, rfl, rfl, rfl⟩

theorem resolved_reads {r : Rec} {s : Signals} (reads : Reads r s) :
    CompiledEnter.resolved s = resumed r := by
  unfold CompiledEnter.resolved resumed
  rw [reads.proposal, reads.prepare, reads.timeout, reads.lock, reads.highTc]

theorem lockRead_of {R : RecordImage} {r : Rec} {s : Signals} (reads : Reads r s) (images : Images R r) :
    s.lock = R.lock.map fun q => u64 q.view := by
  rw [reads.lock, images.lock]

/-- The op-list reading of the view write is the MIR's: `viewAfter`. -/
theorem restoredView_program {r : Rec} {s : Signals} {old : View} (reads : Reads r s)
    (agree : s.«matches» = true) (signs : s.signer = true) (oldRead : s.oldView = u64 old) :
    restoredView s old = viewAfter old r := by
  rw [restoredView_eq s old agree signs, viewAfter, raised, resolved_reads reads, oldRead]

/-- The op-list reading of the `high_pqc` write is the MIR's: `highAfter`. -/
theorem high_program {R : RecordImage} {r : Rec} (images : Images R r) (tv : Option View)
    (vote : Option OwnVote) (bt : Option (Nat × Option Nat)) (σ : Sig) (s : Signals) (old : View)
    (agree : s.«matches» = true) (signs : s.signer = true) :
    (restoredState R tv vote bt σ s old).sig.high = highAfter r := by
  rw [restoredState_sig, restore_sig R tv vote bt σ s agree signs]
  exact images.lock

/-- With `tv` the MIR's `timeout_view` value, `Summarises.fence` holds. -/
theorem fence_program {R : RecordImage} {r : Rec} (images : Images R r) :
    R.timeout.map Prod.fst = (timeoutViewAfter r).map Fin.val := by
  rw [images.timeout, timeoutViewAfter]
  cases r.timeout <;> rfl

/-- `Inv` stated on the generated program alone. -/
theorem program_inv {R : RecordImage} {r : Rec} (lock : R.lock = r.lock) (old : View)
    (tv : Option View) (vote : Option OwnVote) (bt : Option (Nat × Option Nat)) :
    Inv ⟨restoredSig R tv vote bt, viewAfter old r⟩ := by
  intro q hq
  change R.lock = some q at hq
  exact le_raise _ old q.view (lock_le_resumeView _ _ _ _ _ _ (by rw [← lock, hq]; rfl))

/-! ## The view at the call -/

/-- From view zero the restored view is the resumed view. -/
theorem viewAfter_entered (r : Rec) : viewAfter 0 r = toView (resumed r) := raise_zero _

/-- The compiled height entry calls `restore_round` on a receiver at view zero
(`CompiledEnter.receiver_restored`), so the guard reads zero. -/
theorem entered_oldView (i : CompiledEnter.Inputs) (c : AppliedNotice.Config) (t : UInt64) {α : Type}
    (env : CompiledEnter.Recovery α) (record : CompiledEnter.Record) :
    (CompiledEnter.readRestore i c t env record
      (CommitteeHandoff.receiver (CompiledEnter.handoffBase i c t) i.prior.tip t 0 c i.context)).oldView = 0 :=
  rfl

/-- The `Core.view` reading of `enter_height`'s compiled operations. -/
def entryView (v : View) : Op → View
  | .write "view" "0" => 0
  | _ => v

/-- `enter_height` writes view zero before `restore_round` (`CompiledEnter.entryOps`). -/
theorem entry_view (same topo : Bool) (v : View) :
    (CompiledEnter.entryOps same topo false true).foldl entryView v = 0 := by
  cases same <;> cases topo <;> rfl

/-- `enter_height` resets `mine` before `restore_round`: the `reset` premise of
`restoredState_eq` and `RestartSigning.restore_from_entry`. -/
theorem entered_reset (same topo halted conflict : Bool) (key : Option Nat) (other : Nat) (σ : Sig) :
    (SigningTraceEntry.entered same topo halted true conflict key other σ).mine = {} := by
  cases same <;> cases topo <;> cases halted <;> rfl

/-! ## Item 3: the re-signed Prepare at `restart.rs:352` -/

/-- The restoration writes before the `record_vote` call. -/
def writesBeforeVote (s : Signals) : List Op :=
  [.write "high_pqc" "record.lock", .write "timeout_view" "timeoutView"] ++
    (if raised s then [.write "view" "resumed"] else []) ++
    [.write "safety" "some(record)", .write "mine.timeout" "builtTimeout"]

theorem filter_rel' (s : Signals) (agree : s.«matches» = true) (signs : s.signer = true) :
    (CompiledEnter.restoreOps s).filter restoreRel =
      writesBeforeVote s ++ (if resent s then [.call "record_vote"] else []) := by
  rw [filter_rel s agree signs, writesBeforeVote]

theorem prefix_last {α : Type} {x : α} :
    ∀ {P M L : List α}, P ++ x :: M = L ++ [x] → x ∉ L → P = L ∧ M = []
  | [], _, [], h, _ => by simp at h; exact ⟨rfl, h⟩
  | [], _, y :: _, h, n => by
      simp only [List.nil_append, List.cons_append, List.cons.injEq] at h
      exact absurd (h.1 ▸ List.mem_cons_self) n
  | _ :: _, _, [], h, _ => by simp at h
  | _ :: _, _, y :: _, h, n => by
      simp only [List.cons_append, List.cons.injEq] at h
      obtain ⟨rfl, h⟩ := h
      have := prefix_last h (fun m => n (List.mem_cons_of_mem _ m))
      exact ⟨by rw [this.1], this.2⟩

/-- The signer state at the `record_vote` call. -/
def atVote (R : RecordImage) (tv : Option View) (bt : Option (Nat × Option Nat)) (σ : Sig) : Sig :=
  {σ with high := R.lock, timeoutView := tv, safety := some R, mine := {σ.mine with timeout := bt}}

/-- **The state at the call.** At every occurrence of `.call "record_vote"` in the compiled
operations, the call is on the `resent` branch, every restoration write before it has run
(`safety = some R` in particular) and the view is the restored one. -/
theorem state_at_vote (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) (σ : Sig) (s : Signals) (old : View)
    (agree : s.«matches» = true) (signs : s.signer = true) {A B : List Op}
    (split : CompiledEnter.restoreOps s = A ++ .call "record_vote" :: B) :
    resent s = true ∧
      A.foldl (restoreWrite R tv vote bt s) ⟨σ, old⟩ =
        ⟨atVote R tv bt σ, if raised s then toView (CompiledEnter.resolved s) else old⟩ := by
  have hf := congrArg (List.filter restoreRel) split
  rw [filter_rel' s agree signs, List.filter_append, List.filter_cons] at hf
  have rv : restoreRel (.call "record_vote") = true := by simp [restoreRel, sigRelevant]
  simp only [rv, ite_true] at hf
  have notin : CompiledEnter.Op.call "record_vote" ∉ writesBeforeVote s := by
    unfold writesBeforeVote; cases raised s <;> simp
  cases hr : resent s
  · exfalso
    simp only [hr, Bool.false_eq_true, ite_false, List.append_nil] at hf
    have mem : CompiledEnter.Op.call "record_vote" ∈
        A.filter restoreRel ++ .call "record_vote" :: B.filter restoreRel := by simp
    rw [← hf] at mem
    exact notin mem
  · simp only [hr, ite_true] at hf
    have pre := prefix_last hf.symm notin
    refine ⟨rfl, ?_⟩
    rw [foldl_restoreRel, pre.1, writesBeforeVote]
    cases raised s <;> simp [restoreWrite, sigWrite, viewWrite, atVote]

/-- The `RecordInput` of `record_vote(me, VoteKind::Prepare, (v.block_hash, v.result))`:
phase and value from the call's arguments (generated `votePhase`, `voteValue`); the
candidate view, the record and the lock are the `Core.view`, `Core.safety` and
`Core.high_pqc` that `record_vote` reads (`machine/votes.rs:365`). -/
def voteInput (base : RecordInput) (σ : Sig) (view : View) (v : PrepareReservation.Vote) : RecordInput :=
  {base with data := {base.data with phase := votePhase, candidate := ⟨u64 view, voteValue v⟩},
             safety := σ.safety, high := σ.high}

theorem resent_reads {r : Rec} {s : Signals} (reads : Reads r s) (h : resent s = true) :
    ∃ c sig, r.prepare = some c ∧ c.view = resumed r ∧ r.signature = some sig ∧
      prepareKept r = some c := by
  unfold resent at h
  rw [reads.prepare, reads.signed] at h
  have hv : CompiledEnter.resumeView s.proposal s.prepare s.timeout s.lock s.highTc = resumed r :=
    resolved_reads reads
  rw [reads.prepare] at hv
  rw [hv] at h
  cases hp : r.prepare with
  | none => simp [hp] at h
  | some c =>
    cases hs : r.signature with
    | none => simp [hs] at h
    | some sig =>
      simp [hp, hs] at h
      exact ⟨c, sig, rfl, h, rfl, by simp [prepareKept, hp, h]⟩

/-- From view zero, the view at the call is the resumed view in both guard cases. -/
theorem view_at_vote (s : Signals) (entered : s.oldView = 0) :
    (if raised s then toView (CompiledEnter.resolved s) else 0) = toView (CompiledEnter.resolved s) := by
  rw [raised, entered]
  exact raise_zero _

theorem candidate_at (s : Signals) (c : PrepareReservation.Vote) (base : RecordInput) (σ : Sig)
    (hc : c.view = CompiledEnter.resolved s) :
    (voteInput base σ (toView (CompiledEnter.resolved s)) c).data.candidate = c := by
  simp only [voteInput, u64_toView, ← hc, voteValue]

/-- **The three `R` hypotheses of `RestartSigning.resentVote` at `restart.rs:352`**, from the
compiled call: `safety` (the record is installed before the call), `phase` (the call's
`VoteKind::Prepare`) and `candidate` (the call's value and the restored view). `entered`:
`restore_round` runs at view zero (`entered_oldView`, `entry_view`). Without it the view
could stay above the resumed view, `record_vote` would miss the cached branch and could
sign afresh. -/
theorem restore_vote {R : RecordImage} {tv : Option View} {vote : Option OwnVote}
    {bt : Option (Nat × Option Nat)} {σ : Sig} {s : Signals} {r : Rec} (base : RecordInput)
    (reads : Reads r s) (images : Images R r) (agree : s.«matches» = true) (signs : s.signer = true)
    (entered : s.oldView = 0) {A B : List Op}
    (split : CompiledEnter.restoreOps s = A ++ .call "record_vote" :: B) :
    ∃ c sig, prepareKept r = some c ∧ R.prepare = some c ∧ R.signature = some sig ∧
      (voteInput base (A.foldl (restoreWrite R tv vote bt s) ⟨σ, 0⟩).sig
          (A.foldl (restoreWrite R tv vote bt s) ⟨σ, 0⟩).view c).safety = some R ∧
      (voteInput base (A.foldl (restoreWrite R tv vote bt s) ⟨σ, 0⟩).sig
          (A.foldl (restoreWrite R tv vote bt s) ⟨σ, 0⟩).view c).data.phase = .prepare ∧
      (voteInput base (A.foldl (restoreWrite R tv vote bt s) ⟨σ, 0⟩).sig
          (A.foldl (restoreWrite R tv vote bt s) ⟨σ, 0⟩).view c).data.candidate = c := by
  obtain ⟨hr, hst⟩ := state_at_vote R tv vote bt σ s 0 agree signs split
  obtain ⟨c, sig, hc, hv, hs, hk⟩ := resent_reads reads hr
  refine ⟨c, sig, hk, by rw [images.prepare, hc], by rw [images.signature, hs], ?_, rfl, ?_⟩
  · rw [hst]; rfl
  · rw [hst, view_at_vote s entered]
    exact candidate_at s c base _ (by rw [hv, resolved_reads reads])

/-- The own Prepare `restore_round` holds after the call: `record_vote`'s result on the
`resent` branch, none otherwise. -/
def compiledVote (base : RecordInput) (R : RecordImage) (tv : Option View) (bt : Option (Nat × Option Nat))
    (σ : Sig) (s : Signals) (r : Rec) : Option OwnVote :=
  if resent s then
    (prepareKept r).bind fun c =>
      (recordVote (voteInput base (atVote R tv bt σ) (toView (CompiledEnter.resolved s)) c)).vote
  else none

/-- `compiledVote` is the result of the `record_vote` call at its position in the compiled
operations. -/
theorem compiledVote_at_call {R : RecordImage} {tv : Option View} {vote : Option OwnVote}
    {bt : Option (Nat × Option Nat)} {σ : Sig} {s : Signals} {r : Rec} (base : RecordInput)
    (agree : s.«matches» = true) (signs : s.signer = true) (entered : s.oldView = 0) {A B : List Op}
    (split : CompiledEnter.restoreOps s = A ++ .call "record_vote" :: B) :
    resent s = true ∧ ∃ st : VState, A.foldl (restoreWrite R tv vote bt s) ⟨σ, 0⟩ = st ∧
      st = ⟨atVote R tv bt σ, toView (CompiledEnter.resolved s)⟩ ∧
      compiledVote base R tv bt σ s r =
        (prepareKept r).bind fun c => (recordVote (voteInput base st.sig st.view c)).vote := by
  obtain ⟨hr, hst⟩ := state_at_vote R tv vote bt σ s 0 agree signs split
  rw [view_at_vote s entered] at hst
  refine ⟨hr, _, hst, rfl, ?_⟩
  simp only [compiledVote, hr, ite_true]

/-- On the `resent` branch the call takes `record_vote`'s cached branch
(`RestartSigning.resentVote` with its three `R` hypotheses discharged): no write, no
persist, the recorded signature, the recorded reservation's event. -/
theorem resent_call {R : RecordImage} {tv : Option View} {bt : Option (Nat × Option Nat)} {σ : Sig}
    {s : Signals} {r : Rec} (base : RecordInput) (reads : Reads r s) (images : Images R r)
    (hr : resent s = true) :
    ∃ c sig, prepareKept r = some c ∧ R.prepare = some c ∧ R.signature = some sig ∧
      recordVote (voteInput base (atVote R tv bt σ) (toView (CompiledEnter.resolved s)) c) =
        ⟨some R, [], some ⟨(voteInput base (atVote R tv bt σ) (toView (CompiledEnter.resolved s)) c).data,
          base.memberIndex, sig⟩⟩ ∧
      voteEvent ⟨(voteInput base (atVote R tv bt σ) (toView (CompiledEnter.resolved s)) c).data,
          base.memberIndex, sig⟩ = .prepare c.view.toNat c.value := by
  obtain ⟨c, sig, hc, hv, hs, hk⟩ := resent_reads reads hr
  have held : R.prepare = some c := by rw [images.prepare, hc]
  have signed : R.signature = some sig := by rw [images.signature, hs]
  have := resentVote (voteInput base (atVote R tv bt σ) (toView (CompiledEnter.resolved s)) c) R c sig
    rfl held signed rfl (candidate_at s c base _ (by rw [hv, resolved_reads reads]))
  exact ⟨c, sig, hk, held, signed, this⟩

/-- `Restored.vote` for the compiled vote. -/
theorem compiledVote_restored {R : RecordImage} {tv : Option View} {bt : Option (Nat × Option Nat)}
    {σ : Sig} {s : Signals} {r : Rec} (base : RecordInput) (reads : Reads r s) (images : Images R r) :
    ∀ v, compiledVote base R tv bt σ s r = some v →
      ∃ c, R.prepare = some c ∧ voteEvent v = .prepare c.view.toNat c.value := by
  intro v hv
  unfold compiledVote at hv
  cases hr : resent s with
  | false => simp [hr] at hv
  | true =>
    obtain ⟨c, sig, hk, held, -, call, ev⟩ := resent_call (tv := tv) (bt := bt) (σ := σ) base reads images hr
    simp only [hr, ite_true, hk, Option.bind_some, call] at hv
    cases hv
    exact ⟨c, held, ev⟩

theorem compiledVote_resent (base : RecordInput) (R : RecordImage) (tv : Option View)
    (bt : Option (Nat × Option Nat)) (σ : Sig) (s : Signals) (r : Rec) :
    (if resent s then compiledVote base R tv bt σ s r else none) = compiledVote base R tv bt σ s r := by
  unfold compiledVote; cases resent s <;> rfl

/-! ## Item 4: the rebuilt Timeout (`Core::build_timeout`, `machine/timeout.rs:65`) -/

/-- `record.timeout.clone().and_then(|t| self.build_timeout(me, t.view, t.high_pqc, t.load))` with
the compiled `build_timeout`. `before` and `after` are the `Core` fields read before and after
`Core::sign`. -/
def rebuilt (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32)
    (sign : TimeoutSignerArgs → Option Nat) (r : Rec) : Option (BuiltTimeoutVote CommitSelection.Candidate) :=
  builtTimeout r fun w q l => buildTimeoutNormal CommitSelection.Candidate.view before after slot member w q l sign

/-- A built timeout as `MineImage.timeout` stores it. -/
def builtImage (b : BuiltTimeoutVote CommitSelection.Candidate) : Nat × Option Nat :=
  (b.view.val, b.highPqc.map fun q => q.view.val)

/-- A rebuilt timeout carries the recorded view, certificate and load and is signed over the
request for them. -/
theorem rebuilt_some {before after : TimeoutBuildContext} {slot : Nat} {member : UInt32}
    {sign : TimeoutSignerArgs → Option Nat} {r : Rec} {b : BuiltTimeoutVote CommitSelection.Candidate}
    (h : rebuilt before after slot member sign r = some b) :
    ∃ t, r.timeout = some t ∧ b.view = t.1 ∧ b.highPqc = t.2 ∧ b.memberIndex = member ∧
      b.instanceId = after.instanceId ∧ b.epoch = after.epoch ∧ b.height = after.height ∧
      b.load = r.timeoutLoad ∧
      sign (buildTimeoutRequest CommitSelection.Candidate.view before slot t.1 t.2 r.timeoutLoad) =
        some b.signature := by
  unfold rebuilt builtTimeout at h
  cases ht : r.timeout with
  | none => simp [ht] at h
  | some t =>
    simp only [ht, Option.bind_some, buildArgs, buildTimeout_result] at h
    cases hs : sign (buildTimeoutRequest CommitSelection.Candidate.view before slot t.1 t.2 r.timeoutLoad) with
    | none =>
      rw [show buildTimeoutRequest CommitSelection.Candidate.view before slot t.1 t.2 r.timeoutLoad =
        ⟨slot, .timeout, before.height, t.1, ⟨before.instanceId, before.epoch, before.height, t.1,
          t.2.map CommitSelection.Candidate.view, r.timeoutLoad⟩⟩ from rfl] at hs
      simp [hs] at h
    | some sig =>
      rw [show buildTimeoutRequest CommitSelection.Candidate.view before slot t.1 t.2 r.timeoutLoad =
        ⟨slot, .timeout, before.height, t.1, ⟨before.instanceId, before.epoch, before.height, t.1,
          t.2.map CommitSelection.Candidate.view, r.timeoutLoad⟩⟩ from rfl] at hs
      simp only [hs, Option.map_some, Option.some.injEq] at h
      subst h
      exact ⟨t, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, hs⟩

/-- **`Restored.built`**: the rebuilt timeout has the recorded `(view, high_pqc)`. -/
theorem rebuilt_built {R : RecordImage} {r : Rec} (images : Images R r) (before after : TimeoutBuildContext)
    (slot : Nat) (member : UInt32) (sign : TimeoutSignerArgs → Option Nat) :
    ∀ p, (rebuilt before after slot member sign r).map builtImage = some p → R.timeout = some p := by
  intro p hp
  cases hb : rebuilt before after slot member sign r with
  | none => simp [hb] at hp
  | some b =>
    simp only [hb, Option.map_some, Option.some.injEq] at hp
    subst hp
    obtain ⟨t, ht, hv, hq, -⟩ := rebuilt_some hb
    rw [images.timeout, ht]
    simp [builtImage, reservedViews, hv, hq]

/-- The timeout preimage depends only on the views and the load (`tmo_preimage` takes `hq`, the
carried certificate's view). -/
theorem same_request (ctx : TimeoutBuildContext) (slot₀ slot : Nat) (load : List UInt8) {w₀ w : View}
    {c₀ c : Option CommitSelection.Candidate} (views : reservedViews (w₀, c₀) = reservedViews (w, c)) :
    buildTimeoutRequest CommitSelection.Candidate.view ctx slot₀ w₀ c₀ load =
      {buildTimeoutRequest CommitSelection.Candidate.view ctx slot w c load with slot := slot₀} := by
  simp only [reservedViews, Prod.mk.injEq] at views
  obtain ⟨hw, hc⟩ := views
  have hw' : w₀ = w := Fin.ext hw
  have hc' : c₀.map CommitSelection.Candidate.view = c.map CommitSelection.Candidate.view := by
    cases c₀ <;> cases c <;> simp_all [Fin.ext_iff]
  simp [buildTimeoutRequest, hw', hc']

/-- **Same preimage arguments.** Any original timeout `(w₀, c₀)` whose views the record
holds, signed with the recorded load (`sign_timeout` records the load it signs,
`CompiledSigningProgram.timeoutLoad`), was requested with the same kind, height, view and
preimage arguments as the rebuilt one, under the same `Core` context; only the key slot may
differ. The rebuilt signature is the signer's answer to that request. -/
theorem rebuilt_preimage {R : RecordImage} {r : Rec} (images : Images R r) {before after : TimeoutBuildContext}
    {slot : Nat} {member : UInt32} {sign : TimeoutSignerArgs → Option Nat}
    {b : BuiltTimeoutVote CommitSelection.Candidate} (h : rebuilt before after slot member sign r = some b)
    {w₀ : View} {c₀ : Option CommitSelection.Candidate} (original : R.timeout = some (reservedViews (w₀, c₀)))
    (slot₀ : Nat) :
    buildTimeoutRequest CommitSelection.Candidate.view before slot₀ w₀ c₀ r.timeoutLoad =
        {buildTimeoutRequest CommitSelection.Candidate.view before slot b.view b.highPqc b.load
          with slot := slot₀} ∧
      sign (buildTimeoutRequest CommitSelection.Candidate.view before slot b.view b.highPqc b.load) =
        some b.signature := by
  obtain ⟨t, ht, hv, hq, -, -, -, -, hl, hs⟩ := rebuilt_some h
  rw [images.timeout, ht] at original
  simp only [Option.map_some, Option.some.injEq] at original
  rw [hv, hq, hl]
  exact ⟨same_request before slot₀ slot r.timeoutLoad (by rw [← original]), hs⟩

/-- The rebuilt timeout's event is the one its image names. -/
theorem rebuilt_event (b : BuiltTimeoutVote CommitSelection.Candidate) :
    timeoutEvent b.view b.highPqc = .timeout (builtImage b).1 (builtImage b).2 := rfl

/-- **`Restored` from the compiled calls**: the own Prepare is `record_vote`'s result and the
own Timeout the compiled `build_timeout`'s. -/
theorem compiled_restored {R : RecordImage} {r : Rec} {s : Signals} (base : RecordInput)
    (reads : Reads r s) (images : Images R r) (tv : Option View) (σ : Sig)
    (before after : TimeoutBuildContext) (slot : Nat) (member : UInt32) (sign : TimeoutSignerArgs → Option Nat) :
    Restored R
      (compiledVote base R tv ((rebuilt before after slot member sign r).map builtImage) σ s r)
      ((rebuilt before after slot member sign r).map builtImage) :=
  ⟨compiledVote_restored base reads images, rebuilt_built images before after slot member sign⟩

end Sumeragi.CompiledRestoreView
