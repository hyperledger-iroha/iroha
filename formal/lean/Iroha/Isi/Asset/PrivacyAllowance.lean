import Iroha.Isi.Asset.ControlsSettle

/-! Funded privacy reserve allowance at the exact asset key in the numeric apply hook.
The public Asset ISIs select ordinary custody. Typed deposit and bridge purposes are shown
for the shared helper's accounting contract. -/
namespace Iroha.Isi.Asset.PrivacyAllowance

deriving instance DecidableEq for Maintenance.Reserve

inductive Purpose where
  | ordinary
  | deposit (owner : Maintenance.Reserve)
  | withdraw (owner : Maintenance.Reserve)

structure Tables where
  rows : AssetKey → Nat → Except Err (Option Maintenance.Reserve)
  funded : AssetKey → Nat → Option Nat

structure Update where
  key : AssetKey
  protocol : Nat
  value : Nat

def prepareExact (l : Ledger) (tab : Tables) (s t : AssetKey) (q : Nat)
    (owner : Maintenance.Reserve) (deposit : Bool) : Except Err Update := do
  check (s != t && s.definition == t.definition && s.scope == t.scope && q != 0)
  let k := if deposit then t else s
  check (← Maintenance.reserved k (tab.rows k))
  check (owner.protocol < 3 && (← tab.rows k owner.protocol) == some owner)
  let old ← lookup (tab.funded k owner.protocol) .policy
  check (old ≤ l.amount k)
  let next ← if deposit then lookup (checkedAdd old q) .arithmetic else lookup (checkedSub old q) .policy
  return ⟨k,owner.protocol,next⟩

def prepare (l : Ledger) (tab : Tables) (s t : AssetKey) (q : Nat) :
    Purpose → Except Err (Option Update)
  | .ordinary => .ok none
  | .deposit owner => some <$> prepareExact l tab s t q owner true
  | .withdraw owner => some <$> prepareExact l tab s t q owner false

theorem ordinary_no_write (l tab s t q) : prepare l tab s t q .ordinary = .ok none := rfl

/-- A successful withdrawal cannot draw on an unfunded deposit or bootstrap balance. -/
theorem withdrawal_backed {old before q next : Nat} (funded : old ≤ before)
    (debit : checkedSub old q = some next) : q ≤ old ∧ next ≤ before - q := by
  obtain ⟨hq,_,hn⟩ := checkedSub_eq_some.mp debit
  omega

theorem deposit_backed {old before q next : Nat} (funded : old ≤ before)
    (credit : checkedAdd old q = some next) : next ≤ before + q := by
  obtain ⟨_,hn⟩ := checkedAdd_eq_some.mp credit
  omega

private theorem bind_ok {a : Except Err α} {f : α → Except Err β} {v : β} :
    (a >>= f) = .ok v ↔ ∃ x, a = .ok x ∧ f x = .ok v := by
  cases a <;> simp [Bind.bind,Except.bind]

private theorem checked {b : Bool} {e : Err} {u : Unit} : check b e = .ok u ↔ b = true := by
  cases b <;> simp [check]

private theorem present {o : Option α} {e : Err} {x : α} : lookup o e = .ok x ↔ o = some x := by
  cases o <;> simp [lookup]

/-- The exact returned update is backed by the corresponding post-movement balance. -/
theorem update_backed {l tab s t q owner deposit u}
    (ok : prepareExact l tab s t q owner deposit = .ok u) :
    u.key = (if deposit then t else s) ∧ u.protocol = owner.protocol ∧
    ∃ old, tab.funded u.key u.protocol = some old ∧ old ≤ l.amount u.key ∧
      (if deposit then u.value = old + q ∧ u.value ≤ l.amount t + q
       else q ≤ old ∧ u.value = old - q ∧ u.value ≤ l.amount s - q) := by
  cases deposit <;> simp only [prepareExact, Bool.false_eq_true, if_false,if_true,bind_ok,
    present,checked,decide_eq_true_eq,Pure.pure,Except.pure,Except.ok.injEq] at ok ⊢
  all_goals
    repeat' obtain ⟨x,hx,ok⟩ := ok
    subst_vars
    simp only [true_and]
    first
    | exact ⟨_,by assumption,by assumption,(checkedSub_eq_some.mp (by assumption)).1,
        (checkedSub_eq_some.mp (by assumption)).2.2,
        (withdrawal_backed (by assumption) (by assumption)).2⟩
    | exact ⟨_,by assumption,by assumption,(checkedAdd_eq_some.mp (by assumption)).2,
        deposit_backed (by assumption) (by assumption)⟩

end Iroha.Isi.Asset.PrivacyAllowance
