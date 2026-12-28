import Iroha.Isi.Registry.AccountCreationState

/-! Register<Account> for every optional extension: identity precheck with the controller checks of
the ID's class and of the controller the registration reveals, the limits of a multisig
registration, metadata bounds, primary label admission and lease check, opaque-identifier
uniqueness, insertions, the controller record, retained retail wallet reopening, and the
directory projection of the AccountCreated notification. The implicit-creation fee of a multisig
registration, paid by the registering authority, is a program argument that sees balances and
permissions only: the Rust owner charges it with the embedded numeric transfer or checked burn
kernel (`NumericFee.charge`), whose own tables are outside this model. Gas and the event buffers are omitted; the error branches that
undo an insertion cannot be reached once the purge and absence checks on the same overlay have
succeeded. -/
namespace Iroha.Isi.Registry.AccountCreation
open Iroha.Isi.Account
open Iroha.Isi.Account.Alias

abbrev Fee := Iroha.Isi.Asset.Admission.Fee

/-- `charge payer created fee`: `apply_implicit_creation_fee`. -/
abbrev Charge := AccountId → AccountId → Fee → Prog Unit Unit

/-- The fee program sees balances and permissions, not the account tables. -/
def ledgerLens : Lens State Unit where
  get _ := ()
  put s _ := s
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

/-- The effects a fee program may have: a transfer to the fee sink or a burn. -/
def feeClass : Effects := {moves := true, burns := true}

def labelled (w : World State) (who : AccountId) (i : Payload) : Check Bindings :=
  prepareLabel (bindingWorld w) w.fam.codec w.fam.dir.kaigi i.account who i.label

def maintained (w : World State) : World Iroha.Isi.Asset.Maintenance.State :=
  ⟨w.ledger,w.authz,w.fam.maintenance⟩

def insertedWorld (w : World State) (i : Payload) (b : Bindings) : World State :=
  ⟨accountsAfter w.ledger i.account,w.authz,recorded (inserted w.fam w.ledger i b) i⟩

/-- Under implicit receipt only a controller with fewer than two members needs an
authoritative scope read. A private root or a failed read refuses registration. -/
def memberGuard (scope : Check Bool) (policy : Iroha.Isi.Asset.Admission.Policy)
    (members : Option Nat) : Check Unit := do
  if policy.implicitReceive && members.any (· < 2) then check (!(← scope))

/-- `apply_multisig_registration_limits`, for a revealed multisig outside the initial genesis:
check the member count, charge the implicit-creation fee through `charge`, then check the
per-transaction creation count (`max_implicit_creations_per_tx`). A refused count fails the
instruction, so the transaction's rollback returns the fee. The fee does not change the count.
The SCCP refund of an absent multisig sender registers without these limits; that path is
modelled with the SCCP refund (`SccpRefund`). -/
def limits (charge : Fee → Prog Unit Unit) (members : Option Nat) : Prog State Unit := do
  let w ← view
  if members.isSome ∧ w.fam.initialGenesis = false then
    let p := (← readResult w.fam.admission).getD {}
    readResult (memberGuard w.fam.privateRoot p members)
    (Iroha.Isi.Asset.Admission.feeProg charge p.fee).lift ledgerLens
    readResult (check (w.fam.createdTx < p.txCap.toNat))
    modifyFam fun s => {s with createdTx := s.createdTx + 1}

/-- `register_account` after `precheck_register_account`'s controller checks. -/
def register (charge : Charge) (who : AccountId) (i : Payload) : Prog State Unit := do
  let w ← view
  readResult (identityRest w.fam i)
  limits (charge who i.account) i.multisigSize
  let l ← view
  readResult (sizeChecks l.fam i)
  let b ← readResult (labelled l who i)
  readResult (opaqueChecks l.fam i)
  readResult (recordChecks l.fam i)
  ledger (.account i.account true)
  setFam (recorded (inserted l.fam l.ledger i b) i)
  let m ← view
  (Reopen.exec (source m.fam) i.account).lift maintenanceLens
  modifyFam (fun s => created s i)

def exec (charge : Charge) (who : AccountId) (i : Payload) : Prog State Unit := do
  let w ← view
  readResult (controllerPrecheck w i)
  register charge who i

