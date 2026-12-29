import Sumeragi.BodyRetention
import Sumeragi.Liveness

/-!
# Exclusion by two ordinary timeout certificates (§7.4, §15 Q2)

All certificates refer to one authenticated instance, epoch, height and committee.
The preceding TC T still justifies the proposal. If its high names block B at u,
a verified TC W in [u, T.view] that does not name B permits a fresh proposal.
W carries no further witness. Neither the timeout signing rule nor the lock changes.

`Safety` proves agreement under this rule. Here we apply that induction
to evidence retention, durable driver decisions and the delivery
assumptions for one synchronized view.
-/

namespace Sumeragi.TimeoutExclusion

open BodyRetention Availability.Broadcast
variable {C : Committee} {H : History C} {v w e : Nat} {x y : Value}

def Fresh (tc : TimeoutCert H e) : Prop :=
  ∀ u a, tc.high = some (u, a) → Override H e u a.blockHash

theorem freshExcludesCommit (r : HonestRules H) {tc : TimeoutCert H e}
    (fresh : Fresh tc) (prior : v ≤ e) : ¬ CommitQC H v x := by
  intro commit
  obtain ⟨u, high, lower, _⟩ := priorCommitRequiresSameHigh r tc commit prior
  obtain ⟨a, _, covers, other⟩ := fresh u x high
  obtain ⟨j, attached, _, _⟩ :=
    priorCommitRequiresSameHigh r a.tc commit (Nat.le_trans lower covers)
  exact other (by simp [Evidence.block, attached])

/-! ## Two retained certificates

Once the first TC exists, store a maximum-view TC and, only when it names
a block, the greatest-view alternative not naming that block. A tie may
supply a witness. The latest TC itself covers every other block.
-/

structure Pair (H : History C) where
  latest : Evidence H
  alt : Option (Evidence H)

namespace Pair

variable {p : Pair H} {a : Evidence H} {u b : Nat}

def Valid (p : Pair H) : Prop :=
  ∀ w, p.alt = some w → w.view ≤ p.latest.view ∧
    p.latest.block ≠ none ∧ w.block ≠ p.latest.block

def Covers (p : Pair H) (u b : Nat) : Prop :=
  p.latest.Covers u b ∨ ∃ w, p.alt = some w ∧ w.Covers u b

def initial (a : Evidence H) : Pair H := ⟨a, none⟩

theorem initialValid (a : Evidence H) : (initial a).Valid := by
  simp [Valid, initial]

/-- Keep the incumbent latest in a tie. When the latest changes block,
its predecessor dominates every earlier alternative. -/
def insert (p : Pair H) (a : Evidence H) : Pair H :=
  if p.latest.view < a.view then
    ⟨a, if a.block = none then none
        else if a.block = p.latest.block then p.alt else some p.latest⟩
  else if p.latest.block = none ∨ a.block = p.latest.block then p
  else if p.alt.any (fun w => decide (a.view ≤ w.view)) then p
  else ⟨p.latest, some a⟩

theorem insertValid (ok : p.Valid) (a : Evidence H) : (p.insert a).Valid := by
  unfold insert
  split
  · intro w hw
    simp only at hw ⊢
    split at hw
    · contradiction
    split at hw
    · have := ok w hw
      grind
    · cases hw
      grind
  · split
    · exact ok
    split
    · exact ok
    intro w hw
    cases hw
    simp only
    grind

/-- Every qualifying TC observed before or at insertion has an equally
useful retained representative. No fabricated evidence is introduced. -/
theorem insertCovers (ok : p.Valid) (a : Evidence H) :
    (p.insert a).Covers u b ↔ p.Covers u b ∨ a.Covers u b := by
  cases prev : p.alt with
  | none =>
    simp only [insert, prev, Option.any_none, Bool.false_eq_true, ↓reduceIte]
    split <;> simp [Covers, Evidence.Covers, prev] <;> grind
  | some w =>
    have := ok w prev
    simp only [insert, prev, Option.any_some, decide_eq_true_eq]
    split <;> simp [Covers, Evidence.Covers, prev] <;> grind

