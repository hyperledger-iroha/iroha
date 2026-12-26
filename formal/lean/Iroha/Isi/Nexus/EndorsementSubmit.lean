import Iroha.Isi.Nexus.Endorsement

/-! `SubmitDomainEndorsement` and the family invariant. `submit` is the shared helper
`verify_domain_endorsement_payload` without a policy override; `Register<Domain>` runs the same
helper on the endorsement in its metadata. -/

namespace Iroha.Isi.Nexus.Endorsement

/-- `resolve_endorsement_policy`; committee 0 stands for the literal `"default"`. -/
def State.policy (s : State) (d : Nat) : Option Policy :=
  (s.policies.get d).orElse fun _ =>
    if s.defaultQuorum > 0 then some ⟨0, u64Max, true⟩ else none

/-- `resolve_endorsement_committee`. -/
def State.committee (s : State) (p : Policy) : Option Committee :=
  (s.committees.get p.committee).orElse fun _ =>
    if s.defaultKeys.isEmpty then none else some ⟨p.committee, s.defaultKeys, s.defaultQuorum, 0⟩

def Body.inWindow (b : Body) (h : Nat) : Bool :=
  b.blockStart.all (fun s => decide (s ≤ h)) && b.blockEnd.all (fun e => decide (h ≤ e))

/-- `validate_endorsement_scope`. -/
def scopeGuards (s : State) (b : Body) (p : Policy) : Guards :=
  [(b.committee == p.committee, .policy), (decide (s.height < b.expires), .policy),
   (decide (b.issued ≤ s.height), .policy), (decide (s.height - b.issued ≤ p.maxAge), .policy),
   (b.blockStart.all (fun x => b.blockEnd.all (fun y => decide (x ≤ y))), .malformed),
   (b.inWindow s.height, .policy), (b.dataspace.all (fun x => s.dataspaces.contains x), .notFound)]

def identityGuards (C : Crypto) (d : Nat) (b : Body) : Guards :=
  [(b.domain == d, .malformed), (b.statement == C.domainHash d, .malformed), (b.version == 1, .malformed)]

/-- Quorum of distinct live committee signatures over a fresh body hash. -/
def quorumGuards (C : Crypto) (s : State) (e : Endorsement) (c : Committee) : Guards :=
  [(c.valid, .policy), ((s.records.get (C.bodyHash e.body)).isNone, .alreadyExists),
   (decide (c.quorum ≤ min (s.count C (C.bodyHash e.body) c.members e.signatures []) u16Max), .verification)]

/-- `persist_endorsement_record`. -/
def State.persist (C : Crypto) (s : State) (d : Nat) (e : Endorsement) : State :=
  let h := C.bodyHash e.body
  let ix := (s.byDomain.get d).getD []
  { s with
    records := s.records.put h (e, s.height)
    byDomain := if ix.contains h then s.byDomain else s.byDomain.put d (ix ++ [h]) }

/-- `verify_domain_endorsement_payload(domain, endorsement, _, None)`. -/
def submit (C : Crypto) (d : Nat) (e : Endorsement) : Prog State Unit := do
  let w ← view
  checkAll (identityGuards C d e.body)
  let p ← expect (w.fam.policy d) .notFound
  if p.required then do
    checkAll (scopeGuards w.fam e.body p)
    let c ← expect (w.fam.committee p) .notFound
    checkAll (quorumGuards C w.fam e c)
    setFam (w.fam.persist C d e)
  else pure ()

/-- What an accepted endorsement satisfied. -/
structure Accepted (C : Crypto) (s : State) (d : Nat) (e : Endorsement) (p : Policy)
    (c : Committee) : Prop where
  scope : (scopeGuards s e.body p).hold
  committee : s.committee p = some c
  quorum : (quorumGuards C s e c).hold