/-- The exact result of the limits. -/
def Limited (charge : Fee → Prog Unit Unit) (members : Option Nat) (w l : World State) : Prop :=
  if members.isSome ∧ w.fam.initialGenesis = false then
    ∃ o, w.fam.admission = .ok o ∧ memberGuard w.fam.privateRoot (o.getD {}) members = .ok () ∧
      ∃ m,
      (Iroha.Isi.Asset.Admission.feeProg charge (o.getD {}).fee).run ⟨w.ledger,w.authz,()⟩ = .ok ((),m) ∧
      w.fam.createdTx < (o.getD {}).txCap.toNat ∧
      l = ⟨m.ledger,m.authz,{w.fam with createdTx := w.fam.createdTx + 1}⟩
  else l = w

theorem lift_ledger_ok {p : Prog Unit Unit} {w v : World State} {u : Unit} :
    (p.lift ledgerLens).run w = .ok (u,v) ↔
    ∃ m, p.run ⟨w.ledger,w.authz,()⟩ = .ok ((),m) ∧ v = ⟨m.ledger,m.authz,w.fam⟩ := by
  cases u
  rw [Prog.run_lift]
  cases h : p.run ⟨w.ledger,w.authz,ledgerLens.get w.fam⟩ with
  | error e => simp [ledgerLens] at h ⊢
  | ok r =>
    obtain ⟨⟨⟩,m⟩ := r
    simp only [ledgerLens] at h ⊢
    simp [eq_comm]

theorem limits_ok (charge a) (w l : World State) :
    (limits charge a).run w = .ok ((),l) ↔ Limited charge a w l := by
  unfold limits Limited
  simp only [bind_ok_iff,view_ok_iff,run_ite]
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,h⟩
    split at h
    · rename_i hc
      rw [if_pos hc]
      obtain ⟨o,_,ho,h⟩ := bind_ok_iff.1 h
      obtain ⟨ho,rfl⟩ := (readResult_ok ..).1 ho
      obtain ⟨⟨⟩,_,hg,h⟩ := bind_ok_iff.1 h
      obtain ⟨hg,rfl⟩ := (readResult_ok ..).1 hg
      obtain ⟨⟨⟩,m,hm,h⟩ := bind_ok_iff.1 h
      obtain ⟨m',hm',rfl⟩ := lift_ledger_ok.1 hm
      obtain ⟨⟨⟩,_,hk0,h⟩ := bind_ok_iff.1 h
      obtain ⟨hk,rfl⟩ := (readResult_ok ..).1 hk0
      refine ⟨o,ho,hg,m',hm',?_,?_⟩
      · simpa [check] using hk
      · simpa [modifyFam_ok_iff,eq_comm] using h
    · rename_i hc
      rw [if_neg hc]
      simpa [pure_ok_iff,eq_comm] using h
  · intro h
    refine ⟨w,w,⟨rfl,rfl⟩,?_⟩
    split at h
    · rename_i hc
      rw [if_pos hc]
      obtain ⟨o,ho,hg,m,hm,hk,rfl⟩ := h
      refine bind_ok_iff.2 ⟨o,w,(readResult_ok ..).2 ⟨ho,rfl⟩,?_⟩
      refine bind_ok_iff.2 ⟨(),w,(readResult_ok ..).2 ⟨hg,rfl⟩,?_⟩
      refine bind_ok_iff.2 ⟨(),_,lift_ledger_ok.2 ⟨m,hm,rfl⟩,
        bind_ok_iff.2 ⟨(),_,(readResult_ok ..).2 ⟨?_,rfl⟩,?_⟩⟩
      · simp [check,hk]
      · simp
    · rename_i hc
      rw [if_neg hc]
      simp [h]

/-- The limits change the creation count, balances and permissions, and no other table. -/
theorem limits_fam {charge a} {w l : World State} (h : (limits charge a).run w = .ok ((),l)) :
    ∃ n, l.fam = {w.fam with createdTx := n} := by
  rw [limits_ok] at h
  unfold Limited at h
  split at h
  · obtain ⟨_,_,_,_,_,_,rfl⟩ := h
    exact ⟨_,rfl⟩
  · rw [h]
    exact ⟨w.fam.createdTx,rfl⟩

theorem limits_within {charge : Fee → Prog Unit Unit} {c : Effects} (hf : c.fam = true)
    (hc : ∀ f, (charge f).Within c) (a) : (limits charge a).Within c := by
  unfold limits
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  split
  · refine Prog.Within.bind (readResult_within _ _) (fun o => ?_)
    refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
    refine Prog.Within.bind (Prog.Within.lift _ ?_) (fun _ => ?_)
    · cases (o.getD {}).fee with
      | none => exact Prog.Within.pure _
      | some f => exact hc f
    · exact Prog.Within.bind (readResult_within _ _) (fun _ => Prog.Within.modifyFam hf _)
  · exact Prog.Within.pure _

