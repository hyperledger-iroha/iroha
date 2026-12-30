import Iroha.Isi.Asset.RetailDayState

/-! The monetary dispatcher and its one-shot operation receipt. The typed numeric
kernel is a compositional dependency. The characterization exposes the required
successful inner run explicitly. The kernel owns its own tables and may return a
prepared DAY usage write. No result here establishes that the Rust kernel refines
a particular instantiation of this dependency. -/

namespace Iroha.Isi.Asset.RetailDay
open Uid (Cell ensure fromOption liftCheck liftCheck_ok liftCheck_within)

structure State (κ : Type) where
  tables : Tables
  numeric : κ

def innerWorld (w : World (State κ)) : World κ := ⟨w.ledger, w.authz, w.fam.numeric⟩

def innerLens (κ : Type) : Lens (State κ) κ where
  get s := s.numeric
  put s k := { s with numeric := k }
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

theorem lift_ok {p : Prog κ α} {w v : World (State κ)} {a : α} :
    (p.lift (innerLens κ)).run w = .ok (a,v) ↔
    ∃ s, p.run (innerWorld w) = .ok (a,s) ∧ v = ⟨s.ledger, s.authz, ⟨w.fam.tables, s.fam⟩⟩ := by
  rw [Prog.run_lift]
  change (match p.run (innerWorld w) with
    | .error e => Except.error e
    | .ok (result, s) => .ok (result, (⟨s.ledger, s.authz, ⟨w.fam.tables, s.fam⟩⟩ : World (State κ)))) = .ok (a,v) ↔ _
  cases h : p.run (innerWorld w) with
  | error e => simp
  | ok r => rcases r with ⟨b,s⟩; simp [eq_comm]; grind

/-- Concrete branch reached after the endpoint, issuer and physical lane checks. -/
inductive Call where
  | issue (reserve : AssetKey)
  | retire (reserve : AssetKey)
  | credit (reserve retail : AssetKey)
  | defund (retail reserve : AssetKey)
  deriving DecidableEq

def classFor (q : Purpose) : Effects :=
  {fam := true, moves := true, mints := q == .mintToReserve, burns := q == .burnReserve}

structure NumericKernel (κ : Type) where
  run : AccountId → Tables → Policy → Purpose → Call → Nat → Prog κ (Option UsageUpdate)
  limited : ∀ a t p q c n, (run a t p q c n).Within (classFor q)

def authorize (t : Tables) (a : AccountId) (op : Operation) : Except Err (Policy × Call) := do
  let ds ← fromOption t.txSpace .policy
  ensure (ds.id != 0 && t.worldSpace == some ds && op.digest != 0 && op.amount != 0)
  let p ← exactPolicy t op.definition ds
  let _ ← exactActivation t p
  match t.rows (.operation op.definition op.digest) with
  | .absent => pure ()
  | _ => throw .alreadyExists
  ensure (t.encode (.operation op)) .malformed
  let asset := fun account => AssetKey.mk account op.definition (.dataspace ds)
  let reserve := asset p.reserve
  match op.purpose, op.retail with
  | .mintToReserve, none =>
    ensure (p.monetaryIssuer == a) .unauthorized
    return (p, .issue reserve)
  | .burnReserve, none =>
    ensure (p.monetaryIssuer == a) .unauthorized
    return (p, .retire reserve)
  | .creditRetail, some r =>
    ensure (a == p.reserve && r != p.reserve) .unauthorized
    return (p, .credit reserve (asset r))
  | .defundRetail, some r =>
    ensure (a == r && r != p.reserve) .unauthorized
    return (p, .defund (asset r) reserve)
  | _, _ => throw .policy

def storeResult (t : Tables) (op : Operation) (u : Option UsageUpdate) : Except Err Tables := do
  let t' ← u.elim (.ok t) (writeUsage t)
  return t'.store (.operation op)

def exec (n : NumericKernel κ) (a : AccountId) (q : Purpose) (d : AssetDefId)
    (retail : Option AccountId) (amount digest : Nat) : Prog (State κ) Unit := do
  let w ← view
  let op : Operation := ⟨d, q, retail, amount, digest⟩
  let (policy, call) ← liftCheck (authorize w.fam.tables a op)
  let u ← (n.run a w.fam.tables policy q call amount).lift (innerLens κ)
  let t ← liftCheck (storeResult w.fam.tables op u)
  modifyFam (fun s => {s with tables := t})

