import Sumeragi.Rotation
import Sumeragi.Signer
import Sumeragi.Synchronization

/-! Post-GST progress for one fixed instance, height and parent (§§5–9).
The trace interface exposes individual timeout/vote deliveries and local aggregation.
Time is elapsed logical milliseconds. An event in the history stays observable after
the reducer retires the corresponding pool. A synchronized view entry is the L1
interface to the pacemaker; the proof below composes L2–L5 from that interface. -/

namespace Sumeragi.Liveness

inductive Phase where | prepare | commit
  deriving DecidableEq
inductive Event where
  | enter (view : Nat) -- first entry of a fresh synchronized view at this height
  | proposal (view : Nat) (value : Value)
  | ready (voter view : Nat) (value : Value) -- durable body and valid local execution
  | broadcastStage (voter view : Nat)
  | sendVote (phase : Phase) (voter view : Nat) (value : Value) -- own/broadcast at stage 2
  | receiveVote (phase : Phase) (recipient voter view : Nat) (value : Value)
  | qc (phase : Phase) (recipient view : Nat) (value : Value)
  | sendTimeout (voter view : Nat)
  | receiveTimeout (recipient voter view : Nat)
  | tc (recipient view : Nat)
  | committed (recipient view : Nat) (value : Value)

abbrev Trace := Nat → Event → Prop

/-- History at a deadline, including locally generated messages. -/
def By (r : Trace) (time : Nat) (e : Event) := ∃ atTime ≤ time, r atTime e

theorem By.later {r : Trace} {t u : Nat} {e : Event} (h : By r t e) (le : t ≤ u) : By r u e := by
  obtain ⟨i, hi, he⟩ := h
  exact ⟨i, Nat.le_trans hi le, he⟩

/-- A CommitQC observed by an honest running participant, including a selectively delivered QC. -/
def Decided (r : Trace) (online : Nat → Prop) (time : Nat) :=
  ∃ p v b, online p ∧ By r time (.qc .commit p v b)

theorem Decided.later {r : Trace} {online : Nat → Prop} {t u : Nat}
    (h : Decided r online t) (le : t ≤ u) : Decided r online u := by
  obtain ⟨p, v, b, hp, hb⟩ := h
  exact ⟨p, v, b, hp, hb.later le⟩

/-- Per-node start levels and timeouts. Only the saturated entry of the §9.1 timeout
table is needed. Peers may have different local caps. -/
structure Clock where
  levelCap : Nat → Nat
  start : Nat → Nat
  timeoutAt : Nat → Nat → Nat

def Clock.timeout (c : Clock) (p view : Nat) :=
  c.timeoutAt p (min (c.levelCap p) (c.start p + view))

/-- L3. After enough failed views, even a node starting at level zero uses its cap. -/
theorem saturated_timeout (c : Clock) (p view : Nat) (enough : c.levelCap p ≤ view) :
    c.timeout p view = c.timeoutAt p (c.levelCap p) := by
  unfold Clock.timeout
  rw [Nat.min_eq_left (by omega)]

/-- Upper bounds relative to synchronized entry. Anchor spread includes proposal allowance;
build includes pacing, work/TC selection, original control and RS16 authoring; execution
includes admission, body recovery, parent apply and deterministic execution. Wire includes
verified receipt; status includes waiting for a processed Status carrying the retained QC.
Positive slack at the earliest timeout accounts for due-Tick priority. -/
structure Budget where
  depth : Nat
  anchorSpread : Nat
  build : Nat
  execution : Nat
  maxTimeout : Nat
  tick : Nat
  localWork : Nat
  wire : Nat
  status : Nat

def Budget.readyBy (b : Budget) := b.build + b.execution
def Budget.stageBy (b : Budget) := b.anchorSpread + b.maxTimeout / 2 + b.tick
def Budget.voteBy (b : Budget) := max b.readyBy b.stageBy + b.localWork
def Budget.lockBy (b : Budget) := b.voteBy + max b.status (b.wire + b.localWork)
def Budget.commitVoteBy (b : Budget) := b.lockBy + b.localWork
def Budget.decisionBy (b : Budget) := b.commitVoteBy + b.wire + b.localWork
def Budget.timeoutBy (b : Budget) := b.anchorSpread + b.maxTimeout + b.tick + b.localWork
def Budget.nextBy (b : Budget) := b.timeoutBy + b.wire + b.localWork + b.status

