import Sumeragi.DriverFairness

/-! Progress with a finite amount of timer work and bounded loop latency.
The twelve deadlines and the clock samples are the inputs to Rust's O5
selector. Within each service interval the environment bounds the time
at which the next turn can start. After a due tick, at least one due slot
is serviced and other slots cannot become due before that next sample.
Rearming and new arrivals are permitted between intervals. -/
namespace Sumeragi.NodeTiming

open DriverFeedback DriverFairness NodeApplication CertifiedApply

def dueSlots (t : Turn) :=
  DriverTick.slots.filter fun k => (t.deadlines k).any fun d => d.val ≤ t.now.val

theorem free_iff (t : Turn) (clock : t.now.val < DriverTick.maxMillis) :
    free t ↔ dueSlots t = [] := by
  have allSlots (k : DriverTick.Slot) : k ∈ DriverTick.slots := by cases k <;> decide
  have pos : ¬free t ↔ ∃ k, k ∈ dueSlots t := by
    rw [free,Nat.not_lt,DriverTick.due_iff]
    simp only [Nat.ne_of_lt clock,false_or,true_and]
    constructor
    · rintro ⟨k,d,hd,le⟩
      exact ⟨k, List.mem_filter.mpr ⟨allSlots k,by simp [hd,le]⟩⟩
    · rintro ⟨k,mem⟩
      obtain ⟨_,hit⟩ := List.mem_filter.mp mem
      cases hd : t.deadlines k with
      | none => simp [hd] at hit
      | some d => exact ⟨k,d,hd,by simpa [hd] using hit⟩
  cases eq : dueSlots t with
  | nil => simp [eq] at pos; simp [pos]
  | cons k ks =>
    have no := pos.mpr ⟨k,by simp [eq]⟩
    simp [no]

/-- An observable obligation per timer, independent of the event selected
by the driver's local queue. Clock saturation is excluded explicitly. -/
structure Serviced (ts : Stream) (through : Nat) : Prop where
  clock : ∀ i, i < through → (ts i).now.val < DriverTick.maxMillis
  tick : ∀ i, i+1 < through → dueSlots (ts i) ≠ [] →
    (∀ k ∈ dueSlots (ts (i+1)), k ∈ dueSlots (ts i)) ∧
    ∃ k ∈ dueSlots (ts i), k ∉ dueSlots (ts (i+1))

