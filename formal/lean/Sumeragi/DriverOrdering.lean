import Sumeragi.DriverPipeline

/-! Cross-invariants of the persistence queue and publication barrier at the
kernel boundary. A worker completion supplies its own sequence; the queue's
accepted watermark determines which effects the kernel receives. -/
namespace Sumeragi.DriverOrdering
open DriverPipeline

structure Bounds (b : DriverBarrier.State) (durable last : Nat) : Prop where
  order : DriverBarrier.Invariant b
  pending : ∀ n ∈ b.pending, durable < n ∧ n ≤ last
  held : ∀ e ∈ b.held, durable < e.1

private theorem widen {b d l m} (h : Bounds b d l) (up : l ≤ m) : Bounds b d m :=
  ⟨h.order, fun n mem => ⟨(h.pending n mem).1, Nat.le_trans (h.pending n mem).2 up⟩, h.held⟩

private theorem shifted {b d l} (h : Bounds b d l) (old new : Nat) (bound : new ≤ l) :
    Bounds (DriverBarrier.superseded b old new) d l := by
  refine ⟨DriverBarrier.supersededInvariant b old new h.order, ?_, ?_⟩
  · intro n hn
    change b.pending.map (DriverBarrier.later old new) = some n at hn
    obtain ⟨x, hx, rfl⟩ := Option.map_eq_some_iff.mp hn
    obtain ⟨lo, hi⟩ := h.pending x hx
    refine ⟨Nat.lt_of_lt_of_le lo (DriverBarrier.later_ge ..), ?_⟩
    unfold DriverBarrier.later
    split <;> omega
  · intro e he
    obtain ⟨x, hx, rfl⟩ := List.mem_map.mp he
    exact Nat.lt_of_lt_of_le (h.held x hx) (DriverBarrier.later_ge ..)

private theorem redirected {b d l} (h : Bounds b d l) (pair : Option (Nat × Nat))
    (bound : ∀ old new, pair = some (old,new) → new ≤ l) : Bounds (redirect b pair) d l := by
  cases pair with
  | none => exact h
  | some xy => exact shifted h xy.1 xy.2 (bound _ _ rfl)

private theorem addRecord {b d l} (h : Bounds b d l) (room : d < l) :
    Bounds (DriverBarrier.persisting b l) d l :=
  ⟨DriverBarrier.persistingInvariant b l h.order (fun n hn => (h.pending n hn).2),
   fun _ hn => by cases hn; exact ⟨room, Nat.le_refl _⟩, h.held⟩

private theorem offer {b d l} (h : Bounds b d l) (a : DriverBarrier.Action) :
    Bounds (DriverBarrier.admit b a).1 d l := by
  refine ⟨DriverBarrier.admitInvariant b a h.order, ?_, ?_⟩
  · rw [DriverBarrier.admitPending]
    exact h.pending
  · cases hp : b.pending with
    | none => simpa [DriverBarrier.admit, hp] using h.held
    | some seq =>
      by_cases g : DriverBarrier.gated a = true
      · rw [DriverBarrier.heldOnAdmit b seq a hp g]
        intro e he
        rcases List.mem_append.mp ((DriverBarrier.holdSublist b seq a).subset he) with mem | last
        · exact h.held e mem
        · obtain rfl := List.mem_singleton.mp last
          exact (h.pending seq hp).1
      · simpa [DriverBarrier.admit, hp, g] using h.held

private theorem acknowledge {b d l} (h : Bounds b d l) (done : Nat) :
    Bounds (DriverBarrier.release b done).1 done l := by
  refine ⟨DriverBarrier.releaseInvariant b done h.order, ?_, fun _ he => DriverBarrier.releaseAbove b done h.order he⟩
  intro p hp
  change (if b.pending.any (fun n => decide (n ≤ done)) then none else b.pending) = some p at hp
  split at hp
  · contradiction
  next condition =>
    obtain ⟨_, upper⟩ := h.pending p hp
    simp [hp] at condition
    exact ⟨condition, upper⟩

private theorem narrow {b d l d'} (h : Bounds b d l) (le : d' ≤ d) : Bounds b d' l :=
  ⟨h.order, fun n hn => ⟨Nat.lt_of_le_of_lt le (h.pending n hn).1, (h.pending n hn).2⟩,
   fun e he => Nat.lt_of_le_of_lt le (h.held e he)⟩