/-- Conditions selecting a saturated view led by an honest eligible work holder.
The Run obligations below specify timely voting and scheduling within this view. -/
structure GoodWindow {c : Committee} (q : Quorum c) (leader : Nat → Nat) (work : Nat → Prop)
    (r : Trace) (b : Budget) (s v : Nat) : Prop where
  entry : r s (.enter v)
  warm : b.depth ≤ v
  eligible : leader v ∈ q
  available : work v

/-- Delivery, scheduling and reducer obligations for a synchronized post-GST suffix.
`online` denotes honest running members, and `live` selects exactly q of them.
Voting rules are needed only during an uncommitted, unfenced good view. Bounds are
checked against each voter's local timer. The synchronization hypothesis excludes prior
fences and higher-view evidence at fresh entry, and includes bounded TC/status catch-up.
All events here refer to the same height; the time origin is arbitrary. -/
structure Run {c : Committee} (live : Quorum c) (online : Nat → Prop) (leader : Nat → Nat)
    (work : Nat → Prop) (clock : Clock) (b : Budget) (r : Trace) : Prop where
  honest : ∀ p, online p → p ∈ c.members ∧ c.Honest p
  running : ∀ p, p ∈ live → online p
  capReached : ∀ p, p ∈ live → clock.levelCap p ≤ b.depth
  capUpper : ∀ p, p ∈ live → clock.timeoutAt p (clock.levelCap p) ≤ b.maxTimeout
  /-- Sufficient common time before any live voter times out, including Status relay.
  The budget is checked against real post-GST latencies, not nominal configuration. -/
  fits : ∀ p, p ∈ live → b.decisionBy < clock.timeoutAt p (clock.levelCap p)
  /-- If the group has not already advanced or decided, bounded deadlines and ticks
  produce each signer's durable timeout (§6.6). Earlier joins are also allowed. -/
  timeout : ∀ {s v}, r s (.enter v) → ¬ Decided r online (s + b.nextBy) →
    ¬ By r (s + b.nextBy) (.enter (v+1)) →
    ∀ p, p ∈ live → By r (s + b.timeoutBy) (.sendTimeout p v)
  timeoutDelivery : ∀ {p j v t}, p ∈ live → j ∈ live → By r t (.sendTimeout p v) →
    By r (t + b.wire) (.receiveTimeout j p v)
  timeoutPool : ∀ {s j v t}, r s (.enter v) → ¬ Decided r online (s + b.nextBy) →
    ¬ By r (s + b.nextBy) (.enter (v+1)) → j ∈ live →
    (∀ p, p ∈ live → By r t (.receiveTimeout j p v)) →
    By r (t + b.localWork) (.tc j v)
  synchronize : ∀ {s j v t}, r s (.enter v) → ¬ Decided r online (s + b.nextBy) →
    ¬ By r (s + b.nextBy) (.enter (v+1)) → j ∈ live → By r t (.tc j v) →
    By r (t + b.status) (.enter (v+1))
  /-- An eligible honest leader with work produces one admissible nonempty proposal.
  A TC carrying a PrepareQC selects a certified re-proposal. -/
  propose : ∀ {s v}, r s (.enter v) → leader v ∈ live → work v → b.depth ≤ v →
    ¬ Decided r online (s + b.decisionBy) → ∃ x, By r (s + b.build) (.proposal v x)
  execute : ∀ {s p v x t}, GoodWindow live leader work r b s v → p ∈ live →
    By r t (.proposal v x) → t + b.execution ≤ s + b.decisionBy →
    ¬ Decided r online (t + b.execution) → By r (t + b.execution) (.ready p v x)
  /-- Stable synchronized good view: no early/join fence or higher-view departure
  before its deadline, and a bounded Tick fires the stage-2 backstop (§5.2, §6.11). -/
  stage : ∀ {p s v}, p ∈ live → leader v ∈ live → work v → r s (.enter v) →
    b.decisionBy < clock.timeout p v → ¬ Decided r online (s + b.decisionBy) →
    By r (s + b.anchorSpread + clock.timeout p v / 2 + b.tick) (.broadcastStage p v)
  /-- At stage 2 an executed value yields a Prepare broadcast (or was already
  broadcast), unless a PrepareQC was already held and suppresses retransmission. -/
  prepare : ∀ {s p v x t}, GoodWindow live leader work r b s v → t + b.localWork ≤ s + b.decisionBy →
    p ∈ live → By r t (.ready p v x) →
    By r t (.broadcastStage p v) → ¬ Decided r online (t + b.localWork) →
    By r (t + b.localWork) (.sendVote .prepare p v x) ∨
    By r (t + b.localWork) (.qc .prepare p v x)
  deliverVote : ∀ {phase p j v x t}, p ∈ live → j ∈ live → By r t (.sendVote phase p v x) →
    By r (t + b.wire) (.receiveVote phase j p v x)
  aggregate : ∀ {s phase j v x t}, GoodWindow live leader work r b s v →
    t + b.localWork ≤ s + b.decisionBy → ¬ Decided r online (s + b.decisionBy) → j ∈ live →
    (∀ p, p ∈ live → By r t (.receiveVote phase j p v x)) →
    By r (t + b.localWork) (.qc phase j v x)
  /-- A holder of a selectively delivered PrepareQC sends it via unsettled Status;
  §6.11 relays the lock even when that member has stopped re-sending its Prepare. -/
  relayLock : ∀ {s p j v x t}, GoodWindow live leader work r b s v → t + b.status ≤ s + b.decisionBy →
    p ∈ live → j ∈ live → By r t (.broadcastStage p v) →
    By r t (.qc .prepare p v x) → ¬ Decided r online (t + b.status) →
    By r (t + b.status) (.qc .prepare j v x)
  commitVote : ∀ {s p v x t}, GoodWindow live leader work r b s v → t + b.localWork ≤ s + b.decisionBy →
    p ∈ live → By r t (.broadcastStage p v) →
    By r t (.qc .prepare p v x) → ¬ Decided r online (t + b.localWork) →
    By r (t + b.localWork) (.sendVote .commit p v x)
  /-- Verified CommitQC dissemination (including Status/catch-up) and §6.8 commit. -/
  relayCommit : ∀ {p j v x t}, online p → online j → By r t (.qc .commit p v x) →
    By r (t + b.status) (.qc .commit j v x) ∨
    (∃ w y, By r (t + b.status) (.committed j w y))
  applyQC : ∀ {j v x t}, online j → By r t (.qc .commit j v x) →
    ∃ w y, By r (t + b.localWork) (.committed j w y)