/-- Arbitrarily long, out-of-order delivery preserves coverage in two slots. -/
theorem afterInsertions (ok : p.Valid) (xs : List (Evidence H)) :
    (xs.foldl insert p).Valid ∧
    ((xs.foldl insert p).Covers u b ↔ p.Covers u b ∨ ∃ a ∈ xs, a.Covers u b) := by
  induction xs generalizing p with
  | nil => simp [ok]
  | cons a xs ih =>
    obtain ⟨valid, iff⟩ := ih (insertValid ok a)
    exact ⟨valid, by rw [List.foldl_cons, iff, insertCovers ok]; simp; grind⟩

/-- A responder can replace its original release TC many times before a
peer hears from it. Delivering the two remaining certificates in either
order transfers every earlier exclusion, even amid unrelated deliveries. -/
theorem relay {source : Pair H} {sent received : List (Evidence H)}
    (ok : p.Valid) (sourceOk : source.Valid) (held : source.Covers u b)
    (latest : (sent.foldl insert source).latest ∈ received)
    (alt : ∀ w, (sent.foldl insert source).alt = some w → w ∈ received) :
    (received.foldl insert p).Covers u b := by
  apply (afterInsertions ok received).2.mpr
  right
  rcases (afterInsertions sourceOk sent).2.mpr (Or.inl held) with first | ⟨w, hw, covers⟩
  · exact ⟨_, latest, first⟩
  · exact ⟨w, alt w hw, covers⟩

/-- Require the actual retained alternate, not merely a witness somewhere in history. -/
def Witness (p : Pair H) (u b : Nat) : Prop :=
  ∃ w, p.alt = some w ∧ w.Covers u b

theorem witnessSound (ok : p.Valid) (witness : p.Witness u b) :
    Override H p.latest.view u b := by
  obtain ⟨w, hw, cover⟩ := witness
  exact ⟨w, (ok w hw).1, cover⟩

/-- When the newest TC names the released block at a covered Prepare
view, the other retained TC is an admissible, bounded witness. -/
theorem overrideLatest (high : p.latest.tc.high = some (u, x))
    (held : p.Covers u x.blockHash) : p.Witness u x.blockHash := by
  rcases held with ⟨_, other⟩ | ⟨w, hw, cover⟩
  · exact (other (by simp [Evidence.block, high])).elim
  · exact ⟨w, hw, cover⟩

end Pair

/-! ## Release on a durable record

The driver considers the new branch only after an authenticated TC is
durable and the pressure threshold at this height is reached. The TC's
high, the durable lock and the entire keep set remain pinned.
Unknown provenance is explicit here, separate from known unsigned bodies.
-/

/-- One release decision at one height. The signing bound accounts for
every key and for reservations, including an unsuccessful signature. -/
structure Record (H : History C) where
  state : Decision
  cut : Evidence H
  /-- First eligible TC view, absent when pressure is unset or for another height. -/
  pressure : Option Nat
  unknown : Nat → Bool
  linked : state.tcHigh = cut.tc.high
  checked : LockChecked H state

namespace Record

variable {d : Record H} {b : Nat}

def enabled (d : Record H) : Bool :=
  d.pressure.any (fun first => decide (first ≤ d.cut.view))

def canDrop (d : Record H) (b : Nat) : Bool :=
  !d.unknown b && (releasable d.state b ||
    (!names d.state.lock b && !names d.state.tcHigh b && !d.state.keep b &&
      (d.enabled && (d.state.signed b).any (fun s => decide (s ≤ d.cut.view)))))

def Tracks (d : Record H) (v : Nat) (x : Value) : Prop :=
  d.unknown x.blockHash = true ∨ Tracked d.state v x

theorem unknownRetained (unknown : d.unknown b = true) : d.canDrop b = false := by
  simp [canDrop, unknown]

