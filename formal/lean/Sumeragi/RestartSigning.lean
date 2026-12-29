import Sumeragi.CompiledSigningTrace
import Sumeragi.CompiledRestore
import Sumeragi.CompiledEnterProgram
import Sumeragi.Durability
import Sumeragi.Recovery
import Sumeragi.RouteOrigin
import Sumeragi.HonestSafety
import Sumeragi.CompiledFormation

/-! Honest signing across a crash.

A restarted node rebuilds its signing state from the last acknowledged safety
record. `restoredSig` is that state after `restore_round`'s restoration writes
(`CompiledEnter.restoreOps`): `safety ← some record`, `high_pqc ← record.lock`,
`timeout_view ← record.timeout_view()`, `mine.timeout ← build_timeout(record.timeout)`
and, only for a signed reservation of the resumed view, `mine.prepare ←
record_vote(Prepare)` through its cached branch. `restore_from_entry` derives
this from the generated op list, and `order_restore` shows that every
restoration write precedes the first call that can change it again
(`propose`, the own-pool inserts, `try_commit`).

Its `Signer` projection (`CompiledSigningTrace.proj`) reads three fields: the
lock from `high_pqc`, the Prepare floor from the reservation in `safety`, the
vote floor from `timeout_view`. `entry` shows that this state matches the
pre-crash stream cut at the durable prefix `d` (`lost base d`), so
`CompiledSigningTrace.follows` applies to every post-restart trace
(`crossCrash`). Matching the raw stream fails exactly on `Matches.record`
when a volatile reservation followed the last durable record
(`raw_entry_fails`); persist-before-send is what makes dropping that suffix
sound (`DriverInterface.persistBeforeSend`). -/
namespace Sumeragi.RestartSigning
open CompiledSigningProgram CompiledSigning CompiledSigningTrace
open SigningRefinement (View)

/-! ## Item 2: the signing state after `restore_round` -/

/-- The signer projection of a durable record and the restored timeout fence. -/
def recProj (R : RecordImage) (tv : Option View) : Signer.Record :=
  ⟨CommitSelection.lockOf R.lock, Signer.rank (R.prepare.map (·.view.toNat)), Signer.rank (tv.map Fin.val)⟩

/-- `Sig` after the restoration writes; `enter_height` reset `mine` before. -/
def restoredSig (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) : Sig :=
  ⟨some R, tv, R.lock, ⟨vote, none, bt⟩⟩

theorem restored_proj (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) : proj (restoredSig R tv vote bt) = recProj R tv := rfl

/-- The `Sig` reading of `restore_round`'s compiled operations
(`CompiledEnter.restoreOps`): the five restoration writes. Every other
operation leaves `Sig` unchanged here; the calls that can change `Sig` after
the restoration (`sigBoundary`) are steps of the post-restart trace. -/
def sigWrite (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) (σ : Sig) (op : CompiledEnter.Op) : Sig :=
  if op = .write "high_pqc" "record.lock" then {σ with high := R.lock}
  else if op = .write "timeout_view" "timeoutView" then {σ with timeoutView := tv}
  else if op = .write "safety" "some(record)" then {σ with safety := some R}
  else if op = .write "mine.timeout" "builtTimeout" then {σ with mine := {σ.mine with timeout := bt}}
  else if op = .call "record_vote" then {σ with mine := {σ.mine with prepare := vote}}
  else σ

/-- The operations `sigWrite` interprets. -/
def sigRelevant (op : CompiledEnter.Op) : Bool :=
  op == .write "high_pqc" "record.lock" || op == .write "timeout_view" "timeoutView" ||
    op == .write "safety" "some(record)" || op == .write "mine.timeout" "builtTimeout" ||
    op == .call "record_vote"

/-- The calls of `restore_round` after which `Sig` can change through an
ordinary signing or certificate path: `propose`, the own-pool inserts (which
may form a certificate) and `try_commit`. -/
def sigBoundary (op : CompiledEnter.Op) : Bool :=
  op == .call "propose" || op == .call "pool_insert" || op == .call "timeout_insert" ||
    op == .call "try_commit"

def sigOrdered (op : CompiledEnter.Op) : Bool := sigRelevant op || sigBoundary op

theorem sigWrite_irrelevant (R tv vote bt σ) (op : CompiledEnter.Op) (h : sigRelevant op = false) :
    sigWrite R tv vote bt σ op = σ := by
  simp only [sigRelevant, Bool.or_eq_false_iff, beq_eq_false_iff_ne, ne_eq] at h
  simp [sigWrite, h]

