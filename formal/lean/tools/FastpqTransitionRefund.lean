import FastpqTransitionStorage

/-! Retiring an attempt's RefundRoute while transition owners drop.
The credit word and pool count have different linearization points.
A refund that sees CLOSED, or the balance taken by swap, may wait
before the original pool's fetch_sub. Other owners can release or
reserve pool credit between those instructions. A positive control
charge stays live throughout this interval.

This is an interleaving proof over the Rust atomic contracts. It starts
after the sole spender has stopped using retained credits. It does not
model release notifications, TLS lookup or the machine memory model. -/
-- Rust: crates/iroha_allocation/src/lib.rs::impl RefundRoute {
-- Rust: crates/iroha_allocation/src/lib.rs::impl Drop for RetainedAttemptCredits {
-- Rust: crates/iroha_allocation/src/lib.rs::impl Pool {
namespace Fastpq.Security.TransitionRefund
open TransitionStorage (Event returned dropStore store nesting)
open TransitionWire (Transition)
set_option maxHeartbeats 900000

def closed : Nat := 2^64 - 1

structure State where
  word : Nat
  reserved : Nat
  live : Nat
  pending : Nat
  other : Nat
  deriving DecidableEq

def held (s : State) := if s.word = closed then 0 else s.word

def Valid (control : Nat) (s : State) :=
  0 < control ∧ s.word ≤ closed ∧ s.reserved ≤ closed ∧
  s.reserved = control + s.other + s.live + held s + s.pending

/-- Zero bytes return without an atomic access. A successful try_update
adds to the active route. A closed observation passes the claim to the pool. -/
def refund (s : State) (n : Nat) :=
  if n = 0 then s else
  if s.word = closed then {s with live := s.live - n, pending := s.pending + n}
  else {s with live := s.live - n, word := s.word + n}

def retire (s : State) := {s with word := closed, pending := s.pending + s.word}
def release (s : State) (n : Nat) :=
  {s with pending := s.pending - n, reserved := s.reserved - n}

variable {control n : Nat} {s u : State}

theorem room (h : Valid control s) (active : s.word ≠ closed) (own : n ≤ s.live) :
    s.word + n < closed := by
  simp only [Valid,held,active,↓reduceIte] at h
  omega

theorem refunded (h : Valid control s) (own : n ≤ s.live) :
    Valid control (refund s n) ∧ (refund s n).live = s.live - n ∧
    (refund s n).reserved = s.reserved ∧
    ((refund s n).word = closed ↔ s.word = closed) := by
  unfold refund
  split
  · rename_i zero
    simp only [zero,Nat.sub_zero,h,iff_self,and_self]
  · split
    · rename_i inactive
      simp [Valid,held,inactive] at h ⊢
      omega
    · rename_i active
      have fits := room h active own
      have ne : s.word + n ≠ closed := by omega
      simp [Valid,held,active,ne] at h ⊢
      omega

theorem retired (h : Valid control s) (active : s.word ≠ closed) :
    Valid control (retire s) ∧ (retire s).word = closed ∧
      (retire s).pending = s.pending + held s := by
  simp [Valid,retire,held,active] at h ⊢
  omega

theorem released (h : Valid control s) (due : n ≤ s.pending) :
    n ≤ s.reserved ∧ Valid control (release s n) := by
  by_cases hword : s.word = closed <;> simp [Valid,release,held,hword] at h ⊢ <;> omega

/-- Model both orders of the successful credit update and the swap.
A CAS that loses to the closing swap observes CLOSED. -/
theorem race (h : Valid control s) (active : s.word ≠ closed) (own : n ≤ s.live) :
    Valid control (retire (refund s n)) ∧
    retire (refund s n) = refund (retire s) n ∧
      (retire (refund s n)).pending = s.pending + s.word + n := by
  have result := refunded h own
  refine ⟨(retired result.1 (fun eq => active (result.2.2.2.mp eq))).1,?_⟩
  by_cases zero : n = 0
  · simp [zero,refund,retire]
  · simp [refund,retire,zero,active]
    omega

inductive Action where
  | retry
  | drop (bytes : Nat)
  | close
  | pay (bytes : Nat)
  | acquireOther (bytes : Nat) (limit : UInt64)
  | releaseOther (bytes : Nat)
  deriving DecidableEq

/-- The admissibility guards express possession of a live charge, a
single retiring owner and a pending payout. Successful foreign pool
counter changes use the same 64-bit bounds as the captured operations. -/
def step (s : State) : Action → Option State
  | .retry => some s
  | .drop k => if k ≤ s.live then some (refund s k) else none
  | .close => if s.word = closed then none else some (retire s)
  | .pay k => if k ≤ s.pending then some (release s k) else none
  | .acquireOther k l =>
    if k ≤ l.toNat - s.reserved then
      some {s with reserved := s.reserved + k, other := s.other + k}
    else none
  | .releaseOther k =>
    if k ≤ s.other then some {s with reserved := s.reserved - k, other := s.other - k}
    else none

def amount : Action → Nat
  | .drop k => k
  | _ => 0

def swaps : Action → Nat
  | .close => 1
  | _ => 0

def retiredCount (s : State) : Nat := if s.word = closed then 1 else 0

theorem step_ok (h : Valid control s) {a : Action} (ok : step s a = some u) :
    Valid control u ∧ u.live + amount a = s.live ∧
      retiredCount u = retiredCount s + swaps a := by
  cases a with
  | retry => cases ok;exact ⟨h,rfl,rfl⟩
  | drop k =>
    simp only [step] at ok
    split at ok
    · next own =>
      cases ok
      obtain ⟨valid,live,_,same⟩ := refunded h own
      exact ⟨valid,by rw [live,amount,Nat.sub_add_cancel own],by simp [retiredCount,same,swaps]⟩
    · contradiction
  | close =>
    simp only [step] at ok
    split at ok
    · contradiction
    · next open_ =>
      cases ok
      exact ⟨(retired h open_).1,rfl,by simp [retiredCount,retire,swaps,open_]⟩
  | pay k =>
    simp only [step] at ok
    split at ok
    · next due => cases ok;exact ⟨(released h due).2,rfl,rfl⟩
    · contradiction
  | acquireOther k l =>
    simp only [step] at ok
    split at ok
    · cases ok
      have upper : l.toNat ≤ closed := by have := l.toNat_lt; unfold closed; omega
      refine ⟨?_,rfl,rfl⟩
      simp only [Valid,held] at h ⊢
      omega
    · contradiction
  | releaseOther k =>
    simp only [step] at ok
    split at ok
    · cases ok
      refine ⟨?_,rfl,rfl⟩
      simp only [Valid,held] at h ⊢
      omega
    · contradiction

def run (s : State) : List Action → Option State
  | [] => some s
  | a :: as => (step s a).bind fun next => run next as

theorem run_ok (h : Valid control s) {as : List Action} (ok : run s as = some u) :
    Valid control u ∧ u.live + (as.map amount).sum = s.live ∧
      retiredCount u = retiredCount s + (as.map swaps).sum := by
  induction as generalizing s with
  | nil => cases ok;exact ⟨h,rfl,rfl⟩
  | cons a as ih =>
    obtain ⟨m,one,rest⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨hm,live,ret⟩ := step_ok h one
    obtain ⟨good,left,done⟩ := ih hm rest
    simp only [List.map_cons,List.sum_cons]
    exact ⟨good,by omega,by omega⟩

theorem settled {as : List Action} (h : Valid control s) (active : s.word ≠ closed)
    (ok : run s as = some u) (all : (as.map amount).sum = s.live)
    (once : (as.map swaps).sum = 1) :
    u.word = closed ∧ u.live = 0 ∧ u.reserved = control + u.other + u.pending ∧
      (release u u.pending).reserved = control + u.other := by
  obtain ⟨good,left,done⟩ := run_ok h ok
  have shut : u.word = closed := by
    by_cases eq : u.word = closed
    · exact eq
    · simp [retiredCount,active,eq,once] at done
  simp only [Valid,held,shut,↓reduceIte] at good
  exact ⟨shut,by omega,by omega,by simp only [release];omega⟩

def claims : List Event → List Nat
  | [] => []
  | .release _ :: es => claims es
  | .refund t :: es => t.bytes :: claims es

theorem claims_sum (es : List Event) : (claims es).sum = returned es := by
  induction es with
  | nil => rfl
  | cons e es ih => cases e <;> simp [claims,returned,ih]

def drops : List Action → List Nat
  | [] => []
  | .drop k :: as => k :: drops as
  | _ :: as => drops as

theorem drops_sum (as : List Action) : (as.map amount).sum = (drops as).sum := by
  induction as with
  | nil => rfl
  | cons a as ih => cases a <;> simp [amount,drops,ih]

private theorem sum_perm {xs ys : List Nat} (perm : xs.Perm ys) : xs.sum = ys.sum := by
  induction perm with
  | nil => rfl
  | cons x _ ih => rw [List.sum_cons,List.sum_cons,ih]
  | swap a b xs => simp only [List.sum_cons];omega
  | trans _ _ ih₁ ih₂ => exact ih₁.trans ih₂

/-- All field and outer buffer refunds of one transition owner,
in any order relative to retirement and payouts. The remaining
resident bytes after the payouts belong to the control and other owners. -/
theorem transitions (pool : Nat) (xs : List Transition) {as : List Action}
    (h : Valid control s) (active : s.word ≠ closed)
    (live : s.live = 224 * xs.length + nesting xs)
    (owned : (drops as).Perm (claims (dropStore (store pool xs.length xs))))
    (once : (as.map swaps).sum = 1) (ok : run s as = some u) :
    u.word = closed ∧ u.live = 0 ∧ u.reserved = control + u.other + u.pending ∧
      (release u u.pending).reserved = control + u.other := by
  apply settled h active ok _ once
  rw [drops_sum,sum_perm owned,claims_sum,TransitionStorage.refund,live]

theorem append {xs ys : List Action} (ok : run s xs = some u) :
    run s (xs ++ ys) = run u ys := by
  induction xs generalizing s with
  | nil => cases ok; rfl
  | cons a xs ih =>
    obtain ⟨m,one,rest⟩ := Option.bind_eq_some_iff.mp ok
    rw [List.cons_append,run,one,Option.bind_some,ih rest]

theorem payable (s : State) (xs : List Nat) (funded : xs.sum ≤ s.live) :
    ∃ u, run s (xs.map Action.drop) = some u := by
  induction xs generalizing s with
  | nil => exact ⟨s,rfl⟩
  | cons n xs ih =>
    rw [List.sum_cons] at funded
    have enough : n ≤ s.live := by omega
    have next : xs.sum ≤ (refund s n).live := by
      unfold refund
      split
      · exact Nat.le_trans (Nat.le_add_left ..) funded
      · split <;> dsimp only <;> omega
    rw [List.map_cons,run,step]
    simp only [enough,↓reduceIte,Option.bind_some]
    exact ih _ next

/-- For each modeled ordering and each position of the closing swap,
the full amount is due even if all pool subtractions are delayed. The
model includes orderings that Rust drop order would rule out. -/
theorem any_cut (h : Valid control s) (active : s.word ≠ closed) (xs ys : List Nat)
    (total : (xs ++ ys).sum = s.live) :
    ∃ u, run s (xs.map Action.drop ++ .close :: ys.map Action.drop) = some u ∧
      Valid control u ∧ u.word = closed ∧ u.live = 0 ∧
      u.pending ≤ u.reserved ∧ (release u u.pending).reserved = control + u.other := by
  rw [List.sum_append] at total
  have drop_count (xs : List Nat) : (xs.map Action.drop).map amount = xs := by
    induction xs with
    | nil => rfl
    | cons x xs ih => rw [List.map_cons,List.map_cons,amount,ih]
  have no_swap (xs : List Nat) : ((xs.map Action.drop).map swaps).sum = 0 := by
    induction xs with
    | nil => rfl
    | cons x xs ih => rw [List.map_cons,List.map_cons,List.sum_cons,show swaps (.drop x) = 0 from rfl,ih]
  obtain ⟨m,first⟩ := payable s xs (by omega)
  obtain ⟨good,live,open_⟩ := run_ok h first
  rw [drop_count] at live
  have enabled : m.word ≠ closed := by
    intro disabled
    rw [no_swap] at open_
    simp [retiredCount,active,disabled] at open_
  obtain ⟨u,second⟩ := payable (retire m) ys (by simp only [retire];omega)
  have all : run s (xs.map Action.drop ++ .close :: ys.map Action.drop) = some u := by
    rw [append first,run]
    simp only [step,enabled,↓reduceIte,Option.bind_some,second]
  obtain ⟨shut,empty,_,balance⟩ := settled h active all
    (by rw [List.map_append,List.sum_append,List.map_cons,List.sum_cons,
      show amount .close = 0 from rfl,drop_count,drop_count,Nat.zero_add,total])
    (by rw [List.map_append,List.sum_append,List.map_cons,List.sum_cons,swaps,
      no_swap,no_swap])
  have valid := (run_ok h all).1
  exact ⟨u,all,valid,shut,empty,(released valid (Nat.le_refl u.pending)).1,balance⟩

theorem recover_store (pool : Nat) (xs : List Transition) (h : Valid control s)
    (active : s.word ≠ closed) (live : s.live = 224 * xs.length + nesting xs)
    (before after : List Nat)
    (order : (before ++ after).Perm (claims (dropStore (store pool xs.length xs)))) :
    ∃ u, run s (before.map Action.drop ++ .close :: after.map Action.drop) = some u ∧
      Valid control u ∧ u.word = closed ∧ u.live = 0 ∧
      u.pending ≤ u.reserved ∧ (release u u.pending).reserved = control + u.other := by
  exact any_cut h active before after (by rw [sum_perm order,claims_sum,TransitionStorage.refund,live])

theorem recover_failure {pool count credits v g reason remaining es}
    (failed : TransitionStorage.new pool count credits v g =
      .failed reason remaining es) (h : Valid control s) (active : s.word ≠ closed)
    (live : s.live = credits) (before after : List Nat)
    (order : (before ++ after).Perm (remaining :: claims es)) :
    ∃ u, run s (before.map Action.drop ++ .close :: after.map Action.drop) = some u ∧
      Valid control u ∧ u.word = closed ∧ u.live = 0 ∧
      u.pending ≤ u.reserved ∧ (release u u.pending).reserved = control + u.other := by
  exact any_cut h active before after (by
    rw [sum_perm order,List.sum_cons,claims_sum,live]
    exact (TransitionStorage.failure failed).1)

end Fastpq.Security.TransitionRefund
