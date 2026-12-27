import Iroha.Isi.Asset.PaymentFinalQuote

/-! Coupling of the native monthly maintenance and transaction-pricing views. The raw
registry reader checks parameter identity and decoding. Monthly projection uses its list of
registered prices. The payment quote additionally validates the registry before choosing the
applicable enacted revision. Both readers retain original order and decoding failures. -/
namespace Iroha.Isi.Asset.PaymentFinal

abbrev Registry := Iroha.Isi.Registry.Metadata.Retail.Registry

def projectedRegistry (s : Payment.State) : Except Err (Option (List Maintenance.Policy)) :=
  s.registry.map fun r => r.map fun reg => reg.prices.map projectedPolicy

def maintenanceView (m : Maintenance.State) (s : Payment.State) : Maintenance.State :=
  {m with registry := projectedRegistry s}

def projectedWorld (w : Numeric.W) : World Maintenance.State :=
  ⟨w.ledger,w.authz,maintenanceView w.fam.maintenance w.fam.payment⟩

/-- Every price selected by the validating payment reader is present, with the exact
definition, earning date, revision, schedule, treasury and policy hash, in the maintenance view. -/
theorem active_in_maintenance {s : Payment.State} {p : Policy} (ok : s.activePolicy = .ok (some p)) :
    ∃ reg, s.registry = .ok (some reg) ∧ reg.valid s.classifiers = true ∧
      projectedRegistry s = .ok (some (reg.prices.map projectedPolicy)) ∧
      projectedPolicy p ∈ reg.prices.map projectedPolicy := by
  cases hr : s.registry with
  | error e => simp [Payment.State.activePolicy,hr,Bind.bind,Except.bind] at ok
  | ok r =>
    cases r with
    | none => simp [Payment.State.activePolicy,hr,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
    | some reg =>
      cases hv : reg.valid s.classifiers with
      | false => simp [Payment.State.activePolicy,hr,hv,check,Bind.bind,Except.bind] at ok
      | true =>
        simp [Payment.State.activePolicy,hr,hv,check,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
        have hp := List.mem_of_find?_eq_some (show reg.prices.reverse.find? _ = some p from ok)
        exact ⟨reg,rfl,hv,by simp [projectedRegistry,hr,Except.map],List.mem_map_of_mem (by simpa using hp)⟩

/-- Monthly assessment selects the same earning-period row before and after projection.
The transaction's enactment-height filter belongs only to the priced quote. -/
theorem earning_price (r : Registry) (period : Nat) :
    (r.prices.map projectedPolicy).reverse.find? (fun p => decide (p.effective ≤ period)) =
    (r.prices.reverse.find? (fun p => decide (p.effective.toNat ≤ period))).map projectedPolicy := by
  rw [← List.map_reverse,List.find?_map]
  rfl

/-- At the fee definition of the registry head, read-only quote status computes exactly the
post-settlement wallet of the maintenance plan (including its failures). -/
theorem status_eq_plan (w : Numeric.W) (a : AccountId) (r : Registry) (p : Policy)
    (hr : w.fam.payment.registry = .ok (some r)) (hp : r.prices.getLast? = some p) :
    status w a = (Maintenance.plan (projectedWorld w) (w.fam.maintenance.amx.paymentAsset a p.asset)).map
      (fun t => t.map Maintenance.Plan.after) := by
  cases hw : w.fam.maintenance.wallets a with
  | error e => simp [status,Maintenance.plan,projectedWorld,maintenanceView,Amx.Balances.paymentAsset,hw,Bind.bind,Except.bind,Except.map]
  | ok recd =>
    cases recd with
    | none => simp [status,Maintenance.plan,projectedWorld,maintenanceView,Amx.Balances.paymentAsset,hw,Bind.bind,Except.bind,
        Except.map,Pure.pure,Except.pure]
    | some recd =>
      simp [status,Maintenance.plan,projectedWorld,maintenanceView,projectedRegistry,projectedPolicy,
        Amx.Balances.paymentAsset,
        hw,hr,hp,lookup,Option.elim,Bind.bind,Except.bind,Except.map,Pure.pure,Except.pure]
      repeat first | split | rfl
      all_goals simp_all

end Iroha.Isi.Asset.PaymentFinal
