import Iroha.Isi.Registry.AccountCreationState

/-! Register<Account> for every optional extension: identity precheck, metadata bounds, primary
label admission and lease check, opaque-identifier uniqueness, insertions, retained retail
wallet reopening, and the directory projection of the AccountCreated notification. The event
buffers are omitted; the error branches that undo an insertion cannot be reached once the
purge and absence checks on the same overlay have succeeded. -/
namespace Iroha.Isi.Registry.AccountCreation
open Iroha.Isi.Account
open Iroha.Isi.Account.Alias

def labelled (w : World State) (who : AccountId) (i : Payload) : Check Bindings :=
  prepareLabel (bindingWorld w) w.fam.codec w.fam.dir.kaigi i.account who i.label

def maintained (w : World State) : World Iroha.Isi.Asset.Maintenance.State :=
  ⟨w.ledger,w.authz,w.fam.maintenance⟩

def insertedWorld (w : World State) (i : Payload) (b : Bindings) : World State :=
  ⟨accountsAfter w.ledger i.account,w.authz,inserted w.fam w.ledger i b⟩

def exec (who : AccountId) (i : Payload) : Prog State Unit := do
  let w ← view
  readResult (identityChecks w i)
  let b ← readResult (labelled w who i)
  readResult (opaqueChecks w.fam i)
  ledger (.account i.account true)
  setFam (inserted w.fam w.ledger i b)
  let m ← view
  (Reopen.exec (source m.fam) i.account).lift maintenanceLens
  modifyFam (fun s => created s i)

/-- The exact result of a registration, in the handler's order. -/
def Registered (who : AccountId) (i : Payload) (w v : World State) : Prop :=
  identityChecks w i = .ok () ∧ ∃ b, labelled w who i = .ok b ∧ opaqueChecks w.fam i = .ok () ∧
  ∃ n, (Reopen.exec (source (insertedWorld w i b).fam) i.account).run
      (maintained (insertedWorld w i b)) = .ok ((),n) ∧
    v = ⟨n.ledger,n.authz,created {(insertedWorld w i b).fam with maintenance := n.fam} i⟩

theorem lift_maintenance_ok {p : Prog Iroha.Isi.Asset.Maintenance.State Unit} {w v : World State}
    {u : Unit} : (p.lift maintenanceLens).run w = .ok (u,v) ↔
    ∃ n, p.run (maintained w) = .ok ((),n) ∧
      v = ⟨n.ledger,n.authz,{w.fam with maintenance := n.fam}⟩ := by
  cases u
  rw [Prog.run_lift]
  unfold maintained
  cases h : p.run ⟨w.ledger,w.authz,maintenanceLens.get w.fam⟩ with
  | error e => simp [maintenanceLens] at h ⊢; simp [h]
  | ok r =>
    obtain ⟨⟨⟩,m⟩ := r
    simp only [maintenanceLens] at h ⊢
    simp [h,eq_comm]

private theorem unit_ok (x : Check Unit) : (∃ u, x = .ok u) ↔ x = .ok () :=
  ⟨fun ⟨⟨⟩,h⟩ => h,fun h => ⟨(),h⟩⟩

theorem ok (who i) (w v : World State) :
    (exec who i).run w = .ok ((),v) ↔ Registered who i w v := by
  isi_ok [exec,Registered,readResult_ok,lift_maintenance_ok,LedgerEvent.apply,Except.ok.injEq,unit_ok]
  constructor
  · rintro ⟨h,b,hb,ho,_,⟨n,hn,rfl⟩,rfl⟩
    exact ⟨h,b,hb,ho,n,hn,rfl⟩
  · rintro ⟨h,b,hb,ho,n,hn,rfl⟩
    exact ⟨h,b,hb,ho,_,⟨n,hn,rfl⟩,rfl⟩

def effectClass : Effects := {fam := true, moves := true, registers := true}

theorem within (who i) : (exec who i).Within effectClass := by
  have reopen (c a) : ((Reopen.exec c a).lift maintenanceLens).Within effectClass :=
    Prog.Within.mono (c := Effects.transfers) (c' := effectClass) (fun _ => rfl) (fun h => h)
      (by intro e; cases e <;> simp [Effects.transfers,effectClass,Effects.allows])
      (Prog.Within.lift _ (Reopen.exec_within c a))
  unfold exec
  effects [readResult_within,reopen]

theorem conservation {who i w v} (h : (exec who i).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply ∧ v.authz = w.authz :=
  ⟨(within who i).supply_eq rfl rfl rfl h,(within who i).authz_eq rfl h⟩

/-- A labelled registration needs the alias permission and a live lease owned by the account. -/
theorem label_authority {who i w v} (h : (exec who i).run w = .ok ((),v)) {k} (hk : i.label = some k) :
    manage (bindingWorld w) w.fam.codec who k = .ok true ∧
      requireLease w.fam.dir.bindings k i.account = .ok () := by
  obtain ⟨_,b,hb,_⟩ := (ok ..).1 h
  unfold labelled at hb
  rw [hk] at hb
  exact prepareLabel_authority _ _ _ _ _ _ _ hb

/-- Without a label the signer is never consulted: any account may register any identity. -/
theorem unlabelled_permissionless {i w v} (who other : AccountId) (none' : i.label = none)
    (h : (exec who i).run w = .ok ((),v)) : (exec other i).run w = .ok ((),v) := by
  rw [ok] at h ⊢
  obtain ⟨a,b,hb,rest⟩ := h
  refine ⟨a,b,?_,rest⟩
  simpa [labelled,none',prepareLabel] using hb

end Iroha.Isi.Registry.AccountCreation
