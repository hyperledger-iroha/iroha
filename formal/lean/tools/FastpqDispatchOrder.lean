import FastpqDispatchNetwork

/-! Network source visits on the non-genesis path. Digest workers fill
private predictions. The State thread alone consumes admissions. The
projection records its calls to execute_network_source, including the
failing call, and the inputs that a payment run completes in place of
such calls. It omits scratch writes, joins and installations, which
do not themselves execute a source.

The inputs describe the frozen order, the number of packed rows, and
observations from the payment scans. They need not predict any payment
correctly. A payment run reports how many leading inputs it completed.
That it applies exactly those inputs, in order, with the outcome of
ordinary execution is a separate obligation, compared by native tests.
TODO: derive the scans and pool outcomes from the loaded
implementation, including thread creation, resource limits and unwind. -/

-- Rust: crates/iroha_core/src/state/output_network.rs::fn execution_runs<'a>(
-- Rust: crates/iroha_core/src/state/output_network.rs::impl ExecutionRuns {
-- Rust: crates/iroha_core/src/state/output_network.rs::fn execute_ordered_network(
-- Rust: crates/iroha_core/src/state/output_network.rs::fn execute_payment_windows(
-- Rust: crates/iroha_core/src/state/output_network.rs::fn execute_payment_pass(
-- Rust: crates/iroha_core/src/state/output_network.rs::fn freeze_network_order(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/ordered.rs::fn resume_at(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/ordered.rs::pub(in crate::state) fn plan_payment_window<
-- Rust: crates/iroha_core/src/fastpq/transfer_digest_plan.rs::fn pack<
namespace Fastpq.Security.DispatchOrder
open DispatchNetwork (Borrow attempt consume freeze pending)
set_option maxRecDepth 4096
set_option maxHeartbeats 550000

def window : Nat := 1024
def history : Nat := 256

inductive Pass where
  | initial | resume
  deriving DecidableEq

/-- The scanner computes ready pairs up to the first gap. After the
gap it tests only whether the remaining instructions match a shape. -/
structure Observation where
  ready : Bool
  shape : Bool

inductive Scan where
  | unavailable
  | emptyHistory
  | patterns (rows : List Observation)

structure Config where
  unmetered : Bool
  workers : Nat
  packed : Nat
  scan : Pass → List Nat → Scan
  /-- The sampled payments repeat and their observation is funded. -/
  repeated : Bool
  /-- Inputs that a payment run completes at the head of this remainder. -/
  run : List Nat → Nat
  /-- The ordinary share after a declined run, before the window limit. -/
  share : List Nat → Nat

def runs (cfg : Config) (order : List Nat) : Nat × Nat :=
  let count := order.length
  if count < 8 ∨ order ≠ List.range count then (count,count)
  else
    let front := min (count / 2) 128
    let lead := if cfg.repeated = true then front
      else if 64 ≤ count ∧ cfg.unmetered = true then
        front + count / (6 * window) * window
      else count
    (front,lead)

theorem cuts (cfg : Config) (order : List Nat) :
    (runs cfg order).1 ≤ (runs cfg order).2 ∧ (runs cfg order).2 ≤ order.length := by
  unfold runs window
  dsimp only
  split
  · exact ⟨Nat.le_refl _,Nat.le_refl _⟩
  · split
    · dsimp only; omega
    · split <;> dsimp only <;> omega

def resumeAt (pass : Pass) (prepared count : Nat) (remaining : List Bool) : Option Nat :=
  if pass = .resume ∨ count ≤ prepared then none
  else
    let afterGap := prepared + 1
    let search := min (count - afterGap) history
    let skip := ((remaining.take search).findIdx? id).getD search
    let offset := afterGap + skip
    if offset < count then some offset else none

theorem resume_limits {pass prepared count remaining offset}
    (got : resumeAt pass prepared count remaining = some offset) :
    pass = .initial ∧ prepared < offset ∧ offset < count ∧ offset ≤ prepared+1+history := by
  unfold resumeAt at got
  split at got
  · contradiction
  next no =>
    let search := min (count-(prepared+1)) history
    have bound : ((remaining.take search).findIdx? id).getD search ≤ history := by
      cases found : (remaining.take search).findIdx? id with
      | none => exact Nat.min_le_right _ _
      | some j =>
        have lt := (List.findIdx?_eq_some_iff_findIdx_eq.mp found).1
        rw [List.length_take] at lt
        change j ≤ history
        unfold search at lt
        omega
    dsimp only at got
    split at got
    · have eq := Option.some.inj got
      have p : pass = .initial := by cases pass <;> simp_all
      refine ⟨p,?_⟩
      unfold search at bound
      omega
    · contradiction

structure Plan where
  resume : Option Nat
  pending : Option Nat

def fallback : Plan := ⟨none,none⟩

/-- Only nonempty delayed rows create a pending window. A failed
opportunistic scan falls back to executing the entire input slice. -/
def plan (cfg : Config) (workers : Nat) (pass : Pass) (chunk : List Nat) : Plan :=
  let count := chunk.length
  if count = 0 ∨ window < count ∨ cfg.unmetered = false then fallback
  else match cfg.scan pass chunk with
  | .unavailable => fallback
  | .emptyHistory => ⟨if pass = .initial ∧ history < count then some history else none,none⟩
  | .patterns rows =>
      let inputs := rows.take count
      let prepared := (inputs.takeWhile Observation.ready).length
      let lead := if workers > 1 ∧ count ≥ 32 then (count+15)/16 else count
      let later := if lead < prepared then some lead else none
      let remaining := (inputs.drop (prepared+1)).map Observation.shape
      ⟨resumeAt pass prepared count remaining,later⟩

private theorem prepared_le (rows : List Observation) :
    (rows.takeWhile Observation.ready).length ≤ rows.length := by
  induction rows with
  | nil => simp
  | cons x xs ih =>
    cases h : x.ready <;> simp [List.takeWhile,h,ih]

def Safe (pass : Pass) (count : Nat) (p : Plan) : Prop :=
  (∀ i, p.resume = some i → pass = .initial ∧ 0 < i ∧ i < count) ∧
  (∀ k, p.pending = some k → k < p.resume.getD count)

theorem safety (cfg : Config) (workers : Nat) (pass : Pass) (chunk : List Nat) :
    Safe pass chunk.length (plan cfg workers pass chunk) := by
  unfold plan
  dsimp only
  split
  · simp [Safe,fallback]
  split
  · simp [Safe,fallback]
  · split <;> simp_all [Safe,history]
  next rows _ =>
    let inputs := rows.take chunk.length
    let prepared := (inputs.takeWhile Observation.ready).length
    have bounded : prepared ≤ chunk.length := by
      have h := prepared_le inputs
      unfold inputs at h
      rw [List.length_take] at h
      exact Nat.le_trans h (Nat.min_le_left _ _)
    constructor
    · intro i eq
      obtain ⟨initial,lt,hi,_⟩ := resume_limits eq
      exact ⟨initial,by omega,hi⟩
    · intro k eq
      let lead := if workers > 1 ∧ chunk.length ≥ 32 then (chunk.length+15)/16 else chunk.length
      let remaining := (inputs.drop (prepared+1)).map Observation.shape
      change (if lead < prepared then some lead else none) = some k at eq
      change k < (resumeAt pass prepared chunk.length remaining).getD chunk.length
      split at eq
      · have same := Option.some.inj eq
        cases got : resumeAt pass prepared chunk.length remaining with
        | none => change k < chunk.length; omega
        | some i =>
          have lt := (resume_limits got).2.1
          change k < i
          omega
      · contradiction

/-- A pending worker joins after the lead. The caller executes the
tail only on success. No predicted row is itself an executed input. -/
def paymentPass (p : Plan) (chunk : List Nat) : List Nat :=
  let run := chunk.take (p.resume.getD chunk.length)
  match p.pending with
  | none => run
  | some lead => run.take lead ++ run.drop lead

theorem pass_order (p : Plan) (chunk : List Nat) :
    paymentPass p chunk = chunk.take (p.resume.getD chunk.length) := by
  unfold paymentPass
  cases p.pending <;> simp

def paymentChunk (cfg : Config) (workers : Nat) (chunk : List Nat) : List Nat :=
  let first := plan cfg workers .initial chunk
  let result := paymentPass first chunk
  match first.resume with
  | none => result
  | some offset =>
    let rest := chunk.drop offset
    result ++ paymentPass (plan cfg workers .resume rest) rest

theorem resumed (cfg : Config) (workers : Nat) (chunk : List Nat) :
    (plan cfg workers .resume chunk).resume = none := by
  cases got : (plan cfg workers .resume chunk).resume with
  | none => rfl
  | some i => cases ((safety cfg workers .resume chunk).1 i got).1

theorem chunk_order (cfg : Config) (workers : Nat) (chunk : List Nat) :
    paymentChunk cfg workers chunk = chunk := by
  unfold paymentChunk
  dsimp only
  rw [pass_order]
  cases (plan cfg workers .initial chunk).resume <;>
    simp only [pass_order,resumed,Option.getD_some,Option.getD_none,List.take_length,
      List.take_append_drop]

/-- A run that completes nothing leaves a share of at least one input to
the ordinary executor. The loop always advances. -/
def windows (cfg : Config) (workers : Nat) (xs : List Nat) : List Nat :=
  if _empty : xs = [] then []
  else
    let done := min (cfg.run xs) xs.length
    if _ran : 0 < done then
      xs.take done ++ windows cfg workers (xs.drop done)
    else
      let share := max 1 (min (cfg.share xs) window)
      paymentChunk cfg workers (xs.take share) ++ windows cfg workers (xs.drop share)
termination_by xs.length
decreasing_by
  all_goals
    have pos : 0 < xs.length := List.length_pos_iff.mpr _empty
    rw [List.length_drop]
    omega

theorem windows_order (cfg : Config) (workers : Nat) (xs : List Nat) :
    windows cfg workers xs = xs := by
  rw [windows]
  split
  · exact Eq.symm (by assumption)
  · dsimp only
    split
    · rw [windows_order cfg workers (xs.drop _),List.take_append_drop]
    · rw [chunk_order,windows_order cfg workers (xs.drop _),List.take_append_drop]
termination_by xs.length
decreasing_by
  all_goals
    have pos : 0 < xs.length := List.length_pos_iff.mpr (by assumption)
    rw [List.length_drop]
    omega

/-- A packed suffix can only exist after the first buffer has filled.
With that suffix pending the lead windows run without the pool. -/
def schedule (cfg : Config) (order : List Nat) : List Nat :=
  let cuts := runs cfg order
  let busy := cfg.workers > 1 ∧ max 1 cuts.2 < cfg.packed
  let workers := if busy then 0 else cfg.workers
  order.take cuts.1 ++
    windows cfg workers ((order.drop cuts.1).take (cuts.2-cuts.1)) ++
    windows cfg cfg.workers (order.drop cuts.2)

theorem ordered (cfg : Config) (order : List Nat) : schedule cfg order = order := by
  obtain ⟨lo,_⟩ := cuts cfg order
  unfold schedule
  dsimp only
  rw [windows_order,windows_order,← List.take_add,Nat.add_sub_of_le lo,List.take_append_drop]

theorem earlier {cfg : Config} {order : List Nat} {i : Nat}
    (distinct : order.Nodup) (present : i ∈ order) :
    ∃ pre post, schedule cfg order = pre ++ i :: post ∧ i ∉ pre ∧ i ∉ post := by
  obtain ⟨pre,post,eq⟩ := List.mem_iff_append.mp present
  rw [eq,List.nodup_append,List.nodup_cons] at distinct
  refine ⟨pre,post,(ordered cfg order).trans eq,?_,distinct.2.1.1⟩
  exact fun member => distinct.2.2 i member i (by simp) rfl

theorem atIndex (cfg : Config) {order : List Nat} {n i : Nat}
    (perm : order.Perm (List.range n)) (valid : i < n) :
    ∃ pre post, schedule cfg order = pre ++ i :: post ∧ i ∉ pre ∧ i ∉ post :=
  earlier (perm.nodup_iff.mpr List.nodup_range) (perm.mem_iff.mpr (List.mem_range.mpr valid))


/-- The stable list of reveal positions is zipped with the sorted
sources. Non-reveals keep their original ordinal. If either iterator
ends, no further replacements occur. -/
def place (reveal : Nat → Bool) : List Nat → List Nat → List Nat
  | [], _ => []
  | i :: xs, ys =>
    if reveal i then
      match ys with
      | [] => i :: xs
      | y :: rest => y :: place reveal xs rest
    else i :: place reveal xs ys

def orderFor (n : Nat) (reveal : Nat → Bool) (sorted : List Nat) :=
  place reveal (List.range n) sorted

private theorem replaced (reveal : Nat → Bool) (xs : List Nat) :
    place reveal xs (xs.filter reveal) = xs := by
  induction xs with
  | nil => rfl
  | cons i xs ih =>
    cases h : reveal i <;> simp [place,h,ih]

private theorem partitioned (reveal : Nat → Bool) (xs ys : List Nat)
    (len : ys.length = (xs.filter reveal).length) :
    (place reveal xs ys).Perm (xs.filter (fun i => !reveal i) ++ ys) := by
  induction xs generalizing ys with
  | nil =>
    simp at len
    subst ys
    simp [place]
  | cons i xs ih =>
    cases h : reveal i with
    | false =>
      simp [h] at len
      simpa [place,h] using List.Perm.cons i (ih ys len)
    | true =>
      cases ys with
      | nil => simp [h] at len
      | cons y ys =>
        simp [h] at len
        simp [place,h]
        exact (List.Perm.cons y (ih ys len)).trans List.perm_middle.symm

/-- The only property required of the unstable sort is preservation
of the reveal ordinals. No ordering assumption on the keys is needed. -/
theorem order_perm {n : Nat} {reveal : Nat → Bool} {sorted : List Nat}
    (perm : sorted.Perm ((List.range n).filter reveal)) :
    (orderFor n reveal sorted).Perm (List.range n) := by
  have original := partitioned reveal (List.range n) ((List.range n).filter reveal) rfl
  rw [replaced] at original
  exact ((partitioned _ _ _ perm.length_eq).trans (perm.append_left _)).trans original.symm

theorem default_order (n : Nat) : orderFor n (fun _ => false) [] = List.range n := by
  have empty : (List.range n).filter (fun _ => false) = [] := by simp
  simpa only [orderFor,empty] using replaced (fun _ => false) (List.range n)

private theorem place_fixed {reveal : Nat → Bool} {xs : List Nat} {i j : Nat}
    (hit : xs[j]? = some i) (other : reveal i = false) (ys : List Nat) :
    (place reveal xs ys)[j]? = some i := by
  induction xs generalizing j ys with
  | nil => simp at hit
  | cons a xs ih =>
    cases j with
    | zero =>
      simp at hit
      subst a
      simp [place,other]
    | succ j =>
      simp at hit
      cases h : reveal a with
      | false => simpa [place,h] using ih hit ys
      | true =>
        cases ys with
        | nil => simpa [place,h] using hit
        | cons y ys => simpa [place,h] using ih hit ys

theorem fixed (cfg : Config) {n i : Nat} {reveal : Nat → Bool}
    (sorted : List Nat) (valid : i < n) (other : reveal i = false) :
    (schedule cfg (orderFor n reveal sorted))[i]? = some i := by
  rw [ordered]
  exact place_fixed (List.getElem?_range valid) other sorted

/-- The prefix is the one at the original Network ordinal. Reordering
reveals can change its contents, but cannot move this external input. -/
theorem ordinary (cfg : Config) {n i : Nat} {reveal : Nat → Bool} {sorted : List Nat}
    (perm : sorted.Perm ((List.range n).filter reveal)) (valid : i < n)
    (other : reveal i = false) :
    let visits := schedule cfg (orderFor n reveal sorted)
    visits = visits.take i ++ i :: visits.drop (i+1) ∧
    i ∉ visits.take i ∧ i ∉ visits.drop (i+1) := by
  let visits := schedule cfg (orderFor n reveal sorted)
  have nd : visits.Nodup := by
    unfold visits
    rw [ordered]
    exact (order_perm perm).nodup_iff.mpr List.nodup_range
  obtain ⟨hi,eq⟩ := List.getElem?_eq_some_iff.mp (fixed cfg sorted valid other)
  have split : visits = visits.take i ++ i :: visits.drop (i+1) := by
    have whole := List.take_append_drop i visits
    rw [List.drop_eq_getElem_cons hi,eq] at whole
    exact whole.symm
  rw [split,List.nodup_append,List.nodup_cons] at nd
  exact ⟨split,fun member => nd.2.2 i member i (by simp) rfl,nd.2.1.1⟩

/-- An error in execute_network_source stops the caller's iteration.
A recorded transaction rejection which returns normally still counts
as a completed source. The state and error types are arbitrary. -/
inductive Outcome (σ ε : Type) where
  | done (state : σ)
  | failed (completed : List Nat) (before : σ) (index : Nat) (reason : ε)

variable {σ ε : Type} {step : σ → Nat → Except ε σ}
  {s t before : σ} {i n : Nat} {pre post order : List Nat} {err : ε}

def execute (step : σ → Nat → Except ε σ) : σ → List Nat → Outcome σ ε
  | s, [] => .done s
  | s, i :: rest =>
    match step s i with
    | .error e => .failed [] s i e
    | .ok next =>
      match execute step next rest with
      | .done last => .done last
      | .failed earlier atFailure bad reason => .failed (i :: earlier) atFailure bad reason

theorem done_cons :
    execute step s (i :: post) = .done t ↔
      ∃ next, step s i = .ok next ∧ execute step next post = .done t := by
  cases head : step s i with
  | error e => simp [execute,head]
  | ok next =>
    cases rest : execute step next post <;> simp [execute,head,rest]

theorem done_append :
    execute step s (pre ++ post) = .done t ↔
      ∃ middle, execute step s pre = .done middle ∧ execute step middle post = .done t := by
  induction pre generalizing s with
  | nil => simp [execute]
  | cons i xs ih =>
    simp only [List.cons_append,done_cons,ih]
    constructor
    · rintro ⟨next,head,middle,front,tail⟩
      exact ⟨middle,⟨next,head,front⟩,tail⟩
    · rintro ⟨middle,⟨next,head,front⟩,tail⟩
      exact ⟨next,head,middle,front,tail⟩

/-- Failure after any prefix determines the entire observed history.
This also covers an error in a pending lead before installation and
a failure in the initial pass before the resume slice would run. -/
theorem first_error :
    execute step s order = .failed pre before i err ↔
      ∃ tail, order = pre ++ i :: tail ∧ execute step s pre = .done before ∧
        step before i = .error err := by
  induction pre generalizing s order with
  | nil =>
    cases order with
    | nil => simp [execute]
    | cons j rest =>
      cases h : step s j with
      | error e =>
        simp only [execute,h,List.nil_append,List.cons.injEq,Outcome.failed.injEq,Outcome.done.injEq]
        constructor
        · rintro ⟨_,rfl,rfl,rfl⟩
          exact ⟨rest,⟨rfl,rfl⟩,rfl,h⟩
        · rintro ⟨_,⟨rfl,_⟩,rfl,r⟩
          rw [h] at r
          exact ⟨by simp,rfl,rfl,Except.error.inj r⟩
      | ok next =>
        cases tail : execute step next rest <;> simp [execute,h,tail] <;> grind
  | cons j xs ih =>
    cases order with
    | nil => simp [execute]
    | cons k rest =>
      cases h : step s k with
      | error e =>
        rw [execute,h]
        simp only [List.cons_append,List.cons.injEq,done_cons]
        constructor
        · intro impossible; cases impossible
        · rintro ⟨_,⟨rfl,_⟩,⟨_,bad,_⟩,_⟩
          rw [h] at bad
          cases bad
      | ok next =>
        have iff : execute step s (k::rest) = .failed (j::xs) before i err ↔
            k = j ∧ execute step next rest = .failed xs before i err := by
          cases h' : execute step next rest <;> simp [execute,h,h',and_assoc]
        rw [iff,ih]
        constructor
        · rintro ⟨rfl,tail,restEq,front,bad⟩
          exact ⟨tail,by simp [restEq],done_cons.mpr ⟨next,h,front⟩,bad⟩
        · rintro ⟨tail,consEq,front,bad⟩
          obtain ⟨rfl,restEq⟩ := List.cons.inj consEq
          obtain ⟨next',head,prior⟩ := done_cons.mp front
          have eq : next' = next := Except.ok.inj (head.symm.trans h)
          subst next'
          exact ⟨rfl,tail,restEq,prior,bad⟩

theorem failure (cfg : Config) (perm : order.Perm (List.range n))
    (stop : execute step s (schedule cfg order) = .failed pre before i err) :
    ∃ post, order = pre ++ i :: post ∧ (pre ++ [i]).Nodup ∧ i ∉ post ∧
      execute step s pre = .done before ∧ step before i = .error err := by
  rw [ordered] at stop
  obtain ⟨post,split,prior,bad⟩ := first_error.mp stop
  have nd := perm.nodup_iff.mpr List.nodup_range
  rw [split,List.nodup_append,List.nodup_cons] at nd
  refine ⟨post,split,List.nodup_append.mpr ⟨nd.1,by simp,?_⟩,nd.2.1.1,prior,bad⟩
  intro a ha b hb
  exact nd.2.2 a ha b (by simp at hb; simp [hb])

theorem success (cfg : Config) (perm : order.Perm (List.range n)) (valid : i < n)
    (ok : execute step s (schedule cfg order) = .done t) :
    ∃ pre post before after, schedule cfg order = pre ++ i :: post ∧ i ∉ pre ∧ i ∉ post ∧
      execute step s pre = .done before ∧ step before i = .ok after ∧
      execute step after post = .done t := by
  obtain ⟨pre,post,split,fresh,later⟩ := atIndex cfg perm valid
  rw [split] at ok
  obtain ⟨before,prior,rest⟩ := done_append.mp ok
  obtain ⟨after,one,tail⟩ := done_cons.mp rest
  exact ⟨pre,post,before,after,split,fresh,later,prior,one,tail⟩

/-- A failure in the prefix skips every tail. The prefix can end in the
lead of a pending pass, the first pass or the initial digest run. -/
theorem stop (failed : execute step s order = .failed pre before i err)
    (tail : List Nat) :
    execute step s (order ++ tail) = .failed pre before i err := by
  obtain ⟨rest,split,ok,bad⟩ := first_error.mp failed
  exact first_error.mpr ⟨rest ++ tail,by simp [split],ok,bad⟩

/-- A pending job always leaves a nonempty slice on the calling thread.
If the lead fails, no network input from that slice is attempted. -/
theorem pending_tail (cfg : Config) (workers : Nat) (pass : Pass) (xs : List Nat)
    {lead : Nat} (delayed : (plan cfg workers pass xs).pending = some lead) :
    let p := plan cfg workers pass xs
    let run := xs.take (p.resume.getD xs.length)
    lead < run.length ∧ run.drop lead ≠ [] ∧
    (execute step s (run.take lead) = .failed pre before i err →
      execute step s (paymentPass p xs) = .failed pre before i err) := by
  let p := plan cfg workers pass xs
  let run := xs.take (p.resume.getD xs.length)
  have safe : Safe pass xs.length p := safety ..
  have hi : p.resume.getD xs.length ≤ xs.length := by
    cases h : p.resume with
    | none => exact Nat.le_refl _
    | some k => exact Nat.le_of_lt (safe.1 _ h).2.2
  have lt : lead < run.length := by
    rw [show run = xs.take (p.resume.getD xs.length) from rfl,List.length_take,Nat.min_eq_left hi]
    exact safe.2 _ delayed
  refine ⟨lt,?_,?_⟩
  · intro empty
    have eq : (run.drop lead).length = 0 := congrArg List.length empty
    rw [List.length_drop] at eq
    omega
  · intro failed
    have same := stop failed (run.drop lead)
    rw [List.take_append_drop] at same
    rw [pass_order]
    exact same

/-- A successful shared borrow returns the original Network index.
The Rust path converts u32 to u64 before calling bind_source. -/
theorem attempted {b : BlockReader.Block} {f : DispatchNetwork.Pending}
    {index : UInt32} {x : Borrow} (ok : attempt b f index = some x) :
    x.index = index.toUInt64 ∧ x.index.toNat = index.toNat ∧
    b.slots[index.toNat]? = some ⟨.external x.ptr x.wire,x.lane,x.space⟩ := by
  obtain ⟨⟨input,lane,space⟩,slot,rest⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨admitted,_,rest⟩ := Option.bind_eq_some_iff.mp rest
  obtain ⟨_,_,rest⟩ := Option.bind_eq_some_iff.mp rest
  cases input with
  | external ptr wire =>
    obtain ⟨e,_,got⟩ := Option.bind_eq_some_iff.mp rest
    cases got
    exact ⟨rfl,by simp,slot⟩
  | reveal => cases rest
  | other => cases rest

/-- The final universal clause in DispatchNetwork.Located is used at
the prefix of the computed schedule. It is fresh by permutation, then
consumed even if the source verdict is a recorded rejection. -/
theorem permuted (cfg : Config) {b : BlockReader.Block} {slot : BlockReader.Slot}
    {index : UInt32} {x : Borrow} {verdict : Nat → Bool}
    (perm : order.Perm (List.range b.slots.length))
    (position : b.slots[index.toNat]? = some slot)
    (accepted : verdict index.toNat = true)
    (available : ∀ v earlier, v index.toNat = true → index.toNat ∉ earlier →
      attempt b (consume (freeze b v) earlier) index = some x) :
    ∃ pre post, schedule cfg order = pre ++ index.toNat :: post ∧
      index.toNat ∉ pre ∧ index.toNat ∉ post ∧
      consume (freeze b verdict) pre index.toNat = some index.toNat ∧
      attempt b (consume (freeze b verdict) pre) index = some x ∧
      x.index.toNat = index.toNat ∧
      consume (freeze b verdict) (pre ++ [index.toNat]) index.toNat = none := by
  obtain ⟨valid,_⟩ := List.getElem?_eq_some_iff.mp position
  obtain ⟨pre,post,split,first,last⟩ := atIndex cfg perm valid
  have got := available verdict pre accepted first
  refine ⟨pre,post,split,first,last,?_,got,(attempted got).2.1,?_⟩
  · simp [pending,first,freeze,accepted,position]
  · simp [pending]

/-- On a successful complete run we use the actual intermediate state
at this same prefix, with no independent earlier-index input. -/
theorem selected (cfg : Config) {b : BlockReader.Block} {slot : BlockReader.Slot}
    {index : UInt32} {x : Borrow} {verdict : Nat → Bool}
    (perm : order.Perm (List.range b.slots.length))
    (position : b.slots[index.toNat]? = some slot)
    (accepted : verdict index.toNat = true)
    (available : ∀ v earlier, v index.toNat = true → index.toNat ∉ earlier →
      attempt b (consume (freeze b v) earlier) index = some x)
    (ok : execute step s (schedule cfg order) = .done t) :
    ∃ pre post before after,
      schedule cfg order = pre ++ index.toNat :: post ∧
      execute step s pre = .done before ∧ step before index.toNat = .ok after ∧
      execute step after post = .done t ∧ index.toNat ∉ pre ∧ index.toNat ∉ post ∧
      attempt b (consume (freeze b verdict) pre) index = some x ∧
      x.index = index.toUInt64 ∧
      b.slots[index.toNat]? = some ⟨.external x.ptr x.wire,x.lane,x.space⟩ := by
  obtain ⟨valid,_⟩ := List.getElem?_eq_some_iff.mp position
  obtain ⟨pre,post,a,z,split,first,last,prior,one,tail⟩ := success cfg perm valid ok
  have got := available verdict pre accepted first
  exact ⟨pre,post,a,z,split,prior,one,tail,first,last,got,(attempted got).1,(attempted got).2.2⟩

/-- Whether this Network position participates in the reveal sort.
The classification uses the block projection from the same admission,
including any unsigned inputs that do not occur in the owner vector. -/
def isReveal (b : BlockReader.Block) (i : Nat) : Bool :=
  match b.slots[i]? with
  | some ⟨.reveal _ _ _,_,_⟩ => true
  | _ => false

def reveals (b : BlockReader.Block) :=
  (List.range b.slots.length).filter (isReveal b)

theorem no_reveals {b : BlockReader.Block} {sorted : List Nat}
    (empty : ∀ j, j < b.slots.length → isReveal b j = false)
    (perm : sorted.Perm (reveals b)) :
    orderFor b.slots.length (isReveal b) sorted = List.range b.slots.length := by
  have none : reveals b = [] := by
    apply List.filter_eq_nil_iff.mpr
    intro j valid
    simp [empty j (List.mem_range.mp valid)]
  have noSorted := perm.length_eq
  rw [none,List.length_nil,List.length_eq_zero_iff] at noSorted
  rw [noSorted,← none]
  exact replaced _ _

/-- The actual earlier visits at an authenticated External slot
are the first i entries of the scheduler output, even if surrounding
reveals trade places. Owner ordinals need not equal i. -/
theorem external (cfg : Config) {b : BlockReader.Block} {sorted : List Nat}
    {index : UInt32} {x : Borrow} {verdict : Nat → Bool} {ptr raw lane space}
    (perm : sorted.Perm (reveals b))
    (position : b.slots[index.toNat]? = some ⟨.external ptr raw,lane,space⟩)
    (accepted : verdict index.toNat = true)
    (available : ∀ v earlier, v index.toNat = true → index.toNat ∉ earlier →
      attempt b (consume (freeze b v) earlier) index = some x) :
    let i := index.toNat
    let visits := schedule cfg (orderFor b.slots.length (isReveal b) sorted)
    visits = visits.take i ++ i :: visits.drop (i+1) ∧
    i ∉ visits.take i ∧ i ∉ visits.drop (i+1) ∧
    attempt b (consume (freeze b verdict) (visits.take i)) index = some x ∧
    x.index = index.toUInt64 ∧ x.ptr = ptr ∧ x.wire = raw := by
  obtain ⟨valid,_⟩ := List.getElem?_eq_some_iff.mp position
  have other : isReveal b index.toNat = false := by simp [isReveal,position]
  obtain ⟨split,fresh,later⟩ := ordinary cfg perm valid other
  have got := available verdict _ accepted fresh
  obtain ⟨idx,_,original⟩ := attempted got
  rw [position] at original
  simp only [Option.some.injEq,BlockReader.Slot.mk.injEq,BlockReader.Carrier.external.injEq]
    at original
  exact ⟨split,fresh,later,got,idx,original.1.1.symm,original.1.2.symm⟩
#print axioms cuts
#print axioms resume_limits
#print axioms safety
#print axioms pass_order
#print axioms resumed
#print axioms chunk_order
#print axioms windows_order
#print axioms ordered
#print axioms earlier
#print axioms atIndex
#print axioms order_perm
#print axioms default_order
#print axioms fixed
#print axioms ordinary
#print axioms done_cons
#print axioms done_append
#print axioms first_error
#print axioms failure
#print axioms success
#print axioms stop
#print axioms pending_tail
#print axioms attempted
#print axioms permuted
#print axioms selected
#print axioms no_reveals
#print axioms external
end Fastpq.Security.DispatchOrder