theorem foldl_relevant (R tv vote bt) :
    ∀ (ops : List CompiledEnter.Op) (σ : Sig),
      ops.foldl (sigWrite R tv vote bt) σ = (ops.filter sigRelevant).foldl (sigWrite R tv vote bt) σ
  | [], _ => rfl
  | op :: ops, σ => by
      cases h : sigRelevant op
      · simp [h, sigWrite_irrelevant R tv vote bt σ op h, foldl_relevant R tv vote bt ops]
      · simp [h, foldl_relevant R tv vote bt ops]

/-- The `record_vote(Prepare)` branch of `restore_round`: a reservation of the
resumed view whose signature the record holds. -/
def resent (r : CompiledEnter.RestoreSignals) : Bool :=
  (r.prepare.isSome &&
      decide (r.prepare.getD 0 = CompiledEnter.resumeView r.proposal r.prepare r.timeout r.lock r.highTc)) &&
    r.signedPrepare

theorem filter_checkpoint (r : CompiledEnter.RestoreSignals) (agree : r.«matches» = true)
    (signs : r.signer = true) (tail : List CompiledEnter.Op) :
    (CompiledEnter.restoreCheckpointWith r tail).filter sigRelevant =
      [.write "high_pqc" "record.lock", .write "timeout_view" "timeoutView"] ++ tail.filter sigRelevant := by
  unfold CompiledEnter.restoreCheckpointWith
  simp [agree, signs, sigRelevant, apply_ite (List.filter sigRelevant)]

theorem filter_remainder (r : CompiledEnter.RestoreSignals) :
    (CompiledEnter.restoreRemainder r).filter sigRelevant =
      [.write "safety" "some(record)", .write "mine.timeout" "builtTimeout"] ++
        (if resent r then [.call "record_vote"] else []) := by
  unfold CompiledEnter.restoreRemainder resent
  simp [sigRelevant, List.filter_append, apply_ite (List.filter sigRelevant)]
  by_cases h : r.signedPrepare = true <;> simp [h]

/-- The restoration writes of the compiled `restore_round`, in program order,
on a normal return past `record_matches_tip` with a signing key. -/
theorem filter_restore (r : CompiledEnter.RestoreSignals) (agree : r.«matches» = true)
    (signs : r.signer = true) :
    (CompiledEnter.restoreOps r).filter sigRelevant =
      [.write "high_pqc" "record.lock", .write "timeout_view" "timeoutView",
       .write "safety" "some(record)", .write "mine.timeout" "builtTimeout"] ++
        (if resent r then [.call "record_vote"] else []) := by
  rw [CompiledEnter.restoreOps, filter_checkpoint r agree signs, filter_remainder]
  simp

theorem ordered_checkpoint (r : CompiledEnter.RestoreSignals) (agree : r.«matches» = true)
    (signs : r.signer = true) (tail : List CompiledEnter.Op) :
    (CompiledEnter.restoreCheckpointWith r tail).filter sigOrdered =
      [.write "high_pqc" "record.lock", .write "timeout_view" "timeoutView"] ++ tail.filter sigOrdered := by
  unfold CompiledEnter.restoreCheckpointWith
  simp [agree, signs, sigOrdered, sigRelevant, sigBoundary, apply_ite (List.filter sigOrdered)]

theorem boundary_checkpoint (r : CompiledEnter.RestoreSignals) (agree : r.«matches» = true)
    (signs : r.signer = true) (tail : List CompiledEnter.Op) :
    (CompiledEnter.restoreCheckpointWith r tail).filter sigBoundary = tail.filter sigBoundary := by
  unfold CompiledEnter.restoreCheckpointWith
  simp [agree, signs, sigBoundary, apply_ite (List.filter sigBoundary)]

theorem order_remainder (r : CompiledEnter.RestoreSignals) :
    (CompiledEnter.restoreRemainder r).filter sigOrdered =
      (CompiledEnter.restoreRemainder r).filter sigRelevant ++
        (CompiledEnter.restoreRemainder r).filter sigBoundary := by
  unfold CompiledEnter.restoreRemainder
  simp [sigOrdered, sigRelevant, sigBoundary, List.filter_append, apply_ite (List.filter sigOrdered),
    apply_ite (List.filter sigRelevant), apply_ite (List.filter sigBoundary)]

