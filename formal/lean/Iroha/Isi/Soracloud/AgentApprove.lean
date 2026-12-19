import Iroha.Isi.Soracloud.AgentWallet

/-! # `ApproveSoracloudAgentWalletSpend` -/

namespace Iroha.Isi.Soracloud.Agent.Approve

structure Args where
  apartment : Nat
  id : Nat
  signed : AccountId → Bool
  fmtOk : Bool

def row (s : State) (r : Apartment) (q : WalletRequest) (total n : Nat) : Apartment :=
  Apartment.touch (recordSpend { r with pending := r.pending.filter (·.id != q.id) } q.asset (day s)
    total) n

def ev (s : State) (r : Apartment) (q : WalletRequest) (n : Nat) : AgentEvent :=
  spendEvent s r .walletApproved n q.id q.asset q.amount

def after (s : State) (r : Apartment) (q : WalletRequest) (total n : Nat) : State :=
  s.commitAgent (row s r q total n) (ev s r q n)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let r ← expect (w.fam.agents.apartments x.apartment) .notFound
  require (r.live w.fam.env.height) .policy
  require (r.can walletSign) .policy
  let q ← expect (r.pending.find? (·.id == x.id)) .notFound
  let sp ← expect (w.ledger.spec q.asset) .notFound
  require (sp.admits q.amount) .spec
  let l ← expect (limitFor w.fam r q.asset) .policy
  require (Request.specOk sp l) .spec
  require (decide (q.amount ≤ l.perTx)) .policy
  let t ← expect (checkedAdd (spentOn r q.asset (day w.fam)) q.amount) .arithmetic
  require (decide (t ≤ l.perDay)) .policy
  require (accepts (row w.fam r q t n) (ev w.fam r q n)) .malformed
  setFam (after w.fam r q t n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧
  ∃ n, w.fam.next = some n ∧ ∃ r, w.fam.agents.apartments x.apartment = some r ∧
  r.live w.fam.env.height = true ∧ r.can walletSign = true ∧
  ∃ q, r.pending.find? (·.id == x.id) = some q ∧ ∃ sp, w.ledger.spec q.asset = some sp ∧
  sp.admits q.amount = true ∧ ∃ l, limitFor w.fam r q.asset = some l ∧
  Request.specOk sp l = true ∧ q.amount ≤ l.perTx ∧
  ∃ t, checkedAdd (spentOn r q.asset (day w.fam)) q.amount = some t ∧
  t ≤ l.perDay ∧ accepts (row w.fam r q t n) (ev w.fam r q n) = true ∧
  w' = { w with fam := after w.fam r q t n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩
theorem no_value {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) : w'.ledger = w.ledger := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := (ok ..).1 h
  rfl

/-- The approval consumes the pending request and the day's book stays inside the daily limit. -/
theorem consumes {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hk : Keyed w.fam) :
    ∃ r q l r', w.fam.agents.apartments x.apartment = some r ∧
      r.pending.find? (·.id == x.id) = some q ∧ limitFor w.fam r q.asset = some l ∧
      w'.fam.agents.apartments x.apartment = some r' ∧
      (∀ p ∈ r'.pending, p.id ≠ x.id) ∧
      spentOn r' q.asset (day w.fam) = spentOn r q.asset (day w.fam) + q.amount ∧
      spentOn r' q.asset (day w.fam) ≤ l.perDay ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, n, hn, r, hr, _, _, q, hq, sp, _, _, l, hl, _, _, t, ht, hd, _, rfl⟩ := (ok ..).1 h
  have hid : q.id = x.id := by simpa using List.find?_some hq
  have e : spentOn (row w.fam r q t n) q.asset (day w.fam) = t :=
    (spentOn_record _ q.asset q.asset _ _ t).trans (if_pos ⟨rfl, rfl⟩)
  refine ⟨r, q, l, row w.fam r q t n, hr, hq, hl, ?_, ?_, ?_, ?_, (State.next_eq hn).2⟩
  · rw [← hk _ _ hr]; exact upd_same _ _ _
  · intro p hp
    have := (List.mem_filter.1 (show p ∈ r.pending.filter (·.id != q.id) from hp)).2
    rw [bne_iff_ne, hid] at this; exact this
  · rw [e]; exact (checkedAdd_eq_some.1 ht).2
  · rw [e]; exact hd

/-- A request is approved at most once. -/
theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (hk : Keyed w.fam) (e1 : y.apartment = x.apartment) (e2 : y.id = x.id) :
    (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, _, r', _, _, _, hr', hp, _⟩ := consumes h hk
  obtain ⟨_, _, _, _, _, r₂, hr₂, _, _, q, hq, _⟩ := (ok ..).1 h2
  rw [e1, hr'] at hr₂
  cases hr₂
  have hid : q.id = x.id := by simpa [e2] using List.find?_some hq
  exact hp q (List.mem_of_find?_eq_some hq) hid

/-- The approval block's own limit applies, even when the alias has changed. -/
theorem replay_bound {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ r q l e, w.fam.agents.apartments x.apartment = some r ∧
      r.pending.find? (·.id == x.id) = some q ∧ limitFor w.fam r q.asset = some l ∧
      q.amount ≤ l.perTx ∧ w'.fam.agents.events.head? = some e ∧
      e.walletLimit = some l ∧ spendBound e r (day w.fam) := by
  obtain ⟨_, _, _, n, _, r, hr, _, _, q, hq, _, _, _, l, hl, _, hp, t, ht, hd, _, rfl⟩ :=
    (ok ..).1 h
  exact ⟨r, q, l, ev w.fam r q n, hr, hq, hl, hp, rfl, hl,
    spendEvent_bound _ _ _ hl hp ht hd⟩

end Iroha.Isi.Soracloud.Agent.Approve