theorem beforePressure (early : ∀ first, d.pressure = some first → d.cut.view < first)
    (known : d.unknown b = false) : d.canDrop b = releasable d.state b := by
  have off : d.enabled = false := by
    cases hp : d.pressure with
    | none => simp [enabled, hp]
    | some first => simp [enabled, hp, Nat.not_le.mpr (early first hp)]
  simp [canDrop, known, off]

/-- The residual signing bound passed to the lock rule in `BodyLedger::durable`. -/
def uncovered (d : Record H) (b : Nat) : Option Nat :=
  (d.state.signed b).filter (fun s => !d.enabled || decide (d.cut.view < s))

/-- Equivalence of the two release branches to filtering before the lock
test. The driver reserves the maximum view for unknown signing bounds,
rejects it as a TC cutoff and represents lock views in 64 bits. -/
theorem driverRelease (d : Record H) (b : Nat)
    (sentinel : d.unknown b = true → d.state.signed b = some (UInt64.size - 1))
    (room : d.cut.view < UInt64.size - 1)
    (bound : ∀ v x, d.state.lock = some (v, x) → v ≤ UInt64.size - 1) :
    d.canDrop b = releasable { d.state with signed := d.uncovered } b := by
  cases hu : d.unknown b with
  | true =>
    rw [unknownRetained hu]
    generalize UInt64.size - 1 = limit at *
    cases hl : d.state.lock with
    | none => simp [releasable, uncovered, Option.filter, sentinel hu, room, hl, lockAbove]
    | some pair =>
      simp [releasable, uncovered, Option.filter, sentinel hu, room, hl, lockAbove,
        Nat.not_lt_of_ge (bound _ _ hl)]
  | false =>
    cases hs : d.state.signed b with
    | none => simp [canDrop, hu, releasable, uncovered, hs]
    | some s =>
      by_cases le : s ≤ d.cut.view <;> cases on : d.enabled <;>
        simp [canDrop, hu, releasable, uncovered, Option.filter, hs, le, on, ← Nat.not_le] <;> grind

theorem pins (released : d.canDrop b = true) :
    names d.state.lock b = false ∧ names d.state.tcHigh b = false ∧ d.state.keep b = false := by
  simp only [canDrop, Bool.and_eq_true, Bool.or_eq_true, Bool.not_eq_true'] at released
  rcases released.2 with old | ⟨⟨⟨l, t⟩, k⟩, _⟩
  · exact releaseSparesKeepSet old
  · exact ⟨l, t, k⟩

/-- A released Prepare signer can supply a covering witness or has a
strictly higher verified lock. A lock alone is never an override. -/
theorem releaseAuthority (tracked : d.Tracks v x) (released : d.canDrop x.blockHash = true) :
    d.cut.Covers v x.blockHash ∨
    ∃ u a, v < u ∧ d.state.lock = some (u, a) ∧ PrepareQC H u a ∧
      a.blockHash ≠ x.blockHash := by
  rcases tracked with unknown | ⟨s, hs, lower⟩
  · rw [unknownRetained unknown] at released
    contradiction
  have unpinned := (pins released).2.1
  rcases Bool.or_eq_true_iff.mp (Bool.and_eq_true_iff.mp released).2 with old | fresh
  · obtain ⟨u, a, lock, later, other⟩ := releaseNeedsHigherLock old hs
    exact Or.inr ⟨u, a, by omega, lock, d.checked u a lock, other⟩
  · have upper : s ≤ d.cut.view := by
      simpa [hs] using (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp fresh).2).2
    refine Or.inl ⟨Nat.le_trans lower upper, ?_⟩
    rw [d.linked] at unpinned
    unfold Evidence.block
    cases high : d.cut.tc.high with
    | none => simp
    | some pair => simpa [names, high] using unpinned

