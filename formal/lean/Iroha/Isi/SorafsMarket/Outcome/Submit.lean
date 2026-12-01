import Iroha.Isi.SorafsMarket.Outcome.Policy

/-! # SoraFS proof outcomes: submission -/

namespace Iroha.Isi.SorafsMarket.Outcome

def decisionCode : Decision → Nat
  | .accepted => 1 | .late => 2 | .future => 3 | .invalidProof => 4 | .expired => 5 | .other n => n + 6

/-- `prepare_pdp_outcome`. -/
def Archive.prepare (s : State) (a : Archive) : Option Prepared := do
  chk (a.valid s.signed)
  chk ((!a.decision.requires || a.proof.isSome) && (a.decision.allows || a.proof.isNone))
  some ⟨.pdp, a.challenge, s.archiveDigest a, a.provider, a.manifest, a.admission,
    decisionCode a.decision, a.issued, a.deadline, a.proof.map (·.2.1), none, a.proof.isSome⟩

/-- `prepare_potr_outcome`. -/
def Receipt.prepare (r : Receipt) (admission : Nat) : Option Prepared := do
  chk (admission != 0)
  chk r.valid
  some ⟨.potr, r.scope, r.digest, r.provider, r.manifest, admission, r.status, r.requestedMs / 1000,
    r.recordedMs / 1000, none, some (r.gatewayKey, r.providerKey), true⟩

/-- `validate_outcome_against_current_policy`. -/
def Prepared.governed (x : Prepared) (p : Policy) (now : Nat) : Bool :=
  p.provider == x.provider && p.admission == x.admission &&
  decide (p.start ≤ now ∧ now ≤ p.stop) && decide (p.start ≤ x.from_ ∧ x.until_ ≤ p.stop) &&
  x.pdpKey.all (· == p.pdpKey) && x.potrKeys.all (fun k => k.1 == p.gatewayKey && k.2 == p.potrKey)

/-- `read_outcome`: a stored record must still verify. -/
def State.outcome (s : State) (x : Prepared) : Option (Option Record) :=
  match s.outcomes.get (x.kind, x.id) with
  | none => some none
  | some r => if s.recordOk r then some (some r) else none

/-- Recording a new outcome. -/
def record (b : Block) (a : AccountId) (x : Prepared) : Prog State Unit := do
  let w ← view
  require (w.ledger.account a) .notFound
  let p ← expect (w.fam.policy x.provider) .policy
  require (x.governed p.policy b.now) .policy
  require (x.hasProof || may b w.authz a (records x.provider)) .unauthorized
  require (w.fam.recordOk ⟨x, a, b.nowMs⟩) .verification
  let s ← expect (State.append b { w.fam with
    outcomes := w.fam.outcomes.put (x.kind, x.id) ⟨x, a, b.nowMs⟩ } ⟨x, a, b.nowMs⟩) .policy
  setFam s