/-- Every restoration write precedes every call that can change `Sig`
afterwards: the restored state is complete before the first post-restart
signing or certificate step of `restore_round`. -/
theorem order_restore (r : CompiledEnter.RestoreSignals) (agree : r.«matches» = true)
    (signs : r.signer = true) :
    (CompiledEnter.restoreOps r).filter sigOrdered =
      (CompiledEnter.restoreOps r).filter sigRelevant ++ (CompiledEnter.restoreOps r).filter sigBoundary := by
  rw [CompiledEnter.restoreOps, ordered_checkpoint r agree signs, order_remainder,
    filter_checkpoint r agree signs, boundary_checkpoint r agree signs]
  simp

/-- Item 2 over the compiled op list: the restoration writes set `safety` to the
record, the live lock to the record lock, `timeout_view` to the record's, the
own Timeout to the rebuilt one, and the own Prepare to `record_vote`'s result
exactly on the `resent` branch. -/
theorem restore_sig (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) (σ : Sig) (r : CompiledEnter.RestoreSignals)
    (agree : r.«matches» = true) (signs : r.signer = true) :
    (CompiledEnter.restoreOps r).foldl (sigWrite R tv vote bt) σ =
      {σ with high := R.lock, timeoutView := tv, safety := some R,
              mine := {σ.mine with timeout := bt, prepare := if resent r then vote else σ.mine.prepare}} := by
  rw [foldl_relevant, filter_restore r agree signs]
  cases h : resent r <;> simp [sigWrite] <;> rfl

/-- From the state `enter_height` leaves (`mine ← Mine::default()`), the
restoration writes produce `restoredSig`. -/
theorem restore_from_entry (R : RecordImage) (tv : Option View) (vote : Option OwnVote)
    (bt : Option (Nat × Option Nat)) (σ : Sig) (r : CompiledEnter.RestoreSignals)
    (agree : r.«matches» = true) (signs : r.signer = true) (reset : σ.mine = {}) :
    (CompiledEnter.restoreOps r).foldl (sigWrite R tv vote bt) σ =
      restoredSig R tv (if resent r then vote else none) bt := by
  rw [restore_sig R tv vote bt σ r agree signs]
  obtain ⟨s, t, hi, m⟩ := σ
  change m = {} at reset
  subst reset
  cases resent r <;> rfl

/-- A record that fails `record_matches_tip` halts `restore_round` before any
write: the compiled operations are the check and the halt. -/
theorem inconsistent_halts (r : CompiledEnter.RestoreSignals) (h : r.«matches» = false) :
    CompiledEnter.restoreOps r = [.call "record_matches_tip", .call "halt_inconsistent"] := by
  unfold CompiledEnter.restoreOps CompiledEnter.restoreCheckpointWith
  simp [h]

/-- The stream `es` as a history. -/
def stream (es : List Event) (i : Nat) : Event := es[i]?.getD .idle

theorem before_stream (es : List Event) :
    ∀ n, n ≤ es.length → Signer.before (stream es) n = (es.take n).foldl Signer.update {}
  | 0, _ => rfl
  | n + 1, h => by
      rw [Signer.before, before_stream es n (by omega), List.take_add_one, List.foldl_append,
        List.getElem?_eq_getElem (by omega : n < es.length)]
      simp [stream, List.getElem?_eq_getElem (by omega : n < es.length)]

/-- Connection to `Durability`: if the durable events pass
`Durability.checkSigningPrefix` and the record summarises them, the stream
follows the signer rule and the restored Core's abstract record is the fold of
`Signer.update` over exactly those events. -/
theorem fromChecked (es : List Event) (ok : Durability.checkSigningPrefix {} es = true)
    (R : RecordImage) (tv : Option View) (vote : Option OwnVote) (bt : Option (Nat × Option Nat))
    (summary : recProj R tv = es.foldl Signer.update {}) :
    Signer.Follows (stream es) ∧
      proj (restoredSig R tv vote bt) = Signer.before (stream es) es.length := by
  refine ⟨?_, ?_⟩
  · have := Durability.checkedPrefixFollows es ok
    exact this
  · rw [restored_proj, before_stream es es.length (Nat.le_refl _), List.take_length, summary]

/-! ## Item 3: every signature after restart is admissible -/

/-- The pre-crash stream with the volatile suffix from `d` on erased. -/
def lost (base : Nat → Event) (d t : Nat) : Event := if t < d then base t else .idle

theorem before_lost (base : Nat → Event) (d : Nat) :
    ∀ t, t ≤ d → Signer.before (lost base d) t = Signer.before base t
  | 0, _ => rfl
  | t + 1, h => by
      simp [Signer.before, before_lost base d t (by omega), lost, show t < d by omega]

