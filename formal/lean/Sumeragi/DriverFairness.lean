import Sumeragi.NodeApplication

/-! Liveness after collection. Count actual input selections, including
higher-priority ticks. Network delay, storage retries and time spent inside
one loop iteration are outside this bound. -/
namespace Sumeragi.DriverFairness

open DriverFeedback NodeApplication CertifiedApply

abbrev Stream := Nat → Turn

def first (ts : Stream) (n : Nat) := (List.range n).map ts

def free (t : Turn) : Prop :=
  t.now.val < DriverTick.coreWakeup ⟨false,t.deadlines⟩

def Fair (ts : Stream) : Prop :=
  ∀ start, ∃ i, start ≤ i ∧ free (ts i)

def Frequent (ts : Stream) (gap through : Nat) : Prop :=
  ∀ start, start + gap ≤ through → ∃ i, start ≤ i ∧ i < start + gap ∧ free (ts i)

def count (ts : Stream) (n : Nat) := opportunities (first ts n)

private theorem add (xs ys : List Turn) :
    opportunities (xs ++ ys) = opportunities xs + opportunities ys := by
  induction xs with
  | nil => simp [opportunities]
  | cons t rest ih =>
    simp only [List.cons_append,opportunities,ih]
    split <;> omega

private theorem succ (ts : Stream) (n : Nat) :
    count ts (n+1) = count ts n +
      (if DriverTick.coreWakeup ⟨false,(ts n).deadlines⟩ ≤ (ts n).now.val then 0 else 1) := by
  simp [count,first,List.range_succ,add,opportunities]

private theorem mono (ts : Stream) {i j : Nat} (le : i ≤ j) : count ts i ≤ count ts j := by
  induction le with
  | refl => exact Nat.le_refl _
  | step _ ih => rw [succ]; omega

private theorem gain {ts : Stream} {i j : Nat} (le : i ≤ j) (ok : free (ts j)) :
    count ts i + 1 ≤ count ts (j+1) := by
  rw [succ,if_neg (Nat.not_le_of_gt ok)]
  exact Nat.succ_le_succ (mono ts le)

theorem Fair.enough {ts : Stream} (fair : Fair ts) (k : Nat) :
    ∃ n, k ≤ count ts n := by
  induction k with
  | zero => exact ⟨0,Nat.zero_le _⟩
  | succ k ih =>
    obtain ⟨start,h⟩ := ih
    obtain ⟨j,le,ok⟩ := fair start
    exact ⟨j+1,Nat.le_trans (Nat.succ_le_succ h) (gain le ok)⟩

theorem Frequent.enough {ts : Stream} {gap through} (freq : Frequent ts gap through) (k : Nat)
    (within : k*gap ≤ through) :
    k ≤ count ts (k*gap) := by
  induction k with
  | zero => exact Nat.zero_le _
  | succ k ih =>
    rw [Nat.succ_mul] at within ⊢
    obtain ⟨j,le,lt,ok⟩ := freq (k*gap) within
    exact Nat.le_trans (Nat.succ_le_succ (ih (by omega))) (Nat.le_trans (gain le ok) (mono ts lt))

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteAuthentication.Formation h d} {s : Site f} {a : Available s}
  {p : AtSite s} {x : NativeApply.Session}

/-- The application proof uses the original worker observations and a prefix
of the supplied turns. Its delivered field identifies the exact dispatch index. -/
def ByTurn (w : Work a x) (v : Projection a x.config p.live) (ts : Stream) (n : Nat) : Prop :=
  ∃ service : Service a p x, service.toWork = w ∧ service.turns = first ts n ∧ Completed service v

private theorem finish (w : Work a x) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    {ts : Stream} {n} (live : Live (first ts n))
    (capacity : w.localQueue.length + 1 ≤ count ts n) : ByTurn w v ts n :=
  ⟨⟨w,first ts n,live,capacity⟩,rfl,rfl,complete _ v original⟩

/-- No uniform service interval is needed if local opportunities recur. -/
theorem eventually (w : Work a x) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    {ts : Stream} (live : ∀ n, Live (first ts n)) (fair : Fair ts) :
    ∃ n, ByTurn w v ts n := by
  obtain ⟨n,enough⟩ := fair.enough (w.localQueue.length + 1)
  exact ⟨n,finish w v original (live n) enough⟩

/-- With at least one local opportunity per gap, only this finite prefix has
to stay live. Equal later notices and intervening arrivals cannot overtake. -/
theorem bounded (w : Work a x) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    {ts : Stream} {gap : Nat} (freq : Frequent ts gap ((w.localQueue.length+1)*gap))
    (live : Live (first ts ((w.localQueue.length+1)*gap))) :
    ByTurn w v ts ((w.localQueue.length+1)*gap) :=
  finish w v original live (freq.enough _ (Nat.le_refl _))

theorem ByTurn.dispatched {w : Work a x} {v : Projection a x.config p.live} {ts n}
    (done : ByTurn w v ts n) :
    ∃ service : Service a p x, service.toWork = w ∧ service.turns = first ts n ∧
      ∃ cursor i, i < n ∧
        (completion service cursor).event = some (CommitApply.appliedEvent (head a.item) x.config) ∧
        readNotice v.decode (selected service cursor i) = some (event a p v) := by
  obtain ⟨service,same,turns,result⟩ := done
  obtain ⟨cursor,i,_,emitted,lt,_,_,read,_⟩ := result.delivered
  exact ⟨service,same,turns,cursor,i,by simpa [turns,first] using lt,emitted,read⟩

private def tick : Turn := {now := 4, deadlines := fun _ => some 4}
private def idle : Turn := {now := 4}

example : ¬ Fair (fun _ => tick) := by
  intro fair
  obtain ⟨_,_,ok⟩ := fair 0
  exact (show ¬ free tick from by unfold free; decide) ok

/-- Alternation attains the bound with two prior items and gap two. -/
example : let ts := fun i : Nat => if i % 2 = 0 then tick else idle
    let e := CommitApply.Event.blockApplied 2 41 101 7
    let q := collect ⟨false,[.other 1,.other 2]⟩ [.worker e]
    count ts 5 = 2 ∧ count ts 6 = 3 ∧
      run q (first ts 6) = [.timer,.handled (.other 1),.timer,.handled (.other 2),.timer,.notice e] := by
  decide

end Sumeragi.DriverFairness