/-- Every held effect waits strictly beyond the durable watermark. Every
outstanding barrier points to a sequence already allocated by this queue. -/
theorem barrierOrder {stored s} (path : Reached stored s) :
    Bounds s.barrier s.writes.durable s.writes.last := by
  induction path with
  | init backoff count bytes => exact ⟨DriverBarrier.initialInvariant count bytes, by simp [initial], by simp [initial]⟩
  | @record s prior k v room ih =>
    let q := (DriverPersistence.pushRecord s.writes k v).1
    let old := (DriverPersistence.pushRecord s.writes k v).2
    have watermark := (DriverPersistence.valid (writesTrace prior)).ordered.watermark
    have up : q.last = s.writes.last+1 := rfl
    change Bounds (DriverBarrier.persisting (redirect s.barrier (old.map (fun n => (n, q.last)))) q.last)
      s.writes.durable q.last
    apply addRecord _ (by omega)
    apply redirected (widen ih (by omega)) _
    intro o n pair
    obtain ⟨x, _, same⟩ := Option.map_eq_some_iff.mp pair
    cases same
    exact Nat.le_refl _
  | body _ _ _ _ ih | prune _ _ _ ih => exact widen ih (Nat.le_succ _)
  | offer _ a ih => exact offer ih a
  | @bound s prior seq live ih =>
    obtain ⟨e, mem, rfl⟩ := live
    have b := (DriverPersistence.valid (writesTrace prior)).ordered.bounds e mem
    refine ⟨DriverBarrier.awaitingInvariant _ _ ih.order, ?_, ih.held⟩
    intro p hp
    change p ∈ (DriverBarrier.awaiting s.barrier e.seq).pending at hp
    rw [DriverBarrier.awaiting_pending] at hp
    cases h : s.barrier.pending with
    | none =>
      simp only [h, Option.elim, Option.mem_def, Option.some.injEq] at hp
      subst hp; exact b
    | some m =>
      simp only [h, Option.elim, Option.mem_def, Option.some.injEq] at hp
      subst hp
      have old := ih.pending m h
      exact ⟨Nat.lt_of_lt_of_le old.1 (Nat.le_max_left _ _), Nat.max_le.mpr ⟨old.2, b.2⟩⟩
  | @poll s prior now ih =>
    have shape := (DriverPersistence.next_shape s.writes now).2
    simpa only [DriverPipeline.poll, shape.1, shape.2] using ih
  | @ok s prior seq auth ih =>
    let q := DriverPersistence.done s.writes seq
    have same : q.last = s.writes.last := by
      cases ha : DriverPersistence.accepted s.writes seq <;> simp [q, DriverPersistence.done, ha]
    change Bounds (DriverBarrier.release s.barrier q.durable).1 q.durable q.last
    rw [same]
    exact acknowledge ih _
  | @err s prior seq write full now returned ih =>
    have ord := (DriverPersistence.valid (writesTrace prior)).ordered
    have base : Bounds (redirect s.barrier (DriverPersistence.failed s.writes seq write full now).2.pair)
        s.writes.durable s.writes.last :=
      redirected ih _ (fun _ _ eq => DriverPersistence.failedNewerBound ord eq)
    show Bounds (refusedRelease (redirect s.barrier (DriverPersistence.failed s.writes seq write full now).2.pair)
        seq (DriverPersistence.failed s.writes seq write full now).2).1
      (DriverPersistence.failed s.writes seq write full now).1.durable
      (DriverPersistence.failed s.writes seq write full now).1.last
    rw [DriverPersistence.failed_watermark, DriverPersistence.failed_last]
    generalize hf : (DriverPersistence.failed s.writes seq write full now).2 = f at base ⊢
    cases f with
    | refused =>
      have below : s.writes.durable ≤ seq := by
        cases ha : DriverPersistence.accepted s.writes seq with
        | none => simp [DriverPersistence.failed, ha] at hf
        | some e =>
          obtain ⟨flight, rfl⟩ := (DriverPersistence.accepted_iff ..).mp ha
          exact Nat.le_of_lt (ord.bounds e (by simp [DriverPersistence.live, flight])).1
      exact narrow (acknowledge base seq) below
    | _ => exact base

