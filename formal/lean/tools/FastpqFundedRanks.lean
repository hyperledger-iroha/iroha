import FastpqFundedRuns

/-! The count and write loop in `funded_preparation.rs::index_keys`.
A row carries its original position and immutable key. The previous
position retains that key because the loop only writes key_index.
A missing assignment represents the initial usize::MAX marker. On
success each assigned index reads the same key in the allocation pass.
The order need not be sorted to establish this run-by-run property.
TODO: connect the original positions and immutable key reads to the
prepaid slices and the two compiled unstable sorts. -/
namespace Fastpq.Security.FundedRanks
open NoritoProof (Bytes)
open FundedRuns (unique)
set_option maxHeartbeats 900000

structure State where
  count : Nat
  index : Nat → Option Nat
  previous : Option (Nat × Bytes)

def initial : State := ⟨0,fun _ => none,none⟩

def write (s : State) (x : Nat × Bytes) (count : Nat) : State :=
  ⟨count,fun i => if i = x.1 then some (count - 1) else s.index i,some x⟩

def step (limit : Nat) (s : State) (x : Nat × Bytes) : Option State :=
  if s.previous.map Prod.snd = some x.2 then some (write s x s.count)
  else if s.count + 1 ≤ limit then some (write s x (s.count + 1))
  else none

def scan (limit : Nat) (s : State) : List (Nat × Bytes) → Option State
  | [] => some s
  | x :: xs => (step limit s x).bind fun next => scan limit next xs

def run (xs : List (Nat × Bytes)) (limit : Nat) := scan limit initial xs

private def suffix (s : State) (xs : List (Nat × Bytes)) :=
  unique (s.previous.map Prod.snd) (xs.map Prod.snd)

private theorem census (xs : List (Nat × Bytes)) (limit : Nat) (s : State)
    (bound : s.count ≤ limit) :
    let n := s.count + (suffix s xs).length
    (scan limit s xs).isSome = true ↔ n ≤ limit := by
  induction xs generalizing s with
  | nil => simp [scan,suffix,unique,bound]
  | cons x xs ih =>
    by_cases same : s.previous.map Prod.snd = some x.2
    · simpa [scan,step,same,suffix,unique,write] using ih (write s x s.count) bound
    by_cases enough : s.count + 1 ≤ limit
    · have h := ih (write s x (s.count + 1)) enough
      simp only [scan,step,same,enough,↓reduceIte,Option.bind_some,h]
      simp only [suffix,write,List.map_cons,unique,same,↓reduceIte,List.length_cons,Option.map_some]
      omega
    · simp [scan,step,same,enough,suffix,unique]
      omega

private theorem exact_count {xs : List (Nat × Bytes)} {limit s out}
    (pass : scan limit s xs = some out) :
    out.count = s.count + (suffix s xs).length := by
  induction xs generalizing s with
  | nil => cases pass; simp [suffix,unique]
  | cons x xs ih =>
    obtain ⟨next,read,rest⟩ := Option.bind_eq_some_iff.mp pass
    have h := ih rest
    unfold step at read
    split at read
    · rename_i same
      cases read
      simpa [write,suffix,unique,same] using h
    split at read
    · cases read
      rename_i same _
      simp only [write,suffix,List.map_cons,unique,same,↓reduceIte,List.length_cons,Option.map_some] at h ⊢
      omega
    contradiction

theorem succeeds {xs limit} : (run xs limit).isSome = true ↔
    (unique none (xs.map Prod.snd)).length ≤ limit := by
  simpa [initial,suffix,run] using census xs limit initial (Nat.zero_le _)

theorem accepted {xs limit s} (ok : run xs limit = some s) :
    s.count = (unique none (xs.map Prod.snd)).length ∧ s.count ≤ limit := by
  have count : s.count = (unique none (xs.map Prod.snd)).length := by
    simpa [initial,suffix] using exact_count (xs := xs) (s := initial) (limit := limit) ok
  exact ⟨count,count.symm ▸ (succeeds.mp (by rw [ok];rfl))⟩

theorem refused {xs limit} : run xs limit = none ↔
    limit < (unique none (xs.map Prod.snd)).length := by
  rw [← Nat.not_le,← succeeds]
  cases run xs limit <;> simp

private theorem retained {xs : List (Nat × Bytes)} {limit s out i}
    (pass : scan limit s xs = some out) (absent : i ∉ xs.map Prod.fst) :
    out.index i = s.index i := by
  induction xs generalizing s with
  | nil => cases pass; rfl
  | cons x xs ih =>
    obtain ⟨next,read,rest⟩ := Option.bind_eq_some_iff.mp pass
    simp only [List.map_cons,List.mem_cons,not_or] at absent
    rw [ih rest absent.2]
    unfold step at read
    split at read
    · cases read; simp [write,absent.1]
    split at read
    · cases read; simp [write,absent.1]
    contradiction

