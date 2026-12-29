import FastpqFundedStatement

/-! Counter writes in FundedPaths::allocate on a 64-bit target.
A checked addition runs before each limit check. A failed limit check
keeps that write. Overflow skips the write. An interval search needs
one charge, plus one for first() on wrap. The probe window is checked
before the two neighbour lookups. Only a completed call inserts a key.

The model uses the logical intervals and an already reserved arena.
TODO: refine the predecessor and successor operations, neighbours and
physical writes to the linked AVL and ChargedBuffer implementation. -/
namespace Fastpq.Security.FundedCharge
open NoritoProof (Bytes)
open FundedIntervals (Table Valid candidate distance place empty)
open FundedDictionary (ordered)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

inductive Cause where
  | overflow | limit | full | window
  deriving DecidableEq, Repr

structure Halt where
  cause : Cause
  steps : Nat
  deriving DecidableEq, Repr

/-- The assignment to *steps occurs only after checked_add succeeds. -/
def bill (cap : Nat) : Nat → Nat → Except Halt Nat
  | 0, s => .ok s
  | n+1, s =>
    if 2^64 ≤ s+1 then .error ⟨.overflow,s⟩
    else if cap < s+1 then .error ⟨.limit,s+1⟩
    else bill cap n (s+1)

def exhausted (cap : Nat) : Halt :=
  if cap+1 < 2^64 then ⟨.limit,cap+1⟩ else ⟨.overflow,2^64-1⟩

theorem billed (cap cost s : Nat) (live : s ≤ cap) (fit : s < 2^64) :
    bill cap cost s =
      if s+cost ≤ cap ∧ s+cost < 2^64 then .ok (s+cost) else .error (exhausted cap) := by
  induction cost generalizing s with
  | zero => simp [bill,live,fit]
  | succ n ih =>
    rw [bill]
    split
    · unfold exhausted
      split
      · omega
      split
      · omega
      rw [show s = 2^64-1 by omega]
    split
    · unfold exhausted
      split
      · omega
      split
      · rw [show s = cap by omega]
      omega
    rw [ih _ (by omega) (by omega),show s+1+n = s+(n+1) by omega]

theorem split_bill (cap a b s : Nat) :
    (bill cap a s).bind (bill cap b) = bill cap (a+b) s := by
  induction a generalizing s with
  | zero => simp [bill,Except.bind]
  | succ n ih =>
    rw [Nat.succ_add,bill,bill]
    split
    · rfl
    split
    · rfl
    exact ih _

/-- For any valid prefix, the final arena guard cannot refuse a new
interval. The caller removes zero, one or two live neighbours. -/
theorem room {live removed used count : Nat} (valid : removed ≤ live)
    (bound : live ≤ used) (fresh : used < count) (width : count < 2^64) :
    live - removed + 1 ≤ count ∧ live - removed + 1 < 2^64 ∧
    live - removed + 1 ≤ used + 1 ∧ live - removed + removed = live := by
  omega

/-- First choose the search charge, then apply the probe-window test,
then charge both adjacent lookups. The candidate is a pure projection. -/
def attempt (t : Table) (k : Bytes) (b : UInt32) (count cap : Nat) : Except Halt Table :=
  if (t.path k).isSome then .ok t else
    match candidate t b.toNat with
    | none => (bill cap 2 t.steps).bind fun s => .error ⟨.full,s⟩
    | some (p,n) =>
      (bill cap (n-2) t.steps).bind fun s =>
        if distance b.toNat p < count then
          (bill cap 2 s).bind fun z => .ok {FundedIntervals.insert t k p n with steps := z}
        else .error ⟨.window,s⟩

private theorem join {α : Type} (x : Except Halt Nat) (f : Nat → Except Halt Nat)
    (g : Nat → Except Halt α) : (x.bind f).bind g = x.bind (fun y => (f y).bind g) := by
  cases x <;> rfl

