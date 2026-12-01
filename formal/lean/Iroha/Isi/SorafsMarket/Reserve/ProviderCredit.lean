import Iroha.Isi.SorafsMarket.Reserve.Reachable

/-!
# SoraFS provider credit rows

`UpsertProviderCredit` mirrors the owner-funded reserve partition into the credit ledger. The bond
invariant says that bonded collateral plus the slash lien never exceeds the owner-funded part of
the partition, so a lien cannot be withdrawn from under it.
-/

namespace Iroha.Isi.SorafsMarket.Reserve

/-- `total_reserved_custody`: every partition decodes, matches its key and sums inside the domain. -/
def totalReserved : List (Nat × Account) → Option Nat
  | [] => some 0
  | (k, c) :: t => do
    chk (c.valid k)
    let r ← totalReserved t
    xadd r c.balance

/-- `verified_provider_bond`. -/
def verifiedBond (s : State) (l : Ledger) (pid : Nat) (owner : AccountId) (gib : Nat) :
    Option Nat := do
  chk s.readable
  let h ← s.head
  let c ← s.providers.get pid
  chk (c.valid pid)
  chk (c.terms.owner == owner)
  chk (gib ≤ c.terms.capacity)
  let bal ← xor? (l.amount h.policy.policy.custodyKey)
  let total ← totalReserved s.providers
  chk (total ≤ bal)
  xsub c.balance c.principal

/-- Slash history is authored by penalties only. -/
def slashKept (cur : Option Credit) (r : Credit) : Bool :=
  match cur with
  | some c => r.slashed == c.slashed && r.penalty == c.penalty
  | none => r.slashed == 0 && r.penalty.isNone

def upserts : Perm := unit "CanUpsertSorafsProviderCredit"

def Upsert.exec (a : AccountId) (pid : Nat) (expected : Option Nat) (r : Credit) :
    Prog State Unit := do
  requirePerm a upserts
  require (pid != 0) .malformed
  let w ← view
  require (expected == (w.fam.credit.get pid).map w.fam.creditHash) .policy
  let o ← expect (w.fam.owners.get pid) .notFound
  let bond ← expect (verifiedBond w.fam w.ledger pid o ((w.fam.committed.get pid).getD 0)) .policy
  require (slashKept (w.fam.credit.get pid) r) .policy
  require (checkedAdd r.bonded r.slashed == some bond) .policy
  setFam { w.fam with credit := w.fam.credit.put pid r }

theorem Upsert.ok_iff (a pid ex r w w') : (Upsert.exec a pid ex r).run w = .ok ((), w') ↔
    w.authz.holds a upserts = true ∧ (pid != 0) = true ∧
    ex = (w.fam.credit.get pid).map w.fam.creditHash ∧
    ∃ o, w.fam.owners.get pid = some o ∧
    ∃ bond, verifiedBond w.fam w.ledger pid o ((w.fam.committed.get pid).getD 0) = some bond ∧
    slashKept (w.fam.credit.get pid) r = true ∧ checkedAdd r.bonded r.slashed = some bond ∧
    w' = { w with fam := { w.fam with credit := w.fam.credit.put pid r } } := by
  isi_ok [Upsert.exec]

theorem Upsert.within (a pid ex r) : (Upsert.exec a pid ex r).Within Effects.tables := by
  unfold Upsert.exec; effects

theorem Upsert.authority {a pid ex r w w'} (h : (Upsert.exec a pid ex r).run w = .ok ((), w')) :
    w.authz.holds a upserts = true := ((Upsert.ok_iff ..).1 h).1

/-- An accepted row commits exactly the owner-funded part of the provider's partition. -/
theorem Upsert.exact {a pid ex r w w'} (h : (Upsert.exec a pid ex r).run w = .ok ((), w')) :
    ∃ c, w.fam.providers.get pid = some c ∧ r.bonded + r.slashed + c.principal = c.balance := by
  obtain ⟨_, _, _, o, _, bond, hb, _, hs, _⟩ := (Upsert.ok_iff ..).1 h
  simp only [verifiedBond, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, xsub_some,
    xor?_some] at hb
  obtain ⟨_, _, _, _, c, hc, _, _, _, _, _, _, _, _, _, _, _, _, hle, _, _, rfl⟩ := hb
  obtain ⟨_, e⟩ := checkedAdd_eq_some.1 hs
  exact ⟨c, hc, by omega⟩