variable {c : Committee} {q : Quorum c} {online : Nat → Prop} {leader : Nat → Nat}
  {work : Nat → Prop} {clock : Clock} {b : Budget} {r : Trace}
  (run : Run q online leader work clock b r)
include run

/-- L2. Unless the height decides or the view has already advanced, the live quorum
supplies q distinct timeouts to an honest collector, which forms the TC for the next view. -/
theorem failed_view_ends {s v} (entered : r s (.enter v)) :
    Decided r online (s + b.nextBy) ∨ By r (s + b.nextBy) (.enter (v+1)) := by
  apply Classical.or_iff_not_imp_left.mpr
  intro pending
  apply Classical.byContradiction
  intro stuck
  obtain ⟨j, member, _⟩ := q.honestSigner
  have votes := run.timeout entered pending stuck
  have tc := run.timeoutPool entered pending stuck member (fun p hp => run.timeoutDelivery hp member (votes p hp))
  have next := run.synchronize entered pending stuck member tc
  exact stuck (next.later (by simp [Budget.nextBy, Nat.add_assoc]))

/-- L4. Even a silent or selectively forwarding proxy cannot prevent a decision within
the stated overlap. Either the live quorum broadcasts Prepares, or a holder relays the
PrepareQC. Every live member can then broadcast Commit, yielding an exact CommitQC. -/
theorem good_view_decides {s v} (entered : r s (.enter v)) (warm : b.depth ≤ v)
    (eligible : leader v ∈ q) (available : work v) : Decided r online (s + b.decisionBy) := by
  classical
  apply Classical.byContradiction
  intro pending
  have window : GoodWindow q leader work r b s v := ⟨entered, warm, eligible, available⟩
  have before {t} (le : t ≤ s + b.decisionBy) : ¬ Decided r online t :=
    fun decided => pending (decided.later le)
  obtain ⟨x, prop⟩ := run.propose entered eligible available warm pending
  have readyLe : b.readyBy ≤ max b.readyBy b.stageBy := Nat.le_max_left ..
  have stageLe : b.stageBy ≤ max b.readyBy b.stageBy := Nat.le_max_right ..
  have voteLe : b.voteBy ≤ b.lockBy := by simp [Budget.lockBy]
  have lockLe : b.lockBy ≤ b.commitVoteBy := by simp [Budget.commitVoteBy]
  have commitLe : b.commitVoteBy ≤ b.decisionBy := by simp [Budget.decisionBy, Nat.add_assoc]
  have voteAt : max b.readyBy b.stageBy + b.localWork = b.voteBy := rfl
  have ready (p) (hp : p ∈ q) : By r (s + max b.readyBy b.stageBy) (.ready p v x) := by
    have eq : s + b.build + b.execution = s + b.readyBy := by simp [Budget.readyBy, Nat.add_assoc]
    exact (run.execute window hp prop (by omega) (before (by omega))).later (by omega)
  have stage (p) (hp : p ∈ q) : By r (s + max b.readyBy b.stageBy) (.broadcastStage p v) := by
    have sat := saturated_timeout clock p v (Nat.le_trans (run.capReached p hp) warm)
    have hi := run.capUpper p hp
    have half := Nat.div_le_div_right hi (c := 2)
    have lo := run.fits p hp
    have raised := run.stage hp eligible available entered (by omega) pending
    have upper : b.anchorSpread + clock.timeout p v / 2 + b.tick ≤ b.stageBy := by
      rw [sat]; unfold Budget.stageBy; omega
    exact raised.later (by omega)
  have prepares (p) (hp : p ∈ q) :
      By r (s + b.voteBy) (.sendVote .prepare p v x) ∨ By r (s + b.voteBy) (.qc .prepare p v x) := by
    simpa [Budget.voteBy, Nat.add_assoc] using
      run.prepare window (by omega) hp (ready p hp) (stage p hp) (before (by omega))
  have locks (j) (hj : j ∈ q) : By r (s + b.lockBy) (.qc .prepare j v x) := by
    by_cases known : ∃ p, p ∈ q ∧ By r (s + b.voteBy) (.qc .prepare p v x)
    · obtain ⟨p, hp, held⟩ := known
      have limit : s + b.voteBy + b.status ≤ s + b.lockBy := by
        have := Nat.le_max_left b.status (b.wire + b.localWork)
        unfold Budget.lockBy
        omega
      exact (run.relayLock window (by omega) hp hj ((stage p hp).later (by omega)) held (before (by omega))).later limit
    · have pool (p) (hp : p ∈ q) := run.deliverVote hp hj
          ((prepares p hp).resolve_right (fun h => known ⟨p, hp, h⟩))
      have limit : s + b.voteBy + b.wire + b.localWork ≤ s + b.lockBy := by
        have := Nat.le_max_right b.status (b.wire + b.localWork)
        unfold Budget.lockBy
        omega
      exact (run.aggregate window (by omega) pending hj pool).later limit
  have commits (p) (hp : p ∈ q) : By r (s + b.commitVoteBy) (.sendVote .commit p v x) := by
    simpa [Budget.commitVoteBy, Nat.add_assoc] using
      run.commitVote window (by unfold Budget.commitVoteBy at commitLe; omega) hp
        ((stage p hp).later (by omega)) (locks p hp) (before (by
          unfold Budget.commitVoteBy at commitLe
          omega))
  obtain ⟨j, hj, _⟩ := q.honestSigner
  have cert := run.aggregate window (by simp [Budget.decisionBy, Nat.add_assoc]) pending hj
    (fun p hp => run.deliverVote hp hj (commits p hp))
  exact pending ⟨j, v, x, run.running j hj, cert.later (by simp [Budget.decisionBy, Nat.add_assoc])⟩

