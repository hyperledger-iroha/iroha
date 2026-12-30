import Iroha.Core.Catalog

/-!
# Balance theorem for the two prepared legs of a bilateral settlement

This is the numeric-delta stage shared by DvP, PvP, and repo. Inputs are the two resolved balance
partitions, after scope and consent selection. Policy admission, the aggregate control and retail
rows, and the receipt belong to the surrounding handler and are outside this lemma.
-/

namespace Iroha.Isi.Custody.Settlement

inductive Order where
  | deliveryThenPayment | paymentThenDelivery
  deriving DecidableEq

/-- The only well-formed SettlementAtomicity wire discriminant is AllOrNothing. -/
inductive Atomicity where
  | allOrNothing

structure Leg where
  source : AssetKey
  destination : AssetKey
  amount : Nat
  deriving DecidableEq

def Leg.apply (l : Leg) : Prog σ Unit := move l.source l.destination l.amount

def ordered (o : Order) (x y : Leg) : Leg × Leg :=
  match o with
  | .deliveryThenPayment => (x, y)
  | .paymentThenDelivery => (y, x)

def pair (o : Order) (_ : Atomicity) (x y : Leg) : Prog σ Unit := do
  let legs := ordered o x y
  legs.1.apply
  legs.2.apply

theorem pair_success (o : Order) (mode : Atomicity) (x y : Leg) (w w' : World σ) :
    (pair o mode x y).run w = .ok ((), w') ↔
      let (a, b) := ordered o x y
      ∃ middle final, w.ledger.move a.source a.destination a.amount = .ok middle ∧
        middle.move b.source b.destination b.amount = .ok final ∧ w' = { w with ledger := final } := by
  cases o <;> simp only [pair, ordered, Leg.apply, bind_ok_iff, move_ok_iff] <;>
    constructor
    <;> first
       | rintro ⟨_, _, ⟨m, hm, rfl⟩, f, hf, rfl⟩; exact ⟨m, f, hm, hf, rfl⟩
       | rintro ⟨m, f, hm, hf, rfl⟩; exact ⟨(), _, ⟨m, hm, rfl⟩, f, hf, rfl⟩

theorem pair_all_or_nothing (o : Order) (mode : Atomicity) (x y : Leg) (w : World σ) :
    let tx : Tx σ := [pair o mode x y]
    let (a, b) := ordered o x y
    (∃ e, tx.exec w = .error e ∧ tx.apply w = w) ∨
      (∃ m f, w.ledger.move a.source a.destination a.amount = .ok m ∧
        m.move b.source b.destination b.amount = .ok f ∧ tx.apply w = { w with ledger := f }) := by
  dsimp only
  cases h : (pair o mode x y).run w with
  | error e =>
    have ht : Tx.exec [pair o mode x y] w = .error e := by
      simp [Tx.exec, seq, run_bind', h]
    exact Or.inl ⟨e, ht, Tx.atomic _ _ ht⟩
  | ok p =>
    obtain ⟨⟨⟩, w'⟩ := p
    obtain ⟨m, f, hm, hf, rfl⟩ := (pair_success o mode x y w _).1 h
    have ht : Tx.exec [pair o mode x y] w = .ok ((), { w with ledger := f }) := by
      simp [Tx.exec, seq, run_bind', h]
    exact Or.inr ⟨m, f, hm, hf, Tx.commit _ ht⟩

/-- Net value of a single bucket after transferring between distinct counterparties. -/
def Leg.balanceAfter (a : Leg) (before : AssetKey → Nat) (k : AssetKey) : Nat :=
  if k = a.source then before k - a.amount else
  if k = a.destination then before k + a.amount else before k

theorem Leg.exact {a : Leg} {l l' : Ledger} (hd : a.source ≠ a.destination)
    (h : l.move a.source a.destination a.amount = .ok l') :
    l'.amount = a.balanceAfter l.amount := by
  obtain ⟨_, _, _, _, _, _, _, _, hh⟩ := Ledger.move_ok h
  funext k
  rw [hh k]
  by_cases hs : k = a.source
  · simp [Leg.balanceAfter, hd, hs]
  · by_cases ht : k = a.destination <;> simp_all [Leg.balanceAfter]

theorem disjoint_legs_commute (x y : Leg)
    (h : ∀ i ∈ [x.source, x.destination], i ∉ [y.source, y.destination])
    (before : AssetKey → Nat) :
    x.balanceAfter (y.balanceAfter before) = y.balanceAfter (x.balanceAfter before) := by
  have hs := h x.source (by simp)
  have ht := h x.destination (by simp)
  simp only [List.mem_cons, List.not_mem_nil, or_false, not_or] at hs ht
  funext k
  by_cases a : k = x.source
  · subst k; simp [Leg.balanceAfter, hs.1, hs.2]
  · by_cases b : k = x.destination
    · subst k; simp [Leg.balanceAfter, a, ht.1, ht.2]
    · simp [Leg.balanceAfter, a, b]

/-- In either order, both exact debits and both exact credits are present in any successful
numeric successor. The definitions must differ and each leg must have distinct endpoints, as in
the bilateral preconditions. The equation also frames every unrelated balance. -/
theorem pair_four_balances (o : Order) (mode : Atomicity) (x y : Leg) (w w' : World σ)
    (hx : x.source ≠ x.destination) (hy : y.source ≠ y.destination)
    (hd : x.source.definition ≠ y.source.definition)
    (run : (pair o mode x y).run w = .ok ((), w')) :
    w'.ledger.amount = y.balanceAfter (x.balanceAfter w.ledger.amount) := by
  cases o with
  | deliveryThenPayment =>
    obtain ⟨m, f, hm, hf, rfl⟩ := (pair_success _ _ _ _ _ _).1 run
    rw [Leg.exact hy hf, Leg.exact hx hm]
  | paymentThenDelivery =>
    obtain ⟨m, f, hm, hf, rfl⟩ := (pair_success _ _ _ _ _ _).1 run
    have dy : y.source.definition = y.destination.definition := (Ledger.move_ok hm).1
    have dx : x.source.definition = x.destination.definition := (Ledger.move_ok hf).1
    rw [Leg.exact hx hf, Leg.exact hy hm]
    apply disjoint_legs_commute
    intro i hi hj
    have hxi : x.source.definition = i.definition := by
      rcases List.mem_cons.1 hi with rfl | hi
      · rfl
      · rw [List.mem_singleton.1 hi]; exact dx
    have hyi : y.source.definition = i.definition := by
      rcases List.mem_cons.1 hj with rfl | hj
      · rfl
      · rw [List.mem_singleton.1 hj]; exact dy
    exact hd (hxi.trans hyi.symm)

end Iroha.Isi.Custody.Settlement
