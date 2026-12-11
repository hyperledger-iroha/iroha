import Sumeragi.ArchiveRetry

/-! From a native session to the actual scheduler result that emits BlockApplied.
The environment supplies finite refusal histories, service at the indicated
polls and delivery of worker replies. Core handling of the event is separate. -/
namespace Sumeragi.WorkerEmission

open CommitApply NativeApply CertifiedStore

/-- The first capture can succeed. Otherwise the final poll must be enabled
after all the failed captures of the same visible owner. -/
inductive Captures (x : Session) (h : Head) (b : DriverPersistence.Backoff)
    (tail : List Head) (later : UInt64) (released : Nat → Bool) : Nat → Prop where
  | first : Captures x h b tail later released 0
  | retried {pausedAt k}
      (history : ArchiveRetry.PendingHistory x h b tail pausedAt k)
      (due : ready pausedAt later released = true) :
      Captures x h b tail later released (k+1)

def marks (h : Head) (count : Nat) : List Mark :=
  [.checked h,.durable h] ++ List.replicate count (.checked h)

def worker (x : Session) (h : Head) : Nat → CommitWorker.Backend
  | 0 => x.calls
  | _+1 => ArchiveRetry.retryCalls x h

def input (x : Session) (h : Head) (count : Nat) (later : UInt64) : Input :=
  .done later (CommitWorker.run (worker x h count) h .publish)

/-- The last request dispatches the original head. The scheduler's failure
counter may saturate independently of the number of rechecks in the trace. -/
theorem dispatched {x : Session} {h b previous tail cursor now release later released count}
    (ok : Ready x h)
    (auth : KuraAppend.Authenticated x.store (x.bodyOf h.body) h.qc)
    (journal : JournalReady x.disk x.frame)
    (waiting : Waiting b previous h tail x.bodyOf x.calls cursor)
    (appendDue : ready cursor now release = true)
    (captures : Captures x h b tail later released count) :
    ∃ failures : Nat,
      Trace b previous h .appended {tail,failures} (marks h count) ∧
      start h .appended {tail,failures} later released true =
        ({tail,failures,busy := true},some (.publish,h)) ∧
      CommitWorker.run (worker x h count) h .publish = .published x.config := by
  obtain ⟨_,_,stored⟩ := ArchiveRetry.durable ok auth journal waiting appendDue
  cases captures with
  | first =>
    exact ⟨0,stored,rfl,(CommitWorker.published_iff ..).mpr (ok.replies auth journal).published⟩
  | @retried pausedAt k history due =>
    obtain ⟨checked,published⟩ := history.readyToPublish ok stored due
    exact ⟨pausedAt.failures,checked,rfl,published⟩

/-- Expose the reachable prefix and the complete final transition, so a
driver can consume its event directly. Every failed capture adds one check.
The single durable append precedes the notice and only this head is popped. -/
def Emission (x : Session) (h : Head) (b : DriverPersistence.Backoff) (previous : UInt64)
    (tail : List Head) (count : Nat) (later : UInt64) : Prop :=
    ∃ c : Cursor,
      Trace b previous h .appended c (marks h count) ∧
      CommitApply.run b previous h .appended c (input x h count later) =
        ⟨.applied x.config,.published x.config,{tail},some (appliedEvent h x.config)⟩ ∧
      Trace b previous h (.applied x.config) {tail}
        (marks h count ++ [.applied (appliedEvent h x.config)])

theorem emitted {x : Session} {h b previous tail cursor now release later released count}
    (ok : Ready x h)
    (auth : KuraAppend.Authenticated x.store (x.bodyOf h.body) h.qc)
    (journal : JournalReady x.disk x.frame)
    (waiting : Waiting b previous h tail x.bodyOf x.calls cursor)
    (appendDue : ready cursor now release = true)
    (captures : Captures x h b tail later released count) :
    Emission x h b previous tail count later := by
  obtain ⟨failures,t,issued,published⟩ := dispatched ok auth journal waiting appendDue captures
  have poll : Trace b previous h .appended {tail,failures,busy := true} (marks h count) := by
    have step := t.step (.poll later released true)
    rw [CommitApply.run,issued] at step
    rw [← List.append_nil (marks h count)]
    exact step
  have done : CommitApply.run b previous h .appended {tail,failures,busy := true}
      (input x h count later) =
      ⟨.applied x.config,.published x.config,{tail},some (appliedEvent h x.config)⟩ := by
    rw [input,published]
    rfl
  have result := poll.step (input x h count later)
  rw [done] at result
  exact ⟨_,poll,done,result⟩

end Sumeragi.WorkerEmission
