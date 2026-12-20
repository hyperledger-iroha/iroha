import Sumeragi.DriverPipeline

/-! Fix one original safety record and observe effects first offered after it.
For those effects, a later watermark must correspond to a written record of the
*same instance and key*, even across repeated coalescing and other keys' writes.
The contents of successive records remain subject to the reducer's signing rules. -/
namespace Sumeragi.DriverRecordOrigin
open DriverPipeline

/-- Start just after the selected record is routed. A marked occurrence has no
older copy in the held queue at that cut. Distinct occurrences may be given
distinct ghost identifiers in the action projection. -/
inductive After (stored : DriverPersistence.Entry → Prop) (k : DriverPersistence.Key)
    (origin : Nat) (marked : DriverBarrier.Action → Prop) (admits : DriverPersistence.Key → Nat → Prop) : State → Prop where
  | start {s} (prior : Reached stored s) (content : Nat) (source : admits k content) (seq : origin = s.writes.last+1)
      (room : s.writes.last+1 < 2^64) (fresh : ∀ e ∈ s.barrier.held, ¬ marked e.2) :
      After stored k origin marked admits (routeRecord s k content)
  | record {s} (past : After stored k origin marked admits s) (key : DriverPersistence.Key) (v : Nat) (source : admits key v)
      (room : s.writes.last+1 < 2^64) : After stored k origin marked admits (routeRecord s key v)
  | body {s} (past : After stored k origin marked admits s) (h v : Nat) (room : s.writes.last+1 < 2^64) :
      After stored k origin marked admits {s with writes := DriverPersistence.push s.writes (.body h v)}
  | prune {s} (past : After stored k origin marked admits s) (h : Nat) (room : s.writes.last+1 < 2^64) :
      After stored k origin marked admits {s with writes := DriverPersistence.push s.writes (.prune h)}
  | offer {s} (past : After stored k origin marked admits s) (a) : After stored k origin marked admits (routeHeld s a).1
  | poll {s} (past : After stored k origin marked admits s) (now) : After stored k origin marked admits (DriverPipeline.poll s now).1
  | ok {s} (past : After stored k origin marked admits s) (seq)
      (auth : ∀ e, DriverPersistence.accepted s.writes seq = some e → stored e) :
      After stored k origin marked admits (completeOk s seq).1
  | err {s} (past : After stored k origin marked admits s) (seq write full now)
      (ret : DriverPersistence.ReturnedWrite s.writes seq write) :
      After stored k origin marked admits (completeErr s seq write full now).1
  | bound {s} (past : After stored k origin marked admits s) (seq : Nat)
      (live : ∃ e ∈ DriverPersistence.live s.writes, e.seq = seq) :
      After stored k origin marked admits (routeBound s seq)

private def limit (s : State) := s.barrier.pending.getD s.writes.durable

private abbrev Cover (k : DriverPersistence.Key) (origin n : Nat) (s : State) :=
  DriverPersistence.RecordCover k origin n s.writes s.receipts

private structure Safe (k : DriverPersistence.Key) (origin : Nat) (marked : DriverBarrier.Action → Prop)
    (s : State) : Prop where
  current : Cover k origin (limit s) s
  held : ∀ e ∈ s.barrier.held, marked e.2 → Cover k origin e.1 s

private theorem weaken {k origin n m s} (old : Cover k origin n s) (le : n ≤ m) : Cover k origin m s := by
  obtain ⟨i,v,lo,hi,mem⟩ := old
  exact ⟨i,v,lo,Nat.le_trans hi le,mem⟩

private def tag (n : Nat) (pair : Option (Nat × Nat)) :=
  match pair with
  | none => n
  | some (a,b) => DriverBarrier.later a b n

private theorem tag_ge (n pair) : n ≤ tag n pair := by
  cases pair with
  | none => exact Nat.le_refl _
  | some p => exact DriverBarrier.later_ge ..

private theorem redirect_held (b pair) : (redirect b pair).held =
    b.held.map (fun e => (tag e.1 pair,e.2)) := by cases pair <;> simp [redirect, tag, DriverBarrier.superseded]

private theorem redirect_pending (b pair) : (redirect b pair).pending =
    b.pending.map (fun n => tag n pair) := by cases pair <;> simp [redirect, tag, DriverBarrier.superseded]