theorem within {t : Table} {k : Bytes} {b : UInt32} {count cap p n} (ok : Valid t)
    (fresh : t.path k = none) (chosen : candidate t b.toNat = some (p,n))
    (window : distance b.toNat p < count) (live : t.steps ≤ cap) (fit : t.steps < 2^64) :
    attempt t k b count cap =
      if t.steps+n ≤ cap ∧ t.steps+n < 2^64 then .ok (FundedIntervals.insert t k p n)
      else .error (exhausted cap) := by
  have charge := (FundedIntervals.first_free ok (Nat.le_of_lt_succ b.toNat_lt) chosen).2.2.1
  simp only [attempt,fresh,Option.isSome_none,Bool.false_eq_true,↓reduceIte,chosen,window]
  rw [← join, split_bill, show n-2+2 = n by omega,billed _ _ _ live fit]
  split <;> rfl

/-- The check that returns a limit error has already written cap + 1.
At the usize ceiling the failing checked addition writes nothing. -/
theorem refused {t : Table} {k : Bytes} {b : UInt32} {count cap p n e} (ok : Valid t)
    (fresh : t.path k = none) (chosen : candidate t b.toNat = some (p,n))
    (window : distance b.toNat p < count) (live : t.steps ≤ cap) (fit : t.steps < 2^64)
    (failure : attempt t k b count cap = .error e) :
    ((cap+1 < 2^64 ∧ e = ⟨.limit,cap+1⟩ ∧ cap < t.steps+n) ∨
     (2^64 ≤ cap+1 ∧ e = ⟨.overflow,2^64-1⟩ ∧ 2^64 ≤ t.steps+n)) ∧
    t.steps ≤ e.steps ∧ e.steps ≤ t.steps+n := by
  rw [within ok fresh chosen window live fit] at failure
  split at failure
  · contradiction
  cases failure
  unfold exhausted
  split
  · exact ⟨.inl ⟨by omega,rfl,by omega⟩,by dsimp; omega,by dsimp; omega⟩
  · exact ⟨.inr ⟨by omega,rfl,by omega⟩,by dsimp; omega,by dsimp; omega⟩

theorem outside {t : Table} {k : Bytes} {b : UInt32} {count cap p n} (fresh : t.path k = none)
    (chosen : candidate t b.toNat = some (p,n))
    (window : count ≤ distance b.toNat p) (live : t.steps ≤ cap) (fit : t.steps < 2^64) :
    attempt t k b count cap =
      if t.steps+(n-2) ≤ cap ∧ t.steps+(n-2) < 2^64
      then .error ⟨.window,t.steps+(n-2)⟩ else .error (exhausted cap) := by
  simp only [attempt,fresh,Option.isSome_none,Bool.false_eq_true,↓reduceIte,chosen,
    Nat.not_lt.mpr window,billed _ _ _ live fit]
  split <;> rfl

theorem full {t : Table} {k : Bytes} {b : UInt32} {count cap} (fresh : t.path k = none)
    (taken : candidate t b.toNat = none) (live : t.steps ≤ cap) (fit : t.steps < 2^64) :
    attempt t k b count cap =
      if t.steps+2 ≤ cap ∧ t.steps+2 < 2^64 then .error ⟨.full,t.steps+2⟩
      else .error (exhausted cap) := by
  simp only [attempt,fresh,Option.isSome_none,Bool.false_eq_true,↓reduceIte,taken,billed _ _ _ live fit]
  split <;> rfl

theorem decision {t : Table} (ok : Valid t) (k : Bytes) (b : UInt32) (count cap : Nat)
    (live : t.steps ≤ cap) (fit : t.steps < 2^64) :
    (attempt t k b count cap).toOption = place t k b count cap := by
  cases old : t.path k with
  | some _ => simp [attempt,place,old,Except.toOption]
  | none =>
    cases h : candidate t b.toNat with
    | none =>
      rw [full old h live fit]
      simp only [place,old,Option.isSome_none,Bool.false_eq_true,↓reduceIte,h,Option.bind_none]
      split <;> rfl
    | some pair =>
      obtain ⟨p,n⟩ := pair
      by_cases valid : distance b.toNat p < count
      · rw [within ok old h valid live fit]
        simp only [place,old,Option.isSome_none,Bool.false_eq_true,↓reduceIte,h,
          Option.bind_some,valid,true_and]
        split <;> rfl
      · rw [outside old h (Nat.le_of_not_gt valid) live fit]
        simp only [place,old,Option.isSome_none,Bool.false_eq_true,↓reduceIte,h,
          Option.bind_some,valid,false_and]
        split <;> rfl