private theorem history {s next : State} {prior : List Bytes} {limit x}
    (len : prior.length = s.count) (last : prior.getLast? = s.previous.map Prod.snd)
    (ok : step limit s x = some next) (xs : List (Nat × Bytes)) :
    ∃ after : List Bytes, after.length = next.count ∧ after.getLast? = some x.2 ∧
      next.previous = some x ∧ next.index x.1 = some (after.length - 1) ∧
      prior ++ suffix s (x :: xs) = after ++ suffix next xs := by
  unfold step at ok
  split at ok
  · rename_i same
    cases ok
    exact ⟨prior,len,last.trans same,rfl,by simp [write,len],
      by simp [suffix,unique,same,write]⟩
  split at ok
  · cases ok
    rename_i diff _
    exact ⟨prior ++ [x.2],by simp [write,len],List.getLast?_concat,rfl,
      by simp [write,len],by simp [suffix,unique,diff,write]⟩
  contradiction

private theorem written {xs : List (Nat × Bytes)} {prior : List Bytes} {limit s out}
    (len : prior.length = s.count) (last : prior.getLast? = s.previous.map Prod.snd)
    (indices : (xs.map Prod.fst).Nodup) (pass : scan limit s xs = some out) :
    ∀ i k, (i,k) ∈ xs → ∃ j, out.index i = some j ∧
      (prior ++ suffix s xs)[j]? = some k := by
  induction xs generalizing s prior with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨next,read,rest⟩ := Option.bind_eq_some_iff.mp pass
    obtain ⟨after,sized,head,prev,write,append⟩ := history len last read xs
    rw [List.map_cons,List.nodup_cons] at indices
    intro i k hit
    rw [append]
    rcases List.mem_cons.mp hit with eq|tail
    · subst x
      rw [List.getLast?_eq_getElem?] at head
      have bound := (List.getElem?_eq_some_iff.mp head).choose
      exact ⟨_,(retained rest indices.1).trans write,(List.getElem?_append_left bound).trans head⟩
    · exact ih sized (by rw [prev];exact head) indices.2 rest _ _ tail

theorem lookup {xs : List (Nat × Bytes)} {limit s}
    (indices : (xs.map Prod.fst).Nodup) (ok : run xs limit = some s) :
    ∀ i k, (i,k) ∈ xs → ∃ j, s.index i = some j ∧
      (unique none (xs.map Prod.snd))[j]? = some k := by
  simpa [suffix,initial] using
    written (s := initial) (prior := []) (limit := limit) rfl rfl indices ok

theorem complete {xs : List (Nat × Bytes)} {limit : Nat}
    (indices : (xs.map Prod.fst).Nodup)
    (fit : (unique none (xs.map Prod.snd)).length ≤ limit) :
    ∃ s, run xs limit = some s ∧ s.count = (unique none (xs.map Prod.snd)).length ∧
      ∀ i k, (i,k) ∈ xs → ∃ j, s.index i = some j ∧
        (unique none (xs.map Prod.snd))[j]? = some k := by
  obtain ⟨s,pass⟩ := Option.isSome_iff_exists.mp (succeeds.mpr fit)
  exact ⟨s,pass,(accepted pass).1,lookup indices pass⟩

theorem outside {xs limit s i} (ok : run xs limit = some s) (miss : i ∉ xs.map Prod.fst) :
    s.index i = none :=
  retained (s := initial) (limit := limit) ok miss

private theorem length_le (keys : List Bytes) (prev : Option Bytes) :
    (unique prev keys).length ≤ keys.length := by
  induction keys generalizing prev with
  | nil => simp [unique]
  | cons x xs ih =>
    have short := ih (some x)
    rw [unique]
    split <;> simp only [List.length_cons] <;> omega

private theorem empty_count {xs : List (Nat × Bytes)} {s out limit}
    (inv : s.count = 0 → s.previous = none) (ok : scan limit s xs = some out) :
    out.count = 0 → out.previous = none := by
  induction xs generalizing s with
  | nil => cases ok; exact inv
  | cons x xs ih =>
    obtain ⟨next,read,rest⟩ := Option.bind_eq_some_iff.mp ok
    apply ih _ rest
    unfold step at read
    split at read
    · rename_i repeatKey
      cases read
      intro zero
      simp [inv zero] at repeatKey
    split at read
    · cases read; simp [write]
    contradiction

theorem bounded {xs limit s} (ok : run xs limit = some s) : s.count ≤ xs.length := by
  rw [(accepted ok).1]
  simpa using length_le (xs.map Prod.snd) none

/-- `xs` is the prefix already processed. The next checked count fits
the machine word even on a key-limit refusal. Every successful write
subtracts from a positive count and differs from the unassigned marker. -/
theorem arithmetic {xs limit s} (ok : run xs limit = some s)
    (room : xs.length + 1 < 2^64) (x : Nat × Bytes) :
    s.count + 1 < 2^64 ∧ ∀ next, step limit s x = some next →
      0 < next.count ∧ next.count ≤ s.count + 1 ∧
      next.index x.1 = some (next.count - 1) ∧ next.count - 1 < 2^64 - 1 := by
  have bound := bounded ok
  have inv := empty_count (s := initial) (xs := xs) (limit := limit) (fun _ => rfl) ok
  refine ⟨by omega,?_⟩
  intro next read
  unfold step at read
  split at read
  · rename_i repeatKey
    have ne : s.count ≠ 0 := by
      intro zero
      simp [inv zero] at repeatKey
    cases read
    refine ⟨?_,?_,by simp [write],?_⟩ <;> simp only [write]
    all_goals omega
  split at read
  · cases read
    refine ⟨?_,?_,by simp [write],?_⟩ <;> simp only [write]
    all_goals omega
  contradiction

end Fastpq.Security.FundedRanks