private theorem propagated {stored k origin marked s} (path : Reached stored s)
    (inv : Safe k origin marked s) (key content) : Safe k origin marked (routeRecord s key content) := by
  let q := s.writes
  let next := (DriverPersistence.pushRecord q key content).1
  let old := (DriverPersistence.pushRecord q key content).2
  let pair := old.map fun n => (n,next.last)
  have v := DriverPersistence.valid (writesTrace path)
  have bounded : Cover k origin q.last s := by
    obtain ⟨i,c,lo,_,mem⟩ := inv.current
    refine ⟨i,c,lo,?_,mem⟩
    rcases mem with live | disk
    · exact (v.ordered.bounds _ live).2
    · exact Nat.le_trans (v.receiptBound _ disk) v.ordered.watermark
  constructor
  · exact DriverPersistence.coverPushRecord v.ordered bounded key content (q.last+1)
      (Nat.le_succ _) (fun _ _ _ => Nat.le_refl _)
  · intro e member selected
    change e ∈ (redirect s.barrier pair).held at member
    rw [redirect_held] at member
    obtain ⟨item, before, rfl⟩ := List.mem_map.mp member
    apply DriverPersistence.coverPushRecord v.ordered (inv.held _ before selected) key content _ (tag_ge ..)
    intro removed hbound affects
    change q.last+1 ≤ tag item.1 (old.map _)
    change old = some removed at hbound
    rw [hbound]
    exact DriverBarrier.supersededWait removed next.last item.1 affects

private theorem preservedOffer {k origin marked s} (inv : Safe k origin marked s) (a) :
    Safe k origin marked (routeHeld s a).1 := by
  have p := DriverBarrier.admitPending s.barrier a
  constructor
  · simpa [limit, routeHeld, p] using inv.current
  · intro e member selected
    change e ∈ (DriverBarrier.admit s.barrier a).1.held at member
    cases h : s.barrier.pending with
    | none => exact inv.held _ (by simpa [DriverBarrier.admit, h] using member) selected
    | some n =>
      by_cases g : DriverBarrier.gated a
      · rw [DriverBarrier.heldOnAdmit _ _ _ h g] at member
        rcases List.mem_append.mp ((DriverBarrier.holdSublist s.barrier n a).subset member) with m | m
        · exact inv.held e m selected
        · obtain rfl := List.mem_singleton.mp m
          simpa [limit, h] using inv.current
      · exact inv.held e (by simpa [DriverBarrier.admit,h,g] using member) selected