/-- Iterate TC progress for finitely many views, keeping the elapsed-time bound. -/
theorem reaches_view_or_decides {s v} (entered : r s (.enter v)) (offset : Nat) :
    Decided r online (s + offset * b.nextBy) ∨ By r (s + offset * b.nextBy) (.enter (v+offset)) := by
  induction offset with
  | zero => exact Or.inr ⟨s, by simp, by simpa using entered⟩
  | succ k ih =>
    have stepBound : s + (k+1)*b.nextBy = s + k*b.nextBy + b.nextBy := by
      simp [Nat.add_mul, Nat.add_assoc]
    rw [stepBound]
    obtain done | ⟨u, bound, entry⟩ := ih
    · exact Or.inl (done.later (by omega))
    · obtain done | next := failed_view_ends run entry
      · exact Or.inl (done.later (by omega))
      · exact Or.inr (next.later (by omega))

/-- The first honest CommitQC reaches all honest running members. A member that has
already committed the height can have used a different QC or view. -/
theorem all_commit {t} (d : Decided r online t) (p : Nat) (hp : online p) :
    ∃ w x, By r (t + b.status + b.localWork) (.committed p w x) := by
  obtain ⟨j, v, x, hj, qc⟩ := d
  obtain delivered | ⟨w, y, done⟩ := run.relayCommit hj hp qc
  · exact run.applyQC hp delivered
  · exact ⟨w, y, done.later (by omega)⟩

