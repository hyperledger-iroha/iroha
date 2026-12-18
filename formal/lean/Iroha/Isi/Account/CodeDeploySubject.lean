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

def fresh (w : World State) (subject : AccountId) : World State :=
  {w with ledger := {w.ledger with account := Code.put w.ledger.account subject true}}

def created (s : State) (subject : AccountId) : State :=
  {s with registry := LifecycleAccount.insertBare s.registry subject []}

/-- Only a validated address binding can reach this path. The subject is a protocol
account, so its creation does not admit a new controller through public registration. -/
def restore (_who subject : AccountId) (known : Bool) (src : Reopen.PolicySource) : Prog State Unit :=
  if known then pure () else do
    ledger (.account subject true)
    (Reopen.exec src subject).lift walletLens
    modifyFam (fun s => created s subject)

def Restored (subject : AccountId) (known : Bool) (src : Reopen.PolicySource) (w t : World State) : Prop :=
  if known then t = w else
    ∃ m, Along walletLens (fun x y => (Reopen.exec src subject).run x = .ok ((),y)) (fresh w subject) m ∧
      t = {m with fam := created m.fam subject}

theorem restore_iff (who sub known src w t) :
    (restore who sub known src).run w = .ok ((),t) ↔ Restored sub known src w t := by
  cases known with
  | true => simp [restore,Restored,eq_comm]
  | false =>
    have ho (u : Unit) (x y : World State) :
        ((Reopen.exec src sub).lift walletLens).run x = .ok (u,y) ↔
          Along walletLens (fun a b => (Reopen.exec src sub).run a = .ok ((),b)) x y :=
      lift_iff walletLens (Reopen.exec src sub) _ (fun _ _ => Iff.rfl) x y
    isi_ok [restore,Restored,fresh,Bool.false_eq_true,↓reduceIte,LedgerEvent.apply,Except.ok.injEq,ho]
    rfl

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
  restore who b.subject (w.ledger.account b.subject) s.reopenSource
  let m ← view
  require ((m.fam.activation.subjectAddresses b.subject).all (· == i.addr)) .policy
  setFam (pin m.fam b.subject i.addr)

def HasSubject (who : AccountId) (i : Input) (p : Prepared) (w t : World State) : Prop :=
  ∃ b s, setup w who i p = .ok (b,s) ∧ ∃ m,
    Restored b.subject (w.ledger.account b.subject) s.reopenSource {w with fam := s} m ∧
    ((m.fam.activation.subjectAddresses b.subject).all (· == i.addr)) ∧
    t = {m with fam := pin m.fam b.subject i.addr}

theorem ensure_iff (who i p w t) : (ensureSubject who i p).run w = .ok ((),t) ↔ HasSubject who i p w t := by
  have hu (a b known src) (u : Unit) (v z : World State) :
      (restore a b known src).run v = .ok (u,z) ↔ Restored b known src v z := restore_iff .. 
  isi_ok [ensureSubject,HasSubject,Alias.readResult_ok,hu,Prod.exists]

def bounds : Effects := {fam := true,authz := true,moves := true,registers := true}

theorem fits {p : Prog σ Unit} {c : Effects} (h : p.Within c)
    (hm : c.mints = false) (hb : c.burns = false) (hr : c.retires = false) : p.Within bounds := by
  apply Prog.Within.mono (h := h)
  · intro _; rfl
  · intro _; rfl
  · intro ev; cases ev <;> simp [Effects.allows,bounds,hm,hb,hr]

theorem restore_within (who sub known src) : (restore who sub known src).Within bounds := by
  unfold restore
  have ho := fits ((Reopen.exec_within src sub).lift walletLens) rfl rfl rfl
  effects [Prog.Within.ledger (.account sub true) (by rfl),ho]

theorem ensure_within (who i p) : (ensureSubject who i p).Within bounds := by
  unfold ensureSubject
  effects [Alias.readResult_within,restore_within]

end Iroha.Isi.Account.Deploy
