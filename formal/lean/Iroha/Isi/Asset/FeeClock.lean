import Iroha.Isi.Asset.ControlsSettle

/-! Re-settling at the very same ledger time issues no maintenance movement once the month's
cursor has advanced. This property does not assume equal cached and physical balances, a policy
rate, positive funds, successful receipt writing or unchanged control settings. -/
namespace Iroha.Isi.Asset.Maintenance

def Current (w : Wallet) (now : Nat) : Prop := w.last = now ∧ now < w.stop

/-- A cursor already at the target integrates zero time. Even malformed out-of-range accumulator
values cannot produce a different *successful* result. -/
theorem integrate_current (r r' : Wallet) (now : Nat) (hl : r.last = now)
    (ok : integrate r now = .ok r') : r' = r := by
  subst now
  cases r with
  | mk a start stop activeFrom last weighted active balance payments enrolled closed previous =>
    cases closed <;> simp [integrate,check, Bind.bind, Except.bind, Pure.pure, Except.pure] at ok
    all_goals first | exact ok.symm | (repeat split at ok <;> simp_all)

theorem project_current (r : Wallet) (ps : List Policy) (now : Nat) (av : Bool) (r' : Wallet)
    (rs : List Receipt) (hc : Current r now) (ok : project ps r now av = .ok (r',rs)) :
    r' = r ∧ rs = [] := by
  obtain ⟨hl,ht⟩ := hc
  have hmin : min now r.stop = now := Nat.min_eq_left (Nat.le_of_lt ht)
  have hlookup : catchUp 12 now r.stop = .ok () := by simp [catchUp,ht]; rfl
  have hloop : projectLoop ps now av 13 r = .ok (r',rs) := by
    cases hz : r.closed.isNone <;> simpa [project,hl,check,hz,hlookup,Bind.bind,Except.bind,Pure.pure,Except.pure] using ok
  rw [projectLoop] at hloop
  simp only [stepMonth,hmin] at hloop
  cases hi : integrate r now with
  | error e => simp [hi,Bind.bind,Except.bind] at hloop
  | ok x =>
    obtain rfl := integrate_current _ _ _ hl hi
    simpa [hi,ht,Bind.bind,Except.bind,Pure.pure,Except.pure,eq_comm] using hloop

/-- The only way materialization can issue a movement is a nonempty successful projection. -/
theorem plan_current (w : World State) (k : AssetKey) (p : Plan)
    (h : ∀ r, w.fam.wallets k.account = .ok (some r) → Current r w.fam.now)
    (ok : plan w k = .ok (some p)) : p.receipts = [] := by
  cases hw : w.fam.wallets k.account with
  | error e => simp [plan,hw,Bind.bind,Except.bind] at ok
  | ok opt =>
    cases opt with
    | none => simp [plan,hw,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
    | some r =>
      have hc := h r hw
      cases hg : w.fam.registry with
      | error e => simp [plan,hw,hg,Bind.bind,Except.bind] at ok
      | ok registry =>
        cases registry with
        | none => simp [plan,hw,hg,lookup,Bind.bind,Except.bind] at ok
        | some ps =>
          cases he : ps.getLast?.any (fun p => p.definition == k.definition) with
          | false => simp [plan,hw,hg,lookup,he,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
          | true =>
            cases hv : reserved k (w.fam.reserve k) with
            | error e => simp [plan,hw,hg,lookup,he,hv,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
            | ok av =>
              simp only [plan,hw,hg,lookup,Option.elim,he,Bool.not_true,Bool.false_eq_true,
                if_false,hv,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
              split at ok
              · cases ok
              · rename_i result hproj
                obtain ⟨r',rs⟩ := result
                cases ok
                exact (project_current _ _ _ _ _ _ hc hproj).2

/-- Repeated settlement never overwrites a prepared physical balance once all keyed wallet
cursors are current. This also covers an unenrolled account and a non-fee asset. -/
theorem settle_current_ledger (w w' : World State) (k : AssetKey)
    (h : ∀ r, w.fam.wallets k.account = .ok (some r) → Current r w.fam.now)
    (ok : (settle k).run w = .ok ((),w')) : w'.ledger = w.ledger := by
  cases hp : plan w k with
  | error e => simp [settle,hp,readResult] at ok
  | ok opt =>
    cases opt with
    | none =>
      simp [settle,hp,readResult] at ok
      rw [← ok]
    | some p =>
      have hrs := plan_current w k p h hp
      cases hw : writeWallet w.fam p.after <;> simp [settle,hp,readResult,hrs,applyReceipts,hw] at ok
      rw [← ok]

end Iroha.Isi.Asset.Maintenance