/-- Per-height liveness given a particular future turn with available work. -/
theorem height_progress_at {s v} (entered : r s (.enter v)) (offset : Nat)
    (warm : b.depth ≤ v + offset) (eligible : leader (v+offset) ∈ q)
    (available : work (v+offset)) :
    ∀ p, online p → ∃ w x, By r
      (s + offset * b.nextBy + b.decisionBy + b.status + b.localWork) (.committed p w x) := by
  intro p hp
  apply all_commit run _ p hp
  obtain done | ⟨t, bound, entry⟩ := reaches_view_or_decides run entered offset
  · exact done.later (by omega)
  · exact (good_view_decides run entry warm eligible available).later (by omega)

omit run in
/-- Under continuous admissible work at eligible honest leaders, the saturated window
needs at most f further failed views. The bound starts at fresh synchronized entry;
reaching this suffix after a partition or a restart is a separate L1 obligation. -/
theorem height_progress (rotation : Rotation c)
    (execution : Run q online rotation.leader work clock b r) {s v}
    (entered : r s (.enter v))
    (load : ∀ w, b.depth ≤ w → rotation.leader w ∈ q → work w) :
    ∀ p, online p → ∃ w x, By r
      (s + (b.depth - v + c.f) * b.nextBy + b.decisionBy + b.status + b.localWork)
      (.committed p w x) := by
  let waitViews := b.depth - v
  obtain ⟨k, hk, liveLeader⟩ := rotation.hitsQuorum q (v + waitViews)
  have turn : rotation.leader (v + (waitViews+k)) ∈ q := by
    simpa [Nat.add_assoc] using liveLeader
  have warm : b.depth ≤ v + (waitViews+k) := by dsimp [waitViews]; omega
  intro p hp
  obtain ⟨w, x, done⟩ := height_progress_at execution entered (waitViews+k) warm turn
    (load _ warm turn) p hp
  have bound := Nat.mul_le_mul_right b.nextBy (Nat.add_le_add_left hk waitViews)
  exact ⟨w, x, done.later (by dsimp [waitViews] at *; omega)⟩

omit run in
/-- If just one non-demoted live leader persistently holds work, allow a full turn of
the non-demoted roster. Other leaders may have empty queues. -/
theorem sparse_height_progress (rotation : Rotation c)
    (execution : Run q online rotation.leader work clock b r) {s v}
    (entered : r s (.enter v)) (holder : Nat) (active : holder ∈ rotation.active)
    (liveHolder : holder ∈ q)
    (load : ∀ w, b.depth ≤ w → rotation.leader w = holder → work w) :
    ∀ p, online p → ∃ w x, By r
      (s + (b.depth - v + (rotation.active.length-1)) * b.nextBy +
        b.decisionBy + b.status + b.localWork) (.committed p w x) := by
  let waitViews := b.depth - v
  obtain ⟨k, hk, held⟩ := rotation.visits (v + waitViews) holder active
  have turn : rotation.leader (v + (waitViews+k)) = holder := by
    simpa [Nat.add_assoc] using held
  have warm : b.depth ≤ v + (waitViews+k) := by dsimp [waitViews]; omega
  intro p hp
  obtain ⟨w, x, done⟩ := height_progress_at execution entered (waitViews+k) warm (turn ▸ liveHolder)
    (load _ warm turn) p hp
  have bound := Nat.mul_le_mul_right b.nextBy
    (Nat.add_le_add_left (show k ≤ rotation.active.length-1 by omega) waitViews)
  exact ⟨w, x, done.later (by dsimp [waitViews] at *; omega)⟩

end Sumeragi.Liveness
