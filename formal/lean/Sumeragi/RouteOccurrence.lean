import Sumeragi.CompiledDispatch
import Sumeragi.RouteInstall

/-! Positional occurrences on the certificate return path.

`DriverFeedback.origin` and `FeedbackAgreement.Inputs` relate a dispatched
notice to the local queue by membership, so two equal queue entries can share
one witness. This module indexes the occurrences instead.

* `stream q turns` lists every local-queue occurrence in FIFO order: the
  pending items, then the items each turn appends (`collect` drops only the
  synchronous recovery item).
* `consumed q turns i` counts the queue heads popped by the selections before
  turn `i`. `occurrence` shows that the notice selected at run index `i` is the
  occurrence at stream position `consumed q turns i`, and that this occurrence
  had been appended by turn `i`. `consumed_lt` and `consumed_injective` show
  that two selections at different run indices read different stream
  positions, so they never share an occurrence even when the items are equal.
* For a queue built from arrival batches, `batchOccurrence` returns the
  arrival index of the selected occurrence, its rank among queued arrivals,
  and that it arrived no later than the selecting turn.
* For the cumulative installation log of `RouteInstall.Run`, `Run.qcAt` shows
  that the `k`-th delivered job carries the `k`-th installed certificate, and
  `Run.installedAt` that the `k`-th installation was admitted by a route at a
  reachable state with exactly `k` earlier installations.

All statements are about the Lean models `DriverFeedback.run` and
`RouteInstall.Run`. Their correspondence to the native driver loop and worker
batches is an interface stated by the theorems that use them. -/
namespace Sumeragi.RouteOccurrence

open DriverFeedback (Queue Turn Item immediate collect select run)
open CompiledDispatch (turnAt turnAt_eq)

/-- The items a reached turn appends to the local queue. -/
def fresh (t : Turn) : List Item := t.incoming.filter fun e => !immediate e

/-- Every occurrence that enters the local queue, in FIFO order. -/
def stream (q : Queue) (turns : List Turn) : List Item := q.pending ++ turns.flatMap fresh

/-- Queue heads popped by the selections of the turns before index `i`. -/
def consumed (q : Queue) : List Turn → Nat → Nat
  | [], _ => 0
  | _ :: _, 0 => 0
  | t :: rest, j+1 =>
    if t.reached then
      ((collect q t.incoming).pending.length - (select (collect q t.incoming) t).2.pending.length) +
        consumed (select (collect q t.incoming) t).2 rest j
    else 0

/-- A selection either leaves the pending items alone or pops exactly the head. -/
theorem select_pending (q : Queue) (t : Turn) :
    (select q t).2.pending = q.pending ∨ ∃ e, q.pending = e :: (select q t).2.pending := by
  obtain ⟨halted, pending⟩ := q
  cases pending with
  | nil =>
    left
    simp only [select]
    split <;> rfl
  | cons e rest =>
    simp only [select]
    split
    · exact Or.inl rfl
    · exact Or.inl rfl
    · exact Or.inl rfl
    · exact Or.inr ⟨e, rfl⟩

/-- The queue a reached turn selects from is the suffix of everything appended
so far after exactly `consumed q turns i` pops. -/
theorem fifo {q : Queue} {turns : List Turn} {i : Nat} {ready : Queue} {t : Turn}
    (found : turnAt q turns i = some (ready,t)) :
    ∃ pre : List Item, pre.length = consumed q turns i ∧
      q.pending ++ (turns.take (i+1)).flatMap fresh = pre ++ ready.pending := by
  induction turns generalizing q i with
  | nil => simp [turnAt] at found
  | cons u rest ih =>
    cases reached : u.reached with
    | false => simp [turnAt, reached] at found
    | true =>
      have col : (collect q u.incoming).pending = q.pending ++ fresh u := by
        rw [DriverFeedback.collected]
        rfl
      cases i with
      | zero =>
        simp only [turnAt, reached, ↓reduceIte, Option.some.injEq, Prod.mk.injEq] at found
        obtain ⟨rfl, rfl⟩ := found
        refine ⟨[], by simp [consumed], ?_⟩
        rw [List.take_succ_cons, List.take_zero, List.flatMap_cons, List.flatMap_nil,
          List.append_nil, List.nil_append, col]
      | succ j =>
        simp only [turnAt, reached, ↓reduceIte] at found
        obtain ⟨pre, len, eq⟩ := ih found
        have parts : q.pending ++ ((u :: rest).take (j+1+1)).flatMap fresh =
            (collect q u.incoming).pending ++ (rest.take (j+1)).flatMap fresh := by
          rw [col, List.take_succ_cons, List.flatMap_cons, List.append_assoc]
        rcases select_pending (collect q u.incoming) u with same | ⟨e, popped⟩
        · refine ⟨pre, ?_, ?_⟩
          · simp only [consumed, reached, ↓reduceIte, same, Nat.sub_self, Nat.zero_add, len]
          · rw [parts, ← same, eq]
        · refine ⟨e :: pre, ?_, ?_⟩
          · simp only [consumed, reached, ↓reduceIte, List.length_cons, len]
            rw [popped, List.length_cons]
            omega
          · rw [parts, popped, List.cons_append, eq, List.cons_append]

