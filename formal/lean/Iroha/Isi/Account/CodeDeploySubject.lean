import Iroha.Isi.Account.CodeDeployState

/-! Contract-subject registration and retained-wallet reopening before alias rotation. -/
namespace Iroha.Isi.Account.Deploy
open Iroha.Isi.Registry
open Alias (Check check)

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

/-- Only the address-derived subject verified by `setup` reaches this native write.
Ordinary controllerless protocol registration remains restricted to genesis. -/
def materialize (subject : AccountId) : Prog LifecycleAccount.State Unit := do
  let w ← view
  ledger (.account subject true)
  setFam (LifecycleAccount.insertBare w.fam subject [])

theorem materialize_ok (subject w t) :
    (materialize subject).run w = .ok ((),t) ↔ t = LifecycleAccount.afterBare w subject [] := by
  isi_ok [materialize, LifecycleAccount.afterBare, LedgerEvent.apply, Except.ok.injEq]
  rfl

theorem materialize_within (subject) :
    (materialize subject).Within {fam := true, registers := true} := by
  unfold materialize
  effects []

def restore (subject : AccountId) (known : Bool) (src : Reopen.PolicySource) : Prog State Unit :=
  if known then pure () else do
    (materialize subject).lift registryLens
    (Reopen.exec src subject).lift walletLens

def Restored (subject : AccountId) (known : Bool) (src : Reopen.PolicySource) (w t : World State) : Prop :=
  if known then t = w else
    ∃ m, Along registryLens (fun x y => y = LifecycleAccount.afterBare x subject []) w m ∧
      Along walletLens (fun x y => (Reopen.exec src subject).run x = .ok ((),y)) m t

theorem restore_iff (sub known src w t) :
    (restore sub known src).run w = .ok ((),t) ↔ Restored sub known src w t := by
  cases known with
  | true => simp [restore,Restored,eq_comm]
  | false =>
    have hb := lift_iff registryLens (materialize sub) _ (materialize_ok sub)
    have ho := lift_iff walletLens (Reopen.exec src sub) _ (fun _ _ => Iff.rfl)
    simp only [restore,Restored,Bool.false_eq_true,↓reduceIte,bind_ok_iff]
    constructor
    · rintro ⟨⟨⟩,m,br,op⟩
      exact ⟨m,(hb w m).mp br,(ho m t).mp op⟩
    · rintro ⟨m,br,op⟩
      exact ⟨(),m,(hb w m).mpr br,(ho m t).mpr op⟩

def setup (w : World State) (who : AccountId) (i : Input) (p : Prepared) : Check (Contract.Binding × State) := do
  let s := w.fam
  let a := s.activation
  let c := a.core
  let addr := i.addr
  let subject := c.binding.subjectId addr
  let direct : Contract.Binding := ⟨subject,⟨1,.direct who,.account who,none,false,none,none,1,none⟩⟩
  let b := (c.binding.bindings addr).getD direct
  check (b.subject == subject && b.lifecycle.valid)
  let binding := if (c.binding.bindings addr).isSome then c.binding else Contract.write c.binding addr b
  let art := {c.artifacts with c10Marked := c.artifacts.c10Marked || p.c10}
  let act := {a with aliases := aliasState s,core := {c with binding,artifacts := art}}
  return (b,{s with activation := act})

def pin (s : State) (subject : AccountId) (addr : Nat) : State :=
  let act := s.activation
  {s with activation := {act with subjectAddresses := Code.put act.subjectAddresses subject (some addr)}}

def ensureSubject (who : AccountId) (i : Input) (p : Prepared) : Prog State Unit := do
  let w ← view
  let (b,s) ← Alias.readResult (setup w who i p)
  setFam s
  restore b.subject (w.ledger.account b.subject) s.reopenSource
  let m ← view
  require ((m.fam.activation.subjectAddresses b.subject).all (· == i.addr)) .policy
  setFam (pin m.fam b.subject i.addr)

def HasSubject (who : AccountId) (i : Input) (p : Prepared) (w t : World State) : Prop :=
  ∃ b s, setup w who i p = .ok (b,s) ∧ ∃ m,
    Restored b.subject (w.ledger.account b.subject) s.reopenSource {w with fam := s} m ∧
    ((m.fam.activation.subjectAddresses b.subject).all (· == i.addr)) ∧
    t = {m with fam := pin m.fam b.subject i.addr}

theorem ensure_iff (who i p w t) : (ensureSubject who i p).run w = .ok ((),t) ↔ HasSubject who i p w t := by
  have hu (b known src) (u : Unit) (v z : World State) :
      (restore b known src).run v = .ok (u,z) ↔ Restored b known src v z := restore_iff ..
  isi_ok [ensureSubject,HasSubject,Alias.readResult_ok,hu,Prod.exists]

def bounds : Effects := {fam := true,authz := true,moves := true,registers := true}

theorem fits {p : Prog σ Unit} {c : Effects} (h : p.Within c)
    (hm : c.mints = false) (hb : c.burns = false) (hr : c.retires = false) : p.Within bounds := by
  apply Prog.Within.mono (h := h)
  · intro _; rfl
  · intro _; rfl
  · intro ev; cases ev <;> simp [Effects.allows,bounds,hm,hb,hr]

theorem restore_within (sub known src) : (restore sub known src).Within bounds := by
  unfold restore
  have hb := fits ((materialize_within sub).lift registryLens) rfl rfl rfl
  have ho := fits ((Reopen.exec_within src sub).lift walletLens) rfl rfl rfl
  effects [hb,ho]

theorem ensure_within (who i p) : (ensureSubject who i p).Within bounds := by
  unfold ensureSubject
  effects [Alias.readResult_within,restore_within]

end Iroha.Isi.Account.Deploy
