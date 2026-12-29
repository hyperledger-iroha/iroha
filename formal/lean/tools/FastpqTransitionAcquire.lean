import FastpqTransitionRefund

/-! Checked arithmetic and linearization points of AllocationBudget::reserve_bytes.
The read guard fixes the limit. A failed weak CAS observes a new value or
fails spuriously. A capacity refusal refers to the last observation, which
may differ from the counter by the time the caller sees the error. This
model takes atomic outcomes as input and makes no progress assumption. -/
-- Rust: crates/iroha_allocation/src/lib.rs::fn reserve_bytes(
namespace Fastpq.Security.TransitionAcquire
open TransitionRefund (State Valid closed held)
set_option maxHeartbeats 650000

structure Demand where
  limit : UInt64
  bytes : Nat
  retained : Nat
  usePool : Bool

def needed (d : Demand) := d.bytes - d.retained

def request (limit bytes : UInt64) (snapshot : Option UInt64) : Option Demand :=
  if bytes > limit then none else
  let saved := min ((snapshot.getD 0).toNat) bytes.toNat
  some ⟨limit,bytes.toNat,saved,!(snapshot.isSome && decide (saved = bytes.toNat))⟩

theorem allowed {limit bytes snapshot d} (ok : request limit bytes snapshot = some d) :
    d.limit = limit ∧ d.bytes = bytes.toNat ∧ d.bytes ≤ limit.toNat ∧
    d.retained = min (snapshot.getD 0).toNat bytes.toNat ∧
    needed d + d.retained = d.bytes ∧
    (d.usePool = false ↔ snapshot.isSome = true ∧ d.retained = d.bytes) := by
  unfold request at ok
  split at ok
  · contradiction
  · next within =>
    have bound : ¬ limit.toNat < bytes.toNat := fun h => within (UInt64.lt_iff_toNat_lt.mpr h)
    cases ok
    simp [needed]
    omega

theorem policy {limit bytes snapshot} :
    request limit bytes snapshot = none ↔ bytes > limit := by
  unfold request
  split <;> simp_all

structure Attempt where
  current : UInt64
  spurious : Bool

inductive Reply where
  | capacity (observed visibleReserved : Nat)
  | granted (previous installed : Nat)
  deriving DecidableEq

def room (d : Demand) (seen : UInt64) :=
  needed d ≤ d.limit.toNat - seen.toNat

instance (d : Demand) (seen : UInt64) : Decidable (room d seen) := by
  unfold room
  infer_instance

/-- A missing CAS outcome is an unfinished execution. The capacity test
precedes the next CAS and requires no further outcome. -/
def loop (d : Demand) (seen : UInt64) : List Attempt → Option Reply
  | [] => if room d seen then none
          else some (.capacity seen.toNat (seen.toNat - d.retained))
  | a :: more =>
    if room d seen then
      if a.current = seen ∧ a.spurious = false then
        some (.granted seen.toNat (seen.toNat + needed d))
      else loop d a.current more
    else some (.capacity seen.toNat (seen.toNat - d.retained))

inductive Retries (d : Demand) : UInt64 → List Attempt → UInt64 → Prop
  | done (seen) : Retries d seen [] seen
  | retry {seen a more last} (fits : room d seen)
      (miss : ¬(a.current = seen ∧ a.spurious = false))
      (tail : Retries d a.current more last) : Retries d seen (a :: more) last

variable {d : Demand} {seen : UInt64} {steps : List Attempt} {n k : Nat}

private theorem advance {pre post last} (seq : Retries d seen pre last) :
    loop d seen (pre ++ post) = loop d last post := by
  induction seq with
  | done => rfl
  | retry fits miss _ ih =>
    rw [List.cons_append,loop]
    simp only [fits,miss,↓reduceIte]
    exact ih

theorem success : loop d seen steps = some (.granted n k) ↔
    ∃ pre a post, steps = pre ++ a :: post ∧ Retries d seen pre a.current ∧
      room d a.current ∧ a.spurious = false ∧ n = a.current.toNat ∧ k = n + needed d := by
  constructor
  · induction steps generalizing seen with
    | nil => simp [loop]
    | cons a steps ih =>
      rw [loop]
      split
      · next fits =>
        split
        · next hit =>
          intro ok
          cases ok
          exact ⟨[],a,steps,rfl,hit.1.symm ▸ Retries.done seen,hit.1.symm ▸ fits,
            hit.2,congrArg UInt64.toNat hit.1.symm,rfl⟩
        · next miss =>
          intro ok
          obtain ⟨pre,x,post,rfl,seq,rest⟩ := ih ok
          exact ⟨a::pre,x,post,rfl,.retry fits miss seq,rest⟩
      · intro h; cases h
  · rintro ⟨pre,a,post,rfl,seq,fits,good,rfl,rfl⟩
    rw [advance seq]
    simp [loop,fits,good]

theorem refusal : loop d seen steps = some (.capacity n k) ↔
    ∃ pre post last, steps = pre ++ post ∧ Retries d seen pre last ∧
      ¬ room d last ∧ n = last.toNat ∧ k = n - d.retained := by
  constructor
  · induction steps generalizing seen with
    | nil =>
      rw [loop]
      split
      · intro h; cases h
      · next stop =>
        intro ok;cases ok
        exact ⟨[],[],seen,rfl,.done _,stop,rfl,rfl⟩
    | cons a steps ih =>
      rw [loop]
      split
      · next fits =>
        split
        · intro h; cases h
        · next miss =>
          intro ok
          obtain ⟨pre,post,last,rfl,seq,rest⟩ := ih ok
          exact ⟨a::pre,post,last,rfl,.retry fits miss seq,rest⟩
      · next stop =>
        intro ok;cases ok
        exact ⟨[],a::steps,seen,rfl,.done _,stop,rfl,rfl⟩
  · rintro ⟨pre,post,last,rfl,seq,stop,rfl,rfl⟩
    rw [advance seq]
    cases post <;> simp [loop,stop]

/-- Even a limit shrink below the outstanding reservations cannot let a
positive acquisition through. A zero-byte CAS may leave the counter above
that limit, but cannot increase it. -/
theorem installed (ok : loop d seen steps = some (.granted n k)) :
    k = n + needed d ∧ k < 2^64 ∧
      (k ≤ d.limit.toNat ∨ (needed d = 0 ∧ k = n)) := by
  obtain ⟨_,a,_,_,_,fits,_,rfl,rfl⟩ := success.mp ok
  have := d.limit.toNat_lt
  have := a.current.toNat_lt
  unfold room at fits
  omega

theorem no_progress (fits : room d seen) (count : Nat) :
    loop d seen (List.replicate count ⟨seen,true⟩) = none := by
  induction count with
  | zero => simp [loop,fits]
  | succ count ih => simp [List.replicate_succ,loop,fits,ih]

/-- The pool CAS already owns the fresh portion. Its only spender then
moves the earlier snapshot from retained credits into the reservation.
Any intervening refunds remain available on the route. -/
def finish (s : State) (d : Demand) :=
  {s with word := s.word - d.retained, live := s.live + d.retained}

theorem spent {control : Nat} {s : State} (valid : Valid control s)
    (active : s.word ≠ closed) (enough : d.retained ≤ s.word) :
    Valid control (finish s d) ∧ (finish s d).word ≠ closed ∧
      (finish s d).word + d.retained = s.word ∧
      (finish s d).reserved = s.reserved := by
  have lt : s.word - d.retained ≠ closed := by unfold Valid at valid;omega
  simp [Valid,held,finish,active,lt] at valid ⊢
  omega

theorem concurrent {limit bytes snapshot control} {s : State}
    (req : request limit bytes (some snapshot) = some d)
    (valid : Valid control s) (active : s.word ≠ closed) (paid : n ≤ s.live)
    (snapshotOk : snapshot.toNat ≤ s.word) :
    Valid control (finish (TransitionRefund.refund s n) d) ∧
    (finish (TransitionRefund.refund s n) d).word =
      s.word - min snapshot.toNat bytes.toNat + n := by
  have taken : d.retained = min snapshot.toNat bytes.toNat := (allowed req).2.2.2.1
  have added : (TransitionRefund.refund s n).word = s.word + n := by
    by_cases z : n = 0 <;> simp [TransitionRefund.refund,z,active]
  have fits := TransitionRefund.room valid active paid
  have ok := (TransitionRefund.refunded valid paid).1
  refine ⟨(spent ok (by omega) (by omega)).1,?_⟩
  rw [finish,added,taken]
  dsimp only
  omega

/-- The fast path does not touch the pool counter. On the slow path,
the linearization point is the successful weak compare-and-exchange. -/
def grant (d : Demand) (observed : UInt64) (outcomes : List Attempt)
    (s : State) (after : Nat) : Prop :=
  if d.usePool then loop d observed outcomes = some (.granted s.reserved after)
  else after = s.reserved

def acquire (s : State) (d : Demand) (after : Nat) : State :=
  finish {s with reserved := after, live := s.live + needed d} d

/-- For an active attempt the reservation owns the full request. Only
the shortfall increases the pool count. Credits returned since the
snapshot remain in the account, even if the limit has shrunk. -/
theorem reservation {limit bytes snapshot control after} {s : State}
    (req : request limit bytes (some snapshot) = some d)
    (ok : grant d seen steps s after) (valid : Valid control s)
    (active : s.word ≠ closed) (loaded : snapshot.toNat ≤ s.word) :
    Valid control (acquire s d after) ∧ (acquire s d after).word ≠ closed ∧
      (acquire s d after).live = s.live + bytes.toNat ∧
      (acquire s d after).word + min snapshot.toNat bytes.toNat = s.word ∧
      after = s.reserved + needed d ∧
      (after ≤ limit.toNat ∨ (after = s.reserved ∧ d.retained = bytes.toNat)) := by
  obtain ⟨cap,size,_,saved,total,fast⟩ := allowed req
  have enough : d.retained ≤ s.word := by
    rw [saved]
    exact Nat.le_trans (Nat.min_le_left snapshot.toNat bytes.toNat) loaded
  have policy : after = s.reserved + needed d ∧ after ≤ closed ∧
      (after ≤ limit.toNat ∨ (after = s.reserved ∧ d.retained = bytes.toNat)) := by
    unfold grant at ok
    split at ok
    · obtain ⟨inc,bound,le⟩ := installed ok
      rw [cap] at le
      unfold closed
      omega
    · next off =>
      have full := (fast.mp (Bool.eq_false_iff.mpr off)).2
      have upper := valid.2.2.1
      omega
  have entry : Valid control {s with reserved := after, live := s.live + needed d} := by
    simp only [Valid,held,active,↓reduceIte] at valid ⊢
    omega
  obtain ⟨out,open_,balance,_⟩ := spent (d := d) entry active enough
  refine ⟨out,open_,?_,?_,policy.1,policy.2.2⟩
  · simp only [acquire,finish]
    omega
  · rw [saved] at balance
    exact balance

/-- Rust installs the fresh portion before debiting the retained word.
A refund of older charges in this interval commutes with the debit. -/
theorem between {limit bytes snapshot control after} {s : State}
    (req : request limit bytes (some snapshot) = some d)
    (ok : grant d seen steps s after) (valid : Valid control s)
    (active : s.word ≠ closed) (loaded : snapshot.toNat ≤ s.word) (own : n ≤ s.live) :
    finish (TransitionRefund.refund
      {s with reserved := after, live := s.live + needed d} n) d =
      TransitionRefund.refund (acquire s d after) n ∧
    Valid control (TransitionRefund.refund (acquire s d after) n) := by
  obtain ⟨entry,open_,size,balance,_⟩ := reservation req ok valid active loaded
  refine ⟨?_,(TransitionRefund.refunded entry (by omega)).1⟩
  have enough : d.retained ≤ s.word := by
    rw [(allowed req).2.2.2.1]
    exact Nat.le_trans (Nat.min_le_left snapshot.toNat bytes.toNat) loaded
  change s.word - d.retained ≠ closed at open_
  by_cases zero : n = 0
  · simp [TransitionRefund.refund,zero,acquire]
  · simp only [TransitionRefund.refund,acquire,finish,zero,active,open_,↓reduceIte,
      State.mk.injEq]
    refine ⟨?_,trivial,?_,trivial,trivial⟩ <;> omega

open TransitionStorage (Ticket Event returned store new Fits dropStore drainRest nesting)
open TransitionWire (Transition)
open TransitionRefund (Action claims run swaps release drops)

/-- Keep every field of a ticket until the atomic counter update. -/
def tickets (refunds : Bool) : List Event → List Ticket
  | [] => []
  | .release t :: es => if refunds then tickets true es else t :: tickets false es
  | .refund t :: es => if refunds then t :: tickets true es else tickets false es

private theorem append_tickets (b : Bool) (xs ys : List Event) :
    tickets b (xs ++ ys) = tickets b xs ++ tickets b ys := by
  induction xs with
  | nil => rfl
  | cons e es ih => cases e <;> cases b <;> simp [tickets,ih]

private theorem paired (xs : List Ticket) :
    tickets false (xs.map Event.release) = xs ∧ tickets true (xs.map Event.release) = [] ∧
    tickets false (xs.map Event.refund) = [] ∧ tickets true (xs.map Event.refund) = xs := by
  induction xs with
  | nil => exact ⟨rfl,rfl,rfl,rfl⟩
  | cons t xs ih => simp [tickets,ih]

private theorem drained (pool i : Nat) (xs : List Transition) :
    tickets false (drainRest pool i xs) = tickets true (drainRest pool i xs) := by
  induction xs generalizing i with
  | nil => rfl
  | cons x xs ih =>
    change _ :: _ :: _ :: tickets false (drainRest pool (i+1) xs) =
      _ :: _ :: _ :: tickets true (drainRest pool (i+1) xs)
    rw [ih]

def cleanupLog (pool : Nat) (xs ys : List Transition) :=
  drainRest pool xs.length ys ++ dropStore (store pool (xs ++ ys).length xs)

/-- At any cut in the drain, the released owners and refunded charges
match individually, including the pool, slot, byte count and alignment. -/
theorem custody (pool : Nat) (xs ys : List Transition) :
    (tickets false (cleanupLog pool xs ys)).Perm (tickets true (cleanupLog pool xs ys)) := by
  rw [cleanupLog,append_tickets,append_tickets,drained]
  apply List.Perm.append_left
  rw [TransitionStorage.order]
  obtain ⟨a,b,c,d⟩ := paired (store pool (xs ++ ys).length xs).ledger
  simp only [append_tickets,a,b,c,d,TransitionStorage.close,tickets,↓reduceIte,
    Bool.false_eq_true,List.nil_append,List.cons_append]
  exact List.perm_middle

private theorem totals {xs ys : List Nat} (order : xs.Perm ys) : xs.sum = ys.sum := by
  induction order with
  | nil => rfl
  | cons x _ ih => rw [List.sum_cons,List.sum_cons,ih]
  | swap a b xs => simp only [List.sum_cons]; omega
  | trans _ _ ih₁ ih₂ => exact ih₁.trans ih₂

theorem amounts (es : List Event) :
    (tickets true es).map Ticket.bytes = claims es := by
  induction es with
  | nil => rfl
  | cons e es ih => cases e <;> simp [tickets,claims,ih]

/-- Other parts of the reservation and earlier owners may still be
live. Include their actual drops along with the unspent portion and
the buffer refunds. The payout need not be immediate. -/
def Retired (control : Nat) (u : State) :=
  u.word = closed ∧ u.live = 0 ∧ u.reserved = control + u.other + u.pending ∧
    (release u u.pending).reserved = control + u.other

variable {limit bytes snapshot : UInt64} {control after : Nat} {s u : State}
  {as : List Action} {outside : List Nat} {pool credits : Nat} {v g : Bool}

private theorem retire_all {later : List Nat} {es : List Event}
    (req : request limit bytes (some snapshot) = some d)
    (ok : grant d seen steps s after) (valid : Valid control s)
    (active : s.word ≠ closed) (loaded : snapshot.toNat ≤ s.word)
    (live : s.live + bytes.toNat = outside.sum + (later.sum + returned es))
    (order : (drops as).Perm (outside ++ (later ++ (tickets true es).map Ticket.bytes)))
    (once : (as.map swaps).sum = 1) (done : run (acquire s d after) as = some u) :
    Retired control u := by
  obtain ⟨h,on_,size,_⟩ := reservation req ok valid active loaded
  apply TransitionRefund.settled h on_ done _ once
  rw [TransitionRefund.drops_sum,totals order,List.sum_append,List.sum_append,amounts,
    TransitionRefund.claims_sum,size,live]

/-- The same conservation law covers no pushes, any intermediate cut
and a complete store. The constructor receives the residual credits
after the earlier rows and auxiliary allocations have been funded.
Later allocations such as the pairs buffer may split the remainder. -/
theorem cleanup {xs ys : List Transition} {later : List Nat}
    (req : request limit bytes (some snapshot) = some d)
    (ok : grant d seen steps s after) (valid : Valid control s)
    (active : s.word ≠ closed) (loaded : snapshot.toNat ≤ s.word)
    (fit : Fits (xs ++ ys).length credits v g)
    (live : s.live + bytes.toNat = outside.sum + (credits + nesting (xs ++ ys)))
    (residual : later.sum = credits - 224 * (xs ++ ys).length)
    (order : (drops as).Perm (outside ++ (later ++
      (tickets true (cleanupLog pool xs ys)).map Ticket.bytes)))
    (once : (as.map swaps).sum = 1) (done : run (acquire s d after) as = some u) :
    Retired control u := by
  apply retire_all req ok valid active loaded _ order once done
  rw [residual,cleanupLog,(TransitionStorage.cleanup pool xs ys fit).2.2.2,live]

theorem failure {count left reason es}
    (req : request limit bytes (some snapshot) = some d)
    (ok : grant d seen steps s after) (valid : Valid control s)
    (active : s.word ≠ closed) (loaded : snapshot.toNat ≤ s.word)
    (failed : new pool count credits v g = .failed reason left es)
    (live : s.live + bytes.toNat = outside.sum + credits)
    (order : (drops as).Perm (outside ++ left :: (tickets true es).map Ticket.bytes))
    (once : (as.map swaps).sum = 1) (done : run (acquire s d after) as = some u) :
    Retired control u := by
  apply retire_all (later := [left]) req ok valid active loaded _ order once done
  rw [List.sum_cons,List.sum_nil,Nat.add_zero,(TransitionStorage.failure failed).1,live]

end Fastpq.Security.TransitionAcquire