/-- The exact result of a registration after its controller checks, in the handler's order. -/
def Admitted (charge : Charge) (who : AccountId) (i : Payload) (w v : World State) :
    Prop :=
  identityRest w.fam i = .ok () ∧ ∃ l, Limited (charge who i.account) i.multisigSize w l ∧
  sizeChecks l.fam i = .ok () ∧ ∃ b, labelled l who i = .ok b ∧ opaqueChecks l.fam i = .ok () ∧
  recordChecks l.fam i = .ok () ∧
  ∃ n, (Reopen.exec (source (insertedWorld l i b).fam) i.account).run
      (maintained (insertedWorld l i b)) = .ok ((),n) ∧
    v = ⟨n.ledger,n.authz,created {(insertedWorld l i b).fam with maintenance := n.fam} i⟩

/-- The exact result of a registration, in the handler's order. -/
def Registered (charge : Charge) (who : AccountId) (i : Payload) (w v : World State) :
    Prop :=
  controllerPrecheck w i = .ok () ∧ Admitted charge who i w v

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

theorem register_ok (charge who i) (w v : World State) :
    (register charge who i).run w = .ok ((),v) ↔ Admitted charge who i w v := by
  unfold register Admitted
  constructor
  · intro g0
    obtain ⟨a1,m1,v1,g1⟩ := bind_ok_iff.1 g0
    obtain ⟨rfl,rfl⟩ := view_ok_iff.1 v1
    obtain ⟨⟨⟩,m2,r2,g2⟩ := bind_ok_iff.1 g1
    obtain ⟨hr,rfl⟩ := (readResult_ok ..).1 r2
    obtain ⟨⟨⟩,l,hl,g3⟩ := bind_ok_iff.1 g2
    obtain ⟨a4,m4,v4,g4⟩ := bind_ok_iff.1 g3
    obtain ⟨rfl,rfl⟩ := view_ok_iff.1 v4
    obtain ⟨⟨⟩,m5,r5,g5⟩ := bind_ok_iff.1 g4
    obtain ⟨hs,rfl⟩ := (readResult_ok ..).1 r5
    obtain ⟨b,m6,r6,g6⟩ := bind_ok_iff.1 g5
    obtain ⟨hb,rfl⟩ := (readResult_ok ..).1 r6
    obtain ⟨⟨⟩,m7,r7,g7⟩ := bind_ok_iff.1 g6
    obtain ⟨ho,rfl⟩ := (readResult_ok ..).1 r7
    obtain ⟨⟨⟩,m8,r8,g8⟩ := bind_ok_iff.1 g7
    obtain ⟨hc,rfl⟩ := (readResult_ok ..).1 r8
    obtain ⟨⟨⟩,m9,r9,g9⟩ := bind_ok_iff.1 g8
    obtain ⟨x,hx,rfl⟩ := ledger_ok_iff.1 r9
    simp only [LedgerEvent.apply,Except.ok.injEq] at hx
    subst hx
    obtain ⟨⟨⟩,m10,r10,g10⟩ := bind_ok_iff.1 g9
    have e10 := setFam_ok_iff.1 r10
    subst e10
    obtain ⟨a11,m11,v11,g11⟩ := bind_ok_iff.1 g10
    obtain ⟨rfl,rfl⟩ := view_ok_iff.1 v11
    obtain ⟨⟨⟩,m12,r12,g12⟩ := bind_ok_iff.1 g11
    obtain ⟨n,hn,rfl⟩ := lift_maintenance_ok.1 r12
    have e13 := modifyFam_ok_iff.1 g12
    subst e13
    exact ⟨hr,_,(limits_ok ..).1 hl,hs,_,hb,ho,hc,_,hn,rfl⟩
  · rintro ⟨hr,l,hl,hs,b,hb,ho,hc,n,hn,rfl⟩
    refine bind_ok_iff.2 ⟨w,w,view_ok_iff.2 ⟨rfl,rfl⟩,?_⟩
    refine bind_ok_iff.2 ⟨(),w,(readResult_ok ..).2 ⟨hr,rfl⟩,?_⟩
    refine bind_ok_iff.2 ⟨(),l,(limits_ok ..).2 hl,?_⟩
    refine bind_ok_iff.2 ⟨l,l,view_ok_iff.2 ⟨rfl,rfl⟩,?_⟩
    refine bind_ok_iff.2 ⟨(),l,(readResult_ok ..).2 ⟨hs,rfl⟩,?_⟩
    refine bind_ok_iff.2 ⟨b,l,(readResult_ok ..).2 ⟨hb,rfl⟩,?_⟩
    refine bind_ok_iff.2 ⟨(),l,(readResult_ok ..).2 ⟨ho,rfl⟩,?_⟩
    refine bind_ok_iff.2 ⟨(),l,(readResult_ok ..).2 ⟨hc,rfl⟩,?_⟩
    refine bind_ok_iff.2 ⟨(),_,ledger_ok_iff.2 ⟨_,rfl,rfl⟩,?_⟩
    refine bind_ok_iff.2 ⟨(),insertedWorld l i b,setFam_ok_iff.2 rfl,?_⟩
    refine bind_ok_iff.2 ⟨_,_,view_ok_iff.2 ⟨rfl,rfl⟩,?_⟩
    refine bind_ok_iff.2 ⟨(),_,lift_maintenance_ok.2 ⟨n,hn,rfl⟩,?_⟩
    exact modifyFam_ok_iff.2 rfl

