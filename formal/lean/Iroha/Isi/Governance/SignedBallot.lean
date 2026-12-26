import Iroha.Isi.Governance.Locks

/-!
# Ballots in a signed transaction

`governance_ballot_selector` is the one list of the ballots that a transaction can sign.
`standalone_governance_ballot_instruction_v1` binds the ballot of a transaction with it. The
rejection tail (`executor_fastpq_rejection_tail.rs`) finds with it the lock that a penalty would
reduce, so that the block has room for that movement even when the ballot is rejected. Both run
before the first instruction. A bound instruction that the tail does not know is a fault, and a
fault stops the block, so the tail must know every ballot that the binding knows.
-/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

/-- An instruction as the list of ballots sees it. -/
inductive Direct where
  | cast (b : Ballot)
  | update (b : Ballot)
  | zk (election : RefId)
  | other (tag : Nat)

/-- `governance_ballot_selector`. -/
def Direct.selector : Direct → Option RefId
  | .cast b => some b.rid
  | .update b => some b.rid
  | .zk e => some e
  | .other _ => none

/-- `Executable`. `none` is a contract call in a mixed batch, `program` is every executable without
direct instructions. -/
inductive Executable where
  | instructions (l : List Direct)
  | batch (l : List (Option Direct))
  | program

def Executable.items : Executable → List (Option Direct)
  | .instructions l => l.map some
  | .batch l => l
  | .program => []

/-- `standalone_governance_ballot_instruction_v1`. -/
def bound (e : Executable) : Except Unit (Option Direct) :=
  match e.items.find? (fun i => (i.bind Direct.selector).isSome) with
  | none => .ok none
  | some i => if e.items.length = 1 then .ok i else .error ()

/-- The ballot part of `check` in the rejection tail: a fault, no penalty to expect, or room for one
movement out of this custody. -/
inductive Tail where | fault | clear | reserve (c : Custody) deriving DecidableEq

/-- The tail of a bound instruction, for a list of ballots `list`. -/
def tailWith (list : Direct → Option RefId) (s : State P) (a : AccountId) : Option Direct → Tail
  | none => .clear
  | some i =>
    match list i with
    | none => .fault
    | some r =>
      match s.locks.get (r, a) with
      | none => .clear
      | some k =>
        if k.owner ≠ a then .fault
        else if k.custody.escrowed = true ∧ k.amount ≠ 0 then .reserve k.custody else .clear

def tail (s : State P) (a : AccountId) (i : Option Direct) : Tail := tailWith Direct.selector s a i

/-- Every lock is stored under its owner. `validate_retained` checks this when a node starts and at
the start of every block. -/
def Owned (s : State P) : Prop := ∀ r a k, s.locks.get (r, a) = some k → k.owner = a

/-- A bound instruction is the only item of its transaction, and it is a ballot. -/
theorem bound_ballot {e : Executable} {i : Direct} (h : bound e = .ok (some i)) :
    e.items = [some i] ∧ i.selector.isSome = true := by
  unfold bound at h
  split at h
  · cases h
  · rename_i x hx
    split at h
    · rename_i hl
      cases h
      obtain ⟨y, hy⟩ := List.length_eq_one_iff.1 hl
      have hm := List.mem_of_find?_eq_some hx
      have hs := List.find?_some hx
      rw [hy, List.mem_singleton] at hm
      exact ⟨by rw [hy, hm], by simpa using hs⟩
    · cases h

/-- No ballot escapes the binding: a transaction without a bound ballot has none among its direct
instructions. -/
theorem unbound_has_none {e : Executable} (h : bound e = .ok none) :
    ∀ i, some i ∈ e.items → i.selector = none := by
  intro i hi
  unfold bound at h
  split at h
  · rename_i hf
    have := List.find?_eq_none.1 hf _ hi
    simpa using this
  · rename_i x hx
    split at h
    · cases h
      have := List.find?_some hx
      simp at this
    · cases h

/-- The tail knows a ballot of every kind. -/
theorem tail_known {s : State P} (ho : Owned s) (a : AccountId) {i : Direct}
    (hi : i.selector.isSome = true) : tail s a (some i) ≠ .fault := by
  obtain ⟨r, hr⟩ := Option.isSome_iff_exists.1 hi
  unfold tail tailWith
  simp only [hr]
  split
  · intro h; cases h
  · rename_i k hk
    simp only [ho r a k hk, ne_eq, not_true_eq_false, if_false]
    split <;> intro h <;> cases h

