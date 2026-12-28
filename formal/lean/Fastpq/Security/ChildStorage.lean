import Fastpq.Security.NestedRuntime

/-! Norito's serial Fields path. A plan owns a temporary Vec of spans.
Planning charges each declared width before checking the end of that
field and pushing its span. The second Vec receives decoded values.
After a typed failure, the typed prefix drops before the plan.

The input is the canonical q77 width plan, with the field ceiling
subsumed by the root check and the same depth summary as NoritoScope.
A span slot records its width. Its site result represents the post-charge
extent check. Typed site results represent canonical field decoding.
Allocation grants are per site. Zero backing bytes mean no allocator call. -/

-- Rust: crates/norito/src/core.rs::fn read_sequence_source(
-- Rust: crates/norito/src/core.rs::fn plan(&self)
-- Rust: crates/norito/src/core.rs::fn visit(
-- Rust: crates/norito/src/core.rs::pub fn read_len_from_slice_with_flags(
-- Rust: crates/norito/src/core.rs::fn read_charged_field_len(
-- Rust: crates/norito/src/core.rs::pub(crate) fn enforce_decode_field_length(
-- Rust: crates/norito/src/core.rs::fn visit_sequence_plan<
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<
-- Rust: crates/norito/src/core.rs::fn reserve_decode_sequence_storage<
-- Rust: crates/norito/src/core/collection.rs::fn reserve_capacity<C: Default>(
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {

namespace Fastpq.Security.ChildStorage
open Fastpq.Security.Runtime Fastpq.Security.Runtime.Vec NativeAdmission
noncomputable section
set_option maxHeartbeats 1300000

variable {α : Type} (read : Visits α) (alloc : Allocator) (ids : List Address)

abbrev Result := Bool × Store

def next (r : Result) (k : Store → Result) : Result := if r.1 then k r.2 else r

theorem next_iff (r : Result) (k : Store → Result) (out : Store) :
    next r k = (true,out) ↔ ∃ m, r = (true,m) ∧ k m = (true,out) := by
  obtain ⟨b,s⟩ := r
  cases b <;> simp [next]

theorem walk_append (s out : Store) (i : Nat) (xs ys : List Action) :
    walk read alloc i ids s (xs ++ ys) = (true,out) ↔
      ∃ m, walk read alloc i ids s xs = (true,m) ∧
        walk read alloc (i + xs.length) ids m ys = (true,out) := by
  rw [NestedRuntime.append]
  exact next_iff _ (fun m => walk read alloc (i + xs.length) ids m ys) out

inductive Refusal where
  | count | metadata | reservation | width | extent | growth
  deriving DecidableEq

abbrev Field (α : Type) := Nat × Option α

def widths (xs : List (Field α)) := xs.map Prod.fst
def valid (xs : List (Field α)) := (xs.map Prod.snd).all Option.isSome
def costs (ws : List Nat) : List Action := ws.map fun w => .check (NoritoScope.reserve w)

structure Plan where
  failure : Option Refusal
  after : Store
  cap : Nat
  slots : List (Option Nat)

def Plan.result (p : Plan) : Result := (p.failure.isNone,p.after)

def scan (cap : Nat) : List (Field α) → Store → Storage.Buffer Nat → Plan
  | [], s, b => ⟨none,s,cap,Storage.slice b⟩
  | (width,answer)::xs, s, b =>
    let r := event ids s (NoritoScope.reserve width)
    if r.1 then
      match answer with
      | none => ⟨some .extent,r.2,cap,Storage.slice b⟩
      | some _ =>
        match Storage.push cap b width with
        | none => ⟨some .growth,r.2,cap,Storage.slice b⟩
        | some b' => scan cap xs r.2 b'
    else ⟨some .width,r.2,cap,Storage.slice b⟩

theorem scan_iff (cap i : Nat) (xs : List (Field α)) (s out : Store) (done : List Nat)
    (room : done.length + xs.length ≤ cap) :
    (scan ids cap xs s (Storage.image done)).result = (true,out) ↔
    walk read alloc i ids s (costs (widths xs)) = (true,out) ∧ valid xs = true := by
  induction xs generalizing s done i with
  | nil => simp [scan,Plan.result,walk,costs,widths,valid]
  | cons x xs ih =>
    obtain ⟨w,a⟩ := x
    have cost : costs (widths ((w,a)::xs)) = .check (NoritoScope.reserve w) ::
        costs (widths xs) := rfl
    have all : valid ((w,a)::xs) = (a.isSome && valid xs) := rfl
    rw [scan.eq_def,cost,walk,advance,all]
    dsimp only
    simp only [List.length_cons] at room
    cases event ids s (NoritoScope.reserve w) with
    | mk ok after =>
      cases ok with
      | false => simp [Plan.result]
      | true =>
        cases a with
        | none => simp [Plan.result]
        | some v =>
          simp only [Storage.push_exact _ _ _ (show done.length < cap by omega),
            Option.isSome_some,↓reduceIte,Bool.true_and]
          exact ih (i+1) after _ (by simp; omega)

theorem scan_success (cap i : Nat) (xs : List (Field α)) (s out : Store) (done : List Nat)
    (room : done.length + xs.length ≤ cap)
    (paid : walk read alloc i ids s (costs (widths xs)) = (true,out))
    (ok : valid xs = true) :
    scan ids cap xs s (Storage.image done) =
      ⟨none,out,cap,(done ++ widths xs).map some⟩ := by
  induction xs generalizing s done i with
  | nil =>
    have eq : s = out := congrArg Prod.snd paid
    simp [scan,eq,Storage.slice_exact,widths]
  | cons x xs ih =>
    obtain ⟨w,a⟩ := x
    cases a with
    | none => simp [valid] at ok
    | some v =>
      change walk read alloc i ids s (.check (NoritoScope.reserve w) :: costs (widths xs)) =
        (true,out) at paid
      rw [walk,advance] at paid
      rw [scan.eq_def]
      dsimp only
      simp only [List.length_cons] at room
      cases h : event ids s (NoritoScope.reserve w) with
      | mk pass after =>
        rw [h] at paid
        cases pass with
        | false => simp at paid
        | true =>
          simp only [Storage.push_exact cap done w (by omega),↓reduceIte]
          rw [ih (i+1) after (done ++ [w]) (by simp; omega) paid ok]
          simp [widths]

/-- A refused charge leaves its partial owner walk intact. A rejected
end offset has already spent the current width. Neither pushes the span. -/
theorem scan_failure (cap i : Nat) (xs : List (Field α)) (s : Store) (done : List Nat)
    (room : done.length + xs.length ≤ cap) (why : Refusal)
    (h : (scan ids cap xs s (Storage.image done)).failure = some why) :
    ∃ pre w a tail m after, xs = pre ++ (w,a) :: tail ∧ valid pre = true ∧
      walk read alloc i ids s (costs (widths pre)) = (true,m) ∧
      ((why = .width ∧ event ids m (NoritoScope.reserve w) = (false,after)) ∨
       (why = .extent ∧ event ids m (NoritoScope.reserve w) = (true,after) ∧ a = none)) ∧
      scan ids cap xs s (Storage.image done) =
        ⟨some why,after,cap,(done ++ widths pre).map some⟩ := by
  induction xs generalizing s done i with
  | nil => simp [scan] at h
  | cons x xs ih =>
    obtain ⟨w,a⟩ := x
    rw [scan.eq_def] at h ⊢
    dsimp only at h ⊢
    simp only [List.length_cons] at room
    cases eq : event ids s (NoritoScope.reserve w) with
    | mk pass after =>
      rw [eq] at h
      cases pass with
      | false =>
        have bad : Refusal.width = why := Option.some.inj h
        subst why
        refine ⟨[],w,a,xs,s,after,rfl,rfl,rfl,Or.inl ⟨rfl,eq⟩,?_⟩
        simp [Storage.slice_exact,widths]
      | true =>
        cases a with
        | none =>
          have bad : Refusal.extent = why := Option.some.inj h
          subst why
          refine ⟨[],w,none,xs,s,after,rfl,rfl,rfl,Or.inr ⟨rfl,eq,rfl⟩,?_⟩
          simp [Storage.slice_exact,widths]
        | some v =>
          simp only [Storage.push_exact cap done w (by omega),↓reduceIte] at h ⊢
          obtain ⟨pre,k,b,tail,m,last,cut,all,paid,bad,stopped⟩ :=
            ih (i+1) after (done ++ [w]) (by simp; omega) h
          refine ⟨(w,some v)::pre,k,b,tail,m,last,by rw [cut]; rfl,all,?_,bad,?_⟩
          · change walk read alloc i ids s (.check (NoritoScope.reserve w) ::
              costs (widths pre)) = _
            rw [walk,advance,eq]
            exact paid
          · rw [stopped]
            simp [widths]

abbrev Input := NoritoScope.Vector

def inputs (i : Nat) (v : Input) : List (Field α) :=
  v.widths.zip (fields read (i+2) v.widths.length)

theorem inputs_exact (i : Nat) (v : Input) (span : Nat) :
    (inputs read i v).length = v.widths.length ∧
    widths (inputs read i v) = v.widths ∧
    valid (inputs read i v) = completes read (i+2) (.storage v.widths.length span) := by
  refine ⟨by simp [inputs,List.length_zip,fields],?_,?_⟩
  · exact List.map_fst_zip (by simp [fields])
  · rw [valid,inputs,List.map_snd_zip (by simp [fields])]
    rfl

def preamble (span : Nat) (v : Input) : List Action :=
  let n := v.widths.length
  [.check ⟨n,0,n,0,v.peak⟩,.check (NoritoScope.reserve n),.storage n span] ++ costs v.widths

theorem vector_eq (span : Nat) (v : Input) :
    vector span v = preamble span v ++ [.storage v.widths.length v.storage] := rfl

def prepare (span i : Nat) (s : Store) (v : Input) : Plan :=
  let n := v.widths.length
  let c := event ids s ⟨n,0,n,0,v.peak⟩
  if c.1 then
    let m := event ids c.2 (NoritoScope.reserve n)
    if m.1 then
      let r := step (alloc (i+2)) ids m.2 (.storage n span)
      if r.1 then scan ids (capacity n span) (inputs read i v) r.2 (Storage.image [])
      else ⟨some .reservation,r.2,0,[]⟩
    else ⟨some .metadata,m.2,0,[]⟩
  else ⟨some .count,c.2,0,[]⟩

private theorem enough (n w : Nat) (s post : Store) (grant : Nat → Bool)
    (r : step grant ids s (.storage n w) = (true,post)) :
    n < 2^64 ∧ n ≤ capacity n w := by
  have width : n < 2^64 := by
    apply Classical.byContradiction
    intro h
    simp [step,representable,h] at r
  refine ⟨width,?_⟩
  by_cases zero : n = 0
  · simp [zero]
  · have := no_regrowth n w width (n-1) (by omega)
    omega

theorem prepare_iff (span i : Nat) (s out : Store) (v : Input) :
    (prepare read alloc ids span i s v).result = (true,out) ↔
      walk read alloc i ids s (preamble span v) = (true,out) := by
  obtain ⟨length,ws,all⟩ := inputs_exact read i v span
  rw [prepare,preamble]
  simp only [List.cons_append,List.nil_append,walk,advance.eq_1]
  cases event ids s ⟨v.widths.length,0,v.widths.length,0,v.peak⟩ with
  | mk counted after =>
    cases counted with
    | false => simp [Plan.result]
    | true =>
      simp only [↓reduceIte]
      cases event ids after (NoritoScope.reserve v.widths.length) with
      | mk charged next =>
        cases charged with
        | false => simp [Plan.result]
        | true =>
          simp only [↓reduceIte]
          rw [advance_eq]
          cases eq : step (alloc (i+2)) ids next (.storage v.widths.length span) with
          | mk ok post =>
            cases ok with
            | false => simp [Plan.result]
            | true =>
              have room : ([] : List Nat).length + (inputs read i v).length ≤
                  capacity v.widths.length span := by
                simpa only [List.length_nil,Nat.zero_add,length] using
                  (enough ids _ _ _ _ _ eq).2
              simp only [↓reduceIte,Bool.true_and]
              rw [scan_iff read alloc ids _ (i+3) _ _ _ _ room,ws,all]
              cases completes read (i+2) (.storage v.widths.length span) <;> simp

/-- When planning returns, exactly n spans are initialized. An early
refusal cannot be mistaken for a smaller successful plan. -/
theorem planned (span i : Nat) (s out : Store) (v : Input)
    (ok : (prepare read alloc ids span i s v).result = (true,out)) :
    prepare read alloc ids span i s v =
      ⟨none,out,capacity v.widths.length span,v.widths.map some⟩ := by
  obtain ⟨length,ws,_⟩ := inputs_exact read i v span
  unfold prepare at ok ⊢
  dsimp only at ok ⊢
  split at ok <;> rename_i a
  · simp only [a,↓reduceIte]
    split at ok <;> rename_i m
    · simp only [m,↓reduceIte]
      cases eq : step (alloc (i+2)) ids
          (event ids (event ids s ⟨v.widths.length,0,v.widths.length,0,v.peak⟩).2
            (NoritoScope.reserve v.widths.length)).2 (.storage v.widths.length span) with
      | mk pass post =>
        rw [eq] at ok
        cases pass with
        | false => simp [Plan.result] at ok
        | true =>
          have room : ([] : List Nat).length + (inputs read i v).length ≤
              capacity v.widths.length span := by
            simpa only [List.length_nil,Nat.zero_add,length] using (enough ids _ _ _ _ _ eq).2
          obtain ⟨paid,valid⟩ := (scan_iff read alloc ids _ (i+3) _ post out _ room).mp ok
          simp only [↓reduceIte,scan_success read alloc ids _ _ _ _ _ _ room paid valid,
            List.nil_append,ws]
    · simp [Plan.result] at ok
  · simp [Plan.result] at ok

def typed (i : Nat) (s : Store) (n stride : Nat) : Storage.Receipt α :=
  if n < 2^64 ∧ stride < 2^64 then
    Storage.run (alloc i) ids s stride (fields read i n)
  else Storage.refused .length s

def result (t : Storage.Receipt α) : Result := (decide (t.status = .returned),t.after)

theorem typed_eq (i : Nat) (s : Store) (n stride : Nat) :
    result (typed read alloc ids i s n stride) =
      advance read alloc i ids s (.storage n stride) := by
  rw [typed,advance]
  split <;> rfl

structure Receipt (α : Type) where
  plan : Plan
  destination : Option (Storage.Receipt α)
  freedSpans : Nat

def Receipt.result (r : Receipt α) : Result :=
  match r.destination with
  | none => (false,r.plan.after)
  | some t => ChildStorage.result t

def run (span i : Nat) (s : Store) (v : Input) : Receipt α :=
  let p := prepare read alloc ids span i s v
  let dest := if p.result.1 then
    some (typed read alloc ids (i+(preamble span v).length) p.after p.slots.length v.storage)
    else none
  ⟨p,dest,Storage.deallocate p.cap span⟩

theorem run_iff (span i : Nat) (s out : Store) (v : Input) :
    (run read alloc ids span i s v).result = (true,out) ↔
      walk read alloc i ids s (vector span v) = (true,out) := by
  rw [vector_eq,walk_append]
  simp only [← prepare_iff]
  rw [run]
  cases h : (prepare read alloc ids span i s v).result with
  | mk pass post =>
    cases pass with
    | false => simp [Receipt.result]
    | true =>
      have p := planned read alloc ids span i s post v h
      simp only [p,Receipt.result,↓reduceIte,List.length_map,typed_eq,walk]
      cases a : advance read alloc (i+(preamble span v).length) ids post
          (.storage v.widths.length v.storage) with
      | mk ok last => cases ok <;> simp [a]

def Receipt.acquired (r : Receipt α) (span : Nat) :=
  r.plan.cap * span + (r.destination.map Storage.Receipt.acquired).getD 0

def Receipt.released (r : Receipt α) :=
  (r.destination.map Storage.Receipt.released).getD 0 + r.freedSpans

theorem spans_freed (span i : Nat) (s : Store) (v : Input) :
    let r := run read alloc ids span i s v
    r.freedSpans = r.plan.cap * span ∧
    (r.plan.failure ≠ none → r.destination = none) := by
  simp [run,Storage.release_exact,Plan.result]

private theorem typed_closed (i : Nat) (s : Store) (n stride : Nat)
    (bad : (typed read alloc ids i s n stride).status ≠ .returned) :
    (typed read alloc ids i s n stride).acquired =
      (typed read alloc ids i s n stride).released := by
  unfold typed at bad ⊢
  split at bad <;> rename_i h
  · simp only [h]
    exact (Storage.refinement (alloc i) ids s stride (fields read i n)
      (by simpa [fields] using h.1) h.2).2.2.2 bad
  · simp only [h,↓reduceIte]
    rfl

/-- On every refused vector both local backings are accounted for,
including spare capacity. Returning memory does not credit any meter. -/
theorem closed (span i : Nat) (s : Store) (v : Input)
    (bad : (run read alloc ids span i s v).result.1 = false) :
    (run read alloc ids span i s v).acquired span =
      (run read alloc ids span i s v).released := by
  unfold run at bad ⊢
  dsimp only at bad ⊢
  split <;> rename_i h
  · simp [h,Receipt.result,result] at bad
    simp [Receipt.acquired,Receipt.released,Storage.release_exact,typed_closed _ _ _ _ _ _ _ bad,
      Nat.add_comm]
  · simp [Receipt.acquired,Receipt.released,Storage.release_exact]

theorem first_none (xs : List (Option α)) (h : xs.all Option.isSome = false) :
    ∃ rest, xs = (Storage.initial xs).map some ++ none :: rest := by
  induction xs with
  | nil => simp at h
  | cons a xs ih =>
    cases a with
    | none => exact ⟨xs,rfl⟩
    | some x =>
      obtain ⟨rest,eq⟩ := ih h
      exact ⟨rest,congrArg (List.cons (some x)) eq⟩

/-- At a typed callback error the dropped slots are exactly the
successes preceding the first missing value. No later slot is read.
The allocation charged n times stride but releases the full capacity. -/
theorem visitor_failure (i : Nat) (s : Store) (n stride : Nat)
    (bad : (typed read alloc ids i s n stride).status = .visitor) :
    let r := typed read alloc ids i s n stride
    ∃ (done : List α) (rest : List (Option α)), fields read i n = done.map some ++ none :: rest ∧
      r.dropped = done.map some ∧ r.moved = [] ∧
      r.acquired = capacity n stride * stride ∧ r.released = r.acquired ∧
      event ids s (NoritoScope.reserve (n*stride)) = (true,r.after) := by
  unfold typed at bad ⊢
  split at bad <;> rename_i h
  · simp only [h]
    have len : (fields read i n).length = n := List.length_ofFn
    rw [Storage.run_exact _ _ _ _ _ (by omega)] at bad ⊢
    simp only [len] at bad ⊢
    split at bad <;> rename_i charge
    · contradiction
    simp only [charge,↓reduceIte]
    split at bad <;> rename_i paid
    · contradiction
    simp only [paid]
    split at bad <;> rename_i mem
    · contradiction
    simp only [mem]
    split at bad <;> rename_i complete
    · contradiction
    simp only [complete]
    obtain ⟨rest,cut⟩ := first_none _ (Bool.eq_false_iff.mpr complete)
    refine ⟨_,rest,cut,rfl,rfl,by simp [Storage.bytes,len],rfl,?_⟩
    simp at paid
    exact Prod.ext paid rfl
  · contradiction

/-- The destination receives a slot for every planned span. A refusal
therefore identifies one child field, even if a later field also fails. -/
theorem destination (span i : Nat) (s : Store) (v : Input) (r : Storage.Receipt α)
    (used : (run read alloc ids span i s v).destination = some r) :
    ∃ post, prepare read alloc ids span i s v =
      ⟨none,post,capacity v.widths.length span,v.widths.map some⟩ ∧
      r = typed read alloc ids (i+(preamble span v).length) post v.widths.length v.storage ∧
      (run read alloc ids span i s v).freedSpans = capacity v.widths.length span * span := by
  unfold run at used ⊢
  dsimp only at used ⊢
  cases h : (prepare read alloc ids span i s v).result with
  | mk pass post =>
    rw [h] at used
    cases pass with
    | false => contradiction
    | true =>
      have p := planned read alloc ids span i s post v h
      simp only [p,↓reduceIte,List.length_map,Option.some.injEq] at used
      exact ⟨post,p,used.symm,by simp [p,Storage.release_exact]⟩

/-- Run the ordinary vectors in declaration order, using each concrete
receipt as the source of the next counter store. -/
def series (span : Nat) : List Input → Nat → Store → Result
  | [], _, s => (true,s)
  | v::vs, i, s => next (run read alloc ids span i s v).result fun post =>
      series span vs (i+(vector span v).length) post

theorem series_iff (span : Nat) (vs : List Input) (i : Nat) (s out : Store) :
    series read alloc ids span vs i s = (true,out) ↔
      walk read alloc i ids s (vs.flatMap (vector span)) = (true,out) := by
  induction vs generalizing i s with
  | nil => rfl
  | cons v vs ih =>
    rw [series,List.flatMap_cons,walk_append,next_iff]
    simp only [run_iff,ih]

/-- The groups result controls whether the sibling decoder is called.
The post-children field result controls the push into the reserved
rounds destination. The value of the current parent slot never becomes
visible on a failed child. -/
def visit (span cap : Nat) :
    List (NestedRuntime.Job α) → Nat → Store → Storage.Buffer (NestedRuntime.Owned α) → Result
  | [], _, s, _ => (true,s)
  | (p,a)::js, i, s, b =>
    next (series read alloc ids span [p.1,p.2] i s) fun post =>
      match a with
      | none => (false,post)
      | some x =>
        match Storage.push cap b (p,x) with
        | none => (false,post)
        | some b' => visit span cap js (i+(NestedRuntime.schedule span p).length) post b'

theorem visit_iff (span cap : Nat) (js : List (NestedRuntime.Job α))
    (i : Nat) (s out : Store) (done : List (NestedRuntime.Owned α))
    (room : done.length + js.length ≤ cap) :
    visit read alloc ids span cap js i s (Storage.image done) = (true,out) ↔
    walk read alloc i ids s (NestedRuntime.actions span js) = (true,out) ∧
      NestedRuntime.complete js = true := by
  induction js generalizing i s done with
  | nil => simp [visit,NestedRuntime.actions,NestedRuntime.complete,walk]
  | cons j js ih =>
    obtain ⟨p,a⟩ := j
    have act : NestedRuntime.actions span ((p,a)::js) =
        NestedRuntime.schedule span p ++ NestedRuntime.actions span js := rfl
    have all : NestedRuntime.complete ((p,a)::js) =
        (a.isSome && NestedRuntime.complete js) := rfl
    have sched : [p.1,p.2].flatMap (vector span) = NestedRuntime.schedule span p := by
      simp [NestedRuntime.schedule]
    rw [visit.eq_def,act,all,walk_append]
    dsimp only
    rw [next_iff]
    simp only [series_iff,sched]
    cases a with
    | none => simp
    | some x =>
      simp only [List.length_cons] at room
      have push := Storage.push_exact cap done (p,x) (by omega)
      have room' : (done ++ [(p,x)]).length + js.length ≤ cap := by simp; omega
      simp only [push,ih _ _ _ room',Option.isSome_some,Bool.true_and,← and_assoc,exists_and_right]

/-- Reserve spans and the outer destination before the first round.
The index of a child remains its site in the original action trace. -/
def rounds (i : Nat) (s : Store) (l : NoritoScope.Layout) (rs : List ProofArrays.FriRound) :=
  let v := NoritoScope.vector NoritoProof.friRound rs l.round 2 3
  let j := i + (preamble l.span v).length
  next (prepare read alloc ids l.span i s v).result fun m =>
    next (step (alloc j) ids m (.storage rs.length l.round)) fun post =>
      visit read alloc ids l.span (capacity rs.length l.round) (NestedRuntime.jobs read j l rs)
        (j+1) post (Storage.image [])

private theorem round_body (i : Nat) (s out : Store) (l : NoritoScope.Layout)
    (rs : List ProofArrays.FriRound) :
    next (step (alloc i) ids s (.storage rs.length l.round)) (fun post =>
      visit read alloc ids l.span (capacity rs.length l.round) (NestedRuntime.jobs read i l rs)
        (i+1) post (Storage.image [])) = (true,out) ↔
    walk read alloc i ids s (.storage rs.length l.round ::
      (rs.flatMap (NoritoScope.roundPlan l)).flatMap (vector l.span)) = (true,out) := by
  obtain ⟨len,acts,all⟩ := NestedRuntime.jobs_exact read i l rs
  rw [next,walk,advance_eq]
  dsimp only
  cases eq : step (alloc i) ids s (.storage rs.length l.round) with
  | mk ok post =>
    cases ok with
    | false => simp
    | true =>
      have room : ([] : List (NestedRuntime.Owned α)).length +
          (NestedRuntime.jobs read i l rs).length ≤ capacity rs.length l.round := by
        simpa only [List.length_nil,Nat.zero_add,len] using (enough ids _ _ _ _ _ eq).2
      simp only [↓reduceIte,Bool.true_and]
      rw [visit_iff _ _ _ _ _ _ _ _ _ _ room,acts,all]
      cases completes read i (.storage rs.length l.round) <;> simp

def roundPlan (l : NoritoScope.Layout) (rs : List ProofArrays.FriRound) :=
  NoritoScope.vector NoritoProof.friRound rs l.round 2 3 ::
    rs.flatMap (NoritoScope.roundPlan l)

theorem rounds_iff (i : Nat) (s out : Store) (l : NoritoScope.Layout)
    (rs : List ProofArrays.FriRound) :
    rounds read alloc ids i s l rs = (true,out) ↔
      walk read alloc i ids s ((roundPlan l rs).flatMap (vector l.span)) = (true,out) := by
  rw [rounds,roundPlan,List.flatMap_cons,vector_eq,List.append_assoc,
    List.cons_append,List.nil_append,walk_append]
  rw [next_iff]
  have len : (NoritoScope.vector NoritoProof.friRound rs l.round 2 3).widths.length =
      rs.length := by simp [NoritoScope.vector]
  simp only [prepare_iff,round_body,len]
  rfl

def leading (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) :=
  [NoritoScope.vector NoritoProof.digest d.friRoots l.digest 2 3,
   NoritoScope.fixed 301 32 l.fp 4, NoritoScope.fixed 301 32 l.fp 4,
   NoritoScope.fixed 2 32 l.fp 4,
   NoritoScope.vector NoritoProof.row d.rows l.row 2 4,
   NoritoScope.vector NoritoProof.quotient d.quotients l.pair 2 4,
   NoritoScope.vector NoritoProof.digest d.rowSiblings l.digest 2 3,
   NoritoScope.vector NoritoProof.digest d.pairSiblings l.digest 2 3]

def terminal (l : NoritoScope.Layout) := [NoritoScope.fixed 128 32 l.fp 3]

theorem schedule (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) :
    NoritoScope.plan l d = leading l d ++ (roundPlan l d.rounds ++ terminal l) := by
  simp [NoritoScope.plan,leading,roundPlan,terminal]

def decode (s : Store) (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) : Result :=
  let i := 1 + ((leading l d).flatMap (vector l.span)).length
  let j := i + ((roundPlan l d.rounds).flatMap (vector l.span)).length
  let root := event ids s { NoritoScope.zero with
    field := (NoritoProof.payload.put d).length, depth := 1 }
  next root fun initial =>
    next (series read alloc ids l.span (leading l d) 1 initial) fun m =>
      next (rounds read alloc ids i m l d.rounds) fun post =>
        series read alloc ids l.span (terminal l) j post

theorem decode_iff (s out : Store) (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) :
    decode read alloc ids s l d = (true,out) ↔
    NestedRuntime.decode read alloc ids s l d = (true,out) := by
  rw [NestedRuntime.decode_iff,requests,schedule,List.flatMap_append,List.flatMap_append,
    walk,advance,decode]
  dsimp only
  simp only [series_iff,rounds_iff,next_iff]
  cases event ids s { NoritoScope.zero with
      field := (NoritoProof.payload.put d).length, depth := 1 } with
  | mk pass post => cases pass <;> simp [walk_append]

def reserve (t : Thread) (n allocation start : Nat)
    (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) : Bool × Thread :=
  let inner := enterDecode t n allocation
  let r := decode read alloc (layers inner.scope.head start) inner.store l d
  (r.1,restore t.scope { inner with store := r.2 })

theorem reserve_iff (t : Thread) (n allocation start : Nat)
    (l : NoritoScope.Layout) (d : ProofArrays.DeepProof) :
    (reserve read alloc t n allocation start l d).1 = true ↔
    (NestedRuntime.reserve read alloc t n allocation start l d).1 = true := by
  have yes (r : Result) : r.1 = true ↔ ∃ out, r = (true,out) := by cases r; simp
  dsimp only [reserve,NestedRuntime.reserve]
  rw [yes,yes]
  simp only [decode_iff]

/-- The first failure of any list of ordinary vectors supplies its own
post-state, after disposing its two local buffers. Successful vectors
in the prefix have already handed their typed output to the caller. -/
theorem first_failure (span : Nat) (vs : List Input) (i : Nat) (s out : Store)
    (bad : series read alloc ids span vs i s = (false,out)) :
    ∃ pre v tail m, vs = pre ++ v :: tail ∧
      series read alloc ids span pre i s = (true,m) ∧
      let r := run read alloc ids span (i+(pre.flatMap (vector span)).length) m v
      r.result = (false,out) ∧ r.acquired span = r.released := by
  induction vs generalizing i s with
  | nil => simp [series] at bad
  | cons v vs ih =>
    rw [series,next] at bad
    cases h : (run read alloc ids span i s v).result with
    | mk pass post =>
      rw [h] at bad
      cases pass with
      | false =>
        have eq : post = out := congrArg Prod.snd bad
        subst post
        exact ⟨[],v,vs,s,rfl,rfl,h,closed _ _ _ _ _ _ _ (congrArg Prod.fst h)⟩
      | true =>
        obtain ⟨pre,x,tail,m,eq,good,failed⟩ :=
          ih (i+(vector span v).length) post bad
        refine ⟨v::pre,x,tail,m,by rw [eq]; rfl,?_,?_⟩
        · rw [series,next,h]
          exact good
        · rw [List.flatMap_cons,List.length_append,← Nat.add_assoc]
          exact failed

/-- The sibling can only be the failing child after a completed group
vector. Its release receipt uses the post-group store. -/
theorem child_failure (span i : Nat) (s out : Store) (p : NestedRuntime.Pair)
    (bad : series read alloc ids span [p.1,p.2] i s = (false,out)) :
    let g := run read alloc ids span i s p.1
    let b := run read alloc ids span (i+(vector span p.1).length) g.result.2 p.2
    (g.result = (false,out) ∧ g.acquired span = g.released) ∨
      (g.result.1 = true ∧ b.result = (false,out) ∧ b.acquired span = b.released) := by
  intro g b
  change next g.result (fun m => series read alloc ids span [p.2]
    (i+(vector span p.1).length) m) = _ at bad
  by_cases h : g.result.1 = true
  · rw [next] at bad
    simp only [h] at bad
    rw [series,next] at bad
    have k : b.result = (false,out) := by
      change (if b.result.1 then (true,b.result.2) else b.result) = _ at bad
      split at bad
      · simp at bad
      · exact bad
    exact Or.inr ⟨h,k,closed _ _ _ _ _ _ _ (congrArg Prod.fst k)⟩
  · have k : g.result = (false,out) := by simpa [next,h] using bad
    exact Or.inl ⟨k,closed _ _ _ _ _ _ _ (congrArg Prod.fst k)⟩

/-- Three 32-byte sibling digests. The span and output requests at
sites 2 and 6 reserve four slots each. Charges still use three. -/
def sample (limit : Nat) (deny : Option Nat) (fail : Option (Nat × Nat)) :=
  let read : Visits Nat := fun i j => if fail = some (i,j) then none else some j
  let grant : Allocator := fun i _ => decide (deny ≠ some i)
  let s : Store := fun _ => cell ⟨3,1024,3,limit,6⟩
  let r := run read grant [0] 16 0 s (NoritoScope.fixed 3 32 32 5)
  (r.plan.failure,r.plan.slots.length,(r.result.2 0).bytes.used,r.freedSpans,
    r.destination.map fun t => (t.status,t.dropped,t.released))

theorem refused_width :
    sample 114 none none = (some .width,1,83,64,none) := by rfl

theorem refused_extent :
    sample 243 none (some (2,1)) = (some .extent,1,115,64,none) := by rfl

theorem refused_output :
    sample 243 (some 6) none = (none,3,243,64,some (.allocation 96,[],0)) := by rfl

theorem refused_value :
    sample 243 none (some (6,1)) = (none,3,243,64,some (.visitor,[some 0],128)) := by rfl

end
end Fastpq.Security.ChildStorage