theorem lost_follows {base : Nat → Event} (initial : Signer.Follows base) (d : Nat) :
    Signer.Follows (lost base d) := by
  intro t
  by_cases h : t < d
  · rw [before_lost base d t (Nat.le_of_lt h)]
    simpa [lost, h] using initial t
  · simp [lost, h, Signer.Allowed]

/-- The durable record `R` (with restored fence `tv`) summarises the prefix of
length `d`: its projection is the abstract record there and its reservations are
events of that prefix. This is what the store acknowledged (`DriverInterface`). -/
structure Summarises (base : Nat → Event) (d : Nat) (R : RecordImage) (tv : Option View) : Prop where
  record : recProj R tv = Signer.before base d
  fence : R.timeout.map Prod.fst = tv.map Fin.val
  prepared : ∀ c, R.prepare = some c → ∃ t < d, base t = .prepare c.view.toNat c.value
  timedOut : ∀ p, R.timeout = some p → ∃ t < d, base t = .timeout p.1 p.2

/-- The own messages `restore_round` rebuilds come from the record. -/
structure Restored (R : RecordImage) (vote : Option OwnVote) (bt : Option (Nat × Option Nat)) : Prop where
  vote : ∀ v, vote = some v → ∃ c, R.prepare = some c ∧ voteEvent v = .prepare c.view.toNat c.value
  built : ∀ p, bt = some p → R.timeout = some p

theorem cacheMatches_self (c : PrepareReservation.Vote) : cacheMatches c c = true := by
  simp [cacheMatches]

/-- The re-sent recorded Prepare (`restart.rs:352`): with the record installed
and its reservation signed, `record_vote(Prepare)` for the reservation takes the
cached branch. It writes nothing, persists nothing, and returns the recorded
signature for the recorded vote: the same event, not a new one. -/
theorem resentVote (i : RecordInput) (R : RecordImage) (c : PrepareReservation.Vote) (s : Nat)
    (safety : i.safety = some R) (held : R.prepare = some c) (signed : R.signature = some s)
    (phase : i.data.phase = .prepare) (candidate : i.data.candidate = c) :
    recordVote i = ⟨some R, [], some ⟨i.data, i.memberIndex, s⟩⟩ ∧
      voteEvent ⟨i.data, i.memberIndex, s⟩ = .prepare c.view.toNat c.value := by
  have hr : retained i = some s := by
    simp [retained, safety, held, candidate, cacheMatches_self, signed, guard]
  refine ⟨?_, ?_⟩
  · simp [recordVote, hr, phase, safety]
  · simp [voteEvent, phase, candidate]