theorem ok (charge who i) (w v : World State) :
    (exec charge who i).run w = .ok ((),v) ↔ Registered charge who i w v := by
  simp only [exec,Registered,bind_ok_iff,view_ok_iff,readResult_ok,register_ok]
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,⟨⟩,_,⟨hp,rfl⟩,h⟩
    exact ⟨hp,h⟩
  · rintro ⟨hp,h⟩
    exact ⟨w,w,⟨rfl,rfl⟩,(),w,⟨hp,rfl⟩,h⟩

def effectClass : Effects := {fam := true, moves := true, burns := true, registers := true}

/-- A registration stays within any class that allows family writes, transfers, registrations
and its fee program. -/
theorem register_within_of {charge : Charge} {e : Effects} (hf : e.fam = true)
    (hm : e.moves = true) (hr : e.registers = true) (hc : ∀ p a f, (charge p a f).Within e) (who i) :
    (register charge who i).Within e := by
  unfold register
  refine Prog.Within.bind Prog.Within.view (fun _ => ?_)
  refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
  refine Prog.Within.bind (limits_within hf (hc who i.account) _) (fun _ => ?_)
  refine Prog.Within.bind Prog.Within.view (fun _ => ?_)
  refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
  refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
  refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
  refine Prog.Within.bind (readResult_within _ _) (fun _ => ?_)
  refine Prog.Within.bind (Prog.Within.ledger _ (by simpa [Effects.allows] using hr)) (fun _ => ?_)
  refine Prog.Within.bind (Prog.Within.setFam hf _) (fun _ => ?_)
  refine Prog.Within.bind Prog.Within.view (fun m => ?_)
  refine Prog.Within.bind (Prog.Within.lift _ ?_) (fun _ => Prog.Within.modifyFam hf _)
  exact Prog.Within.mono (c := Effects.transfers) (c' := e) (fun _ => hf) (fun h => by cases h)
    (by intro x; cases x <;> simp [Effects.transfers,Effects.allows,hm])
    (Reopen.exec_within (source m.fam) i.account)

theorem within_of {charge : Charge} {e : Effects} (hf : e.fam = true)
    (hm : e.moves = true) (hr : e.registers = true) (hc : ∀ p a f, (charge p a f).Within e) (who i) :
    (exec charge who i).Within e := by
  unfold exec
  refine Prog.Within.bind Prog.Within.view (fun _ => ?_)
  exact Prog.Within.bind (readResult_within _ _) (fun _ => register_within_of hf hm hr hc who i)

theorem within {charge : Charge} (hc : ∀ p a f, (charge p a f).Within feeClass) (who i) :
    (exec charge who i).Within effectClass :=
  within_of rfl rfl rfl (fun p a f => Prog.Within.mono (c := feeClass) (c' := effectClass)
    (fun _ => rfl) (fun h => h) (by intro x; cases x <;> simp [feeClass,effectClass,Effects.allows])
    (hc p a f)) who i

theorem feeProg_supply {charge : Fee → Prog Unit Unit} (hc : ∀ f, (charge f).Within {moves := true})
    {fee : Option Fee} {w m : World Unit}
    (h : (Iroha.Isi.Asset.Admission.feeProg charge fee).run w = .ok ((),m)) :
    m.ledger.supply = w.ledger.supply := by
  cases fee with
  | none =>
    simp only [Iroha.Isi.Asset.Admission.feeProg,pure_ok_iff] at h
    rw [h.2]
  | some f => exact (hc f).supply_eq rfl rfl rfl h

/-- A fee that only moves value keeps every total, and no such fee changes a permission. -/
theorem conservation {charge who i w v} (hc : ∀ p a f, (charge p a f).Within {moves := true})
    (h : (exec charge who i).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply ∧ v.authz = w.authz := by
  have hc' (p a f) : (charge p a f).Within feeClass :=
    Prog.Within.mono (c := {moves := true}) (c' := feeClass) (fun h => h) (fun h => h)
      (by intro e; cases e <;> simp [feeClass,Effects.allows]) (hc p a f)
  refine ⟨?_,(within hc' who i).authz_eq rfl h⟩
  rw [ok] at h
  obtain ⟨_,_,l,hl,_,b,_,_,_,n,hn,rfl⟩ := h
  have e1 : l.ledger.supply = w.ledger.supply := by
    unfold Limited at hl
    split at hl
    · obtain ⟨o,_,_,m,hm,_,rfl⟩ := hl
      exact feeProg_supply (hc who i.account) hm
    · rw [hl]
  exact ((Reopen.exec_within (source (insertedWorld l i b).fam) i.account).supply_eq
    rfl rfl rfl hn).trans e1

/-- With implicit receipt a single member, even one with high weight, needs a confirmed
public root. The initial genesis is exempt. -/
theorem singleton_requires_public_scope {charge who i} {w v : World State}
    (h : (exec charge who i).run w = .ok ((),v))
    (one : i.multisigSize = some 1) (live : w.fam.initialGenesis = false)
    (implicitMode : ∀ o, w.fam.admission = .ok o → (o.getD {}).implicitReceive = true) :
    w.fam.privateRoot = .ok false := by
  obtain ⟨_,_,_,hl,_⟩ := (ok ..).1 h
  unfold Limited at hl
  rw [if_pos (by simp [one,live])] at hl
  obtain ⟨o,ho,hg,_⟩ := hl
  rw [memberGuard,one,implicitMode o ho] at hg
  cases hs : w.fam.privateRoot with
  | error e => rw [hs] at hg; cases hg
  | ok b => rw [hs] at hg; cases b <;> first | rfl | cases hg

/-- Only a multisig registration outside the initial genesis pays the fee. -/
theorem fee_free {charge charge' : Charge} {who i} {w v : World State}
    (free : ¬ (i.multisigSize.isSome ∧ w.fam.initialGenesis = false)) :
    (exec charge who i).run w = .ok ((),v) ↔ (exec charge' who i).run w = .ok ((),v) := by
  have e (c : Fee → Prog Unit Unit) (l) : Limited c i.multisigSize w l ↔ l = w := by
    unfold Limited; rw [if_neg free]
  simp only [ok,Registered,Admitted,e]

/-- A labelled registration needs the alias permission and a live lease owned by the account,
both read after the fee. -/
theorem label_authority {charge who i w v} (h : (exec charge who i).run w = .ok ((),v)) {k}
    (hk : i.label = some k) : ∃ l, Limited (charge who i.account) i.multisigSize w l ∧
      manage (bindingWorld l) l.fam.codec who k = .ok true ∧
      requireLease l.fam.dir.bindings k i.account = .ok () := by
  obtain ⟨_,_,l,hl,_,b,hb,_⟩ := (ok ..).1 h
  unfold labelled at hb
  rw [hk] at hb
  exact ⟨l,hl,prepareLabel_authority _ _ _ _ _ _ _ hb⟩

/-- Without a label the signer is consulted only as the payer of a multisig registration's fee:
any account may register any identity that pays no fee, or with the same fee program. -/
theorem unlabelled_permissionless {charge i w v} (who other : AccountId) (none' : i.label = none)
    (payer : ¬ (i.multisigSize.isSome ∧ w.fam.initialGenesis = false) ∨
      charge who i.account = charge other i.account)
    (h : (exec charge who i).run w = .ok ((),v)) : (exec charge other i).run w = .ok ((),v) := by
  rw [ok] at h ⊢
  obtain ⟨p,r,l,hl,s,b,hb,rest⟩ := h
  refine ⟨p,r,l,?_,s,b,?_,rest⟩
  · rcases payer with free | same
    · unfold Limited at hl ⊢
      rw [if_neg free] at hl ⊢
      exact hl
    · rw [← same]
      exact hl
  · simpa [labelled,none',prepareLabel] using hb

end Iroha.Isi.Registry.AccountCreation
