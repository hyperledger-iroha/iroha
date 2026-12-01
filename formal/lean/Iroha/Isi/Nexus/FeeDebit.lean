import Iroha.Isi.Nexus.FeeLeases

/-! Transitions outside the instruction set that change the same tables: the fee charge of a
sponsored transaction (`executor.rs::debit_fee_sponsor_program` followed by
`execute_verified_fee_sponsor_charge`) and the block-start activation pass
(`state.rs::apply_block_start_world_transitions`). They are here so that the family invariants
cover whole executions. Eligibility and rule matching of the signed transaction are opaque. -/

namespace Iroha.Isi.Nexus.Fee

structure Charge where
  program : ProgramId
  revision : Nat
  beneficiary : AccountId
  asset : AssetDefId
  amount : Nat
  /-- Gas is paid to this account; a Nexus fee (`none`) is burned. -/
  destination : Option AccountId

/-- `resolve_fee_sponsor_program`: the revision that pays at this height. -/
def effective (s : State) (p : Program) : Option Nat :=
  match p.scheduled with
  | some (n, at_) =>
    if at_ ≤ s.height then
      match s.safeHeight p.id n s.height with
      | none => none
      | some h =>
        if h = s.height then
          if p.lifecycle = .closing ∨ p.lifecycle = .closed then none else some n
        else if p.lifecycle = .active then p.active else none
    else if p.lifecycle = .active then p.active else none
  | none => if p.lifecycle = .active then p.active else none

/-- Counter keys of one charge: block, program epoch, beneficiary epoch. -/
def Charge.windows (c : Charge) (s : State) (b : Budget) :
    List (ProgramId × AssetDefId × Nat × Nat × Nat) :=
  [(c.program, c.asset, 0, s.height, 0), (c.program, c.asset, 1, (s.height - 1) / b.epoch, 0),
   (c.program, c.asset, 2, (s.height - 1) / b.epoch, c.beneficiary.id)]

def Charge.within (c : Charge) (s : State) (k : ProgramId × AssetDefId × Nat × Nat × Nat)
    (cap : Nat) : Bool :=
  match checkedAdd ((s.counters.get k).getD 0) c.amount with
  | none => false
  | some n => decide (n ≤ cap)

/-- `evaluate_fee_sponsor_capacity` for one charge; unexpired leases are not consulted. -/
def Charge.guards (c : Charge) (s : State) (b : Budget) : Guards :=
  [(s.global c.asset, .policy), (decide (c.amount ≤ b.perTx), .policy),
   (c.within s (c.program, c.asset, 0, s.height, 0) b.perBlock, .policy),
   (c.within s (c.program, c.asset, 1, (s.height - 1) / b.epoch, 0) b.perProgram, .policy),
   (c.within s (c.program, c.asset, 2, (s.height - 1) / b.epoch, c.beneficiary.id)
     b.perBeneficiary, .policy),
   (match checkedAdd c.amount b.reserve with
    | none => false
    | some n => decide (n ≤ s.balance c.program c.asset), .policy)]

def Charge.spend (c : Charge) (s : State) (b : Budget) (left : Nat) : State :=
  { s.setVault c.program c.asset left with
    counters := (c.windows s b).foldl
      (fun t k => Table.put t k ((Table.get t k).getD 0 + c.amount)) s.counters }

/-- The custody side: a payment to the gas account, or a burn after settled maintenance. -/
def Charge.settle (K : Kernel) (c : Charge) (cust : AccountId) : Prog State Unit :=
  match c.destination with
  | some d => pay K (.sponsor c.beneficiary) (custodyKey cust c.asset)
      ⟨d, c.asset, .global⟩ c.amount
  | none => do
    let w ← view
    let r ← expect (K.step (.sponsor c.beneficiary) w.ledger w.fam.assetTables
      (custodyKey cust c.asset) (custodyKey cust c.asset) c.amount) .policy
    emitAll (moves r.1)
    burn (custodyKey cust c.asset) c.amount
    modifyFam fun f => f.withAssets r.2

def Charge.exec (K : Kernel) (c : Charge) (eligible : Bool) : Prog State Unit := do
  let w ← view
  let p ← expect (w.fam.programs.get c.program) .notFound
  require (effective w.fam p == some c.revision) .policy
  let v ← expect (w.fam.revisions.get (c.program, c.revision)) .notFound
  require eligible .unauthorized
  let b ← expect (v.budgets.find? (fun b => b.asset == c.asset)) .notFound
  checkAll (c.guards w.fam b)
  let left ← expect (checkedSub (w.fam.balance c.program c.asset) c.amount) .arithmetic
  let cust ← expect w.fam.custody .policy
  setFam (c.spend w.fam b left)
  Charge.settle K c cust

