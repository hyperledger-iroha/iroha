import FastpqFundedTape

/-! Physical quantity writes in Core. The plan owns an immutable sequence in
business order. A permit borrows its current occurrence until the mutation
owner either acknowledges application or drops the permit without applying
it. An attempt records that outcome, including an unwinding drop. Quantities
are natural numbers in units of 10⁻²⁸. The storage owner supplies the live
values and the acknowledgement. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::fn consume_matching(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn applied(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::impl<K, Q> Drop for QuantityWritePermit<'_, K, Q> {
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn finish(
namespace Fastpq.Security.WritePermits
set_option maxHeartbeats 500000

structure Write (K : Type) where
  key : K
  before : Nat
  after : Nat
  deriving DecidableEq

structure Attempt (K : Type) where
  write : Write K
  applied : Bool
  deriving DecidableEq

inductive WorldKey where
  | balance (id : GrantLookup.Key)
  | supply (id : TransferWire.Definition)
  | retire (asset : FundedKey.Asset)
  deriving DecidableEq

structure Cursor where
  consumed : Nat
  failed : Bool
  deriving DecidableEq

def start : Cursor := ⟨0,false⟩

inductive Error where
  | exhausted | mismatch | incomplete
  deriving DecidableEq

inductive Probe (K : Type) where
  | refused (reason : Error) (state : Cursor)
  | borrowed (expected : Write K) (position : Nat)
  deriving DecidableEq

variable {K : Type}

/-- Only an in-bounds occurrence can be borrowed. On reachable cursors
the missing-index branch is exactly the equality consumed = len. -/
def matching (writes : List (Write K)) (s : Cursor) (key : K → Bool)
    (before after : Nat) : Probe K :=
  if s.failed then .refused .exhausted ⟨s.consumed,true⟩
  else match writes[s.consumed]? with
  | none => .refused .exhausted ⟨s.consumed,true⟩
  | some w =>
    if key w.key = true ∧ w.before = before ∧ w.after = after then .borrowed w s.consumed
    else .refused .mismatch ⟨s.consumed,true⟩

def close (p : Probe K) (applied : Bool) : Cursor :=
  match p with
  | .refused _ s => s
  | .borrowed _ i => if applied then ⟨i+1,false⟩ else ⟨i,true⟩

def finish (writes : List (Write K)) (s : Cursor) : Option Error :=
  if s.failed then some .mismatch
  else if s.consumed = writes.length then none else some .incomplete

variable [DecidableEq K]

def consume (writes : List (Write K)) (s : Cursor) (w : Write K) :=
  matching writes s (fun k => decide (k = w.key)) w.before w.after

def step (writes : List (Write K)) (s : Cursor) (a : Attempt K) :=
  close (consume writes s a.write) a.applied

def run (writes : List (Write K)) (s : Cursor) : List (Attempt K) → Cursor
  | [] => s
  | a :: acts => run writes (step writes s a) acts

def accepted (writes : List (Write K)) (acts : List (Attempt K)) :=
  (finish writes (run writes start acts)).isNone

variable {writes : List (Write K)} {acts : List (Attempt K)} {i : Nat}

theorem exhausted (writes : List (Write K)) (w : Write K) :
    consume writes ⟨writes.length,false⟩ w = .refused .exhausted ⟨writes.length,true⟩ := by
  simp [consume,matching]

theorem poisoned (writes : List (Write K)) (i : Nat) (w : Write K) :
    consume writes ⟨i,true⟩ w = .refused .exhausted ⟨i,true⟩ := rfl

theorem occurrence {expected : Write K} (here : writes[i]? = some expected) (w : Write K) :
    consume writes ⟨i,false⟩ w =
      if w = expected then .borrowed expected i else .refused .mismatch ⟨i,true⟩ := by
  cases expected
  cases w
  simp [consume,matching,here,eq_comm]

omit [DecidableEq K] in
theorem abandoned (w : Write K) (i : Nat) :
    close (.borrowed w i) false = ⟨i,true⟩ := rfl

omit [DecidableEq K] in
theorem applied_once (w : Write K) (i : Nat) :
    close (.borrowed w i) true = ⟨i+1,false⟩ := rfl

theorem irreversible (writes : List (Write K)) (i : Nat) (acts : List (Attempt K)) :
    run writes ⟨i,true⟩ acts = ⟨i,true⟩ := by
  induction acts with
  | nil => rfl
  | cons _ _ ih => exact ih

theorem advance {w : Write K} (here : writes[i]? = some w) (a : Attempt K) :
    step writes ⟨i,false⟩ a =
      if a.write = w ∧ a.applied = true then ⟨i+1,false⟩ else ⟨i,true⟩ := by
  rw [step, occurrence here]
  by_cases eq : a.write = w <;> simp [eq,close]

theorem mismatch {w : Write K} (here : writes[i]? = some w) {a : Attempt K}
    (refusal : ¬ (a.write = w ∧ a.applied = true)) (rest : List (Attempt K)) :
    run writes ⟨i,false⟩ (a :: rest) = ⟨i,true⟩ ∧
    finish writes (run writes ⟨i,false⟩ (a :: rest)) = some .mismatch := by
  simp only [run,advance here,refusal,↓reduceIte,irreversible]
  exact ⟨trivial,rfl⟩

theorem extra (writes : List (Write K)) (a : Attempt K) (rest : List (Attempt K)) :
    run writes ⟨writes.length,false⟩ (a :: rest) = ⟨writes.length,true⟩ := by
  rw [run,step,exhausted]
  exact irreversible _ _ _

/-- Every transition preserves the cursor bound. The successful increment
is representable whenever the original slice length is representable. -/
theorem bounded {s : Cursor} (bound : s.consumed ≤ writes.length) (acts : List (Attempt K)) :
    (run writes s acts).consumed ≤ writes.length := by
  induction acts generalizing s with
  | nil => exact bound
  | cons a acts ih =>
    apply ih
    rcases s with ⟨j,_|_⟩
    · change j ≤ writes.length at bound
      rcases Nat.eq_or_lt_of_le bound with eq | lt
      · subst j
        rw [step,exhausted]
        exact Nat.le_refl _
      · rw [advance (List.getElem?_eq_getElem lt)]
        split
        · exact lt
        · exact bound
    · exact bound

omit [DecidableEq K] in
theorem no_overflow (bound : i < writes.length) (width : writes.length < 2^64) :
    i+1 < 2^64 := by omega

/-- A clean prefix agrees occurrence by occurrence. This includes equal
keys, equal old and new quantities and any number of repeated writes. -/
theorem prefix_iff (bound : i ≤ writes.length) :
    (run writes ⟨i,false⟩ acts).failed = false ↔
      acts.map Attempt.write <+: writes.drop i ∧ ∀ a ∈ acts, a.applied = true := by
  induction acts generalizing i with
  | nil => simp [run]
  | cons a acts ih =>
    rcases Nat.eq_or_lt_of_le bound with eq | lt
    · subst i
      simp [extra]
    · rw [run,advance (List.getElem?_eq_getElem lt),List.drop_eq_getElem_cons lt]
      split
      · next ok => simp only [ih lt,List.map_cons,List.cons_prefix_cons,List.forall_mem_cons,ok.1,ok.2,true_and]
      · next no =>
        rw [irreversible]
        simp only [List.map_cons,List.cons_prefix_cons,List.forall_mem_cons]
        exact iff_of_false (by decide) (fun h => no ⟨h.1.1,h.2.1⟩)

theorem consumed (bound : i ≤ writes.length)
    (clean : (run writes ⟨i,false⟩ acts).failed = false) :
    (run writes ⟨i,false⟩ acts).consumed = i + acts.length := by
  induction acts generalizing i with
  | nil => rfl
  | cons a acts ih =>
    rcases Nat.eq_or_lt_of_le bound with eq | lt
    · subst i
      rw [extra] at clean
      contradiction
    · rw [run,advance (List.getElem?_eq_getElem lt)] at clean ⊢
      split at clean
      · next ok =>
        simp only [ok.1,ok.2, and_self,↓reduceIte,ih lt clean,List.length_cons]
        omega
      · rw [irreversible] at clean
        contradiction

omit [DecidableEq K] in
theorem finish_ok {s : Cursor} :
    finish writes s = none ↔ s.failed = false ∧ s.consumed = writes.length := by
  cases s with
  | mk n b => cases b <;> simp [finish]

theorem accepted_iff :
    accepted writes acts = true ↔
      acts.map Attempt.write = writes ∧ ∀ a ∈ acts, a.applied = true := by
  have pref := prefix_iff (acts := acts) (Nat.zero_le writes.length)
  rw [List.drop_zero] at pref
  simp only [accepted,Option.isNone_iff_eq_none,finish_ok,start]
  constructor
  · rintro ⟨clean,full⟩
    obtain ⟨pre,all⟩ := pref.mp clean
    rw [consumed (Nat.zero_le _) clean,Nat.zero_add] at full
    exact ⟨pre.eq_of_length (by rw [List.length_map,full]),all⟩
  · rintro ⟨eq,all⟩
    have clean := pref.mpr ⟨by rw [eq]; exact List.prefix_rfl,all⟩
    exact ⟨clean,by rw [consumed (Nat.zero_le _) clean,Nat.zero_add,← eq,List.length_map]⟩

theorem exact_writes (ok : accepted writes acts = true) :
    acts.map Attempt.write = writes ∧ ∀ a ∈ acts, a.applied = true :=
  accepted_iff.mp ok

theorem finish_incomplete :
    finish writes (run writes start acts) = some .incomplete ↔
      (acts.map Attempt.write <+: writes) ∧ (∀ a ∈ acts, a.applied = true) ∧
        acts.length < writes.length := by
  have pref := prefix_iff (acts := acts) (Nat.zero_le writes.length)
  rw [List.drop_zero] at pref
  unfold start
  by_cases ok : (run writes ⟨0,false⟩ acts).failed = false
  · obtain ⟨init,all⟩ := pref.mp ok
    have length := init.length_le
    rw [List.length_map] at length
    rw [finish,ok,consumed (Nat.zero_le _) ok,Nat.zero_add]
    rcases Nat.eq_or_lt_of_le length with same | lt
    · simp [same]
    · exact iff_of_true (by simp [Nat.ne_of_lt lt]) ⟨init,all,lt⟩
  · have bad := mt pref.mpr ok
    have poison : (run writes ⟨0,false⟩ acts).failed = true := by
      cases f : (run writes ⟨0,false⟩ acts).failed with
      | false => exact (ok f).elim
      | true => rfl
    rw [finish]
    simp only [poison,↓reduceIte]
    exact iff_of_false (by decide) (fun h => bad ⟨h.1,h.2.1⟩)

theorem finish_mismatch :
    finish writes (run writes start acts) = some .mismatch ↔
      ¬ ((acts.map Attempt.write <+: writes) ∧ ∀ a ∈ acts, a.applied = true) := by
  have pref := prefix_iff (acts := acts) (Nat.zero_le writes.length)
  rw [List.drop_zero] at pref
  rw [← pref,start,finish]
  cases (run writes ⟨0,false⟩ acts).failed <;> simp

/-- The balance and supply calls each select a single key variant. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn consume_balance(
def balance (ws : List (Write WorldKey)) (s : Cursor) (id : GrantLookup.Key)
    (before after : Nat) :=
  matching ws s (fun | .balance k => decide (k = id) | _ => false) before after

-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn consume_supply(
def supply (ws : List (Write WorldKey)) (s : Cursor) (id : TransferWire.Definition)
    (before after : Nat) :=
  matching ws s (fun | .supply k => decide (k = id) | _ => false) before after

-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn consume_retirement(
def retirement (ws : List (Write WorldKey)) (s : Cursor) (id : TransferWire.Definition)
    (token : Option SourceAdmission.Hash) (before : Option Nat) : Probe WorldKey :=
  match before with
  | none => .refused .mismatch ⟨s.consumed,true⟩
  | some q => matching ws s (fun
      | .retire asset => decide (asset.definition = id ∧ some asset.token = token)
      | _ => false) q 0

variable (ws : List (Write WorldKey)) (s : Cursor)

theorem consume_balance (id : GrantLookup.Key) (before after : Nat) :
    balance ws s id before after = consume ws s ⟨.balance id,before,after⟩ := by
  unfold balance consume
  congr 1
  funext k
  cases k <;> simp

theorem consume_supply (id : TransferWire.Definition) (before after : Nat) :
    supply ws s id before after = consume ws s ⟨.supply id,before,after⟩ := by
  unfold supply consume
  congr 1
  funext k
  cases k <;> simp

theorem consume_retirement (id : TransferWire.Definition) (token : SourceAdmission.Hash) (before : Nat) :
    retirement ws s id (some token) (some before) =
      consume ws s ⟨.retire ⟨id,token⟩,before,0⟩ := by
  simp only [retirement,consume]
  congr 1
  funext k
  cases k with
  | balance | supply => simp
  | retire a => cases a; simp

/-- An absent definition is rejected even when the cursor is exhausted.
A missing incarnation reaches the ordinary exhaustion and mismatch tests. -/
theorem missing_definition (id : TransferWire.Definition) (token : Option SourceAdmission.Hash) :
    retirement ws s id token none = .refused .mismatch ⟨s.consumed,true⟩ := rfl

theorem missing_incarnation (id : TransferWire.Definition) (before : Nat) :
    retirement ws s id none (some before) =
      .refused (if s.failed || (ws[s.consumed]?).isNone then .exhausted else .mismatch)
        ⟨s.consumed,true⟩ := by
  cases h : ws[s.consumed]? with
  | none => cases f : s.failed <;> simp [retirement,matching,h,f]
  | some w => cases f : s.failed <;> cases k : w.key <;> simp [retirement,matching,h,f,k]

end Fastpq.Security.WritePermits
