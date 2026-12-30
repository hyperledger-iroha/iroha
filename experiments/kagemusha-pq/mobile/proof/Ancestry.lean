import Std

/-!
The history component of the recursive wallet relation. A ledger cell is
empty or contains one full head. A step merges compatible parents, then
writes one fresh cell. The monetary predicate and the ability to obtain a
valid step for an accepted node remain explicit premises.
-/

namespace Ancestry

abbrev History (H : Type) := Nat → Option H

variable {H : Type}

def weight (h : History H) (i : Nat) : Nat := if (h i).isSome then 1 else 0

def count (h : History H) : Nat → Nat
  | 0 => 0
  | n + 1 => count h n + weight h n

theorem bound (h : History H) (n : Nat) : count h n ≤ n := by
  induction n with
  | zero => exact Nat.le_refl 0
  | succ n ih =>
    rw [count, weight]
    split <;> omega

def Preserves (parent child : History H) :=
  ∀ i, i < 32 → ∀ value, parent i = some value → child i = some value

theorem occupied {a b : History H} (h : Preserves a b) {i : Nat} (hi : i < 32) :
    weight a i ≤ weight b i := by
  unfold weight
  cases e : a i with
  | none => simp
  | some v => simp [h i hi v e]

theorem monotone {a b : History H} (h : Preserves a b) {n : Nat} (hn : n ≤ 32) :
    count a n ≤ count b n := by
  induction n with
  | zero => exact Nat.le_refl 0
  | succ n ih =>
    rw [count, count]
    exact Nat.add_le_add (ih (by omega)) (occupied h (by omega))

theorem grows {a b : History H} (h : Preserves a b) {k n : Nat} (hk : k < n)
    (hn : n ≤ 32) (free : a k = none) {head : H} (write : b k = some head) :
    count a n < count b n := by
  induction n with
  | zero => omega
  | succ n ih =>
    rw [count, count]
    by_cases eq : k = n
    · subst k
      have le := monotone h (n := n) (by omega)
      simp [weight, free, write]
      omega
    · have lt := ih (by omega) (by omega)
      have le := occupied h (i := n) (by omega)
      omega

inductive Op where
  | boot | load | send | receive | redeem
  deriving DecidableEq

structure Public (H K : Type) where
  history : History H
  grant : H
  key : K
  op : Op
  slot : Fin 4
  seq : Fin 8
  head : H

variable {K : Type}

def index (x : Public H K) := x.slot.val * 8 + x.seq.val

theorem valid_index (x : Public H K) : index x < 32 := by
  unfold index
  omega

def rank (x : Public H K) := count x.history 32

/-- Both absent verifier inputs are excluded from the active ancestry. -/
structure Step (x : Public H K) (own peer : Option (Public H K)) : Prop where
  local_active : own.isSome = true ↔ x.op ≠ .boot
  peer_active : peer.isSome = true ↔ x.op = .receive
  sender : ∀ s, peer = some s → s.op = .send ∧ s.slot ≠ x.slot
  same_slot : ∀ p, own = some p → p.slot = x.slot
  inherit : ∀ p, own = some p ∨ peer = some p →
    p.key = x.key ∧ p.grant = x.grant ∧ Preserves p.history x.history ∧
      p.history (index x) = none
  insert : x.history (index x) = some x.head
  exact_union : ∀ i, i < 32 → i ≠ index x → ∀ v, x.history i = some v →
    ∃ p, (own = some p ∨ peer = some p) ∧ p.history i = some v

variable {x p : Public H K} {own peer : Option (Public H K)}

theorem drops (step : Step x own peer) (active : own = some p ∨ peer = some p) :
    rank p < rank x := by
  obtain ⟨_, _, keep, free⟩ := step.inherit p active
  exact grows keep (valid_index x) (Nat.le_refl 32) free step.insert