/-- Durable coverage survives any number of intervening deliveries, even
when the retained witness is no longer the TC that authorized release. -/
theorem recoveredOverride {xs : List (Evidence H)}
    (cover : d.cut.Covers v x.blockHash)
    (high : (xs.foldl Pair.insert (.initial d.cut)).latest.tc.high = some (v, x)) :
    Override H (xs.foldl Pair.insert (.initial d.cut)).latest.view v x.blockHash := by
  obtain ⟨ok, preserves⟩ := Pair.afterInsertions (u := v) (b := x.blockHash)
    (Pair.initialValid d.cut) xs
  exact Pair.witnessSound ok (Pair.overrideLatest high (preserves.mpr (.inl (.inl cover))))

theorem committedRetained (r : HonestRules H) (commit : CommitQC H v x)
    (tracked : d.Tracks v x) : d.canDrop x.blockHash = false := by
  apply Bool.eq_false_iff.mpr
  intro dropped
  rcases releaseAuthority tracked dropped with ⟨lower, other⟩ | ⟨u, a, above, _, qc, other⟩
  · obtain ⟨u, high, _, _⟩ := priorCommitRequiresSameHigh r d.cut.tc commit lower
    exact other (by simp [Evidence.block, high])
  · exact other (congrArg Value.blockHash (preparedAfterCommit r commit (Nat.le_of_lt above) qc).symm)

/-- Every finite, unpinned prefix with known bounds through the durable
TC is reclaimable. This does not imply that sufficient space remains
after pins or that file synchronization completes. -/
theorem clearPrefix (d : Record H) (bodies : List Nat)
    (pressed : d.enabled = true)
    (unpinned : ∀ b ∈ bodies, names d.state.lock b = false ∧ names d.state.tcHigh b = false ∧
      d.state.keep b = false)
    (known : ∀ b ∈ bodies, d.unknown b = false)
    (bounded : ∀ b ∈ bodies, ∀ s, d.state.signed b = some s → s ≤ d.cut.view) :
    bodies.filter (fun b => !d.canDrop b) = [] := by
  apply List.filter_eq_nil_iff.mpr
  intro b hb
  obtain ⟨hl, ht, hk⟩ := unpinned b hb
  cases hs : d.state.signed b with
  | none => simp [canDrop, known b hb, releasable, hl, ht, hk, hs]
  | some s => simp [canDrop, pressed, known b hb, hl, ht, hk, hs, bounded b hb s hs]

end Record

/-! ## Availability at a common observation and conditional progress

A historical write and ineligibility for release at one decision do not
prove uninterrupted storage. The driver must serve the original body or
its committed copy. Participating nodes must deliver their certificates.
-/

variable {log : Persistence}

structure Snapshot (H : History C) (log : Persistence) where
  gate : PrepareGate H log
  recorded : Nat → Record H
  /-- Tracking applies only through a closed prefix, never to future votes. -/
  through : Nat
  tracks : ∀ p, C.Honest p → ∀ t u a, u ≤ through → H.events p t = .prepare u a →
    (recorded p).Tracks u a

variable (s : Snapshot H log) (live : Quorum C)

/-- An honest member of a live quorum stored the exact signed body. -/
theorem signer (seen : v ≤ s.through) (qc : PrepareQC H v x) :
    ∃ p ∈ live, C.Honest p ∧ HadCustody log p x.blockHash ∧ (s.recorded p).Tracks v x := by
  obtain ⟨q, signed⟩ := qc
  obtain ⟨p, member, responder, honest⟩ := q.honestIntersection live
  obtain ⟨t, vote⟩ := signed p member
  obtain ⟨i, body, prior⟩ := s.gate.storeBeforeRecord honest vote
  exact ⟨p, responder, honest, ⟨t, i, body, Nat.le_trans prior (s.gate.releaseAfterRecord honest vote)⟩,
    s.tracks p honest t v x seen vote⟩

def Held (x : Value) : Prop :=
  ∃ p ∈ live, C.Honest p ∧ HadCustody log p x.blockHash ∧ (s.recorded p).canDrop x.blockHash = false