theorem Charge.ok_iff {K c el} {w w' : W} : (Charge.exec K c el).run w = .ok ((), w') ↔
    ∃ p, w.fam.programs.get c.program = some p ∧ effective w.fam p = some c.revision ∧
    ∃ v, w.fam.revisions.get (c.program, c.revision) = some v ∧ el = true ∧
    ∃ b, v.budgets.find? (fun b => b.asset == c.asset) = some b ∧ (c.guards w.fam b).hold ∧
    ∃ left, checkedSub (w.fam.balance c.program c.asset) c.amount = some left ∧
    ∃ cust, w.fam.custody = some cust ∧
      (Charge.settle K c cust).run { w with fam := c.spend w.fam b left } = .ok ((), w') := by
  isi_ok [Charge.exec, checkAll_ok]

/-- A charge respects every budget limit and leaves the reserve floor in the vault. -/
theorem Charge.limits {K c el} {w w' : W} (h : (Charge.exec K c el).run w = .ok ((), w')) :
    ∃ v b, w.fam.revisions.get (c.program, c.revision) = some v ∧ b ∈ v.budgets ∧
      c.amount ≤ b.perTx ∧ c.amount + b.reserve ≤ w.fam.balance c.program c.asset ∧
      ∀ cap k, (cap, k) ∈ [(b.perBlock, (c.program, c.asset, 0, w.fam.height, 0)),
        (b.perProgram, (c.program, c.asset, 1, (w.fam.height - 1) / b.epoch, 0)),
        (b.perBeneficiary, (c.program, c.asset, 2, (w.fam.height - 1) / b.epoch, c.beneficiary.id))] →
        (w.fam.counters.get k).getD 0 + c.amount ≤ cap := by
  obtain ⟨p, _, _, v, hv, _, b, hb, hg, _⟩ := ok_iff.1 h
  have hw : ∀ k cap, c.within w.fam k cap = true → (w.fam.counters.get k).getD 0 + c.amount ≤ cap := by
    intro k cap hk
    unfold Charge.within at hk
    split at hk
    · cases hk
    · rename_i n hn
      obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hn
      simpa using hk
  refine ⟨v, b, hv, List.mem_of_find?_eq_some hb, by simpa using hg.nth 1 rfl, ?_, ?_⟩
  · have h5 := hg.nth 5 rfl
    split at h5
    · cases h5
    · rename_i n hn
      obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hn
      simpa using h5
  · intro cap k hm
    simp only [List.mem_cons, Prod.mk.injEq, List.not_mem_nil, or_false] at hm
    rcases hm with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩
    · exact hw _ _ (hg.nth 2 rfl)
    · exact hw _ _ (hg.nth 3 rfl)
    · exact hw _ _ (hg.nth 4 rfl)

/-! ## Finding: charges ignore live spend leases -/

/-- The guards of a charge do not depend on the stored leases or their usage: whatever capacity is
locked, the charge is admitted exactly as if nothing were locked. -/
theorem Charge.ignores_leases_counterexample (c : Charge) (s : State) (b : Budget)
    (allocs : Table (ProgramId × AssetDefId × Nat) Alloc) (ex st : Nat → Nat) :
    c.guards { s with allocs := allocs, executed := ex, settled := st } b = c.guards s b := rfl

/-- Every number of units up to the mantissa bound is canonical. -/
theorem representable_le {q : Nat} (h : q ≤ maxMantissa) : representable q = true := by
  unfold representable
  rw [List.any_eq_true]
  refine ⟨maxScale, List.mem_range.2 (Nat.lt_succ_self _), ?_⟩
  unfold fitsAt
  rw [Nat.sub_self, Nat.pow_zero, Nat.mod_one, Nat.div_one, Nat.ble_eq_true_of_le h]
  rfl

set_option exponentiation.threshold 600 in
theorem representable_small {q : Nat} (h : q ≤ 10 ^ 40) : representable q = true := by
  refine representable_le (Nat.le_trans h ?_)
  unfold maxMantissa
  exact Nat.le_of_ble_eq_true rfl

/-- Example: a vault of 100 units carrying a live lease of 100 admits a charge of 60. -/
def Charge.sample : Charge := ⟨⟨⟨1⟩, 0⟩, 1, ⟨2⟩, ⟨7⟩, 60, none⟩

def sampleBudget : Budget := ⟨⟨7⟩, 60, 60, 60, 60, 0, 10⟩

def sampleLease : Alloc :=
  ⟨⟨⟨1⟩, 0⟩, 1, ⟨7⟩, 100, ⟨0⟩, 1, 1, 50, 9, 0, 5, 1, 0, 0, 0⟩

def sampleState : State where
  height := 5
  genesis := false
  dataspace := none
  custody := some ⟨3⟩
  global := fun _ => true
  routeDefaults := []
  wires := []
  contracts := fun _ => none
  axt := none
  programs := []
  revisions := []
  enrollments := []
  vaults := [((⟨⟨1⟩, 0⟩, ⟨7⟩), 100)]
  allocs := [((⟨⟨1⟩, 0⟩, ⟨7⟩, 9), sampleLease)]
  executed := fun _ => 0
  settled := fun _ => 0
  counters := []
  assetTables := 0

theorem Charge.overdraws_lease_counterexample :
    (Charge.guards .sample sampleState sampleBudget).hold ∧
    sampleState.locked ⟨⟨1⟩, 0⟩ ⟨7⟩ = some 100 ∧
    checkedSub (sampleState.balance ⟨⟨1⟩, 0⟩ ⟨7⟩) 60 = some 40 := by
  have hr : ∀ n ≤ 100, representable n = true := fun n h => representable_small (by omega)
  have add : ∀ a b, a + b ≤ 100 → checkedAdd a b = some (a + b) := fun a b h =>
    checkedAdd_eq_some.2 ⟨hr _ h, rfl⟩
  have sub : ∀ a b, b ≤ a → a ≤ 100 → checkedSub a b = some (a - b) := fun a b h h' =>
    checkedSub_eq_some.2 ⟨h, hr _ (by omega), rfl⟩
  refine ⟨?_, ?_, ?_⟩
  · intro g hg
    simp only [Charge.guards, List.mem_cons, List.not_mem_nil, or_false] at hg
    rcases hg with rfl | rfl | rfl | rfl | rfl | rfl <;>
      simp [Charge.within, Charge.sample, sampleState, sampleBudget, State.balance, Table.get, add]
  · simp [State.locked, sampleState, lockedRows, sampleLease, sub, add]
  · simp [State.balance, sampleState, Table.get, sub]

end Iroha.Isi.Nexus.Fee