theorem selectedAt {q : Queue} {turns : List Turn} {i : Nat} {x : DriverFeedback.Dispatch}
    (hit : (run q turns)[i]? = some x) :
    ∃ ready t, turnAt q turns i = some (ready,t) ∧ (select ready t).1 = x := by
  rw [← turnAt_eq] at hit
  cases found : turnAt q turns i with
  | none => simp [found] at hit
  | some pair =>
    obtain ⟨ready, t⟩ := pair
    exact ⟨ready, t, rfl, by simpa [found] using hit⟩

/-- The notice selected at run index `i` is the occurrence at stream position
`consumed q turns i`. That occurrence entered the queue by turn `i`. -/
theorem occurrence {q : Queue} {turns : List Turn} {i : Nat} {e : CommitApply.Event}
    (hit : (run q turns)[i]? = some (.notice e)) :
    (stream q turns)[consumed q turns i]? = some (.worker e) ∧
      consumed q turns i < (stream q (turns.take (i+1))).length := by
  obtain ⟨ready, t, found, pick⟩ := selectedAt hit
  have popped := (DriverFeedback.selectedOrigin pick).2
  obtain ⟨pre, len, eq⟩ := fifo found
  have front : stream q (turns.take (i+1)) = pre ++ Item.worker e :: (select ready t).2.pending := by
    rw [stream, eq, popped]
  have whole : stream q turns = stream q (turns.take (i+1)) ++ (turns.drop (i+1)).flatMap fresh := by
    rw [stream, stream, List.append_assoc, ← List.flatMap_append, List.take_append_drop]
  rw [whole, front, ← len]
  constructor
  · rw [List.append_assoc, List.getElem?_append_right (Nat.le_refl _), Nat.sub_self]
    rfl
  · simp

/-- A selection that pops a notice is followed only by selections at strictly
later stream positions. -/
theorem consumed_lt {q : Queue} {turns : List Turn} {i j : Nat} {ready : Queue} {t : Turn}
    {e : CommitApply.Event} {later : Queue × Turn}
    (found : turnAt q turns i = some (ready,t)) (pick : (select ready t).1 = .notice e)
    (other : turnAt q turns j = some later) (lt : i < j) :
    consumed q turns i < consumed q turns j := by
  induction turns generalizing q i j with
  | nil => simp [turnAt] at found
  | cons u rest ih =>
    cases reached : u.reached with
    | false => simp [turnAt, reached] at found
    | true =>
      cases j with
      | zero => omega
      | succ j =>
        cases i with
        | zero =>
          simp only [turnAt, reached, ↓reduceIte, Option.some.injEq, Prod.mk.injEq] at found
          obtain ⟨rfl, rfl⟩ := found
          have popped := (DriverFeedback.selectedOrigin pick).2
          simp only [consumed, reached, ↓reduceIte]
          rw [popped, List.length_cons]
          omega
        | succ i =>
          simp only [turnAt, reached, ↓reduceIte] at found other
          have step := ih found other (by omega)
          simp only [consumed, reached, ↓reduceIte]
          omega

