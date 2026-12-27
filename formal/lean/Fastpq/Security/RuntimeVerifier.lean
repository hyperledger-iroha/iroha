import Fastpq.Security.RuntimeScopes

/-! Resource admission from a thread-local chain of counter owners.
A resource event uses the stateless tests at its entry depth, then the
element walk, then the byte walk. The two private cells represent fresh
default and schema meters for this synchronous decode. The store models
the active counters, not the heap lifetime of the Arc owners. -/

-- Rust: crates/norito/src/core.rs::fn charge_atomic_budget(
-- Rust: crates/norito/src/core.rs::fn enforce_decode_sequence_length(
-- Rust: crates/norito/src/core.rs::fn reserve_allocation_in(
-- Rust: crates/norito/src/core.rs::fn checked_decode_depth(
-- Rust: crates/norito/src/core.rs::fn with_decode_limits<
-- Rust: crates/norito/src/core/budget_scope.rs::fn with_layers<R>(
-- Rust: crates/norito/src/core/decode_attempt.rs::fn layers_in_order<'a>(
-- Rust: crates/norito/src/lib.rs::fn canonical_decode_limits(
-- Rust: crates/norito/src/lib.rs::fn decode_canonical_with_limits_into_slot<
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {

namespace Fastpq.Security.Runtime
open NoritoScope NoritoScope.Order

def event (ids : List Address) (s : Store) (u : Usage) : Bool × Store :=
  if ids.all (fun i => decide (u.sequence ≤ (s i).sequence ∧
      u.field ≤ (s i).field ∧ u.depth ≤ (s i).depth)) then
    let r := Runtime.reserve .elements u.elements s ids
    if r.1 then Runtime.reserve .bytes u.bytes r.2 ids else r
  else (false,s)

/-- The projection includes all the balances on a failed walk. The
second walk only sees the store returned by the first. -/
theorem event_exact (ids : List Address) (s : Store) (u : Usage) (unique : ids.Nodup) :
    project ids (event ids s u) = Order.event u (snapshot s ids) := by
  have gate :
      (snapshot s ids).all (fun b => decide (admit u b)) =
      ids.all (fun i => decide (u.sequence ≤ (s i).sequence ∧
        u.field ≤ (s i).field ∧ u.depth ≤ (s i).depth)) := by
    simp [snapshot,view,admit,List.all_map,Function.comp_def]
  rw [event,Order.event,gate]
  split
  · rw [← reserve_exact .elements _ _ _ unique]
    dsimp only [project]
    split
    · exact reserve_exact .bytes _ _ _ unique
    · rfl
  · rfl

def run (ids : List Address) (s : Store) : List Usage → Bool × Store
  | [] => (true,s)
  | u::us =>
    let r := event ids s u
    if r.1 then run ids r.2 us else r

theorem run_exact (ids : List Address) (s : Store) (us : List Usage) (unique : ids.Nodup) :
    result (project ids (run ids s us)) = runEvents (snapshot s ids) us := by
  induction us generalizing s with
  | nil => rfl
  | cons u us ih =>
    rw [run,runEvents,← event_exact _ _ _ unique]
    cases h : event ids s u with
    | mk b after =>
      cases b
      · rfl
      · exact ih after

theorem run_success (ids : List Address) (s : Store) (us : List Usage) (unique : ids.Nodup) :
    (run ids s us).1 = (runEvents (snapshot s ids) us).isSome := by
  rw [← run_exact _ _ _ unique]
  cases h : run ids s us with
  | mk b after => cases b <;> rfl

/-- A fresh owner is represented by a name above the highest active
address. Old private names are not part of the caller's snapshot. -/
def next : List Address → Address
  | [] => 0
  | i::is => max (i+1) (next is)

theorem next_above (ids : List Address) (i : Address) (hi : i ∈ ids) : i < next ids := by
  induction ids with
  | nil => contradiction
  | cons x xs ih =>
    rw [next]
    rcases List.mem_cons.mp hi with eq|h
    · subst i; exact Nat.lt_of_lt_of_le (Nat.lt_succ_self _) (Nat.le_max_left _ _)
    · exact Nat.lt_of_lt_of_le (ih h) (Nat.le_max_right _ _)

def blank (capacity : Nat) : Meter :=
  ⟨0,UInt64.ofNat capacity,by rw [UInt64.le_iff_toNat_le]; exact Nat.zero_le _⟩

def cell (limits : Usage) : Cell :=
  ⟨limits.sequence,limits.field,limits.depth,blank limits.elements,blank limits.bytes⟩

theorem cell_exact (b : Usage) (he : b.elements < 2^64) (ha : b.bytes < 2^64) :
    view (cell b) = b := by
  simp [view,cell,blank,Meter.free,UInt64.toNat_ofNat',Nat.mod_eq_of_lt he,Nat.mod_eq_of_lt ha]

private theorem defaults_exact (n : Nat) :
    view (cell (defaults 64 n)) = defaults 64 n := by
  apply cell_exact <;> simp only [defaults,sat] <;> omega

private theorem schema_exact (n allocation : Nat) :
    view (cell (schema n allocation)) = schema n allocation := by
  apply cell_exact <;> simp only [schema] <;> omega

def enterDecode (t : Thread) (n allocation : Nat) : Thread :=
  let i := next (visible t.scope.head)
  let s := write (write t.store i (cell (defaults 64 n))) (i+1) (cell (schema n allocation))
  let d := install { t with store := s } [i] t.scope.depth
  install d [i+1] t.scope.depth

private theorem extended (c : Chain) (i : Nat) (bound : ∀ j ∈ visible c, j < i) :
    visible ([i+1] :: [i] :: c) = visible c ++ [i,i+1] := by
  have h : i ∉ c.flatten := by
    intro hi
    exact Nat.lt_irrefl _ (bound i ((visible_mem _ _).mpr hi))
  have k : i+1 ∉ ([i] :: c).flatten := by
    simp only [List.flatten_cons,List.mem_append,List.mem_singleton]
    rintro (eq|hi)
    · omega
    · have := bound _ ((visible_mem _ _).mpr hi)
      exact Nat.not_lt_of_ge (Nat.le_succ i) this
  rw [visible,visible]
  simp only [fresh,if_neg h,if_neg k,List.append_assoc,List.cons_append,List.nil_append]

theorem enter_exact (t : Thread) (n allocation : Nat) :
    let d := enterDecode t n allocation
    snapshot d.store (visible d.scope.head) = snapshot t.store (visible t.scope.head) ++
      [defaults 64 n,schema n allocation] := by
  let ids := visible t.scope.head
  let i := next ids
  let s := write (write t.store i (cell (defaults 64 n))) (i+1) (cell (schema n allocation))
  have unchanged : snapshot s ids = snapshot t.store ids := by
    apply List.map_congr_left
    intro j hj
    have lt : j < i := next_above ids j hj
    simp only [s,write,if_neg (Nat.ne_of_lt (Nat.lt_succ_of_lt lt)),if_neg (Nat.ne_of_lt lt)]
  change snapshot s (visible ([i+1] :: [i] :: t.scope.head)) = _
  rw [extended _ _ (next_above ids)]
  unfold snapshot at *
  rw [List.map_append,unchanged]
  simp [s,write,i,ids,defaults_exact,schema_exact]

def scopedRun (t : Thread) (n allocation start : Nat) (us : List Usage) : Bool × Thread :=
  let d := enterDecode t n allocation
  let r := run (layers d.scope.head start) d.store us
  (r.1,restore t.scope { d with store := r.2 })

theorem restored (t : Thread) (n allocation start : Nat) (us : List Usage) :
    (scopedRun t n allocation start us).2.scope = t.scope := rfl

theorem nested_exact (t : Thread) (n allocation start : Nat) (us : List Usage) :
    (scopedRun t n allocation start us).1 =
      nested (snapshot t.store (visible t.scope.head)) n allocation us := by
  let d := enterDecode t n allocation
  let split := splitAt (visible d.scope.head).length start
  have eq : snapshot d.store (layers d.scope.head start) =
      Order.ordered (snapshot t.store (visible t.scope.head) ++
        [defaults 64 n,schema n allocation]) split := by
    rw [layers_exact,← enter_exact]
    simp only [snapshot,Runtime.ordered,Order.ordered,List.map_append,List.map_drop,List.map_take]
    rfl
  change (run (layers d.scope.head start) d.store us).1 = _
  rw [run_success _ _ _ (layers_nodup _ _),eq,typed]

def environment (t : Thread) (l : Layout) (archive : Nat) (metered : Bool) : Environment :=
  ⟨l,snapshot t.store (visible t.scope.head),archive,metered⟩

/-- No distinctness, counter-balance or final-cost certificates are
required from the caller. The input is the active chain and its store. -/
theorem acceptance (t : Thread) (l : Layout) (archive start : Nat) (metered : Bool)
    (s : Submission) (d : ProofArrays.DeepProof) :
    decode (environment t l archive metered) s = some d ↔
      (s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
        NoritoProof.limits s.policy.proof d = true) ∧
      s.bytes.length - 40 ≤ archive ∧
      (scopedRun t s.bytes.length s.policy.allocation start (trace l d)).1 = true := by
  rw [decode_exact,resources,Bool.and_eq_true,decide_eq_true_eq,nested_exact]
  rfl

end Fastpq.Security.Runtime
