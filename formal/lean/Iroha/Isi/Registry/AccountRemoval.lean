import Iroha.Isi.Registry.AccountRemovalWrites
import Iroha.Isi.Registry.LifecycleProjection

/-! Unregister<Account>: admission, pre-closure guards, retail wallet closure (which can collect
maintenance charges), retained-reference guards, and the teardown of rights, balances, objects
and identity rows. Deletion events are omitted; quantity capture only observes removals. -/
namespace Iroha.Isi.Registry.AccountRemoval
open Metadata (checks checks_ok checks_within)
open Iroha.Isi.Account
open LifecycleProjection (Slice)
abbrev Maintenance := Iroha.Isi.Asset.Maintenance.State

def maintenance : Lens State Maintenance where
  get := State.maintenance
  put s m := {s with maintenance := m}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def numeric : Slice State LifecycleRetirement.State where
  get := State.quantity
  set s t := {s with quantity := t}
  readSet _ _ := rfl
  setRead _ := rfl

/-- `retail_fee::close_account`: nothing without an effective policy; otherwise settle the
wallet and, when it was open, record its closure with a zero balance. -/
def close (c : Reopen.PolicySource) (a : AccountId) : Prog Maintenance Unit := do
  let w ← view
  require (!w.fam.amx.retained a) .policy
  match c.registry with
  | none => pure ()
  | some _ => do
    let reg ← Alias.readResult (Reopen.registry c)
    match reg.effective c.height c.now with
    | none => pure ()
    | some p => do
      Reopen.settleKnown c (reg.prices.map Reopen.price) (w.fam.amx.paymentAsset a p.asset)
      let w ← view
      match ← Alias.readResult (w.fam.wallets a) with
      | none => pure ()
      | some r =>
        if r.closed.isNone then Reopen.write c {r with closed := some c.now, balance := 0} else pure ()

theorem close_within (c a) : (close c a).Within Effects.transfers := by
  unfold close
  effects [Alias.readResult_within,Reopen.settleKnown_within,Reopen.write_within]

def closing (w : World State) (a : AccountId) : Prog State Unit := (close w.fam.fees a).lift maintenance

/-- Teardown after the guards: rights, balances, NFTs and identity rows. -/
def teardown (a : AccountId) : Prog State Unit := do
  let w ← view
  let r := rightsRemoved w a
  setAuthz r.authz
  setFam r.fam
  let m ← view
  numeric.lift (LifecycleRetirement.eraseKeys (partitions m a))
  let n ← view
  let o := nftsRemoved n a
  setAuthz o.authz
  setFam o.fam
  ledger (.account a false)
  setFam (identityRemoved o.fam a)

def exec (who a : AccountId) : Prog State Unit := do
  let w ← view
  checks (admission w who a ++ beforeClose w a)
  closing w a
  let m ← view
  checks (afterClose m a)
  teardown a

def rights (w : World State) (a : AccountId) : World State := {rightsRemoved w a with ledger := w.ledger}

def erased (w : World State) (a : AccountId) : World State :=
  numeric.inject w.fam (LifecycleRetirement.eraseImage (partitions w a) (numeric.project w))

def final (w : World State) (a : AccountId) : World State :=
  let o := nftsRemoved w a
  ⟨withoutAccount w.ledger a,o.authz,identityRemoved o.fam a⟩

/-- The complete teardown of a world whose guards hold. -/
def Torn (a : AccountId) (w v : World State) : Prop :=
  let r := rights w a
  Teardown.CanRemove (partitions r a) r.ledger ∧
    LifecycleRetirement.countsSafe (partitions r a) (numeric.project r) ∧ v = final (erased r a) a

theorem erase_ok (ks) (w v : World State) {u : Unit} :
    (numeric.lift (LifecycleRetirement.eraseKeys ks)).run w = .ok (u,v) ↔
      Teardown.CanRemove ks w.ledger ∧ LifecycleRetirement.countsSafe ks (numeric.project w) ∧
        v = numeric.inject w.fam (LifecycleRetirement.eraseImage ks (numeric.project w)) := by
  cases u
  rw [Slice.lift_ok]
  simp only [LifecycleRetirement.erase_ok]
  change (∃ _, (_ ∧ _ ∧ _) ∧ _) ↔ _
  simp [Slice.project,and_assoc]