/-- A stale compare-and-set is refused. -/
theorem Upsert.cas {a pid ex r w w'} (h : (Upsert.exec a pid ex r).run w = .ok ((), w')) :
    ex = (w.fam.credit.get pid).map w.fam.creditHash := ((Upsert.ok_iff ..).1 h).2.2.1

/-! ## Bond coverage -/

/-- Every credit row is covered by the owner-funded part of an existing partition. -/
def Covered (s : State) : Prop := ∀ pid r, s.credit.get pid = some r →
  ∃ c, s.providers.get pid = some c ∧ r.bonded + r.slashed + c.principal ≤ c.balance

theorem Covered.upsert {a pid ex r w w'} (hi : Covered w.fam)
    (h : (Upsert.exec a pid ex r).run w = .ok ((), w')) : Covered w'.fam := by
  obtain ⟨c, hc, he⟩ := Upsert.exact h
  obtain ⟨_, _, _, _, _, _, _, _, _, rfl⟩ := (Upsert.ok_iff ..).1 h
  intro p q hq
  simp only [Table.get_put] at hq
  by_cases hp : pid = p
  · rw [if_pos hp] at hq; cases hq; subst hp; exact ⟨c, hc, Nat.le_of_eq he⟩
  · rw [if_neg hp] at hq; exact hi p q hq

/-- Writing one partition keeps coverage when its owner-funded part does not shrink. -/
theorem Covered.put {s s' : State} {pid n} (hi : Covered s)
    (hp : s'.providers = s.providers.put pid n) (hc : s'.credit = s.credit)
    (hn : ∀ o, s.providers.get pid = some o →
      o.balance + n.principal ≤ n.balance + o.principal) : Covered s' := by
  intro p r hr
  rw [hc] at hr
  obtain ⟨o, ho, hle⟩ := hi p r hr
  rw [hp]
  by_cases h : pid = p
  · subst h
    refine ⟨n, by simp, ?_⟩
    have := hn o ho
    omega
  · exact ⟨o, by simp [h, ho], hle⟩

theorem Covered.repay {w w' : World State} {K b a r} (hi : Covered w.fam)
    (h : (Repay.exec K b a r).run w = .ok ((), w')) : Covered w'.fam := by
  obtain ⟨_, p, _, c, hc, _, _, m, hm, c', hc', l, _, s, hs, rfl⟩ := (Repay.ok_iff ..).1 h
  obtain ⟨_, h2, h3, _⟩ := advance_spec hc'
  obtain ⟨x, hx, _, g2, g3, _⟩ := Repay.exact hm
  obtain ⟨u, hu, _, _, _, hb, hpr, _⟩ := project_owner hc
  obtain ⟨⟨r1, _, _, _, r5, _⟩, _⟩ := (emit_spec hs).1
  refine hi.put (pid := r.provider) (n := c') r1 r5 (fun o ho => ?_)
  rw [hu] at ho; cases ho; omega

theorem Covered.draw {w w' : World State} {K b a r} (hi : Covered w.fam)
    (h : (Draw.exec K b a r).run w = .ok ((), w')) : Covered w'.fam := by
  obtain ⟨_, p, _, _, c, hc, _, m, hm, c', hc', l, _, s, hs, rfl⟩ := (Draw.ok_iff ..).1 h
  obtain ⟨_, h2, h3, _⟩ := advance_spec hc'
  simp only [Draw.next, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, xadd_some,
    Option.some.injEq] at hm
  obtain ⟨x, hx, _, _, _, _, _, ⟨_, _, rfl⟩, _, ⟨_, _, rfl⟩, rfl⟩ := hm
  obtain ⟨g1, g2, _⟩ := accrued_spec hx
  obtain ⟨u, hu, _, _, _, hb, hpr, _⟩ := project_owner hc
  obtain ⟨⟨r1, _, _, _, r5, _⟩, _⟩ := (emit_spec hs).1
  refine hi.put (pid := r.provider) (n := c') r1 r5 (fun o ho => ?_)
  rw [hu] at ho; cases ho
  simp only at h2 h3
  omega

/-- A withdrawal re-derives the bonded part from what remains: the slash lien and the remaining
bond stay covered. -/
theorem Covered.decide {w w' : World State} {K b a d} (hi : Covered w.fam)
    (h : (Decide.exec K b a d).run w = .ok ((), w')) : Covered w'.fam := by
  obtain ⟨_, p, hp, _, m, _, _, c, hc, _, c1, hc1, n, _, c2, cr, hdc, c', hc', l, _, s, hs, rfl⟩ :=
    (Decide.ok_iff ..).1 h
  obtain ⟨_, h2, h3, _⟩ := advance_spec hc'
  obtain ⟨g1, g2, _⟩ := accrued_spec hc1
  obtain ⟨u, hu, _, _, _, hb, hpr, _⟩ := project_owner hc
  obtain ⟨⟨r1, _, _, _, r5, _⟩, _⟩ := (emit_spec hs).1
  have hd := decided_spec hdc
  by_cases hw : d.approve = true ∧ m.kind = .withdrawal
  · unfold decided at hdc
    simp only [hw.1, hw.2, Bool.not_true, Bool.false_eq_true, if_false, Option.bind_eq_bind,
      Option.bind_eq_some_iff, chk_some, xsub_some, Option.some.injEq, Prod.mk.injEq] at hdc
    obtain ⟨_, _, _, _, rem, ⟨hle, _, _, rfl⟩, _, _, _, _, _, _, cr', hcr, rfl, rfl⟩ := hdc
    intro x r hr
    have hc'r : s.credit = (Decide.writes b a d w.fam m c' cr').credit := r5
    rw [hc'r] at hr
    show ∃ c, s.providers.get x = some c ∧ _
    rw [r1]
    by_cases hx : m.provider = x
    · subst hx
      refine ⟨c', by simp [Decide.writes], ?_⟩
      simp only [State.creditAfter] at hcr
      cases hg : w.fam.credit.get m.provider with
      | none =>
        rw [hg] at hcr
        simp only [Option.some.injEq] at hcr
        subst hcr
        simp only [Decide.writes, hg] at hr
        cases hr
      | some q =>
        rw [hg] at hcr
        simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, xsub_some, xor?_some,
          Option.some.injEq] at hcr
        obtain ⟨_, _, _, _, _, ⟨_, _, rfl⟩, _, _, _, _, _, ⟨hl, _, _, rfl⟩, _, ⟨hs2, _, _, rfl⟩,
          _, _, _, _, rfl⟩ := hcr
        simp only [Decide.writes, Table.get_put_same, Option.some.injEq] at hr
        subst hr
        simp only at hl hs2 h2 h3 ⊢
        omega
    · obtain ⟨o, ho, hle2⟩ : ∃ c, w.fam.providers.get x = some c ∧
          r.bonded + r.slashed + c.principal ≤ c.balance := by
        cases cr' with
        | none => exact hi x r hr
        | some q => simp only [Decide.writes, Table.get_put, hx, if_false] at hr; exact hi x r hr
      exact ⟨o, by simp [Decide.writes, hx, ho], hle2⟩
  · have hcr : cr = none := by
      unfold decided at hdc
      by_cases ha : d.approve = true
      · have hk : m.kind = .topUp := by
          cases hk : m.kind with
          | topUp => rfl
          | withdrawal => exact absurd ⟨ha, hk⟩ hw
        simp only [ha, hk, Bool.not_true, Bool.false_eq_true, if_false, Option.map_eq_some_iff,
          Prod.mk.injEq] at hdc
        obtain ⟨_, _, _, rfl⟩ := hdc
        rfl
      · simp only [ha, Bool.not_false, if_true, Option.some.injEq, Prod.mk.injEq] at hdc
        exact hdc.2.symm
    subst hcr
    refine hi.put (pid := m.provider) (n := c') r1 r5 (fun o ho => ?_)
    rw [hu] at ho; cases ho
    obtain ⟨_, d2, d3⟩ := hd
    simp only at d2 d3
    by_cases ha : d.approve = true
    · have hk : m.kind = .topUp := by
        cases hk : m.kind with
        | topUp => rfl
        | withdrawal => exact absurd ⟨ha, hk⟩ hw
      simp only [ha, hk, if_true] at d3
      omega
    · simp [ha] at d3
      omega

isi "iroha.instruction.v1::sorafs::UpsertProviderCredit" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::UpsertProviderCredit",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn provider_credit_locked_custody(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::pub(super) fn verified_provider_bond(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::fn total_reserved_custody("]
  model := Upsert.exec
  characterization := [Upsert.ok_iff]
  effects := [Upsert.within]
  authority := [Upsert.authority]
  invariant := [Upsert.exact, Upsert.cas, Covered.upsert]

end Iroha.Isi.SorafsMarket.Reserve