/-- An out-of-date or otherwise unrelated acknowledgement leaves the entire
joint projection unchanged and returns no effects to the handler. -/
theorem staleCompletion {stored s} (path : Reached stored s) (seq : Nat)
    (stale : s.writes.flight.map DriverPersistence.Entry.seq ≠ some seq) :
    completeOk s seq = (s, []) := by
  have order := barrierOrder path
  have empty := DriverBarrier.release_noop _ _ order.held (fun n h => (order.pending n h).1)
  have noMatch : DriverPersistence.accepted s.writes seq = none := by
    cases ha : DriverPersistence.accepted s.writes seq with
    | none => rfl
    | some e =>
      obtain ⟨flight, same⟩ := (DriverPersistence.accepted_iff ..).mp ha
      simp [flight, same] at stale
  change (let q := DriverPersistence.done s.writes seq
          let out := DriverBarrier.release s.barrier q.durable
          (State.mk q out.1 ((DriverPersistence.accepted s.writes seq).toList ++ s.receipts), out.2)) = _
  rw [DriverPersistence.stale_done _ _ stale, noMatch]
  simp [empty]

/-- If an acknowledgement actually released effects, the exact in-flight
payload and sequence were accepted, stored, and recorded as the newest receipt. -/
theorem releaseReceipt {stored s} (path : Reached stored s) (seq : Nat)
    (ok : ∀ e, DriverPersistence.accepted s.writes seq = some e → stored e)
    (nonempty : (completeOk s seq).2 ≠ []) :
    ∃ e, s.writes.flight = some e ∧ e.seq = seq ∧ stored e ∧
      (completeOk s seq).1.receipts = e :: s.receipts ∧ (completeOk s seq).1.writes.durable = e.seq := by
  cases ha : DriverPersistence.accepted s.writes seq with
  | none =>
    have stale : s.writes.flight.map DriverPersistence.Entry.seq ≠ some seq := by
      intro eq
      obtain ⟨e, flight, same⟩ := Option.map_eq_some_iff.mp eq
      have hit := (DriverPersistence.accepted_iff ..).mpr ⟨flight, same⟩
      simp [ha] at hit
    simp [staleCompletion path _ stale] at nonempty
  | some e =>
    obtain ⟨flight, rfl⟩ := (DriverPersistence.accepted_iff ..).mp ha
    exact ⟨e, flight, rfl, ok e ha, by simp [completeOk, ha], DriverPersistence.done_matching flight⟩

/-- The last pending barrier, once covered by a matching completion, passes its
entire retained suffix to the effect handler in admission order. -/
theorem drainPending {stored s} (path : Reached stored s) (e : DriverPersistence.Entry)
    (flight : s.writes.flight = some e) (pending : Nat) (last : s.barrier.pending = some pending)
    (covers : pending ≤ e.seq) :
    (completeOk s e.seq).2 = s.barrier.held.map Prod.snd ∧
    (completeOk s e.seq).1.barrier.held = [] := by
  have eq := DriverPersistence.done_matching flight
  change (DriverBarrier.release s.barrier (DriverPersistence.done s.writes e.seq).durable).2 = _ ∧
    (DriverBarrier.release s.barrier (DriverPersistence.done s.writes e.seq).durable).1.held = []
  rw [eq]
  exact DriverBarrier.releasePending _ _ _ (barrierOrder path).order last covers

