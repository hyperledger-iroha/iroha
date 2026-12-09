import Sumeragi.Safety
import Sumeragi.Bootstrap

/-! Join the timed liveness trace to the original authenticated signing history for
the same instance, height and committee. -/

namespace Sumeragi
open Liveness (By)

/-- The verifier attributes a CommitQC to an exact quorum of original signatures
(SR21). A running honest node installs a value only after observing its CommitQC.
Local signing-event indices need not agree with the network's clock. -/
structure Observations {c : Committee} (h : History c) (r : Liveness.Trace)
    (online : Nat → Prop) : Prop where
  verify : ∀ {t p v x}, online p → r t (.qc .commit p v x) →
    ∃ q : Quorum c, ∀ k ∈ q, ∃ i, h.events k i = .commit v x
  install : ∀ {t p v x}, online p → r t (.committed p v x) → By r t (.qc .commit p v x)

/-- An installation observed by an online honest peer has an original exact-quorum CommitQC. -/
theorem Observations.certificate {c : Committee} {h : History c}
    {r : Liveness.Trace} {online : Nat → Prop} (obs : Observations h r online)
    {p v x deadline} (running : online p) (applied : By r deadline (.committed p v x)) :
    CommitQC h v x := by
  obtain ⟨_, _, event⟩ := applied
  obtain ⟨_, _, received⟩ := obs.install running event
  exact obs.verify running received

/-- Combine a per-node installation bound and certificate agreement. Each node
may finish in its own view. Only the certified value is common. -/
private theorem commonValue {c : Committee} {h : History c} (rules : HonestRules h)
    {r : Liveness.Trace} {online : Nat → Prop} (obs : Observations h r online)
    {deadline : Nat} (participant : ∃ p, online p)
    (terminates : ∀ p, online p → ∃ w x, By r deadline (.committed p w x)) :
    ∃ x, ∀ p, online p → ∃ w, By r deadline (.committed p w x) := by
  obtain ⟨first, firstOnline⟩ := participant
  obtain ⟨_, x, firstCommit⟩ := terminates first firstOnline
  refine ⟨x, ?_⟩
  intro p running
  obtain ⟨w, y, commit⟩ := terminates p running
  have eq := agreement rules (obs.certificate running commit) (obs.certificate firstOnline firstCommit)
  exact ⟨w, eq ▸ commit⟩

/-- Every running honest member commits the same value within the post-GST bound;
members may receive different CommitQCs for that value. -/
theorem boundedFinality {c : Committee} {h : History c} (rules : HonestRules h)
    {q : Quorum c} {online work : Nat → Prop} {clock : Liveness.Clock}
    {b : Liveness.Budget} {r : Liveness.Trace} (rotation : Rotation c)
    (run : Liveness.Run q online rotation.leader work clock b r) (obs : Observations h r online)
    {s v} (entered : r s (.enter v))
    (load : ∀ w, b.depth ≤ w → rotation.leader w ∈ q → work w) :
    ∃ x, ∀ p, online p → ∃ w, By r
      (s + (b.depth - v + c.f) * b.nextBy + b.decisionBy + b.status + b.localWork)
      (.committed p w x) := by
  obtain ⟨first, member, _⟩ := q.honestSigner
  exact commonValue rules obs ⟨first, run.running first member⟩
    (Liveness.height_progress rotation run entered load)

/-- Bounded common finality at one height from a finite cut with different local
views. The bound includes recovery of view synchrony under the cut's live custody
and delivery hypotheses. -/
theorem boundedFinalityFromCut {c : Committee} {h : History c} (rules : HonestRules h)
    {q : Quorum c} {online work : Nat → Prop} {clock : Liveness.Clock}
    {b : Liveness.Budget} {r : Liveness.Trace} (rotation : Rotation c)
    (run : Liveness.Run q online rotation.leader work clock b r) (obs : Observations h r online)
    {start frontier interval delay initial : Nat}
    (cut : Bootstrap.Cut q online b r start frontier interval delay)
    (floor : ∀ p, p ∈ q → initial ≤ cut.view p start)
    (load : ∀ w, b.depth ≤ w → rotation.leader w ∈ q → work w) :
    ∃ x, ∀ p, online p → ∃ w, By r
      (start + (frontier+1-initial) * Bootstrap.stepBy b interval delay +
       (b.depth-(frontier+1)+c.f) * b.nextBy + b.decisionBy + b.status + b.localWork)
      (.committed p w x) := by
  obtain ⟨p, hp, _⟩ := q.honestSigner
  exact commonValue rules obs ⟨p, run.running p hp⟩
    (Bootstrap.height_progress_from_cut cut rotation run floor load)

end Sumeragi
