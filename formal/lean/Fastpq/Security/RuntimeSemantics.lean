import Fastpq.Security.RuntimeStore

/-! One shared Norito budget word under contention. Rust 1.99.1
core/src/sync/atomic.rs:3474–3488 implements try_update as a relaxed
load followed by weak compare-exchanges. A failed exchange supplies
the next observed value. The schedule orders observations of this
word only. A zero charge or a refusal takes effect at its deciding
read, even if the caller processes the result later. A successful
positive charge takes effect at the write. The counter has a fixed
ceiling and no external reset during the history. -/

-- Rust: crates/norito/src/core.rs::struct DecodeBudgetCounters {
-- Rust: crates/norito/src/core.rs::fn charge_atomic_budget(
-- Rust: crates/norito/src/core.rs::fn uncharged_refusal(
-- Rust: crates/norito/src/core.rs::fn enforce_decode_sequence_length(
-- Rust: crates/norito/src/core.rs::fn reserve_allocation_in(

namespace Fastpq.Security.Runtime.Atomic
open NoritoScope

/-- The Boolean is the Result tag. The payload is the reported total,
including the attempted charge on a refusal. -/
abbrev Reply := Bool × Nat

/-- The closure uses checked addition. Both Result branches map the
previous value with saturating addition. A zero charge skips the CAS. -/
def trial (u n cap : UInt64) : UInt64 × Reply :=
  if n = 0 then (u,decide (u ≤ cap),u.toNat)
  else
    let next := u+n
    let attempted := if next < u then (0xffffffffffffffff : UInt64) else next
    if next < u ∨ cap < next then (u,false,attempted.toNat)
    else (next,true,attempted.toNat)

/-- Reference transition in unbounded arithmetic. -/
def spec (u : Nat) (n cap : UInt64) : Nat × Reply :=
  let total := u + n.toNat
  if total ≤ cap.toNat then (total,true,total)
  else (u,false,min (2^64-1) total)

private theorem addWord (u n : UInt64) :
    (u+n).toNat = if u.toNat+n.toNat < 2^64 then u.toNat+n.toNat
      else u.toNat+n.toNat - 2^64 := by
  rw [UInt64.toNat_add]
  split
  · rw [Nat.mod_eq_of_lt ‹_›]
  · have := u.toNat_lt
    have := n.toNat_lt
    rw [Nat.mod_eq_sub_mod (by omega), Nat.mod_eq_of_lt (by omega)]

theorem trial_exact (u n cap : UInt64) :
    ((trial u n cap).1.toNat,(trial u n cap).2) = spec u.toNat n cap := by
  have hu := u.toNat_lt
  have hn := n.toNat_lt
  have hc := cap.toNat_lt
  by_cases z : n = 0
  · subst n
    simp only [trial,spec,if_true,UInt64.le_iff_toNat_le,UInt64.toNat_zero,Nat.add_zero]
    split
    · simp [*]
    · simp [*,Nat.min_eq_right (by omega : u.toNat ≤ 2^64-1)]
  · simp only [trial,spec,if_neg z,UInt64.lt_iff_toNat_lt,addWord]
    split
    · next small =>
      rw [if_neg (by omega : ¬ u.toNat + n.toNat < u.toNat)]
      split
      · rw [if_neg (by omega : ¬ u.toNat + n.toNat ≤ cap.toNat)]
        simp only [addWord,if_pos small,Nat.min_eq_right (by omega : u.toNat + n.toNat ≤ 2^64-1)]
      · rw [if_pos (by omega : u.toNat + n.toNat ≤ cap.toNat)]
        simp only [addWord,if_pos small]
    · rw [if_pos (by omega : u.toNat + n.toNat - 2^64 < u.toNat),
        if_neg (by omega : ¬ u.toNat+n.toNat ≤ cap.toNat)]
      rw [if_pos (Or.inl (by omega : u.toNat+n.toNat-2^64 < u.toNat))]
      simp [Nat.min_eq_left (by omega : 2^64-1 ≤ u.toNat + n.toNat)]

/-- The single-word primitive used by Runtime.reserve observes the same
success and residual usage as the atomic operation. -/
theorem meter (m : Meter) (n : UInt64) :
    (charge m n.toNat).map (fun a => a.used.toNat) =
      if (trial m.used n m.limit).2.1 then some (trial m.used n m.limit).1.toNat
      else none := by
  rw [charge_exact, atomic_exact _ _ _ m.limit.toNat_lt]
  have eq := trial_exact m.used n m.limit
  have eq₁ := congrArg Prod.fst eq
  have eq₂ := congrArg Prod.snd eq
  dsimp only at eq₁ eq₂
  rw [eq₁,eq₂]
  unfold spec
  dsimp
  split <;> rfl

structure Ticket where
  amount : UInt64
  seen : UInt64

structure Machine where
  used : UInt64
  pending : Nat → Option Ticket

def idle (u : UInt64) : Machine := ⟨u,fun _ => none⟩

def Machine.set (s : Machine) (i : Nat) (t : Option Ticket) : Machine :=
  { s with pending := fun j => if i = j then t else s.pending j }

structure Entry where
  worker : Nat
  amount : UInt64
  reply : Reply

inductive Action where
  | beginCharge (worker : Nat) (amount : UInt64)
  | weakCas (worker : Nat) (spurious : Bool)

abbrev Transition := Machine × Option Entry

/-- The same check follows a fresh load and an unsuccessful weak CAS.
Only an admissible positive request leaves an exchange outstanding. -/
def observe (cap : UInt64) (s : Machine) (i : Nat) (n : UInt64) : Transition :=
  let r := trial s.used n cap
  if n = 0 ∨ r.2.1 = false then
    (s.set i none,some ⟨i,n,r.2⟩)
  else (s.set i (some ⟨n,s.used⟩),none)

/-- Invalid schedules (duplicate begin or exchange without a ticket)
have no step. A spurious failure can occur even at the expected word. -/
def step (cap : UInt64) (s : Machine) : Action → Option Transition
  | .beginCharge i n =>
    match s.pending i with
    | some _ => none
    | none => some (observe cap s i n)
  | .weakCas i spurious => do
    let t ← s.pending i
    let r := trial t.seen t.amount cap
    if t.amount = 0 ∨ r.2.1 = false then none
    else if spurious ∨ t.seen ≠ s.used then
      some (observe cap s i t.amount)
    else
      some ({s.set i none with used := r.1},some ⟨i,t.amount,r.2⟩)

/-- Internal observations are invisible. An emitted Result carries the
exact total computed by the sequential specification. -/
def Linear (cap : UInt64) (s : Machine) (out : Transition) : Prop :=
  match out.2 with
  | none => out.1.used = s.used
  | some e => spec s.used.toNat e.amount cap = (out.1.used.toNat,e.reply)

theorem observe_exact (cap : UInt64) (s : Machine) (i : Nat) (n : UInt64) :
    Linear cap s (observe cap s i n) := by
  unfold observe
  dsimp
  split
  · next done =>
    change spec s.used.toNat n cap = (s.used.toNat,(trial s.used n cap).2)
    rw [← trial_exact]
    rcases done with z|refused
    · subst n; rfl
    · have h := trial_exact s.used n cap
      unfold spec at h
      dsimp only at h
      split at h
      · have := congrArg (fun r : Nat × Reply => r.2.1) h
        simp [refused] at this
      · rw [h]
        exact congrArg (fun r : Reply => (s.used.toNat,r)) (congrArg Prod.snd h).symm
  · rfl

theorem step_exact (cap : UInt64) (s : Machine) (a : Action) {out : Transition}
    (h : step cap s a = some out) : Linear cap s out := by
  cases a with
  | beginCharge i n =>
    rw [step] at h
    split at h
    · contradiction
    · cases h
      exact observe_exact _ _ _ _
  | weakCas i spurious =>
    simp only [step,bind,Option.bind_eq_some_iff] at h
    obtain ⟨t,_,h⟩ := h
    split at h
    · contradiction
    split at h
    · cases h; exact observe_exact _ _ _ _
    · next win =>
      have same := (not_or.mp win).2
      have eq := Classical.byContradiction same
      cases h
      change spec s.used.toNat t.amount cap =
        ((trial t.seen t.amount cap).1.toNat,(trial t.seen t.amount cap).2)
      rw [eq,trial_exact]

def run (cap : UInt64) (s : Machine) : List Action → Option (Machine × List Entry)
  | [] => some (s,[])
  | a::as => do
    let first ← step cap s a
    let rest ← run cap first.1 as
    return (rest.1,first.2.toList ++ rest.2)

/-- The sequential checker receives no tickets, observation values or
retry counts. It recomputes each payload from the emitted call order. -/
def replay (cap : UInt64) (u : Nat) : List Entry → Option Nat
  | [] => some u
  | e::es =>
    let r := spec u e.amount cap
    if r.2 = e.reply then replay cap r.1 es else none

theorem run_exact (cap : UInt64) (s : Machine) (as : List Action)
    {t : Machine} {log : List Entry} (h : run cap s as = some (t,log)) :
    replay cap s.used.toNat log = some t.used.toNat := by
  induction as generalizing s log with
  | nil => simp [run] at h; obtain ⟨rfl,rfl⟩ := h; rfl
  | cons a as ih =>
    simp only [run,bind,Option.bind_eq_some_iff,pure] at h
    obtain ⟨⟨x,ev⟩,hx,⟨y,es⟩,hy,h⟩ := h
    have linear := step_exact cap s a hx
    cases h
    have tail := ih x hy
    cases ev with
    | none =>
      change x.used = s.used at linear
      rw [linear] at tail
      exact tail
    | some e =>
      change spec s.used.toNat e.amount cap = (x.used.toNat,e.reply) at linear
      change replay cap s.used.toNat (e::es) = _
      rw [replay,linear]
      simp only [if_true]
      exact tail

def paidTotal : List Entry → Nat
  | [] => 0
  | e::es => (if e.reply.1 then e.amount.toNat else 0) + paidTotal es

theorem replay_bounds (cap : UInt64) (u : Nat) (es : List Entry)
    {v : Nat} (valid : u ≤ cap.toNat) (h : replay cap u es = some v) :
    v = u + paidTotal es ∧ v ≤ cap.toNat := by
  induction es generalizing u with
  | nil =>
    simp [replay] at h
    simp [paidTotal,← h,valid]
  | cons e es ih =>
    simp only [replay,spec] at h
    split at h
    · next yes =>
      dsimp only at h
      split at h
      · next payload =>
        obtain ⟨eq,le⟩ := ih _ yes h
        rw [paidTotal,← payload,eq]
        exact ⟨Nat.add_assoc _ _ _,by omega⟩
      · contradiction
    · dsimp only at h
      split at h
      · next payload =>
        rw [paidTotal,← payload]
        simpa using ih _ valid h
      · contradiction

theorem bounded (cap u : UInt64) (valid : u ≤ cap) (as : List Action)
    {t : Machine} {log : List Entry} (h : run cap (idle u) as = some (t,log)) :
    t.used.toNat = u.toNat + paidTotal log ∧ t.used ≤ cap := by
  rw [UInt64.le_iff_toNat_le] at valid ⊢
  exact replay_bounds cap u.toNat log valid (run_exact _ _ _ h)

/-- Per-worker accounting also tracks refused calls and requests of
amount zero. Each worker may issue a new call after its prior result. -/
def waiting (i : Nat) (s : Machine) : List UInt64 :=
  match s.pending i with
  | none => []
  | some t => [t.amount]

def starts (i : Nat) : Action → List UInt64
  | .beginCharge j n => if i = j then [n] else []
  | .weakCas _ _ => []

def ends (i : Nat) (e : Entry) : List UInt64 :=
  if i = e.worker then [e.amount] else []

private theorem observed (cap : UInt64) (s : Machine) (j : Nat) (n : UInt64) (i : Nat) :
    (observe cap s j n).2.toList.flatMap (ends i) ++ waiting i (observe cap s j n).1 =
      if i = j then [n] else waiting i s := by
  unfold observe
  dsimp only
  by_cases same : i = j
  · subst i
    split <;> simp [waiting,Machine.set,ends]
  · split <;> simp [waiting,Machine.set,ends,same,Ne.symm same]

theorem step_attribution (cap : UInt64) (s : Machine) (a : Action)
    {out : Transition} (h : step cap s a = some out) (i : Nat) :
    waiting i s ++ starts i a = out.2.toList.flatMap (ends i) ++ waiting i out.1 := by
  cases a with
  | beginCharge j n =>
    rw [step] at h
    split at h
    · contradiction
    · next free =>
      cases h
      rw [observed]
      by_cases same : i = j
      · subst i; simp [waiting,free,starts]
      · simp [starts,same]
  | weakCas j spur =>
    simp only [step,bind,Option.bind_eq_some_iff] at h
    obtain ⟨t,ht,h⟩ := h
    split at h
    · contradiction
    split at h
    · cases h
      rw [observed]
      by_cases same : i = j
      · subst i; simp [waiting,ht,starts]
      · simp [starts,same]
    · cases h
      by_cases same : i = j
      · subst i; simp [waiting,ht,starts,Machine.set,ends]
      · simp [starts,waiting,Machine.set,ends,same,Ne.symm same]

theorem attribution (cap : UInt64) (s : Machine) (as : List Action)
    {t : Machine} {log : List Entry} (h : run cap s as = some (t,log)) (i : Nat) :
    waiting i s ++ as.flatMap (starts i) =
      log.flatMap (ends i) ++ waiting i t := by
  induction as generalizing s log with
  | nil => simp [run] at h; obtain ⟨rfl,rfl⟩ := h; simp
  | cons a as ih =>
    simp only [run,bind,Option.bind_eq_some_iff,pure] at h
    obtain ⟨⟨x,ev⟩,hx,⟨y,es⟩,hy,h⟩ := h
    cases h
    rw [List.flatMap_cons,← List.append_assoc,step_attribution cap s a hx i,
        List.append_assoc]
    have tail := ih x hy
    simp only [tail,List.flatMap_append,List.append_assoc]

def allAccepted (log : List Entry) := log.all fun e => e.reply.1

def requested (log : List Entry) := (log.map (fun e => e.amount.toNat)).sum

theorem replay_admission (cap : UInt64) (u : Nat) (es : List Entry)
    {v : Nat} (valid : u ≤ cap.toNat) (h : replay cap u es = some v) :
    allAccepted es = true ↔ u + requested es ≤ cap.toNat := by
  induction es generalizing u with
  | nil => simp [allAccepted,requested,valid]
  | cons e es ih =>
    simp only [replay,spec] at h
    split at h
    · next yes =>
      dsimp only at h
      split at h
      · next payload =>
        have tail := ih _ yes h
        simp only [allAccepted,List.all_cons,← payload,Bool.true_and,requested,
          List.map_cons,List.sum_cons,← Nat.add_assoc]
        exact tail
      · contradiction
    · next no =>
      dsimp only at h
      split at h
      · next payload =>
        simp only [allAccepted,List.all_cons,← payload,Bool.false_and,requested,
          List.map_cons,List.sum_cons]
        constructor <;> intro <;> first | contradiction | omega
      · contradiction

/-- In any finite prefix, all decided requests fit exactly when their
sum fits. Outstanding tickets are excluded until they take effect. -/
theorem admission (m : Meter) (as : List Action) {t : Machine} {log : List Entry}
    (h : run m.limit (idle m.used) as = some (t,log)) :
    allAccepted log = true ↔ (charge m (requested log)).isSome = true := by
  rw [success,replay_admission m.limit m.used.toNat _ (UInt64.le_iff_toNat_le.mp m.valid)
    (run_exact _ _ _ h),Meter.free]
  have := UInt64.le_iff_toNat_le.mp m.valid
  omega

/-- Both workers initially see 0. Worker 1 has a spurious failure and
then commits 6. Worker 0's stale CAS reads 6 and its next attempted
total is 11. A zero charge reads the unchanged usage. -/
theorem contention :
    let schedule := [Action.beginCharge 0 5,.beginCharge 1 6,.weakCas 1 true,
      .weakCas 1 false,.weakCas 0 false,.beginCharge 2 0]
    (run 10 (idle 0) schedule).map (fun r => (r.1.used,r.2)) =
      some (6,[⟨1,6,true,6⟩,⟨0,5,false,11⟩,⟨2,0,true,6⟩]) := by
  rfl

end Fastpq.Security.Runtime.Atomic
