import Iroha.Isi.Account.CodeDeployState

/-! Contract-subject registration and retained-wallet reopening before alias rotation. -/
namespace Iroha.Isi.Account.Deploy
open Iroha.Isi.Registry
open Alias (Check check)
open Iroha.Isi.Registry.Metadata (checks checks_ok checks_within put)

def project (l : Lens State σ) (w : World State) : World σ := ⟨w.ledger,w.authz,l.get w.fam⟩
def inject (l : Lens State σ) (w : World State) (t : World σ) : World State :=
  ⟨t.ledger,t.authz,l.put w.fam t.fam⟩

def Along (l : Lens State σ) (r : World σ → World σ → Prop) (w t : World State) : Prop :=
  ∃ v, r (project l w) v ∧ t = inject l w v

theorem lift_iff (l : Lens State σ) (p : Prog σ Unit) (r : World σ → World σ → Prop)
    (hr : ∀ w t, p.run w = .ok ((),t) ↔ r w t) (w t : World State) :
    (p.lift l).run w = .ok ((),t) ↔ Along l r w t := by
  rw [Prog.run_lift]
  unfold Along project inject
  simp only [← hr]
  cases h : p.run ⟨w.ledger,w.authz,l.get w.fam⟩ with
  | error _ => simp
  | ok pair => obtain ⟨⟨⟩,s⟩ := pair; simp [eq_comm]

/-- The address determines the only protocol account deployment can create.
The account carries no controller, metadata, alias, UAID or opaque IDs. Public
registration independently enforces its crypto policy and genesis restriction. -/
private def insertSubject (a : AccountId) : Prog LifecycleAccount.State Unit := do
  let w ← view
  checks (LifecycleAccount.bindingGuards w.fam (LifecycleAccount.bare a []))
  ledger (.account a true)
  setFam (LifecycleAccount.insertRow w.fam a [])

private def Inserted (a : AccountId) (w t : World LifecycleAccount.State) : Prop :=
  (∀ g ∈ LifecycleAccount.bindingGuards w.fam (LifecycleAccount.bare a []), g.1 = true) ∧
  t = {w with ledger := {w.ledger with account := put w.ledger.account a true},
              fam := LifecycleAccount.insertRow w.fam a []}

private theorem insert_ok (a w t) : (insertSubject a).run w = .ok ((),t) ↔ Inserted a w t := by
  isi_ok [insertSubject,Inserted,checks_ok,LedgerEvent.apply,Except.ok.injEq]
  rfl

def notify (a : AccountId) (s : State) : State :=
  {s with registry := LifecycleAccount.notifyCreated s.registry a}

/-- `create_contract_subject`: an existing subject is untouched. For a new row,
the wallet must reopen before the AccountCreated notification becomes visible. -/
def restore (addr : Nat) : Prog State Unit := do
  let w ← view
  let a := w.fam.activation.core.binding.subjectId addr
  if w.ledger.account a then pure () else do
    (insertSubject a).lift registryLens
    (Reopen.exec w.fam.reopenSource a).lift walletLens
    modifyFam (notify a)

def Restored (addr : Nat) (w t : World State) : Prop :=
  let a := w.fam.activation.core.binding.subjectId addr
  if w.ledger.account a then t = w else
    ∃ m r, Along registryLens (Inserted a) w m ∧
      Along walletLens (fun x y => (Reopen.exec w.fam.reopenSource a).run x = .ok ((),y)) m r ∧
      t = {r with fam := notify a r.fam}

theorem restore_iff (addr w t) :
    (restore addr).run w = .ok ((),t) ↔ Restored addr w t := by
  have hb (a : AccountId) := lift_iff registryLens (insertSubject a) _ (insert_ok a)
  have ho (src a) := lift_iff walletLens (Reopen.exec src a) _ (fun _ _ => Iff.rfl)
  unfold restore Restored
  rw [run_bind,run_view]
  dsimp only
  split
  · simp [eq_comm]
  · simp only [bind_ok_iff,modifyFam_ok_iff]
    constructor
    · rintro ⟨⟨⟩,m,br,⟨⟩,r,op,he⟩
      exact ⟨m,r,(hb _ w m).mp br,(ho _ _ m r).mp op,he⟩
    · rintro ⟨m,r,br,op,he⟩
      exact ⟨(),m,(hb _ w m).mpr br,(),r,(ho _ _ m r).mpr op,he⟩