/-- The restored state matches the durable cut of the pre-crash stream. -/
theorem entry {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    {vote : Option OwnVote} {bt : Option (Nat × Option Nat)}
    (sum : Summarises base d R tv) (res : Restored R vote bt) :
    Matches (lost base d) d (restoredSig R tv vote bt) := by
  have seen : ∀ x, (∃ t < d, base t = x) → Seen (lost base d) d x := by
    rintro x ⟨t, lt, ht⟩
    exact ⟨t, lt, by simp [lost, lt, ht]⟩
  refine ⟨?_, ⟨?_, ?_, ?_, ?_, ?_, ?_⟩⟩
  · rw [restored_proj, sum.record, before_lost base d d (Nat.le_refl _)]
  · intro r hr
    simp [restoredSig] at hr
    subst hr
    exact sum.fence
  · intro r c hr hc
    simp [restoredSig] at hr
    subst hr
    exact seen _ (sum.prepared c hc)
  · intro r p hr hp
    simp [restoredSig] at hr
    subst hr
    exact seen _ (sum.timedOut p hp)
  · intro v hv
    obtain ⟨c, hc, ev⟩ := res.vote v hv
    rw [ev]
    exact seen _ (sum.prepared c hc)
  · intro v hv
    cases hv
  · intro p hp
    exact seen _ (sum.timedOut p (res.built p hp))

/-- Main result. A pre-crash history obeying the signer rule, a durable record
summarising its prefix of length `d`, own messages rebuilt from that record, and
any post-restart chain of compiled stretches from the restored state give one
history `h` that obeys `Signer.Follows`, keeps the durable prefix, ends at the
projection of the final state, and contains every post-restart release at or
before its index. -/
theorem crossCrash {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    {vote : Option OwnVote} {bt : Option (Nat × Option Nat)}
    {h : Nat → Event} {n : Nat} {σ : Sig} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (sum : Summarises base d R tv) (res : Restored R vote bt)
    (trace : Trace (lost base d) d (restoredSig R tv vote bt) h n σ rel) :
    Signer.Follows h ∧ Signer.before h n = proj σ ∧
      (∀ x k, (x, k) ∈ rel → ∃ t ≤ k, h t = x) ∧ (∀ t < d, h t = base t) := by
  have r := follows (lost_follows initial d) (entry sum res) trace
  refine ⟨r.1, r.2.1, r.2.2.1, fun t lt => ?_⟩
  rw [r.2.2.2 t lt]
  simp [lost, lt]

/-- With persist-before-send every message released before the crash, at its
pre-crash index, and every message released after it are events of the one
history `crossCrash` produces. -/
theorem allReleased {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    {vote : Option OwnVote} {bt : Option (Nat × Option Nat)}
    {h : Nat → Event} {n : Nat} {σ : Sig} {rel : List (Event × Nat)}
    (initial : Signer.Follows base) (sum : Summarises base d R tv) (res : Restored R vote bt)
    (trace : Trace (lost base d) d (restoredSig R tv vote bt) h n σ rel)
    (rel₀ : List (Event × Nat)) (persistBeforeSend : ∀ x k, (x, k) ∈ rel₀ → k < d ∧ base k = x) :
    Signer.Follows h ∧ ∀ x k, (x, k) ∈ rel₀ ++ rel → ∃ t ≤ k, h t = x := by
  obtain ⟨fol, -, post, keep⟩ := crossCrash initial sum res trace
  refine ⟨fol, fun x k mem => ?_⟩
  rcases List.mem_append.mp mem with old | new
  · obtain ⟨lt, hb⟩ := persistBeforeSend x k old
    exact ⟨k, Nat.le_refl _, by rw [keep k lt, hb]⟩
  · exact post x k new

/-- The re-sent recorded Prepare and the rebuilt Timeout are pre-crash events
of the durable prefix: a later `resendPrepare` or `rebroadcast` releases an
event already in `h`, before `d`. -/
theorem resent_is_precrash {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    {vote : Option OwnVote} {bt : Option (Nat × Option Nat)} {h : Nat → Event}
    (sum : Summarises base d R tv) (res : Restored R vote bt) (keep : ∀ t < d, h t = base t) :
    (∀ v, vote = some v → ∃ t < d, h t = voteEvent v) ∧
      (∀ p, bt = some p → ∃ t < d, h t = .timeout p.1 p.2) := by
  refine ⟨fun v hv => ?_, fun p hp => ?_⟩
  · obtain ⟨c, hc, ev⟩ := res.vote v hv
    obtain ⟨t, lt, ht⟩ := sum.prepared c hc
    exact ⟨t, lt, by rw [keep t lt, ht, ev]⟩
  · obtain ⟨t, lt, ht⟩ := sum.timedOut p (res.built p hp)
    exact ⟨t, lt, by rw [keep t lt, ht]⟩

/-- A reserved but unsigned Prepare (`restart.rs:354`) produces no own vote.
Signing it later is an ordinary `try_prepare` stretch; for the recorded
candidate its event is `idle` (the reservation event is already in the
durable prefix), and the guard is checked against `proj` as for any call. -/
theorem unsigned_reservation (R : RecordImage) (tv : Option View) (bt : Option (Nat × Option Nat))
    (c : PrepareReservation.Vote) (held : R.prepare = some c) :
    (restoredSig R tv none bt).mine.prepare = none ∧
      prepareEvent ((restoredSig R tv none bt).safety.bind (·.prepare)) c = .idle := by
  simp [restoredSig, prepareEvent, held]

/-! ### Volatile state: the raw stream does not match -/

namespace Raw

def x : Value := ⟨1, 1⟩
def y : Value := ⟨2, 2⟩

/-- Before the crash the key reserved Prepare `x` at view 0 (index 0); that
reservation was never acknowledged, so the durable record is the empty one. -/
def base (t : Nat) : Event := if t = 0 then .prepare 0 x else .idle

def σR : Sig := restoredSig {} none none none

/-- The durable cut `d = 0` matches; the raw stream cut after the volatile
reservation does not, on the `record` conjunct (Prepare floor 1 against 0). -/
theorem raw_entry_fails : Matches (lost base 0) 0 σR ∧ ¬ Matches base 1 σR := by
  refine ⟨entry ⟨rfl, rfl, by simp, by simp⟩ ⟨by simp, by simp⟩, ?_⟩
  intro m
  have := congrArg Signer.Record.prepareFloor m.record
  simp [σR, restoredSig, proj, Signer.before, base, Signer.update, Signer.rank] at this

/-- Appending the post-restart Prepare `y` at view 0, which the restored guard
accepts (Prepare floor 0), to the raw stream violates the signer rule: the raw
stream would record an equivocation that never left the node. It is a real
equivocation exactly when the unacknowledged `x` had been released, which
persist-before-send excludes. -/
theorem raw_history_violates :
    Signer.Allowed (proj σR) (.prepare 0 y) ∧ ¬ Signer.Follows (appendAt base 1 (.prepare 0 y)) := by
  refine ⟨by simp [σR, restoredSig, proj, Signer.Allowed, Signer.rank], fun f => ?_⟩
  have := f 1
  simp [Signer.Allowed, Signer.before, appendAt, base, Signer.update] at this

end Raw

/-! ## Item 4: the restored lock -/

theorem ite_false_true {c : Prop} [Decidable c] {a : Bool} (h : (if c then a else false) = true) :
    c ∧ a = true := by
  by_cases hc : c
  · simp [hc] at h; exact ⟨hc, h⟩
  · simp [hc] at h

/-- The lock `restore_round` installs is checked at restart: on a passing
`record_matches_tip`, the record lock has a configuration at its own height
covering it and passes the certificate verifier there. -/
theorem restoredLockVerified {τ : Type} {core : CompiledRestore.CoreView τ}
    {r : CompiledRestore.Record τ} {q : CompiledRestore.Qc}
    (tip : CompiledRestore.matchesTip core r = true) (held : r.lock = some q) :
    ∃ cfg, core.config q.height = some cfg ∧ cfg.contains q.height = true ∧ core.verifyQc cfg q = true := by
  have hv : CompiledRestore.roundVerify core r = true := by
    cases hrv : CompiledRestore.roundVerify core r
    · simp [CompiledRestore.matchesTip, hrv] at tip
    · rfl
  unfold CompiledRestore.roundVerify at hv
  have consistent : core.consistent r = true := by
    cases h : core.consistent r <;> simp [h] at hv ⊢
  simp only [consistent, Bool.not_true, Bool.false_eq_true, ite_false] at hv
  obtain ⟨-, hv⟩ := ite_false_true hv
  obtain ⟨-, hv⟩ := ite_false_true hv
  obtain ⟨-, hv⟩ := ite_false_true hv
  obtain ⟨h4, -⟩ := ite_false_true hv
  have := List.all_eq_true.mp h4 q (by simp [held])
  revert this
  cases hc : core.config q.height with
  | none => simp
  | some cfg =>
    intro h
    by_cases hcon : cfg.contains q.height = true
    · simp [hcon] at h; exact ⟨cfg, rfl, hcon, h⟩
    · simp [hcon] at h

/-- The same lock is also the lock the key learned before the crash: under
`Summarises`, the record lock is the lock of the abstract history at `d`, which
`Signer.lockLearned` traces to a `learn` event of the pre-crash stream. -/
theorem restoredLockLearned {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    (sum : Summarises base d R tv) {v : Nat} {x : Value}
    (locked : CommitSelection.lockOf R.lock = some (v, x)) : ∃ t < d, base t = .learn v x := by
  have : (Signer.before base d).lock = some (v, x) := by
    rw [← sum.record]; exact locked
  exact Signer.lockLearned this

/-- With the verifier's verdict as the observation (`verdict`: the compiled
`verify_qc` acceptance of the record lock is the aggregate verification of a
packet `p` that this receiver reached), the signature-origin premise gives the
restored lock an honest quorum. -/
theorem restoredLockHonest {c : Committee} {hist : History c} {dom : VotePoolAgreement.Domain}
    {agg : RouteCertificate.Aggregate} {log : VoteAuthentication.Log} {reached : RouteOrigin.Reached}
    {τ : Type} {core : CompiledRestore.CoreView τ} {r : CompiledRestore.Record τ} {q : CompiledRestore.Qc}
    (tip : CompiledRestore.matchesTip core r = true) (held : r.lock = some q)
    (p : RouteCertificate.Packet)
    (verdict : ∀ cfg, core.config q.height = some cfg → core.verifyQc cfg q = true →
      RouteCertificate.verify c dom agg p = true ∧
        reached (RouteCertificate.keys c p) (VotePreimage.encode p.fields) p.signature)
    (height : p.qc.fields.height = dom.height)
    (origin : RouteOrigin.HonestOrigin c dom agg log reached)
    (recorded : VoteAuthentication.Recorded hist dom log)
    {v : Nat} {x : Value} (kind : VotePoolAgreement.event p.qc.fields = .prepare v x) :
    HonestPrepareQC hist v x := by
  obtain ⟨cfg, hc, -, hv⟩ := restoredLockVerified tip held
  obtain ⟨ok, seen⟩ := verdict cfg hc hv
  have := (RouteOrigin.checked origin recorded height seen ok).2
  rw [kind] at this
  exact this

/-! ## Item 6: the restored share -/

/-- A Prepare share `restore_round` re-pools at `restart.rs:378` is the vote of
a pre-crash signing event of the same key, at the same height (the record's) and
view (the reservation's): the restored own vote equals the recorded reservation
(`resentVote`), whose event is in the durable prefix (`Summarises.prepared`). -/
theorem restoredShare {base : Nat → Event} {d : Nat} {R : RecordImage} {tv : Option View}
    (sum : Summarises base d R tv) (i : RecordInput) (c : PrepareReservation.Vote) (s : Nat)
    (safety : i.safety = some R) (held : R.prepare = some c) (signed : R.signature = some s)
    (phase : i.data.phase = .prepare) (candidate : i.data.candidate = c) :
    ∃ v, (recordVote i).vote = some v ∧ v.data = i.data ∧ v.signature = s ∧
      ∃ t < d, base t = voteEvent v ∧ voteEvent v = .prepare c.view.toNat c.value := by
  obtain ⟨hr, ev⟩ := resentVote i R c s safety held signed phase candidate
  obtain ⟨t, lt, ht⟩ := sum.prepared c held
  exact ⟨⟨i.data, i.memberIndex, s⟩, by rw [hr], rfl, rfl, t, lt, by rw [ht, ev], ev⟩

/-- `formlocal`'s restart obligation `CompiledFormation.RestoredSignature`.
`read_record` (`SafetyRecord::decode`, safety.rs:173) and `record_matches_tip`
(restart.rs:428, 439) accept a record only if `prepare_signature_verifies`: the
retained Prepare signature verifies under the record key over the recorded
Prepare's preimage. With that verdict as the observation (`verdict`) and
unforgeability with an exact signing log (`VoteAuthentication.Original`), the
retained signature is a logged signing of the call's fields by the key at its
member index. -/
theorem restoredSignature {c : Committee} {dom : VotePoolAgreement.Domain}
    {x : FormationReentry.Context c dom} {i : RecordInput}
    (original : VoteAuthentication.Original x.backend x.log)
    (verdict : ∀ r p sig, i.safety = some r → r.prepare = some p → r.signature = some sig →
      p = i.data.candidate →
      ∃ key f, c.members[i.memberIndex.toNat]? = some key ∧
        VoteAuthentication.project f = FormationReentry.dataFields i.data ∧
        x.backend key (VotePreimage.encode f) sig = true) :
    CompiledFormation.RestoredSignature x i := by
  intro r p sig hs hp hsig hc
  obtain ⟨key, f, hk, hf, hb⟩ := verdict r p sig hs hp hsig hc
  obtain ⟨t, o, hl, he⟩ := original key _ sig hb
  obtain rfl := VotePreimage.encode_eq_iff.mp he
  exact ⟨key, hk, t, o, hl, hf⟩

/-- Under the per-honest-key premise `VoteOrigin.HonestOrigin` alone, the same
verdict gives a logged signing of the call's fields by the key at its member
index, but not with the retained signature value: `HonestOrigin` does not name
the logged signature. This is what `Recorded` needs to place the event in the
history; `RestoredSignature` asks for the exact value. -/
theorem restoredSigning {c : Committee} {dom : VotePoolAgreement.Domain}
    {x : FormationReentry.Context c dom} {i : RecordInput}
    (origin : VoteOrigin.HonestOrigin c dom x.backend x.log x.reached)
    (verdict : ∀ r p sig, i.safety = some r → r.prepare = some p → r.signature = some sig →
      p = i.data.candidate →
      ∃ key f, c.members[i.memberIndex.toNat]? = some key ∧ c.Honest key ∧
        dom.matches (VoteAuthentication.project f) ∧
        VoteAuthentication.project f = FormationReentry.dataFields i.data ∧
        x.reached key (VotePreimage.encode f) sig ∧ x.backend key (VotePreimage.encode f) sig = true) :
    ∀ r p sig, i.safety = some r → r.prepare = some p → r.signature = some sig → p = i.data.candidate →
      ∃ key, c.members[i.memberIndex.toNat]? = some key ∧
        ∃ t f s', x.log key t = some (f, s') ∧ VoteAuthentication.project f = FormationReentry.dataFields i.data := by
  intro r p sig hs hp hsig hc
  obtain ⟨key, f, hk, hon, hd, hf, hr, hb⟩ := verdict r p sig hs hp hsig hc
  obtain ⟨t, s', hl⟩ := origin key f sig (List.mem_of_getElem? hk) hon hd hr hb
  exact ⟨key, hk, t, f, s', hl, hf⟩

/-! ## Item 5: the driver and store interface (hypotheses, no proofs) -/

/-- What the reducer-side restart theorems assume of the driver and the store,
for one key at one height. `base` is the key's full pre-crash event stream at
that height, `rel₀` its releases with their stream indices, `acked` the record
contents the store acknowledged in order, and `supplied` the `RecordState`
handed to `Core::new`; `tvOf` is `SafetyRecord::timeout_view`. Model statements
and Rust functions per field are listed in `reports/restart.md` section 3. -/
structure DriverInterface (base : Nat → Event) (rel₀ : List (Event × Nat))
    (acked : List (Nat × RecordImage)) (supplied : Option RecordImage) (tvOf : RecordImage → Option View) :
    Prop where
  /-- The supplied record is the last acknowledged one, or the record is reported lost. -/
  lastAcknowledged : supplied = (acked.getLast?).map Prod.snd ∨ supplied = none
  /-- Each acknowledged record at stream position `d` summarises the prefix of length `d`. -/
  acknowledgedSummary : ∀ d R, (d, R) ∈ acked → Summarises base d R (tvOf R)
  /-- Persist-before-send: a released signature's reservation is in an acknowledged record. -/
  persistBeforeSend : ∀ x k, (x, k) ∈ rel₀ → ∃ d R, (d, R) ∈ acked ∧ k < d ∧ base k = x
  /-- Acknowledgements are in stream order. -/
  ordered : acked.Pairwise (fun a b => a.1 ≤ b.1)
  /-- A lost record leaves no release at a height the key resumes before R2 anchoring. -/
  lostAnchors : supplied = none → rel₀ = []

/-- A concrete instance: one Prepare at index 0, acknowledged at position 1 and
then released. -/
theorem driverInterface_instance :
    let R : RecordImage := {prepare := some ⟨0, ⟨1, 1⟩⟩}
    DriverInterface (fun t => if t = 0 then .prepare 0 ⟨1, 1⟩ else .idle) [(.prepare 0 ⟨1, 1⟩, 0)]
      [(1, R)] (some R) (fun _ => none) := by
  intro R
  refine ⟨Or.inl rfl, ?_, ?_, by simp, by simp⟩
  · intro d R' mem
    simp at mem
    obtain ⟨rfl, rfl⟩ := mem
    exact ⟨by simp [R, recProj, Signer.before, Signer.update, Signer.rank, CommitSelection.lockOf],
      rfl, fun c hc => ⟨0, by omega, by simp [R] at hc; subst hc; simp⟩, by simp [R]⟩
  · intro x k mem
    simp at mem
    obtain ⟨rfl, rfl⟩ := mem
    exact ⟨1, R, by simp, by omega, by simp⟩

/-- The driver interface yields the hypotheses of `allReleased` for the
supplied record: with the last acknowledgement at `d`, every pre-crash release
lies before `d`. -/
theorem interface_releases {base : Nat → Event} {rel₀ : List (Event × Nat)}
    {acked : List (Nat × RecordImage)} {tvOf : RecordImage → Option View} {d : Nat} {R : RecordImage}
    (iface : DriverInterface base rel₀ acked (some R) tvOf) (last : acked.getLast? = some (d, R)) :
    Summarises base d R (tvOf R) ∧ ∀ x k, (x, k) ∈ rel₀ → k < d ∧ base k = x := by
  have mem : (d, R) ∈ acked := List.mem_of_getLast? last
  refine ⟨iface.acknowledgedSummary d R mem, fun x k hk => ?_⟩
  obtain ⟨d', R', mem', lt, hb⟩ := iface.persistBeforeSend x k hk
  refine ⟨?_, hb⟩
  have hle : d' ≤ d := by
    obtain ⟨init, hinit⟩ := List.getLast?_eq_some_iff.mp last
    have pw := iface.ordered
    rw [hinit] at pw mem'
    rcases List.mem_append.mp mem' with old | new
    · exact (List.pairwise_append.mp pw).2.2 _ old _ (List.mem_singleton_self _)
    · simp at new; obtain ⟨rfl, rfl⟩ := new; exact Nat.le_refl _
  omega

end Sumeragi.RestartSigning