theorem receive (step : Step x own peer) (op : x.op = .receive) :
    ∃ a s, own = some a ∧ peer = some s ∧ s.op = .send ∧
      a.slot ≠ s.slot ∧ rank a < rank x ∧ rank s < rank x := by
  have ha := step.local_active.mpr (by simp [op])
  have hs := step.peer_active.mpr op
  obtain ⟨a, ea⟩ := Option.isSome_iff_exists.mp ha
  obtain ⟨s, es⟩ := Option.isSome_iff_exists.mp hs
  obtain ⟨sent, diff⟩ := step.sender s es
  exact ⟨a, s, ea, es, sent, by rw [step.same_slot a ea]; exact Ne.symm diff,
    drops step (.inl ea), drops step (.inr es)⟩

/-- Each edge points from a child to one of its active parents. -/
inductive Path : Public H K → Public H K → Nat → Prop where
  | here (x : Public H K) : Path x x 0
  | next {x p a : Public H K} {own peer : Option (Public H K)} {n : Nat} : Step x own peer → (own = some p ∨ peer = some p) →
      Path p a n → Path x a (n+1)

theorem path_bound {n : Nat} (path : Path x p n) :
    rank p + n ≤ rank x ∧ p.grant = x.grant ∧ p.key = x.key ∧
      Preserves p.history x.history := by
  induction path with
  | here => exact ⟨Nat.le_refl _, rfl, rfl, fun _ _ _ e => e⟩
  | next step active _ ih =>
    obtain ⟨k, g, keep, _⟩ := step.inherit _ active
    obtain ⟨length, grant, key, prior⟩ := ih
    have drop := drops step active
    exact ⟨by omega, grant.trans g, key.trans k,
      fun i hi v hv => keep i hi v (prior i hi v hv)⟩

/-- With an actual step at the oldest endpoint, every path uses at most
31 active edges, including a path which switches owners at each Receive. -/
theorem edge_limit {n : Nat} (path : Path x p n) (last : Step p own peer) :
    n ≤ 31 := by
  have h := (path_bound path).1
  have max : rank x ≤ 32 := bound _ _
  have empty : Preserves (fun _ => none) p.history := by
    intro _ _ _ e
    cases e
  have min : count (fun _ => (none : Option H)) 32 < rank p :=
    grows empty (valid_index p) (Nat.le_refl 32) rfl last.insert
  omega

theorem leaf (step : Step x none none) :
    x.op = .boot ∧ ∀ i, i < 32 → i ≠ index x → x.history i = none := by
  constructor
  · apply Classical.byContradiction
    intro neq
    have h := step.local_active.mpr neq
    cases h
  · intro i hi ne
    cases e : x.history i with
    | none => rfl
    | some v =>
      obtain ⟨_, active, _⟩ := step.exact_union i hi ne v e
      simp at active

theorem no_cycle {n : Nat} (path : Path x x n) : n = 0 := by
  have h := (path_bound path).1
  omega

/-- The external relation includes all monetary and authorization checks. -/
abbrev Relation (H K : Type) :=
  Public H K → Option (Public H K) → Option (Public H K) → Prop

inductive Derivation (R : Relation H K) : Public H K → Prop where
  | build {x : Public H K} {own peer : Option (Public H K)} : Step x own peer → R x own peer →
      (∀ p, own = some p ∨ peer = some p → Derivation R p) → Derivation R x

/-- One-step extraction with both active parents checked at the same key
suffices for a finite derivation. This theorem assumes extraction. -/
theorem finite_ancestry (accept : Public H K → Prop) (R : Relation H K)
    (unfold_step : ∀ y, accept y → ∃ a b, Step y a b ∧ R y a b ∧
       ∀ q, a = some q ∨ b = some q → accept q)
    (checked : accept x) : Derivation R x := by
  suffices ∀ n, ∀ y, rank y ≤ n → accept y → Derivation R y from
    this 32 x (bound _ _) checked
  intro n
  induction n with
  | zero =>
    intro y hy ok
    obtain ⟨a, b, step, relation, _⟩ := unfold_step y ok
    refine .build step relation ?_
    intro q active
    have h := drops step active
    omega
  | succ n ih =>
    intro y hy ok
    obtain ⟨a, b, step, relation, parents⟩ := unfold_step y ok
    refine .build step relation ?_
    intro q active
    have h := drops step active
    exact ih q (by omega) (parents q active)

end Ancestry