private theorem remaining {t out : Table} {k b count cap}
    (live : t.steps ≤ cap) (fit : t.steps < 2^64) (pass : place t k b count cap = some out) :
    out.steps ≤ cap ∧ out.steps < 2^64 := by
  simp only [place] at pass
  split at pass
  · cases pass
    exact ⟨live,fit⟩
  obtain ⟨⟨p,n⟩,_,rest⟩ := Option.bind_eq_some_iff.mp pass
  split at rest
  · rename_i paid
    cases rest
    exact paid.2
  contradiction

/-- The interval store commits only at insertion. A refusal retains the
completed prefix and the final value written to the separate counter. -/
structure Refusal where
  committed : Table
  halt : Halt

def run (count cap : Nat) (t : Table) : List Bytes → Except Refusal Table
  | [] => .ok t
  | k :: ks =>
    match attempt t k (FundedLeaf.base k) count cap with
    | .error e => .error ⟨t,e⟩
    | .ok u => run count cap u ks

theorem scan (count cap : Nat) (rows : List Bytes) {t : Table} (ok : Valid t)
    (live : t.steps ≤ cap) (fit : t.steps < 2^64) :
    (run count cap t rows).toOption = FundedDictionary.scan count cap t rows := by
  induction rows generalizing t with
  | nil => rfl
  | cons k ks ih =>
    rw [run,FundedDictionary.scan,← decision ok _ _ _ _ live fit]
    cases h : attempt t k (FundedLeaf.base k) count cap with
    | error _ => rfl
    | ok u =>
      have pass := decision ok k (FundedLeaf.base k) count cap live fit
      rw [h] at pass
      have rest := remaining live fit pass.symm
      exact ih (FundedIntervals.placed ok pass.symm).1 rest.1 rest.2

theorem stopped {count cap t rows r} (ok : Valid t) (live : t.steps ≤ cap)
    (fit : t.steps < 2^64) (refuse : run count cap t rows = .error r) :
    ∃ pre k post, rows = pre ++ k :: post ∧
      FundedDictionary.scan count cap t pre = some r.committed ∧
      Valid r.committed ∧ r.committed.steps ≤ cap ∧ r.committed.steps < 2^64 ∧
      attempt r.committed k (FundedLeaf.base k) count cap = .error r.halt := by
  induction rows generalizing t with
  | nil => contradiction
  | cons k ks ih =>
    rw [run] at refuse
    cases step : attempt t k (FundedLeaf.base k) count cap with
    | error e =>
      rw [step] at refuse
      cases refuse
      exact ⟨[],k,ks,rfl,rfl,ok,live,fit,step⟩
    | ok u =>
      rw [step] at refuse
      have pass := decision ok k (FundedLeaf.base k) count cap live fit
      rw [step] at pass
      have next : place t k (FundedLeaf.base k) count cap = some u := pass.symm
      have rest := remaining live fit next
      obtain ⟨pre,x,post,rfl,h,done⟩ := ih (FundedIntervals.placed ok next).1 rest.1 rest.2 refuse
      exact ⟨k::pre,x,post,rfl,by rw [FundedDictionary.scan,next]; exact h,done⟩

def build (rows : List Bytes) (maxKeys cap : Nat) :=
  let keys := ordered rows
  if keys.length ≤ maxKeys then (run keys.length cap empty keys).toOption else none

theorem build_eq (rows : List Bytes) (maxKeys cap : Nat) :
    build rows maxKeys cap = FundedDictionary.build rows maxKeys cap := by
  simp only [build,FundedDictionary.build,scan _ _ _ FundedIntervals.initial (Nat.zero_le _) (by decide)]

/-- Witness the completed ordered scan, with each charge in sequence,
for the very table used by the submitted transfer. -/
theorem prepared {c x o} (ok : FundedStatement.prepare c x = some o) :
    let keys := ordered (FundedStatement.keys c x)
    keys.length ≤ c.maxKeys ∧ run keys.length c.maxSteps empty keys = .ok o.table := by
  have pass := (FundedStatement.ready ok).assigned
  rw [← build_eq] at pass
  dsimp only [build] at pass
  split at pass
  · rename_i bound
    refine ⟨bound,?_⟩
    cases h : run _ _ _ _ with
    | ok result => rw [h] at pass; cases pass; rfl
    | error e => rw [h] at pass; contradiction
  contradiction

end Fastpq.Security.FundedCharge