/-- An existing protocol account is never reinserted or reopened. -/
theorem restore_existing (addr : Nat) (w : World State)
    (known : w.ledger.account (w.fam.activation.core.binding.subjectId addr) = true) :
    (restore addr).run w = .ok ((),w) := by
  rw [restore_iff]
  simp [Restored,known]

/-- Direct deployment requires an unused lifecycle slot, even if a retained
binding is inactive. Check the reverse index before materializing the subject. -/
def setup (w : World State) (who : AccountId) (addr : Nat) : Check Contract.Binding := do
  let s := w.fam.activation
  let retained ← Activation.fetchSubject (project activationLens w) addr
  check retained.isNone
  let subject := s.core.binding.subjectId addr
  check ((s.subjectAddresses subject).all (· == addr))
  let direct : Contract.Binding := ⟨subject,⟨1,.direct who,.account who,none,false,none,none,1,none⟩⟩
  check (direct.subject == subject && direct.lifecycle.valid)
  return direct

theorem setup_fresh (w who addr b) (h : setup w who addr = .ok b) :
    Activation.fetchSubject (project activationLens w) addr = .ok none := by
  unfold setup at h
  cases hf : Activation.fetchSubject (project activationLens w) addr with
  | error e => simp [hf,Bind.bind,Except.bind] at h
  | ok value =>
    cases value with
    | none => rfl
    | some old => simp [hf,Bind.bind,Except.bind,check] at h

/-- Publish the forward binding and reverse index only after subject creation.
A matching reverse index needs no write. -/
def pin (addr : Nat) (b : Contract.Binding) (p : Prepared) (s : State) : State :=
  let a := s.activation
  let c := a.core
  let binding := Contract.write c.binding addr b
  let subject := c.binding.subjectId addr
  let subjectAddresses := if (a.subjectAddresses subject).isSome then a.subjectAddresses
    else Code.put a.subjectAddresses subject (some addr)
  let art := {c.artifacts with c10Marked := c.artifacts.c10Marked || p.c10}
  let act := {a with aliases := aliasState s,core := {c with binding,artifacts := art},subjectAddresses}
  {s with activation := act}

def ensureSubject (who : AccountId) (i : Input) (p : Prepared) : Prog State Unit := do
  let w ← view
  let b ← Alias.readResult (setup w who i.addr)
  restore i.addr
  modifyFam (pin i.addr b p)

def HasSubject (who : AccountId) (i : Input) (p : Prepared) (w t : World State) : Prop :=
  ∃ b, setup w who i.addr = .ok b ∧ ∃ m, Restored i.addr w m ∧
    t = {m with fam := pin i.addr b p m.fam}

theorem ensure_iff (who i p w t) : (ensureSubject who i p).run w = .ok ((),t) ↔ HasSubject who i p w t := by
  have hu (addr) (u : Unit) (v z : World State) :
      (restore addr).run v = .ok (u,z) ↔ Restored addr v z := restore_iff ..
  isi_ok [ensureSubject,HasSubject,Alias.readResult_ok,hu]

def bounds : Effects := {fam := true,authz := true,moves := true,registers := true}

theorem fits {p : Prog σ Unit} {c : Effects} (h : p.Within c)
    (hm : c.mints = false) (hb : c.burns = false) (hr : c.retires = false) : p.Within bounds := by
  apply Prog.Within.mono (h := h)
  · intro _; rfl
  · intro _; rfl
  · intro ev; cases ev <;> simp [Effects.allows,bounds,hm,hb,hr]

theorem restore_within (addr) : (restore addr).Within bounds := by
  have hb (a : AccountId) : (insertSubject a).Within {fam := true, registers := true} := by
    unfold insertSubject
    effects [checks_within]
  have hi (a) := fits ((hb a).lift registryLens) rfl rfl rfl
  have ho (src a) := fits ((Reopen.exec_within src a).lift walletLens) rfl rfl rfl
  dsimp only [restore]
  effects [hi,ho]

theorem ensure_within (who i p) : (ensureSubject who i p).Within bounds := by
  unfold ensureSubject
  effects [Alias.readResult_within,restore_within]

end Iroha.Isi.Account.Deploy