/-- The barrier's outstanding sequence is not beyond every write still owned by
the queue or the worker, so servicing the live writes clears it. It can be a
record, or a body that a proposal, vote or dissemination follows (§7.4 body
bound). A body can leave the queue without a write (a capacity refusal releases
through it, a `Prune` push removes it), so the outstanding sequence itself need
not be live; a newer write then is. -/
theorem pendingLive {stored s} (path : Reached stored s) :
    ∀ n ∈ s.barrier.pending, ∃ e ∈ DriverPersistence.live s.writes, n ≤ e.seq := by
  induction path with
  | init => intro n hn; simp [initial] at hn
  | @record s prior k v room ih =>
    intro n hn
    change n ∈ (DriverBarrier.persisting _ (DriverPersistence.pushRecord s.writes k v).1.last).pending at hn
    simp only [DriverBarrier.persisting, Option.mem_def, Option.some.injEq] at hn
    subst hn
    exact ⟨⟨s.writes.last+1, .record k v⟩, DriverPersistence.pushRecord_live s.writes k v, Nat.le_refl _⟩
  | @body s prior h bytes room ih =>
    intro n hn
    obtain ⟨e, mem, le⟩ := ih n hn
    have top := ((DriverPersistence.valid (writesTrace prior)).ordered.bounds e mem).2
    exact ⟨_, DriverPersistence.push_live s.writes _, by simp only; omega⟩
  | @prune s prior h room ih =>
    intro n hn
    obtain ⟨e, mem, le⟩ := ih n hn
    have top := ((DriverPersistence.valid (writesTrace prior)).ordered.bounds e mem).2
    exact ⟨_, DriverPersistence.push_live s.writes _, by simp only; omega⟩
  | @offer s prior a ih =>
    intro n hn
    change n ∈ (DriverBarrier.admit s.barrier a).1.pending at hn
    rw [DriverBarrier.admitPending] at hn
    exact ih n hn
  | @bound s prior seq live ih =>
    intro n hn
    change n ∈ (DriverBarrier.awaiting s.barrier seq).pending at hn
    rw [DriverBarrier.awaiting_pending] at hn
    obtain ⟨b, bmem, rfl⟩ := live
    cases hp : s.barrier.pending with
    | none =>
      simp only [hp, Option.elim, Option.mem_def, Option.some.injEq] at hn
      exact ⟨b, bmem, by omega⟩
    | some m =>
      simp only [hp, Option.elim, Option.mem_def, Option.some.injEq] at hn
      subst hn
      by_cases le : m ≤ b.seq
      · exact ⟨b, bmem, by omega⟩
      · obtain ⟨e, mem, me⟩ := ih m hp
        exact ⟨e, mem, by omega⟩
  | @poll s prior now ih =>
    intro n hn
    have shape := (DriverPersistence.next_shape s.writes now).1
    obtain ⟨e, mem, le⟩ := ih n hn
    exact ⟨e, by change e ∈ DriverPersistence.live (DriverPersistence.next s.writes now).1; rw [shape]; exact mem,
      le⟩
  | @ok s prior seq auth ih =>
    intro n hn
    change n ∈ (DriverBarrier.release s.barrier (DriverPersistence.done s.writes seq).durable).1.pending at hn
    rw [DriverBarrier.release_pending] at hn
    cases hp : s.barrier.pending with
    | none => simp [hp] at hn
    | some m =>
      simp only [hp, Option.mem_def, Option.filter] at hn
      split at hn
      · next above =>
        obtain rfl : m = n := Option.some.inj hn
        obtain ⟨e, mem, le⟩ := ih m hp
        refine ⟨e, ?_, le⟩
        change e ∈ DriverPersistence.live (DriverPersistence.done s.writes seq)
        cases ha : DriverPersistence.accepted s.writes seq with
        | none => simpa [DriverPersistence.done, ha] using mem
        | some f =>
          obtain ⟨flight, rfl⟩ := (DriverPersistence.accepted_iff ..).mp ha
          have water := DriverPersistence.done_matching flight
          simp only [DriverPersistence.live, flight, Option.toList_some, List.singleton_append,
            List.mem_cons] at mem
          rcases mem with rfl | queued
          · rw [water] at above; simp at above; omega
          · simp [DriverPersistence.done, ha, DriverPersistence.live, queued]
      · contradiction
  | @err s prior seq write full now returned ih =>
    intro n hn
    have ord := (DriverPersistence.valid (writesTrace prior)).ordered
    let result := DriverPersistence.failed s.writes seq write full now
    change n ∈ (refusedRelease (redirect s.barrier result.2.pair) seq result.2).1.pending at hn
    have survives {x : DriverPersistence.Entry} (mem : x ∈ DriverPersistence.live s.writes)
        (ne : x.seq ≠ seq) : x ∈ DriverPersistence.live result.1 := by
      rcases DriverPersistence.failed_keeps (full := full) (now := now) returned mem with after | ⟨same, _⟩
      · exact after
      · exact (ne same).elim
    have own {x : DriverPersistence.Entry} (mem : x ∈ DriverPersistence.live s.writes) (eq : x.seq = seq)
        (notRefused : result.2 ≠ .refused) (notSuperseded : ∀ newer, result.2 ≠ .superseded seq newer) :
        ∃ e ∈ DriverPersistence.live result.1, seq ≤ e.seq := by
      rcases DriverPersistence.failed_keeps (full := full) (now := now) returned mem with after | ⟨_, _, gone⟩
      · exact ⟨x, after, by omega⟩
      · cases ha : DriverPersistence.accepted s.writes seq with
        | none => exact ⟨x, by simpa [result, DriverPersistence.failed, ha] using mem, by omega⟩
        | some f =>
          rcases gone with ⟨waiting, outcome, hd⟩ | ⟨newer, hs⟩
          · obtain ⟨h, c, _, (⟨rfl, rfl⟩ | ⟨rfl, rfl⟩)⟩ := DriverPersistence.bodyDrop_shape hd
            · refine ⟨⟨seq, .prune h⟩, ?_, Nat.le_refl _⟩
              change _ ∈ DriverPersistence.live (DriverPersistence.failed s.writes seq write full now).1
              rw [DriverPersistence.failed_dropped ha hd]
              simp [DriverPersistence.live]
            · exact (notRefused (by simp [result, DriverPersistence.failed_dropped ha hd])).elim
          · exact (notSuperseded newer hs).elim
    have keep {m : Nat} (hm : m ∈ s.barrier.pending) (notRefused : result.2 ≠ .refused)
        (notSuperseded : ∀ newer, result.2 ≠ .superseded seq newer) :
        ∃ e ∈ DriverPersistence.live result.1, m ≤ e.seq := by
      obtain ⟨e, mem, le⟩ := ih m hm
      by_cases same : e.seq = seq
      · obtain ⟨e', mem', le'⟩ := own mem same notRefused notSuperseded
        exact ⟨e', mem', by omega⟩
      · exact ⟨e, survives mem same, le⟩
    generalize hf : result.2 = f at hn
    cases f with
    | refused =>
      simp only [refusedRelease, DriverPersistence.Failure.pair, redirect,
        DriverBarrier.release_pending] at hn
      cases hp : s.barrier.pending with
      | none => simp [hp] at hn
      | some m =>
        simp only [hp, Option.mem_def, Option.filter] at hn
        split at hn
        · next above =>
          obtain rfl : m = n := Option.some.inj hn
          obtain ⟨e, mem, le⟩ := ih m hp
          exact ⟨e, survives mem (by simp at above; omega), le⟩
        · contradiction
    | superseded old newer =>
      have hpair : result.2.pair = some (old, newer) := by simp [hf, DriverPersistence.Failure.pair]
      have same := DriverPersistence.failedPair hpair
      subst same
      obtain ⟨k, c, nc, _, lt, queued⟩ := DriverPersistence.failed_supersedes_same_key ord hpair
      have newerLive : (⟨newer, .record k nc⟩ : DriverPersistence.Entry) ∈ DriverPersistence.live result.1 :=
        survives (List.mem_append_right _ queued) (by simp only; omega)
      simp only [refusedRelease, DriverPersistence.Failure.pair] at hn
      change n ∈ s.barrier.pending.map (DriverBarrier.later old newer) at hn
      obtain ⟨m, hm, rfl⟩ := Option.map_eq_some_iff.mp hn
      obtain ⟨e, mem, le⟩ := ih m hm
      rcases DriverBarrier.later_cases old newer m with eq | eq <;> rw [eq]
      · by_cases hit : e.seq = old
        · exact ⟨_, newerLive, by simp only; omega⟩
        · exact ⟨e, survives mem hit, le⟩
      · exact ⟨_, newerLive, Nat.le_refl _⟩
    | retried | pruned | unknown =>
      simp only [refusedRelease, DriverPersistence.Failure.pair, redirect] at hn
      exact keep hn (by simp [hf]) (by simp [hf])

