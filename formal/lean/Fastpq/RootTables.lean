import Fastpq.CyclotomicFFT

/-! A cache hit, a concurrent first build, eviction or a poisoned mutex all
return the same table. Entries use the entire domain as their key. -/

-- Rust: crates/fastpq_prover/src/cyclotomic.rs::struct Domain
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::const MAX_CACHED_TABLE_WORDS:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::const MAX_CACHED_WORDS:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn root_powers(domain:
-- Rust: crates/fastpq_prover/src/cyclotomic.rs::fn retain(&mut self, domain:

namespace Fastpq.RootTables
open Fastpq.CyclotomicWord

structure Key where
  bits : Nat
  generator : Word
  deriving DecidableEq

def words (key : Key) := 2^key.bits / 2
def powers (key : Key) := (List.range (words key)).map (roots key.generator)

/-- At the start of each iteration Rust holds the next power and all preceding words. -/
def build (g : Word) : Nat → List Word × Word
  | 0 => ([], 1)
  | n+1 =>
    let (table, root) := build g n
    (table ++ [root], mul root g)

theorem build_correct (g : Word) (n : Nat) :
    build g n = ((List.range n).map (roots g), roots g n) := by
  induction n with
  | zero => rfl
  | succ n ih => simp [build, ih, roots, List.range_succ]

structure Entry where
  key : Key
  table : List Word

abbrev Cache := List Entry

def valid (c : Cache) := ∀ e ∈ c, e.table = powers e.key

def weight (c : Cache) := (c.map (fun e => e.table.length)).sum

/-- Drop oldest entries until the next insertion fits. -/
def evict (needed : Nat) : Cache → Cache
  | [] => []
  | e::es =>
    if weight (e::es) + needed > 4 * 2^17 then evict needed es else e::es

theorem evict_valid (c : Cache) (needed : Nat) (ok : valid c) : valid (evict needed c) := by
  induction c with
  | nil => exact ok
  | cons e es ih =>
    rw [evict]
    split
    · exact ih (fun t ht => ok t (List.mem_cons_of_mem _ ht))
    · exact ok

private theorem push_valid {c : Cache} {e : Entry} (ok : valid c) (he : e.table = powers e.key) :
    valid (c ++ [e]) := by
  intro t ht
  simp only [List.mem_append, List.mem_singleton] at ht
  rcases ht with h | rfl
  · exact ok _ h
  · exact he

def sameKey (key : Key) (e : Entry) := decide (e.key = key)

/-- A second builder can reach this lock after another builder retained the key. -/
def retain (c : Cache) (key : Key) (table : List Word) : Cache :=
  if c.any (sameKey key) then c else evict table.length c ++ [⟨key, table⟩]

theorem retain_valid (c : Cache) (key : Key) (ok : valid c) :
    valid (retain c key (powers key)) := by
  unfold retain
  split
  · exact ok
  · exact push_valid (e := ⟨key, powers key⟩) (evict_valid _ _ ok) rfl

def promote (c : Cache) (key : Key) (e : Entry) : Cache := c.eraseP (sameKey key) ++ [e]

private theorem hit_correct {c : Cache} {key : Key} {e : Entry} (ok : valid c)
    (hit : c.find? (sameKey key) = some e) : e.table = powers key ∧ valid (promote c key e) := by
  have member := List.mem_of_find?_eq_some hit
  have keyMatch : sameKey key e = true := List.find?_some hit
  have eq : e.key = key := of_decide_eq_true keyMatch
  exact ⟨eq ▸ ok e member,
    push_valid (fun t ht => ok t (List.mem_of_mem_eraseP ht)) (ok e member)⟩

/-- A miss builds outside the lock. The retain lock may observe a different valid cache. -/
def request (key : Key) (lookupLock retainLock : Bool) (before atRetain : Cache) : List Word × Cache :=
  let table := (build key.generator (words key)).1
  if words key ≤ 2^17 then
    let finish := if retainLock then retain atRetain key table else atRetain
    match (if lookupLock then before.find? (sameKey key) else none) with
    | some e => (e.table, promote before key e)
    | none => (table, finish)
  else (table, before)

theorem request_correct (key : Key) (lookupLock retainLock : Bool) (before atRetain : Cache)
    (h₁ : valid before) (h₂ : valid atRetain) :
    (request key lookupLock retainLock before atRetain).1 = powers key ∧
    valid (request key lookupLock retainLock before atRetain).2 := by
  have fresh : (build key.generator (words key)).1 = powers key := by rw [build_correct]; rfl
  simp only [request, fresh]
  by_cases fits : words key ≤ 2^17
  · simp only [fits, ↓reduceIte]
    cases lookupLock with
    | false =>
      cases retainLock <;> simp [h₂, retain_valid _ _ h₂]
    | true =>
      simp only [↓reduceIte]
      split
      · exact hit_correct h₁ (by assumption)
      · cases retainLock <;> simp [h₂, retain_valid _ _ h₂]
  · simp [fits, h₁]

theorem empty_valid : valid [] := by simp [valid]

/-- Every in-bounds read, including a hit following concurrent use of another
domain with the same length, agrees with the exact word recurrence. -/
theorem request_read (key : Key) (locks₁ locks₂ : Bool) (c c' : Cache)
    (ok : valid c) (ok' : valid c') (j : Nat) (hj : j < words key) :
    (request key locks₁ locks₂ c c').1[j]? = some (roots key.generator j) := by
  rw [(request_correct _ _ _ _ _ ok ok').1]
  simp [powers, hj]

/-- The schedule reads only the first half-domain of roots. Outside that range
the extension of the finite table has no effect on a Rust stage. -/
theorem stage_read (bits k j : Nat) (g : Word) (stage : k+1 ≤ bits) (half : j < 2^k)
    (look keep : Bool) (a b : Cache) (ha : valid a) (hb : valid b) :
    let stride := 2^bits / 2^(k+1)
    (request ⟨bits,g⟩ look keep a b).1[j * stride]? = some (roots g (j * stride)) := by
  dsimp only
  apply request_read _ _ _ _ _ ha hb
  rw [RadixSchedule.stage_stride _ _ stage]
  change _ < 2^bits / 2
  have pos : 1 ≤ bits := by omega
  rw [← Nat.pow_one 2, Nat.pow_div pos Nat.zero_lt_two]
  exact RadixSchedule.root_index_lt _ _ _ stage half

/-- Use the returned table as the operand of each twiddle multiplication. -/
def cachedFft (key : Key) (table : List Word) (v : Nat → Word) (i : Nat) : Word :=
  let ops : RadixSchedule.Ops Word := {
    first := CyclotomicWord.first
    pair := fun j => CyclotomicWord.pair (table[j]?.getD (roots key.generator j)) }
  if key.bits = 0 then v i else canonical (RadixSchedule.run key.bits ops v i)

theorem cached_eq_fft (key : Key) (look keep : Bool) (a b : Cache) (ha : valid a) (hb : valid b)
    (v : Nat → Word) (i : Nat) :
    cachedFft key (request key look keep a b).1 v i = CyclotomicFFT.fft key.bits key.generator v i := by
  rw [(request_correct _ _ _ _ _ ha hb).1]
  have entry (j : Nat) : (powers key)[j]?.getD (roots key.generator j) = roots key.generator j := by
    by_cases bound : j < words key
    · simp [powers, bound]
    · rw [List.getElem?_eq_none (by simpa [powers] using Nat.le_of_not_gt bound :
        (powers key).length ≤ j)]
      rfl
  simp only [cachedFft, entry, CyclotomicFFT.fft, CyclotomicFFT.wordOps]

end Fastpq.RootTables
