import Std

/-! Original PendingFastpqEffectsDecodeV1 owners move from the end.
The loop sees the pending slice in reverse order. The backing capacity
and the number of occupied slots never change. Parser spans retire on
the successful move. The funded tape retains the effects allocation,
its exact charge and the per-effect custodians in their original order.

TODO: refine the raw allocation parts, destructor scheduling, and the
identity of every physical address across asynchronous reads. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn is_complete(&self) -> bool {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn finish(&mut self) -> Result<AllocatedFastpqEffectsV1, Error> {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::pub(super) fn take_complete(
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn truncate(&mut self, len: usize)
namespace Fastpq.Security.DeployArchiveFinish
set_option maxHeartbeats 400000
variable {C E K : Type}

inductive Phase where
  | pending | complete | taken
  deriving DecidableEq

structure Pending (C E K : Type) where
  phase : Phase
  context : Option C
  effects : Option (E × K)
  ledger : Option (List (K × Option Nat))
  spans : List Nat

structure Owner (C E K : Type) where
  context : C
  effects : E
  charge : K
  ledger : List K

def ready (p : Pending C E K) :=
  p.phase == .complete && p.context.isSome && p.effects.isSome && p.ledger.isSome

def retired : Pending C E K := ⟨.taken,none,none,none,[]⟩

def finish (p : Pending C E K) : Option (Owner C E K) × Pending C E K :=
  match p.phase,p.context,p.effects,p.ledger with
  | .complete,some c,some (e,k),some ledger =>
    (some ⟨c,e,k,ledger.map Prod.fst⟩,retired)
  | _,_,_,_ => (none,p)

theorem complete (p : Pending C E K) :
    (finish p).1.isSome = ready p ∧
    (finish p).2 = if ready p then retired else p := by
  rcases p with ⟨phase,context,effects,ledger,spans⟩
  cases phase <;> cases context <;> cases effects <;> cases ledger <;> exact ⟨rfl,rfl⟩

theorem once {p : Pending C E K} {v : Owner C E K} (ok : (finish p).1 = some v) :
    finish (finish p).2 = (none,retired) ∧
    p.context = some v.context ∧ p.effects = some (v.effects,v.charge) ∧
    p.ledger.map (List.map Prod.fst) = some v.ledger := by
  unfold finish at ok
  split at ok
  · cases ok
    simp_all only [finish,retired,Option.map_some]
    simp
  · contradiction

/-- Back-to-front traversal, including the capacity precondition of
push_reserved. Truncation removes just the head of the reversed view. -/
def drain (cap : Nat) : List (Pending C E K) → List (Owner C E K) → Option (List (Owner C E K))
  | [], out => some out.reverse
  | p::ps, out => do
    let v ← (finish p).1
    if out.length < cap then drain cap ps (out ++ [v]) else none

def values (ps : List (Pending C E K)) := ps.filterMap fun p => (finish p).1

theorem order (cap : Nat) (ps : List (Pending C E K)) (out : List (Owner C E K))
    (fits : ps.length + out.length = cap) (ok : ∀ p ∈ ps, ready p = true) :
    drain cap ps out = some ((values ps).reverse ++ out.reverse) := by
  induction ps generalizing out with
  | nil => simp [drain,values]
  | cons p ps ih =>
    rw [List.length_cons] at fits
    have yes := (complete p).1.trans (ok p (by simp))
    obtain ⟨v,eq⟩ := Option.isSome_iff_exists.mp yes
    have step := ih (out ++ [v]) (by simp; omega)
      (fun x hx => ok x (List.mem_cons_of_mem _ hx))
    simp only [drain,eq,bind,Option.bind_some,show out.length < cap by omega,
      ↓reduceIte,step,values,List.filterMap_cons,List.reverse_cons,List.reverse_append,
      List.reverse_nil,List.nil_append,List.append_assoc,List.singleton_append]

def guard (valid : Bool) (cap space : Nat) (ps : List (Pending C E K))
    (out : List (Owner C E K)) :=
  valid && decide (space = cap ∧ cap < 2^64 ∧ ps.length + out.length = cap) && ps.all ready

/-- The flag also includes presence of height, carrier, manifest and
all four buffers. The result flag is the retained destination's valid bit. -/
def take (valid : Bool) (cap space : Nat) (ps : List (Pending C E K))
    (out : List (Owner C E K)) : Bool × Option (List (Owner C E K)) :=
  if guard valid cap space ps out then (false,drain cap ps.reverse out)
  else (valid,none)

theorem accepted {valid cap space} {ps : List (Pending C E K)} {out}
    (ok : guard valid cap space ps out = true) :
    take valid cap space ps out = (false,some (values ps ++ out.reverse)) := by
  simp only [take,ok,↓reduceIte]
  simp only [guard,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true] at ok
  obtain ⟨⟨_,_,_,fits⟩,all⟩ := ok
  rw [order _ _ _ (by simpa using fits) (by simpa using all)]
  simp [values,List.filterMap_reverse]

theorem succeeds {valid cap space} {ps : List (Pending C E K)} {out xs} :
    (take valid cap space ps out).2 = some xs ↔
    guard valid cap space ps out = true ∧ xs = values ps ++ out.reverse := by
  cases ok : guard valid cap space ps out with
  | true => simp [accepted ok,eq_comm]
  | false => simp [take,ok]

/-- The constructor installs exactly the custody supplied by the
successful decoder. It does not synthesize a proof of a valid charge. -/
def pending (v : Owner C E K) (parsers : K → Option Nat) (spans : List Nat) : Pending C E K :=
  ⟨.complete,some v.context,some (v.effects,v.charge),
    some (v.ledger.map fun k => (k,parsers k)),spans⟩

theorem returned (v : Owner C E K) (parsers : K → Option Nat) (spans : List Nat) :
    finish (pending v parsers spans) = (some v,retired) := by
  simp [finish,pending,List.map_map,Function.comp_def]

theorem inventory (xs : List (Owner C E K)) (parsers : K → Option Nat) (spans : List Nat)
    (bound : xs.length < 2^64) :
    take true xs.length xs.length (xs.map fun v => pending v parsers spans) [] =
      (false,some xs) := by
  have ok : guard true xs.length xs.length (xs.map fun v => pending v parsers spans) [] = true := by
    simp [guard,List.all_eq_true,bound,ready,pending]
  rw [accepted ok]
  simp [values,List.filterMap_map,Function.comp_def,returned]

#print axioms complete
#print axioms once
#print axioms order
#print axioms accepted
#print axioms succeeds
#print axioms returned
#print axioms inventory
end Fastpq.Security.DeployArchiveFinish