/-- One due poll followed by a successful completion of the worker-owned
entry, or a poll alone when there is no remaining work. -/
def service (s : State) (now : DriverPersistence.Time) : State × List DriverBarrier.Action :=
  let polled := (poll s now).1
  match polled.writes.flight with
  | none => (polled, [])
  | some e => completeOk polled e.seq

private theorem serviceWrites (s : State) (now : DriverPersistence.Time) :
    (service s now).1.writes = DriverPersistence.service s.writes now := by
  unfold service DriverPersistence.service
  change (match (DriverPersistence.next s.writes now).1.flight with
    | none => ((poll s now).1, []) | some e => completeOk (poll s now).1 e.seq).1.writes = _
  cases h : (DriverPersistence.next s.writes now).1.flight <;> simp only [h] <;> rfl

private theorem serviceReached {s : State} (path : Reached (fun _ => True) s) (now : DriverPersistence.Time) :
    Reached (fun _ => True) (service s now).1 := by
  cases h : (poll s now).1.writes.flight <;> simp only [service, h]
  · exact .poll path now
  · exact .ok (.poll path now) _ (by simp)

/-- Collect all handler calls produced by a finite run of successful service
cycles. The incoming action queue is quiet for this interval. -/
def cycles (now : DriverPersistence.Time) : Nat → State → State × List DriverBarrier.Action
  | 0, s => (s, [])
  | n+1, s =>
    let first := service s now
    let tail := cycles now n first.1
    (tail.1, first.2 ++ tail.2)