private theorem decrease {ts n} (s : Serviced ts n) {i} (before : i+1 < n)
    (due : dueSlots (ts i) ≠ []) :
    (dueSlots (ts (i+1))).length < (dueSlots (ts i)).length := by
  obtain ⟨subset,k,old,gone⟩ := s.tick i before due
  have compare (ks : List DriverTick.Slot) (a b : DriverTick.Slot → Bool)
      (sub : ∀ j ∈ ks, a j = true → b j = true) :
      (ks.filter a).length + (if ks.any (fun j => b j && !a j) then 1 else 0) ≤
        (ks.filter b).length := by
    induction ks with
    | nil => simp
    | cons j ks ih =>
      have tail := ih (fun k hk => sub k (List.mem_cons_of_mem _ hk))
      have one := sub j (by simp)
      cases ha : a j <;> cases hb : b j <;> cases hr : ks.any (fun z => b z && !a z) <;>
        simp [ha,hb,hr] at tail one ⊢ <;> omega
  unfold dueSlots at *
  have old' := List.mem_filter.mp old
  let pred (t : Turn) := fun k => (t.deadlines k).any (fun d => d.val ≤ t.now.val)
  have sub : ∀ j ∈ DriverTick.slots, pred (ts (i+1)) j = true → pred (ts i) j = true :=
    fun j hj due => (List.mem_filter.mp (subset j (List.mem_filter.mpr ⟨hj,due⟩))).2
  have lost : pred (ts (i+1)) k = false := by
    cases h : pred (ts (i+1)) k
    · rfl
    · exact False.elim (gone (List.mem_filter.mpr ⟨old'.1,h⟩))
  have anyLost : DriverTick.slots.any (fun j => pred (ts i) j && !pred (ts (i+1)) j) = true :=
    List.any_eq_true.mpr ⟨k,old'.1,by simp [lost,show pred (ts i) k = true from old'.2]⟩
  have result := compare _ _ _ sub
  rw [anyLost] at result
  exact result

private theorem opportunity {ts n} (s : Serviced ts n) (start budget : Nat)
    (within : start+budget < n) (rank : (dueSlots (ts start)).length ≤ budget) :
    ∃ i, start ≤ i ∧ i ≤ start+budget ∧ free (ts i) := by
  induction budget generalizing start with
  | zero =>
    exact ⟨start,Nat.le_refl _,by omega,(free_iff _ (s.clock start (by omega))).mpr (by simpa using rank)⟩
  | succ b ih =>
    by_cases empty : dueSlots (ts start) = []
    · exact ⟨start,Nat.le_refl _,by omega,(free_iff _ (s.clock start (by omega))).mpr empty⟩
    · have smaller := decrease s (show start+1 < n by omega) empty
      obtain ⟨i,lo,hi,hit⟩ := ih (start+1) (by omega) (by omega)
      exact ⟨i,by omega,by omega,hit⟩

theorem Serviced.frequent {ts n} (s : Serviced ts n) :
    Frequent ts (DriverTick.slots.length+1) n := by
  intro start within
  have rank : (dueSlots (ts start)).length ≤ DriverTick.slots.length :=
    List.length_filter_le ..
  obtain ⟨i,lo,hi,free⟩ := opportunity s start DriverTick.slots.length (by omega) rank
  exact ⟨i,lo,by omega,free⟩

variable {c : Committee} {h : History c} {d : VotePoolAgreement.Domain}
  {f : VoteAuthentication.Formation h d} {s : Site f} {a : Available s}
  {p : AtSite s} {x : NativeApply.Session}

/-- The actual selected notice identifies the completion and the dispatch turn. -/
def AppliedWithin (w : Work a x) (v : Projection a x.config p.live)
    (ts : Stream) (deadline : Nat) : Prop :=
    ∃ service : Service a p x, service.toWork = w ∧ Completed service v ∧
      service.turns = first ts ((w.localQueue.length+1)*13) ∧
      ∃ cursor i, i < (w.localQueue.length+1)*13 ∧
        (ts i).now.val ≤ deadline ∧
        opportunities (service.turns.take i) = w.localQueue.length ∧
        selected service cursor i = some (.notice (CommitApply.appliedEvent (head a.item) x.config)) ∧
        (completion service cursor).event = some (CommitApply.appliedEvent (head a.item) x.config) ∧
        readNotice v.decode (selected service cursor i) = some (event a p v)

/-- Absolute-time bound from the first collected turn, under a clock budget
for adjacent polls. The caller can add measured acquisition and worker time
by supplying an absolute first-turn bound. The MAX sentinel is never a
timer-free opportunity. -/
theorem appliedByFrequent (w : Work a x) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (ts : Stream) (firstBy latency : Nat)
    (start : (ts 0).now.val ≤ firstBy)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 →
      (ts (i+1)).now.val ≤ (ts i).now.val + latency)
    (opportunities : Frequent ts 13 ((w.localQueue.length+1)*13))
    (openLoop : Live (first ts ((w.localQueue.length+1)*13))) :
    AppliedWithin w v ts (firstBy + ((w.localQueue.length+1)*13-1)*latency) := by
  have reached := DriverFairness.bounded w v original opportunities openLoop
  obtain ⟨service,same,turns,done⟩ := reached
  obtain ⟨cursor,i,_,emitted,lt,position,picked,read,_⟩ := done.delivered
  have ix : i < (w.localQueue.length+1)*13 := by simpa [turns,first,DriverTick.slots] using lt
  have time : ∀ j, j < (w.localQueue.length+1)*13 → (ts j).now.val ≤ firstBy + j*latency := by
    intro j bound
    induction j with
    | zero => simpa using start
    | succ j ih =>
      rw [Nat.succ_mul]
      have := step j bound
      have := ih (by omega)
      omega
  have product := Nat.mul_le_mul_right latency (show i ≤ (w.localQueue.length+1)*13-1 by omega)
  have queue := congrArg (fun (t : Work a x) => t.localQueue.length) same
  exact ⟨service,same,done,turns,cursor,i,ix,Nat.le_trans (time i ix) (Nat.add_le_add_left product _),position.trans queue,picked,emitted,read⟩

theorem appliedBy (w : Work a x) (v : Projection a x.config p.live)
    (original : (x.bodyOf a.body.bodyId).head f.qc = head a.item)
    (ts : Stream) (firstBy latency : Nat)
    (start : (ts 0).now.val ≤ firstBy)
    (step : ∀ i, i+1 < (w.localQueue.length+1)*13 →
      (ts (i+1)).now.val ≤ (ts i).now.val + latency)
    (timerService : Serviced ts ((w.localQueue.length+1)*13))
    (openLoop : Live (first ts ((w.localQueue.length+1)*13))) :
    AppliedWithin w v ts (firstBy + ((w.localQueue.length+1)*13-1)*latency) := by
  exact appliedByFrequent w v original ts firstBy latency start step timerService.frequent openLoop

end Sumeragi.NodeTiming