private theorem preservedOk {k origin marked s} (ord : DriverPersistence.Ordered s.writes)
    (inv : Safe k origin marked s) (seq) : Safe k origin marked (completeOk s seq).1 := by
  let q := DriverPersistence.done s.writes seq
  have mono : s.writes.durable ≤ q.durable := by
    by_cases eq : s.writes.flight.map DriverPersistence.Entry.seq = some seq
    · exact Nat.le_of_lt ((DriverPersistence.done_advances_iff ord seq).mpr eq)
    · change _ ≤ (DriverPersistence.done _ _).durable
      rw [DriverPersistence.stale_done _ _ eq]
      exact Nat.le_refl _
  constructor
  · have before : Cover k origin (limit s) (completeOk s seq).1 := DriverPersistence.coverDone inv.current seq
    apply weaken before
    change s.barrier.pending.getD s.writes.durable ≤
      (DriverBarrier.release s.barrier q.durable).1.pending.getD q.durable
    rw [DriverBarrier.release_pending]
    cases h : s.barrier.pending with
    | none => exact mono
    | some n => by_cases lt : q.durable < n <;> simp [Option.filter, lt] <;> omega
  · intro e he marked'
    have sub : (DriverBarrier.release s.barrier q.durable).1.held.Sublist s.barrier.held :=
      List.dropWhile_sublist _
    exact DriverPersistence.coverDone (inv.held e (sub.subset he) marked') seq

private theorem coverBelowLive {k origin n} {q : DriverPersistence.Queue} {r : List DriverPersistence.Entry}
    (cover : DriverPersistence.RecordCover k origin n q r)
    (above : ∀ x ∈ DriverPersistence.live q, n < x.seq) :
    ∃ i c, origin ≤ i ∧ i ≤ n ∧ (⟨i, .record k c⟩ : DriverPersistence.Entry) ∈ r := by
  obtain ⟨i, c, lo, hi, mem⟩ := cover
  rcases mem with live | disk
  · exact absurd (above _ live) (Nat.not_lt.mpr hi)
  · exact ⟨i, c, lo, hi, disk⟩

/-- A capacity refusal releases through the refused sequence number; an effect
left held stays covered, and a cleared barrier needs a cover at the watermark. -/
private theorem refusedSafe {k origin marked} {t : State} (inv : Safe k origin marked t) (seq : Nat)
    (f : DriverPersistence.Failure)
    (cleared : ∀ n, t.barrier.pending = some n → n ≤ seq → f = .refused → Cover k origin t.writes.durable t) :
    Safe k origin marked {t with barrier := (refusedRelease t.barrier seq f).1} := by
  cases f with
  | refused =>
    constructor
    · change Cover k origin ((DriverBarrier.release t.barrier seq).1.pending.getD t.writes.durable) t
      rw [DriverBarrier.release_pending]
      cases h : t.barrier.pending with
      | none => simpa [limit, h] using inv.current
      | some n =>
        by_cases lt : seq < n
        · simpa [Option.filter, lt, limit, h] using inv.current
        · simpa [Option.filter, lt] using cleared n h (Nat.le_of_not_lt lt) rfl
    · intro e member selected
      have sub : (DriverBarrier.release t.barrier seq).1.held.Sublist t.barrier.held := by
        simpa [DriverBarrier.release] using List.dropWhile_sublist _
      exact inv.held e (sub.subset member) selected
  | _ => exact inv

private theorem preservedErr {k origin marked s} (ord : DriverPersistence.Ordered s.writes)
    (bound : ∀ e ∈ s.receipts, e.seq ≤ s.writes.durable)
    (inv : Safe k origin marked s) (seq write full now)
    (ret : DriverPersistence.ReturnedWrite s.writes seq write) :
    Safe k origin marked (completeErr s seq write full now).1 := by
  let failure := (DriverPersistence.failed s.writes seq write full now).2
  let pair := failure.pair
  let t : State := ⟨(DriverPersistence.failed s.writes seq write full now).1, redirect s.barrier pair,
    s.receipts⟩
  suffices base : Safe k origin marked t by
    refine refusedSafe base seq failure ?_
    intro n hn le refused
    have pairNone : pair = none := by simp [pair, refused, DriverPersistence.Failure.pair]
    have current : Cover k origin n t := by
      have c := base.current
      simp only [limit] at c
      rwa [hn] at c
    obtain ⟨i, c, lo, hi, disk⟩ := coverBelowLive current
      (fun x mem => Nat.lt_of_le_of_lt le (DriverPersistence.failed_refused_above ord refused x mem))
    refine ⟨i, c, lo, ?_, Or.inr disk⟩
    change i ≤ (DriverPersistence.failed s.writes seq write full now).1.durable
    rw [DriverPersistence.failed_watermark]
    exact Nat.le_trans (Nat.le_refl _) (bound _ disk)
  have carry {n} (oldCover : Cover k origin n s) :
      Cover k origin (tag n pair) t := by
    apply DriverPersistence.coverFailed ord oldCover seq write full now ret _ (tag_ge ..)
    intro old newer hp affects
    change pair = some (old,newer) at hp
    rw [hp]
    exact DriverBarrier.supersededWait old newer n affects
  constructor
  · cases hp : s.barrier.pending with
    | some n =>
      have previous : Cover k origin n s := by simpa [limit,hp] using inv.current
      have carry' := carry previous
      change Cover k origin ((redirect s.barrier pair).pending.getD _) _
      rwa [redirect_pending, hp]
    | none =>
      have atWater : Cover k origin s.writes.durable s := by simpa [limit,hp] using inv.current
      obtain ⟨n,c,lo,hi,mem⟩ := DriverPersistence.coverDurable ord atWater (Nat.le_refl _)
      refine ⟨n,c,lo,?_,Or.inr mem⟩
      change n ≤ (redirect s.barrier pair).pending.getD (DriverPersistence.failed _ _ _ _ _).1.durable
      simpa [redirect_pending,hp,DriverPersistence.failed_watermark] using hi
  · intro e member selected
    change e ∈ (redirect s.barrier pair).held at member
    rw [redirect_held] at member
    obtain ⟨a,m,rfl⟩ := List.mem_map.mp member
    exact carry (inv.held a m selected)

private theorem preserved {stored k origin marked admits s} (path : After stored k origin marked admits s) :
    Reached stored s ∧ Safe k origin marked s := by
  induction path with
  | @start s prior content source seq room fresh =>
    subst origin
    refine ⟨.record prior k content room, ⟨DriverPersistence.coverInitial s.writes k content s.receipts, ?_⟩⟩
    intro e held watch
    change e ∈ (redirect s.barrier _).held at held
    rw [redirect_held] at held
    obtain ⟨a,old,rfl⟩ := List.mem_map.mp held
    exact (fresh a old watch).elim
  | record _ key v source room ih => exact ⟨.record ih.1 key v room, propagated ih.1 ih.2 key v⟩
  | body _ h v room ih => exact ⟨.body ih.1 h v room, ⟨DriverPersistence.coverPush ih.2.current _,
      fun e he marked' => DriverPersistence.coverPush (ih.2.held e he marked') _⟩⟩
  | prune _ h room ih => exact ⟨.prune ih.1 h room, ⟨DriverPersistence.coverPush ih.2.current _,
      fun e he marked' => DriverPersistence.coverPush (ih.2.held e he marked') _⟩⟩
  | offer _ a ih => exact ⟨.offer ih.1 a, preservedOffer ih.2 a⟩
  | @poll prev _ now ih =>
    have curr := DriverPersistence.coverNext ih.2.current now
    refine ⟨.poll ih.1 now, ⟨?_, fun e he marked' => DriverPersistence.coverNext (ih.2.held e he marked') now⟩⟩
    change DriverPersistence.RecordCover k origin
      (prev.barrier.pending.getD (DriverPersistence.next prev.writes now).1.durable) _ _
    rw [(DriverPersistence.next_shape prev.writes now).2.1]
    exact curr
  | ok _ seq auth ih => exact ⟨.ok ih.1 seq auth, preservedOk (DriverPersistence.valid (writesTrace ih.1)).ordered ih.2 seq⟩
  | err _ seq w full now ret ih =>
    have v := DriverPersistence.valid (writesTrace ih.1)
    exact ⟨.err ih.1 seq w full now ret, preservedErr v.ordered v.receiptBound ih.2 seq w full now ret⟩
  | @bound s _ seq live ih =>
    refine ⟨.bound ih.1 seq live, ⟨?_, ih.2.held⟩⟩
    have up : s.writes.durable ≤ seq := by
      obtain ⟨e, mem, rfl⟩ := live
      exact Nat.le_of_lt ((DriverPersistence.valid (writesTrace ih.1)).ordered.bounds e mem).1
    apply weaken ih.2.current
    simp only [limit, routeBound, DriverBarrier.awaiting]
    cases h : s.barrier.pending <;> simp [Option.elim] <;> omega