private theorem cyclesWrites (now : DriverPersistence.Time) (n : Nat) (s : State) :
    (cycles now n s).1.writes = DriverPersistence.serviceCycles now n s.writes := by
  induction n generalizing s with
  | zero => rfl
  | succ n ih => simp only [cycles, DriverPersistence.serviceCycles, ih, serviceWrites]

private theorem forgetStore {s stored} (h : Reached stored s) : Reached (fun _ => True) s := by
  induction h with
  | init => exact .init ..
  | record _ _ _ room ih => exact .record ih _ _ room
  | body _ _ _ room ih => exact .body ih _ _ room
  | prune _ _ room ih => exact .prune ih _ room
  | offer _ a ih => exact .offer ih a
  | bound _ seq live ih => exact .bound ih seq live
  | poll _ now ih => exact .poll ih now
  | ok _ seq auth ih => exact .ok ih seq (by simp)
  | err _ seq w full now ret ih => exact .err ih seq w full now ret

private theorem cyclesReached {s : State} (path : Reached (fun _ => True) s)
    (now : DriverPersistence.Time) (n : Nat) : Reached (fun _ => True) (cycles now n s).1 := by
  induction n generalizing s with
  | zero => exact path
  | succ n ih => exact ih (serviceReached path now)

private theorem servicePartition (s : State) (now : DriverPersistence.Time) :
    (service s now).2 ++ (service s now).1.barrier.held.map Prod.snd = s.barrier.held.map Prod.snd := by
  cases h : (poll s now).1.writes.flight with
  | none => simp only [service, h]; rfl
  | some e =>
    simp only [service, h]
    let b := (poll s now).1.barrier
    let d := (DriverPersistence.done (poll s now).1.writes e.seq).durable
    change (DriverBarrier.release b d).2 ++ (DriverBarrier.release b d).1.held.map Prod.snd = _
    have eq := congrArg (List.map Prod.snd) (DriverBarrier.releasePartition b d)
    simpa only [DriverBarrier.releasedActions, List.map_append] using eq

private theorem cyclesPartition (now : DriverPersistence.Time) (n : Nat) (s : State) :
    (cycles now n s).2 ++ (cycles now n s).1.barrier.held.map Prod.snd = s.barrier.held.map Prod.snd := by
  induction n generalizing s with
  | zero => rfl
  | succ n ih => simp only [cycles, List.append_assoc, ih, servicePartition]

/-- Once the retry deadline has been reached, servicing all currently live
writes successfully returns every held effect, in order, within that many poll
and completion cycles. This includes any write already in flight. -/
theorem drainAfterWrites {stored s} (path : Reached stored s) (now : DriverPersistence.Time)
    (ready : DriverPersistence.due s.writes now = true) :
    let n := (DriverPersistence.live s.writes).length
    let out := cycles now n s
    out.1.barrier.pending = none ∧ out.1.barrier.held = [] ∧ out.2 = s.barrier.held.map Prod.snd := by
  let n := (DriverPersistence.live s.writes).length
  let finish := (cycles now n s).1
  have endPath : Reached (fun _ => True) finish := cyclesReached (forgetStore path) now n
  have endLive : DriverPersistence.live finish.writes = [] := by
    change DriverPersistence.live (cycles now n s).1.writes = []
    rw [cyclesWrites, DriverPersistence.drain _ _ ready]
    simp [n]
  have order := barrierOrder endPath
  have empty : finish.barrier.pending = none := by
    cases h : finish.barrier.pending with
    | none => rfl
    | some seq =>
      obtain ⟨e, mem, _⟩ := pendingLive endPath seq h
      simp [endLive] at mem
  have held : finish.barrier.held = [] := by
    apply List.eq_nil_iff_forall_not_mem.mpr
    intro e he
    obtain ⟨_, waiting, _⟩ := order.order.waiting e he
    simp [empty] at waiting
  have sent := cyclesPartition now n s
  change _ ++ finish.barrier.held.map Prod.snd = _ at sent
  exact ⟨empty, held, by simpa [held] using sent⟩

end Sumeragi.DriverOrdering