theorem liveCommittedHolder (r : HonestRules H) (seen : v ≤ s.through) (commit : CommitQC H v x) : Held s live x := by
  obtain ⟨p, responder, honest, stored, tracked⟩ :=
    signer s live seen (commit.prepareFromSigning r.signing r.learned)
  exact ⟨p, responder, honest, stored, Record.committedRetained r commit tracked⟩

/-- Delivery is expressed as coverage because the representative can
change. A future TC must advance the proposal round before it can help. -/
def Delivered (pair : Pair H) : Prop :=
  ∀ p ∈ live, C.Honest p → ∀ u b, (s.recorded p).cut.Covers u b → pair.Covers u b

/-- A delayed high leads to a retained original, an override, or a higher
lock to be reflected in a later TC. It cannot justify a fresh proposal
merely because a fetch failed. -/
theorem recover {pair : Pair H} (seen : v ≤ s.through) (sent : Delivered s live pair)
    (high : pair.latest.tc.high = some (v, x)) :
    Held s live x ∨ pair.Witness v x.blockHash ∨
    ∃ p ∈ live, C.Honest p ∧ ∃ u a, v < u ∧
      (s.recorded p).state.lock = some (u, a) ∧ PrepareQC H u a := by
  obtain ⟨p, responder, honest, stored, tracked⟩ := signer s live seen (pair.latest.tc.checked v x high)
  cases h : (s.recorded p).canDrop x.blockHash with
  | false => exact Or.inl ⟨p, responder, honest, stored, h⟩
  | true =>
    right
    rcases Record.releaseAuthority tracked h with covered | ⟨u, a, above, lock, qc, _⟩
    · exact Or.inl (Pair.overrideLatest high (sent p responder honest _ _ covered))
    · exact Or.inr ⟨p, responder, honest, u, a, above, lock, qc⟩

open Liveness in
/-- One synchronized, sufficiently long view with a live leader. The
hypotheses require a TC reflecting the responders' locks, delivery of
release evidence, fresh work with admission capacity, and timely service
of protected bodies. The existing post-GST run supplies execution, exact
vote collection, persistence and delivery within its deadlines. -/
theorem progress {pair : Pair H} (ok : pair.Valid) (sent : Delivered s live pair)
    (seen : ∀ u a, pair.latest.tc.high = some (u, a) → u ≤ s.through)
    (dominates : ∀ u a, pair.latest.tc.high = some (u, a) →
      ∀ p ∈ live, C.Honest p → ∀ w b, (s.recorded p).state.lock = some (w, b) → w ≤ u)
    {online work : Nat → Prop} {leader : Nat → Nat} {clock : Clock} {budget : Budget} {r : Trace}
    (run : Run live online leader work clock budget r) {start : Nat}
    (entered : r start (.enter (pair.latest.view + 1)))
    (warm : budget.depth ≤ pair.latest.view + 1)
    (eligible : leader (pair.latest.view + 1) ∈ live)
    (fresh : Fresh pair.latest.tc → (∀ u a, pair.latest.tc.high = some (u, a) →
      pair.Witness u a.blockHash) → work (pair.latest.view + 1))
    (serve : ∀ u a, pair.latest.tc.high = some (u, a) → Held s live a → work (pair.latest.view + 1)) :
    ∀ p, online p → ∃ w x, By r (start + budget.decisionBy + budget.status + budget.localWork)
      (.committed p w x) := by
  apply all_commit run
  apply good_view_decides run entered warm eligible
  cases high : pair.latest.tc.high with
  | none =>
    apply fresh <;> intro u a eq <;> rw [high] at eq <;> contradiction
  | some value =>
    obtain ⟨v, x⟩ := value
    rcases recover s live (seen v x high) sent high with held | override | ⟨p, hp, honest, u, a, lt, lock, _⟩
    · exact serve v x high held
    · apply fresh <;> intro _ _ eq <;> rw [high] at eq <;> cases eq
      · exact Pair.witnessSound ok override
      · exact override
    · exact (Nat.not_le_of_lt lt (dominates v x high p hp honest u a lock)).elim

end Sumeragi.TimeoutExclusion