theorem teardown_ok (a) (w v : World State) {u : Unit} :
    (teardown a).run w = .ok (u,v) ↔ Torn a w v := by
  cases u
  isi_ok [teardown,Torn,erase_ok,LedgerEvent.apply,Except.ok.injEq]
  constructor
  · rintro ⟨h1,h2,rfl⟩
    exact ⟨h1,h2,rfl⟩
  · rintro ⟨h1,h2,rfl⟩
    exact ⟨h1,h2,rfl⟩

theorem closing_ok (w v : World State) (a) {u : Unit} :
    (closing w a).run w = .ok (u,v) ↔
      ∃ n, (close w.fam.fees a).run ⟨w.ledger,w.authz,w.fam.maintenance⟩ = .ok ((),n) ∧
        v = ⟨n.ledger,n.authz,{w.fam with maintenance := n.fam}⟩ := by
  cases u
  unfold closing
  rw [Prog.run_lift]
  cases h : (close w.fam.fees a).run ⟨w.ledger,w.authz,maintenance.get w.fam⟩ with
  | error e => simp [maintenance] at h ⊢; simp [h]
  | ok r =>
    obtain ⟨⟨⟩,m⟩ := r
    simp only [maintenance] at h ⊢
    simp [h,eq_comm]

/-- Exact condition and result of an account removal. -/
structure Removed (who a : AccountId) (w v : World State) : Prop where
  guards : ∀ g ∈ admission w who a ++ beforeClose w a, g.1 = true
  rest : ∃ m, (closing w a).run w = .ok ((),m) ∧ (∀ g ∈ afterClose m a, g.1 = true) ∧ Torn a m v

theorem exec_ok (who a) (w v : World State) :
    (exec who a).run w = .ok ((),v) ↔ Removed who a w v := by
  isi_ok [exec,checks_ok,teardown_ok]
  constructor
  · rintro ⟨g,⟨⟩,m,hm,h⟩
    exact ⟨g,m,hm,h⟩
  · rintro ⟨g,m,hm,h⟩
    exact ⟨g,(),m,hm,h⟩

def budget : Effects := {fam := true, authz := true, moves := true, burns := true, registers := true}

theorem erase_within (ks) : (LifecycleRetirement.eraseKeys ks).Within budget := by
  have one (k : AssetKey) : (Teardown.removeOne (σ := LifecycleRetirement.State) k).Within budget := by
    unfold Teardown.removeOne
    effects
  induction ks with
  | nil => exact Prog.Within.pure ()
  | cons k ks ih => unfold LifecycleRetirement.eraseKeys; effects [one,ih]

theorem closing_within (w a) : (closing w a).Within budget :=
  Prog.Within.mono (c := Effects.transfers) (c' := budget) (fun _ => rfl) (fun _ => rfl)
    (by intro e; cases e <;> simp [Effects.transfers,budget,Effects.allows])
    (Prog.Within.lift _ (close_within _ _))

theorem teardown_within (a) : (teardown a).Within budget := by
  unfold teardown
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  refine Prog.Within.bind (Prog.Within.setAuthz rfl _) (fun _ => ?_)
  refine Prog.Within.bind (Prog.Within.setFam rfl _) (fun _ => ?_)
  refine Prog.Within.bind Prog.Within.view (fun m => ?_)
  refine Prog.Within.bind (Slice.lift_within _ _ (erase_within _)) (fun _ => ?_)
  refine Prog.Within.bind Prog.Within.view (fun n => ?_)
  refine Prog.Within.bind (Prog.Within.setAuthz rfl _) (fun _ => ?_)
  refine Prog.Within.bind (Prog.Within.setFam rfl _) (fun _ => ?_)
  exact Prog.Within.bind (Prog.Within.ledger _ rfl) (fun _ => Prog.Within.setFam rfl _)

theorem exec_within (who a) : (exec who a).Within budget := by
  unfold exec
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  refine Prog.Within.bind (checks_within _) (fun _ => ?_)
  refine Prog.Within.bind (closing_within _ _) (fun _ => ?_)
  refine Prog.Within.bind Prog.Within.view (fun m => ?_)
  exact Prog.Within.bind (checks_within _) (fun _ => teardown_within a)

end Iroha.Isi.Registry.AccountRemoval