/-- Forget the selected record and retain the underlying kernel history. -/
theorem After.reached {stored k origin marked admits s} (path : After stored k origin marked admits s) :
    Reached stored s := (preserved path).1

/-- A marked gated effect that goes straight to Kernel::effect is covered by a
real successful write of this instance and key at or after the original record. -/
theorem immediateHasRecord {stored k origin marked admits s} (path : After stored k origin marked admits s)
    (a : DriverBarrier.Action) (_ : marked a) (gated : DriverBarrier.gated a = true)
    (released : (routeHeld s a).2 = some a) :
    ∃ seq contents, origin ≤ seq ∧ stored ⟨seq,.record k contents⟩ ∧ ⟨seq,.record k contents⟩ ∈ s.receipts := by
  obtain ⟨reached, inv⟩ := preserved path
  have valid := DriverPersistence.valid (writesTrace reached)
  have clear := ((DriverBarrier.admitImmediate s.barrier a).mp released).resolve_right (by simp [gated])
  have cov : Cover k origin s.writes.durable s := by simpa [limit,clear] using inv.current
  obtain ⟨seq,c,lo,_,mem⟩ := DriverPersistence.coverDurable valid.ordered cov (Nat.le_refl _)
  exact ⟨seq,c,lo,valid.authentic _ mem,mem⟩

/-- A held effect released on acknowledgment has an actual durable same-key
record. Queue supersession may change the record bytes and sequence. Other
keys' receipts and the merely visible staging replacement cannot witness it. -/
theorem releasedHasRecord {stored k origin marked admits s} (path : After stored k origin marked admits s)
    (seq : Nat) (ack : ∀ e, DriverPersistence.accepted s.writes seq = some e → stored e)
    {a : DriverBarrier.Action} (selected : marked a) (released : a ∈ (completeOk s seq).2) :
    ∃ n contents, origin ≤ n ∧ n ≤ (DriverPersistence.done s.writes seq).durable ∧
      stored ⟨n,.record k contents⟩ ∧ ⟨n,.record k contents⟩ ∈ (completeOk s seq).1.receipts := by
  obtain ⟨reached, inv⟩ := preserved path
  let q := DriverPersistence.done s.writes seq
  have v := DriverPersistence.valid (writesTrace (Reached.ok reached seq ack))
  change a ∈ (DriverBarrier.release s.barrier q.durable).2 at released
  rw [DriverBarrier.releasedActions] at released
  obtain ⟨⟨n,action⟩, member, rfl⟩ := List.mem_map.mp released
  have partition := DriverBarrier.releasePartition s.barrier q.durable
  have held : (n,action) ∈ s.barrier.held := partition ▸ List.mem_append_left _ member
  have cover := DriverPersistence.coverDone (inv.held _ held selected) seq
  have past := DriverBarrier.releaseCovered _ _ _ _ member
  obtain ⟨j,c,lo,hi,receipt⟩ := DriverPersistence.coverDurable v.ordered cover past
  exact ⟨j,c,lo,Nat.le_trans hi past,v.authentic _ receipt,receipt⟩

end Sumeragi.DriverRecordOrigin