theorem submit_ok {C : Crypto} {d : Nat} {e : Endorsement} {w w' : W} {u : Unit} :
    (submit C d e).run w = .ok (u, w') ↔ (identityGuards C d e.body).hold ∧
      ∃ p, w.fam.policy d = some p ∧ ((p.required = true ∧ (∃ c, Accepted C w.fam d e p c) ∧
        w' = { w with fam := w.fam.persist C d e }) ∨ (p.required = false ∧ w' = w)) := by
  cases u
  isi_ok [submit, checkAll_ok, ite_ok_iff, Bool.not_eq_true]
  constructor
  · rintro ⟨h1, p, hp, (⟨hr, hs, c, hc, hq, rfl⟩ | ⟨hr, rfl⟩)⟩
    · exact ⟨h1, p, hp, Or.inl ⟨hr, ⟨c, hs, hc, hq⟩, rfl⟩⟩
    · exact ⟨h1, p, hp, Or.inr ⟨hr, rfl⟩⟩
  · rintro ⟨h1, p, hp, (⟨hr, ⟨c, hs, hc, hq⟩, rfl⟩ | ⟨hr, rfl⟩)⟩
    · exact ⟨h1, p, hp, Or.inl ⟨hr, hs, c, hc, hq, rfl⟩⟩
    · exact ⟨h1, p, hp, Or.inr ⟨hr, rfl⟩⟩

def Submit.exec (C : Crypto) (_a : AccountId) (e : Endorsement) : Prog State Unit :=
  submit C e.body.domain e

theorem Submit.ok_iff (C : Crypto) (a : AccountId) (e : Endorsement) (w w' : W) :
    (Submit.exec C a e).run w = .ok ((), w') ↔ (identityGuards C e.body.domain e.body).hold ∧
      ∃ p, w.fam.policy e.body.domain = some p ∧
        ((p.required = true ∧ (∃ c, Accepted C w.fam e.body.domain e p c) ∧
          w' = { w with fam := w.fam.persist C e.body.domain e }) ∨ (p.required = false ∧ w' = w)) :=
  submit_ok

theorem submit_within (C : Crypto) (d : Nat) (e : Endorsement) :
    (submit C d e).Within Effects.tables := by
  unfold submit; effects [checkAll_within]

theorem Submit.within (C : Crypto) (a : AccountId) (e : Endorsement) :
    (Submit.exec C a e).Within Effects.tables := submit_within _ _ _

/-- Anybody may submit; only the committee's signatures count. -/
theorem Submit.permissionless {C : Crypto} {a : AccountId} {e : Endorsement} {w w' : W}
    (h : (Submit.exec C a e).run w = .ok ((), w')) (b : AccountId) :
    (Submit.exec C b e).run w = .ok ((), w') := h

/-- A new record is backed by a quorum of distinct committee members who signed its body with a
live endorsement key. -/
theorem Submit.quorum {C a e} {w w' : W} (h : (Submit.exec C a e).run w = .ok ((), w'))
    (hne : w' ≠ w) : ∃ p c, ∃ S : List Nat, w.fam.policy e.body.domain = some p ∧ w.fam.committee p = some c ∧
      0 < c.quorum ∧ S.Nodup ∧ c.quorum ≤ S.length ∧ ∀ m ∈ S, m ∈ c.members ∧
        ∃ sig ∈ e.signatures, sig.1 = m ∧ w.fam.approves C (C.bodyHash e.body) sig = true := by
  obtain ⟨_, p, hp, (⟨_, ⟨c, ha⟩, _⟩ | ⟨_, e⟩)⟩ := (ok_iff ..).1 h
  · obtain ⟨S, hn, hl, hS⟩ := w.fam.count_distinct C (C.bodyHash e.body) c.members e.signatures []
    have h1 := ha.quorum.nth 2 rfl
    have h0 := ha.quorum.nth 0 rfl
    simp only [Committee.valid, Bool.and_eq_true, decide_eq_true_eq] at h0 h1
    refine ⟨p, c, S, hp, ha.committee, h0.1.2, hn, by omega, fun m hm => ?_⟩
    obtain ⟨x, _, y⟩ := hS m hm
    exact ⟨x, y⟩
  · exact absurd e hne

/-- An endorsement body is accepted once. -/
theorem Submit.no_replay {C a e b f} {w w' w'' : W} (h : (Submit.exec C a e).run w = .ok ((), w'))
    (hne : w' ≠ w) (hf : f.body = e.body) (h2 : (Submit.exec C b f).run w' = .ok ((), w'')) :
    w'' = w' := by
  obtain ⟨_, p, _, (⟨_, _, rfl⟩ | ⟨_, e⟩)⟩ := (ok_iff ..).1 h
  · obtain ⟨_, p', _, (⟨_, ⟨c, ha⟩, _⟩ | ⟨_, e⟩)⟩ := (ok_iff ..).1 h2
    · have := ha.quorum.nth 1 rfl
      simp [State.persist, hf] at this
    · exact e
  · exact absurd e hne

/-! ## Finding: anyone can spend the endorsement of a pending domain registration -/

/-- After anybody submitted an endorsement, `verify_domain_endorsement_payload` refuses it, so the
`Register<Domain>` that carries the same endorsement in its metadata fails. The submission needs
neither the domain nor any permission. -/
theorem Submit.front_run_counterexample {C a e} {w w' : W} (d : Nat)
    (h : (Submit.exec C a e).run w = .ok ((), w')) (hne : w' ≠ w) (hd : d = e.body.domain) :
    ∀ w'', (submit C d e).run w' ≠ .ok ((), w'') := by
  subst hd
  intro w'' h2
  have h3 := no_replay h hne rfl (b := a) h2
  subst h3
  obtain ⟨_, p, hp, (⟨hr, _, rfl⟩ | ⟨_, e⟩)⟩ := (ok_iff ..).1 h
  · obtain ⟨_, p', hp', (⟨_, ⟨c, ha⟩, _⟩ | ⟨hf, _⟩)⟩ := submit_ok.1 h2
    · have := ha.quorum.nth 1 rfl
      simp [State.persist] at this
    · have : p = p' := by
        have e1 : w.fam.policy e.body.domain = some p' := hp'
        rw [hp] at e1; cases e1; rfl
      rw [← this, hr] at hf; cases hf
  · exact hne e

end Iroha.Isi.Nexus.Endorsement