/-- Two notices selected at the same stream position are the same selection. -/
theorem consumed_injective {q : Queue} {turns : List Turn} {i j : Nat} {e e' : CommitApply.Event}
    (left : (run q turns)[i]? = some (.notice e)) (right : (run q turns)[j]? = some (.notice e'))
    (same : consumed q turns i = consumed q turns j) : i = j := by
  obtain ⟨r₁, t₁, found₁, pick₁⟩ := selectedAt left
  obtain ⟨r₂, t₂, found₂, pick₂⟩ := selectedAt right
  rcases Nat.lt_trichotomy i j with lt | eq | gt
  · have := consumed_lt found₁ pick₁ found₂ lt
    omega
  · exact eq
  · have := consumed_lt found₂ pick₂ found₁ gt
    omega

/-- The `k`-th output of a `filterMap` comes from the unique source position
preceded by exactly `k` outputs. -/
theorem filterMap_index {α β : Type _} (f : α → Option β) :
    ∀ (xs : List α) (k : Nat) (y : β), (xs.filterMap f)[k]? = some y →
      ∃ m x, xs[m]? = some x ∧ f x = some y ∧ ((xs.take m).filterMap f).length = k
  | [], k, y, hit => by simp at hit
  | x :: xs, k, y, hit => by
    cases fx : f x with
    | none =>
      rw [List.filterMap_cons_none fx] at hit
      obtain ⟨m, z, found, fz, rank⟩ := filterMap_index f xs k y hit
      exact ⟨m+1, z, by simpa using found, fz, by simpa [List.filterMap_cons_none fx] using rank⟩
    | some z =>
      rw [List.filterMap_cons_some fx] at hit
      cases k with
      | zero =>
        simp only [List.getElem?_cons_zero, Option.some.injEq] at hit
        exact ⟨0, x, rfl, by rw [fx, hit], by simp⟩
      | succ k =>
        rw [List.getElem?_cons_succ] at hit
        obtain ⟨m, w, found, fw, rank⟩ := filterMap_index f xs k y hit
        exact ⟨m+1, w, by simpa using found, fw, by simp [List.filterMap_cons_some fx, rank]⟩

theorem rank_lt {α β : Type _} (f : α → Option β) {xs : List α} {m bound : Nat}
    (lt : ((xs.take m).filterMap f).length < ((xs.take bound).filterMap f).length) : m < bound := by
  apply Nat.lt_of_not_le
  intro le
  have := ((List.take_prefix_take_left (l := xs) le).filterMap f).length_le
  omega

section Batches

variable {α : Type _} (item : α → Option Item)

/-- The queue gathered from an initial drained batch of arrivals. -/
def batchQueue (halted : Bool) (initial : List α) : Queue :=
  collect ⟨halted,[]⟩ (initial.filterMap item)

/-- Each turn receives the image of its own drained batch. -/
def batchTurns (later : List (Turn × List α)) : List Turn :=
  later.map fun (t,batch) => {t with incoming := batch.filterMap item}

/-- The item an arrival contributes to the local queue, if any. -/
def queued (x : α) : Option Item := (item x).filter fun e => !immediate e

theorem batchTurns_take (later : List (Turn × List α)) (n : Nat) :
    (batchTurns item later).take n = batchTurns item (later.take n) := by
  simp [batchTurns]

theorem batch_stream (halted : Bool) (initial : List α) (later : List (Turn × List α)) :
    stream (batchQueue item halted initial) (batchTurns item later) =
      (initial ++ later.flatMap Prod.snd).filterMap (queued item) := by
  have turns : (batchTurns item later).flatMap fresh = (later.flatMap Prod.snd).filterMap (queued item) := by
    induction later with
    | nil => rfl
    | cons p rest ih =>
      obtain ⟨t, batch⟩ := p
      simp only [batchTurns, List.map_cons, List.flatMap_cons, List.filterMap_append] at ih ⊢
      rw [ih]
      congr 1
      simp only [fresh, List.filter_filterMap]
      rfl
  rw [stream, turns, List.filterMap_append]
  congr 1
  simp only [batchQueue, DriverFeedback.collected, List.nil_append, List.filter_filterMap]
  rfl

/-- The notice selected at run index `i` of a batch-built queue is the output
of the arrival at index `m`: exactly `consumed` queued arrivals precede it, and
it belongs to the initial batch or to the batch of a turn no later than `i`. -/
theorem batchOccurrence (halted : Bool) (initial : List α) (later : List (Turn × List α))
    {i : Nat} {e : CommitApply.Event}
    (hit : (run (batchQueue item halted initial) (batchTurns item later))[i]? = some (.notice e)) :
    ∃ m x, (initial ++ later.flatMap Prod.snd)[m]? = some x ∧ item x = some (.worker e) ∧
      (((initial ++ later.flatMap Prod.snd).take m).filterMap (queued item)).length =
        consumed (batchQueue item halted initial) (batchTurns item later) i ∧
      m < initial.length + ((later.take (i+1)).flatMap Prod.snd).length := by
  obtain ⟨found, bound⟩ := occurrence hit
  rw [batch_stream] at found
  rw [batchTurns_take, batch_stream] at bound
  obtain ⟨m, x, pos, out, rank⟩ := filterMap_index (queued item) _ _ _ found
  refine ⟨m, x, pos, (Option.filter_eq_some_iff.mp out).1, rank,
    rank_lt (queued item) (xs := initial ++ later.flatMap Prod.snd) ?_⟩
  have parts : later.flatMap Prod.snd =
      (later.take (i+1)).flatMap Prod.snd ++ (later.drop (i+1)).flatMap Prod.snd := by
    rw [← List.flatMap_append, List.take_append_drop]
  have front : (initial ++ later.flatMap Prod.snd).take
      (initial.length + ((later.take (i+1)).flatMap Prod.snd).length) =
        initial ++ (later.take (i+1)).flatMap Prod.snd := by
    rw [List.take_length_add_append, parts, List.take_left]
  rw [rank, front]
  exact bound

/-- Selections at different run indices of one batch-built queue read
different arrivals. -/
theorem batchDistinct (halted : Bool) (initial : List α) (later : List (Turn × List α))
    {i j m n : Nat} {e e' : CommitApply.Event}
    (left : (run (batchQueue item halted initial) (batchTurns item later))[i]? = some (.notice e))
    (right : (run (batchQueue item halted initial) (batchTurns item later))[j]? = some (.notice e'))
    (rankLeft : (((initial ++ later.flatMap Prod.snd).take m).filterMap (queued item)).length =
      consumed (batchQueue item halted initial) (batchTurns item later) i)
    (rankRight : (((initial ++ later.flatMap Prod.snd).take n).filterMap (queued item)).length =
      consumed (batchQueue item halted initial) (batchTurns item later) j)
    (diff : i ≠ j) : m ≠ n := by
  intro same
  subst same
  exact diff (consumed_injective left right (rankLeft.symm.trans rankRight))

end Batches

open RouteInstall (Run Route Schedule)

/-- The `k`-th delivered job carries the `k`-th installed certificate. -/
theorem Run.qcAt {a : Schedule} {s qs jobs} (r : Run a s qs jobs) {k : Nat}
    {job : CommitInstall.Applied} (found : jobs[k]? = some job) : qs[k]? = some job.qc := by
  obtain ⟨inside, _⟩ := List.getElem?_eq_some_iff.mp found
  rw [r.fifo, List.getElem?_append_left (by simpa using inside), List.getElem?_map, found,
    Option.map_some]

/-- The `k`-th installed certificate was admitted by a route at a reachable
state that had exactly `k` earlier installations. -/
theorem Run.installedAt {a : Schedule} {s qs jobs} (r : Run a s qs jobs) {k : Nat}
    {q : VotePool.QC} (found : qs[k]? = some q) :
    ∃ s' qs' jobs' env result height, Run a s' qs' jobs' ∧ qs'.length = k ∧
      Route (a.history height) (a.domain height) env s' q result := by
  revert found
  induction r with
  | boot => simp
  | @install s qs jobs env q' result prior custody height via ih =>
    intro found
    by_cases old : k < qs.length
    · rw [List.getElem?_append_left old] at found
      exact ih found
    · obtain ⟨inside, _⟩ := List.getElem?_eq_some_iff.mp found
      have eq : k = qs.length := by
        simp only [List.length_append, List.length_singleton] at inside
        omega
      subst eq
      rw [List.getElem?_append_right (Nat.le_refl _), Nat.sub_self] at found
      simp only [List.getElem?_cons_zero, Option.some.injEq] at found
      subst found
      exact ⟨s, qs, jobs, env, result, height, prior, rfl, via⟩
  | flush _ _ _ ih => exact ih
  | store _ _ ih => exact ih

/-- The installation admitted for the `k`-th delivered job. -/
theorem Run.deliveredAt {a : Schedule} {s qs jobs} (r : Run a s qs jobs) {k : Nat}
    {job : CommitInstall.Applied} (found : jobs[k]? = some job) :
    ∃ s' qs' jobs' env result height, Run a s' qs' jobs' ∧ qs'.length = k ∧
      Route (a.history height) (a.domain height) env s' job.qc result :=
  Run.installedAt r (Run.qcAt r found)

end Sumeragi.RouteOccurrence