theorem exec_ok_iff (n : NumericKernel κ) (a q d r amount digest) (w v : World (State κ)) :
    (exec n a q d r amount digest).run w = .ok ((),v) ↔
    ∃ args, authorize w.fam.tables a ⟨d,q,r,amount,digest⟩ = .ok args ∧
      ∃ u mid, (n.run a w.fam.tables args.1 q args.2 amount).run (innerWorld w) = .ok (u,mid) ∧
      ∃ t, storeResult w.fam.tables ⟨d,q,r,amount,digest⟩ u = .ok t ∧
        v = ⟨mid.ledger, mid.authz, ⟨t,mid.fam⟩⟩ := by
  isi_ok [exec, liftCheck_ok, lift_ok]
  constructor
  · rintro ⟨args, ha, u, _, ⟨mid, hm, rfl⟩, t, ht, rfl⟩
    exact ⟨args, ha, u, mid, hm, t, ht, rfl⟩
  · rintro ⟨args, ha, u, mid, hm, t, ht, rfl⟩
    exact ⟨args, ha, u, _, ⟨mid, hm, rfl⟩, t, ht, rfl⟩

theorem exec_within (n : NumericKernel κ) (a q d r amount digest) :
    (exec n a q d r amount digest).Within (classFor q) := by
  unfold exec
  apply Prog.Within.bind Prog.Within.view
  intro w
  apply Prog.Within.bind (liftCheck_within _ _)
  intro args
  apply Prog.Within.bind (Prog.Within.lift _ (n.limited ..))
  intro u
  apply Prog.Within.bind (liftCheck_within _ _)
  intro t
  exact Prog.Within.modifyFam rfl _

/-- The operation row contains the entire original payload, including the optional account. -/
theorem stores_operation {n : NumericKernel κ} {a q d r amount digest w v}
    (h : (exec n a q d r amount digest).run w = .ok ((),v)) :
    v.fam.tables.rows (.operation d digest) = .stored (.operation ⟨d,q,r,amount,digest⟩) := by
  obtain ⟨_, _, u, _, _, t, ht, rfl⟩ := (exec_ok_iff ..).1 h
  let op : Operation := ⟨d,q,r,amount,digest⟩
  change (do let t' ← u.elim (.ok w.fam.tables) (writeUsage w.fam.tables)
             pure (t'.store (.operation op)) : Except Err Tables) = .ok t at ht
  cases hu : u.elim (.ok w.fam.tables) (writeUsage w.fam.tables) with
  | error e => rw [hu] at ht; cases ht
  | ok t' =>
    rw [hu] at ht
    cases ht
    simp [Tables.store, Uid.put, Row.path, op]

/-- The same definition/digest key is barred even if a later submission changes the purpose. -/
theorem refuses_consumed (t : Tables) (a : AccountId) (op : Operation) (args)
    (h : t.rows (.operation op.definition op.digest) ≠ .absent) : authorize t a op ≠ .ok args := by
  unfold authorize
  cases hds : fromOption t.txSpace Err.policy with
  | error e => intro ha; cases ha
  | ok ds =>
    dsimp [Bind.bind, Except.bind]
    split <;> rename_i x hx
    · intro ha; cases ha
    · split <;> rename_i p hp
      · intro ha; cases ha
      · split <;> rename_i m hm
        · intro ha; cases ha
        · cases hr : t.rows (.operation op.definition op.digest) <;> first | contradiction | intro bad; cases bad

theorem no_replay {n : NumericKernel κ} {a q d r amount digest w v}
    (h : (exec n a q d r amount digest).run w = .ok ((),v)) (b q' r' amount' z) :
    (exec n b q' d r' amount' digest).run v ≠ .ok ((),z) := by
  intro again
  obtain ⟨args, ha, _⟩ := (exec_ok_iff ..).1 again
  apply refuses_consumed _ _ _ args _ ha
  simp [stores_operation h]

def permitted (p : Policy) (q : Purpose) (r : Option AccountId) (a : AccountId) : Prop :=
  match q with
  | .mintToReserve | .burnReserve => a = p.monetaryIssuer ∧ r = none
  | .creditRetail => a = p.reserve ∧ ∃ x, r = some x ∧ x ≠ p.reserve
  | .defundRetail => r = some a ∧ a ≠ p.reserve

theorem authorization {t : Tables} {a op args} (h : authorize t a op = .ok args) :
    permitted args.1 op.purpose op.retail a := by
  unfold authorize at h
  simp only [Bind.bind, Except.bind] at h
  repeat first | split at h | contradiction
  all_goals simp_all [Uid.ensure, permitted, Pure.pure, Except.pure] <;> grind

theorem authority {n : NumericKernel κ} {a q d r amount digest w v}
    (h : (exec n a q d r amount digest).run w = .ok ((),v)) :
    ∃ args, authorize w.fam.tables a ⟨d,q,r,amount,digest⟩ = .ok args ∧ permitted args.1 q r a := by
  obtain ⟨args, ha, _⟩ := (exec_ok_iff ..).1 h
  exact ⟨args, ha, authorization ha⟩

theorem transfer_supply {n : NumericKernel κ} {a q d r amount digest w v}
    (h : (exec n a q d r amount digest).run w = .ok ((),v))
    (hq : q = .creditRetail ∨ q = .defundRetail) : v.ledger.supply = w.ledger.supply := by
  rcases hq with rfl | rfl <;> exact (exec_within ..).supply_eq rfl rfl rfl h

end Iroha.Isi.Asset.RetailDay