def Recorded (b : Block) (a : AccountId) (x : Prepared) (w w' : World State) : Prop :=
  w.ledger.account a = true ∧ ∃ p, w.fam.policy x.provider = some p ∧
  x.governed p.policy b.now = true ∧
  (x.hasProof = true ∨ may b w.authz a (records x.provider) = true) ∧
  w.fam.recordOk ⟨x, a, b.nowMs⟩ = true ∧
  ∃ s, State.append b { w.fam with
    outcomes := w.fam.outcomes.put (x.kind, x.id) ⟨x, a, b.nowMs⟩ } ⟨x, a, b.nowMs⟩ = some s ∧
    w' = { w with fam := s }

theorem record_ok {b a x} {w w' : World State} {u : Unit} :
    (record b a x).run w = .ok (u, w') ↔ Recorded b a x w w' := by
  unfold Recorded
  isi_ok [record]

theorem record_within {b a x} : (record b a x).Within Effects.tables := by
  unfold record; effects

/-- Submission of a prepared outcome: an identical replay is accepted, a different one refused. -/
def submit (b : Block) (a : AccountId) (o : Option Prepared) : Prog State Unit := do
  let x ← expect o .malformed
  require (b.nowMs != 0) .policy
  let w ← view
  let e ← expect (w.fam.outcome x) .malformed
  match e with
  | some r => require (r.body == x) .policy
  | none => record b a x

/-- What a submission did. -/
def Done (b : Block) (a : AccountId) (x : Prepared) (e : Option Record) (w w' : World State) : Prop :=
  match e with
  | some r => r.body = x ∧ w' = w
  | none => Recorded b a x w w'

theorem submit_ok {b a o} {w w' : World State} {u : Unit} :
    (submit b a o).run w = .ok (u, w') ↔
      ∃ x, o = some x ∧ (b.nowMs != 0) = true ∧ ∃ e, w.fam.outcome x = some e ∧ Done b a x e w w' := by
  isi_ok [submit]
  refine exists_congr fun x => and_congr_right fun _ => and_congr_right fun _ =>
    exists_congr fun e => and_congr_right fun _ => ?_
  unfold Done
  cases e with
  | none => exact record_ok
  | some r => simp only [require_ok_iff, beq_iff_eq]

theorem submit_within {b a o} : (submit b a o).Within Effects.tables := by
  unfold submit; effects [record_within]

def Pdp.exec (b : Block) (a : AccountId) (x : Archive) : Prog State Unit := do
  let w ← view
  submit b a (x.prepare w.fam)

theorem Pdp.ok_iff (b a x w w') : (Pdp.exec b a x).run w = .ok ((), w') ↔
    ∃ p, x.prepare w.fam = some p ∧ (b.nowMs != 0) = true ∧
      ∃ e, w.fam.outcome p = some e ∧ Done b a p e w w' := by
  isi_ok [Pdp.exec, submit_ok]

theorem Pdp.within (b a x) : (Pdp.exec b a x).Within Effects.tables := by
  unfold Pdp.exec; effects [submit_within]

def Potr.exec (b : Block) (a : AccountId) (x : Receipt) (admission : Nat) : Prog State Unit :=
  submit b a (x.prepare admission)

theorem Potr.ok_iff (b a x m w w') : (Potr.exec b a x m).run w = .ok ((), w') ↔
    ∃ p, x.prepare m = some p ∧ (b.nowMs != 0) = true ∧
      ∃ e, w.fam.outcome p = some e ∧ Done b a p e w w' := by
  isi_ok [Potr.exec, submit_ok]

theorem Potr.within (b a x m) : (Potr.exec b a x m).Within Effects.tables := submit_within

/-- An unsigned terminal outcome needs the provider-scoped permission; a signed one needs the key of
the governed policy. -/
theorem Pdp.authority {b a x w w'} (h : (Pdp.exec b a x).run w = .ok ((), w'))
    (hn : w.fam.outcomes.get (.pdp, x.challenge) = none) :
    (x.proof = none ∧ (b.height = 1 ∨ w.authz.holds a (records x.provider) = true)) ∨
    (∃ d k c f p, x.proof = some (d, k, c, f) ∧ w.fam.signed d k = true ∧
      w.fam.policy x.provider = some p ∧ p.policy.pdpKey = k) := by
  obtain ⟨p, hp, _, e, he, hd⟩ := (Pdp.ok_iff ..).1 h
  simp only [Archive.prepare, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hp
  obtain ⟨_, hv, _, _, rfl⟩ := hp
  simp only [State.outcome, hn, Option.some.injEq] at he
  subst he
  obtain ⟨_, q, hq, hg, hperm, _⟩ := hd
  cases hpr : x.proof with
  | none =>
    refine Or.inl ⟨rfl, ?_⟩
    rcases hperm with h1 | h1
    · simp [hpr] at h1
    · simpa [may] using h1
  | some t =>
    obtain ⟨d, k, c, f⟩ := t
    refine Or.inr ⟨d, k, c, f, q, rfl, ?_, hq, ?_⟩
    · simp only [Archive.valid, hpr, Bool.and_eq_true] at hv
      exact hv.2.1.1
    · simp only [Prepared.governed, hpr, Option.map_some, Option.all_some, Bool.and_eq_true,
        beq_iff_eq] at hg
      exact hg.1.2.symm

theorem Potr.authority {b a x m w w'} (h : (Potr.exec b a x m).run w = .ok ((), w'))
    (hn : w.fam.outcomes.get (.potr, x.scope) = none) :
    x.valid = true ∧ ∃ p, w.fam.policy x.provider = some p ∧ p.policy.gatewayKey = x.gatewayKey ∧
      p.policy.potrKey = x.providerKey := by
  obtain ⟨p, hp, _, e, he, hd⟩ := (Potr.ok_iff ..).1 h
  simp only [Receipt.prepare, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hp
  obtain ⟨_, _, _, hv, rfl⟩ := hp
  simp only [State.outcome, hn, Option.some.injEq] at he
  subst he
  obtain ⟨_, q, hq, hg, _⟩ := hd
  simp only [Prepared.governed, Option.all_some, Bool.and_eq_true, beq_iff_eq] at hg
  exact ⟨hv, q, hq, hg.2.1.symm, hg.2.2.symm⟩

/-- One identity is committed once: a later submission with other material is refused, an identical
one changes nothing. -/
theorem submit_once {b a o w w'} {x : Prepared} {r : Record} (ho : o = some x)
    (hr : w.fam.outcomes.get (x.kind, x.id) = some r)
    (h : (submit b a o).run w = .ok ((), w')) : r.body = x ∧ w' = w := by
  obtain ⟨y, hy, _, e, he, hd⟩ := submit_ok.1 h
  rw [ho] at hy; cases hy
  simp only [State.outcome, hr] at he
  split at he
  · cases he; exact hd
  · cases he

theorem Pdp.once {b a x w w' r} (hr : w.fam.outcomes.get (.pdp, x.challenge) = some r)
    (h : (Pdp.exec b a x).run w = .ok ((), w')) : w' = w := by
  obtain ⟨p, hp, _, e, he, hd⟩ := (Pdp.ok_iff ..).1 h
  simp only [Archive.prepare, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hp
  obtain ⟨_, _, _, _, rfl⟩ := hp
  simp only [State.outcome, hr] at he
  split at he
  · cases he; exact hd.2
  · cases he

theorem Potr.once {b a x m w w' r} (hr : w.fam.outcomes.get (.potr, x.scope) = some r)
    (h : (Potr.exec b a x m).run w = .ok ((), w')) : w' = w := by
  obtain ⟨p, hp, _, e, he, hd⟩ := (Potr.ok_iff ..).1 h
  simp only [Receipt.prepare, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hp
  obtain ⟨_, _, _, _, rfl⟩ := hp
  simp only [State.outcome, hr] at he
  split at he
  · cases he; exact hd.2
  · cases he

end Iroha.Isi.SorafsMarket.Outcome