/-- No signed transaction stops a block through its ballot. -/
theorem bound_never_faults {s : State P} (ho : Owned s) (a : AccountId) {e : Executable}
    {i : Option Direct} (h : bound e = .ok i) : tail s a i ≠ .fault := by
  cases i with
  | none => intro h; cases h
  | some i => exact tail_known ho a (bound_ballot h).2

/-- The reason for one list. A tail with a list of its own is free of faults exactly when that list
has every ballot that the binding knows. One missing kind is enough for a transaction that stops
the block, whatever else the state holds. -/
theorem one_list {s : State P} (ho : Owned s) (list : Direct → Option RefId)
    (hsame : ∀ i r, list i = some r → i.selector = some r) :
    (∀ a e i, bound e = .ok i → tailWith list s a i ≠ .fault) ↔
      ∀ i, i.selector.isSome = true → (list i).isSome = true := by
  constructor
  · intro h i hi
    cases hl : list i with
    | some _ => rfl
    | none =>
      have hb : bound (.instructions [i]) = .ok (some i) := by
        simp [bound, Executable.items, hi]
      exact absurd (by simp [tailWith, hl]) (h ⟨0⟩ _ _ hb)
  · intro h a e i hb
    cases i with
    | none => intro h; cases h
    | some i =>
      have hi := (bound_ballot hb).2
      obtain ⟨r, hr⟩ := Option.isSome_iff_exists.1 (h i hi)
      have ht := tail_known ho a hi
      simp only [tail, tailWith, hsame i r hr] at ht
      simpa only [tailWith, hr] using ht

/-- Whatever a rejected ballot costs, the tail had room for it. The rejection undoes the ballot, so
the penalty meets the locks that the tail read: it moves at most the locked amount, once, between
the two accounts that the tail reserved for. -/
theorem reserved {K : Kernel P} {n : Names} {r : RefId} {a : AccountId} {q reason : Nat}
    {w w' : World (State P)} {s : State P} {i : Direct} (hi : i.selector = some r)
    (ho : Owned s) (hs : s.locks.get (r, a) = w.fam.locks.get (r, a)) (hq : q ≠ 0)
    (h : (Slash.apply K n r a q reason).run w = .ok ((), w')) :
    ∃ k, w.fam.locks.get (r, a) = some k ∧ tail s a (some i) = .reserve k.custody ∧
      q ≤ k.amount := by
  obtain ⟨k, hk, hc, _⟩ := (Slash.apply_ok ..).1 h
  have h₁ := hc (decide (q ≤ k.amount), .policy) (by simp [Slash.lockChecks])
  have h₂ := hc (k.custody.escrowed, .policy) (by simp [Slash.lockChecks, custodyChecks])
  have hle : q ≤ k.amount := of_decide_eq_true h₁
  have hw := ho r a k (hs.trans hk)
  refine ⟨k, hk, ?_, hle⟩
  have hz : k.amount ≠ 0 := by omega
  simp only [tail, tailWith, hi, hs, hk, hw, ne_eq, not_true_eq_false, if_false]
  rw [if_pos ⟨h₂, hz⟩]

/-- An accepted ballot stores its lock under the voter. -/
theorem vote_owned {K : Kernel P} {n : Names} {r : Right} {act : Action} {a : AccountId}
    {b : Ballot} {w w' : World (State P)} (ho : Owned w.fam)
    (h : (vote K n r act a b).run w = .ok ((), w')) : Owned w'.fam := by
  have hb := (vote_authority h).1
  obtain ⟨f, p, _, _, _, pol, l, rfl⟩ := vote_policy h
  intro x o k hk
  simp only [voted, Table.get_set] at hk
  split at hk
  · rename_i he
    cases hk
    rw [(Prod.mk.inj he).2]
    exact hb
  · exact ho x o k hk

/-- A signed ballot is known before it runs, and after it every ballot of every account still is. -/
theorem vote_signed {K : Kernel P} {n : Names} {r : Right} {act : Action} {a : AccountId}
    {b : Ballot} {w w' : World (State P)} (ho : Owned w.fam)
    (h : (vote K n r act a b).run w = .ok ((), w')) {i : Direct} (hi : i.selector.isSome = true)
    (x : AccountId) : tail w.fam x (some i) ≠ .fault ∧ tail w'.fam x (some i) ≠ .fault :=
  ⟨tail_known ho x hi, tail_known (vote_owned ho h) x hi⟩

end Iroha.Isi.Governance.Public
