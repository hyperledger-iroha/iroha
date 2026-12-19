import Iroha.Isi.SorafsPin.CustodyControl

/-!
# Custody control: generations, sequences, revocations and one-time keys
-/

namespace Iroha.Isi.SorafsPin.Control

variable {env : Env} {x : Ctx} {a : AccountId} {j : Journal} {d request : Nat} {act : Action} {r : Row}

structure StepFacts (env : Env) (x : Ctx) (a : AccountId) (j : Journal) (d request : Nat)
    (act : Action) (r : Row) : Prop where
  deployment : r.deployment = d
  rev : r.rev = ((j.current d).map Row.rev).getD 0 + 1
  bound : r.rev ≤ maxRevisions
  normal : act.isRevoke = true ∨ r.rev ≤ normalRevisions
  chained : r.pred = ((j.current d).map env.hash).getD 0
  request : r.request = request
  exec : execution x a ((j.current d).map Row.exec) = some r.exec
  next : next env x j d (j.current d) act = some (r.ctl, r.enrollment)
  valid : r.ctl.valid = true
  scope : r.ctl.policy.binding.scope = env.scope d
  fresh : j.rows d r.rev = none

theorem step_facts (h : step env x a j d request act = some r) :
    StepFacts env x a j d request act r := by
  unfold step at h
  dsimp only at h
  split at h
  · rename_i n ex c e hn hx hc
    split at h
    · rename_i hg
      cases h
      unfold revision at hn
      dsimp only at hn
      split at hn
      · rename_i hb
        cases hn
        exact ⟨rfl, rfl, hb.1, hb.2, rfl, rfl, hx, hc, hg.2.1, hg.2.2.1, hg.2.2.2⟩
      · cases hn
    · cases h
  · cases h

theorem execution_facts {prev : Option Exec} {e : Exec} (h : execution x a prev = some e) :
    e.height = x.height ∧ e.at_ = x.nowMs ∧ e.by_ = a ∧ x.parents + 1 = x.height ∧
    (∀ o, prev = some o → o.height < e.height ∨ (o.height = e.height ∧ e.ordinal = o.ordinal + 1)) := by
  unfold execution at h
  split at h
  · rename_i hg
    split at h
    · cases h; exact ⟨rfl, rfl, rfl, hg.1, by simp⟩
    · rename_i o
      split at h
      · rename_i he
        split at h
        · cases h
          refine ⟨rfl, rfl, rfl, hg.1, fun p hp => ?_⟩
          cases hp; exact Or.inr ⟨he, rfl⟩
        · cases h
      · split at h
        · rename_i hlt
          cases h
          refine ⟨rfl, rfl, rfl, hg.1, fun p hp => ?_⟩
          cases hp; exact Or.inl hlt.1
        · cases h
  · cases h

/-- What a governed reconfiguration keeps: sequence, predecessor and a same-key revocation. -/
theorem configure_facts {c n : Ctl} {p : Policy} (h : configure (some c) p = some n) :
    n.policy = p ∧ n.nextSeq = c.nextSeq ∧ n.pred = c.pred ∧ n.head = none ∧
    c.policy.binding.keyRev ≤ p.binding.keyRev ∧ c.policy.attKeyRev ≤ p.attKeyRev ∧
    c.policy.binding.polRev ≤ p.binding.polRev ∧ c.policy.attPolRev ≤ p.attPolRev ∧
    (p.binding.key = c.policy.binding.key → n.signerRevoked = c.signerRevoked) ∧
    (p.attKey = c.policy.attKey → n.attesterRevoked = c.attesterRevoked) ∧
    (p.binding.key ≠ c.policy.binding.key → c.policy.binding.keyRev < p.binding.keyRev) := by
  unfold configure at h
  split at h
  · cases h
  · dsimp only at h
    split at h
    · cases h
    · split at h
      · rename_i sc ac hs ha
        unfold generation at hs ha
        split at hs
        · cases hs
        split at ha
        · cases ha
        rename_i hs1 ha1
        simp only [not_or, Nat.not_lt, not_and, Classical.not_not] at hs1 ha1
        split at h
        · cases h
        rename_i hp
        simp only [regresses, Bool.or_eq_true, not_or, decide_eq_true_eq, Nat.not_lt] at hp
        cases h
        cases hs
        cases ha
        refine ⟨rfl, rfl, rfl, rfl, hs1.1, ha1.1, hp.1.1.1.1.1, hp.1.1.1.1.2, fun hk => ?_, fun hk => ?_, fun hk => ?_⟩
        · have : ¬ c.policy.binding.keyRev < p.binding.keyRev := fun hl => hs1.2.2 hl hk
          simp [this]
        · have : ¬ c.policy.attKeyRev < p.attKeyRev := fun hl => ha1.2.2 hl hk
          simp [this]
        · rcases Nat.lt_or_ge c.policy.binding.keyRev p.binding.keyRev with hl | hl
          · exact hl
          · exact absurd (hs1.2.1 (by omega)) hk
      · cases h

/-- Per-transition safety of one control row against its predecessor. -/
structure Advance (o r : Row) : Prop where
  rev : r.rev = o.rev + 1
  seq : o.ctl.nextSeq ≤ r.ctl.nextSeq
  keyRev : o.ctl.policy.binding.keyRev ≤ r.ctl.policy.binding.keyRev
  /-- A revoked key stays revoked until the key itself changes to a later generation. -/
  signer : o.ctl.signerRevoked = true → r.ctl.signerRevoked = true ∨
    o.ctl.policy.binding.keyRev < r.ctl.policy.binding.keyRev
  attester : r.ctl.policy.attKey = o.ctl.policy.attKey → o.ctl.attesterRevoked = true →
    r.ctl.attesterRevoked = true

theorem step_advance {o : Row} (ho : j.current d = some o)
    (h : step env x a j d request act = some r) : Advance o r := by
  have f := step_facts h
  have hn := f.next
  have hr : r.rev = o.rev + 1 := by rw [f.rev, ho]; rfl
  rw [ho] at hn
  cases act with
  | configure p =>
    simp only [next] at hn
    split at hn
    · cases hn
    · simp only [Option.map_some, Option.bind_eq_some_iff] at hn
      obtain ⟨c, hc, hn⟩ := hn
      split at hn
      · simp only [Option.some.injEq, Prod.mk.injEq] at hn
        obtain ⟨rfl, _⟩ := hn
        obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11⟩ := configure_facts hc
        refine ⟨hr, by omega, by rw [h1]; exact h5, fun hrv => ?_, fun hk hrv => ?_⟩
        · rw [h1]
          by_cases hk : p.binding.key = o.ctl.policy.binding.key
          · left; rw [h9 hk]; exact hrv
          · right; exact h11 hk
        · rw [h1] at hk; rw [h10 hk]; exact hrv
      · cases hn
  | enroll e =>
    simp only [next, Option.bind_eq_some_iff] at hn
    obtain ⟨an, _, hn⟩ := hn
    split at hn
    · simp only [Option.some.injEq, Prod.mk.injEq] at hn
      obtain ⟨hctl, _⟩ := hn
      refine ⟨hr, by rw [← hctl]; simp, by rw [← hctl]; simp, fun hrv => ?_, fun _ hrv => ?_⟩
      · left; rw [← hctl]; exact hrv
      · rw [← hctl]; exact hrv
    · cases hn
  | revoke s t =>
    simp only [next] at hn
    split at hn
    · cases hn
    · simp only [Option.some.injEq, Prod.mk.injEq] at hn
      obtain ⟨hctl, _⟩ := hn
      refine ⟨hr, by rw [← hctl]; simp, by rw [← hctl]; simp, fun hrv => ?_, fun _ hrv => ?_⟩
      · left; rw [← hctl]; simp [hrv]
      · rw [← hctl]; simp [hrv]

/-- An enrollment advances the sequence by exactly one and needs unrevoked keys and a committed
anchor. -/
theorem step_enroll {o : Row} {e : Enrollment} (ho : j.current d = some o)
    (h : step env x a j d request (.enroll e) = some r) :
    r.ctl.nextSeq = o.ctl.nextSeq + 1 ∧ e.seq = o.ctl.nextSeq ∧ e.pred = o.ctl.pred ∧
    o.ctl.signerRevoked = false ∧ o.ctl.attesterRevoked = false ∧ e.attested = true ∧
    o.exec.height ≤ x.parents ∧ x.nowMs < e.expires := by
  have f := step_facts h
  have hn := f.next
  rw [ho] at hn
  simp only [next, Option.bind_eq_some_iff] at hn
  obtain ⟨an, han, hn⟩ := hn
  split at hn
  · rename_i hg
    simp only [Option.some.injEq, Prod.mk.injEq] at hn
    obtain ⟨hctl, _⟩ := hn
    have he := hg.1
    simp only [enrolls, fresh, Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq, decide_eq_true_eq] at he
    unfold anchorOf at han
    split at han
    · rename_i hc
      exact ⟨by rw [← hctl], he.1.1.1.2, he.1.1.2, he.1.1.1.1.1.1.1.1.1.2, he.1.1.1.1.1.1.1.1.2, he.2,
        hc.1, he.1.2.1.1.1.1.1.2⟩
    · cases han
  · cases hn

/-- Use requires a committed row, an active enrolled head, unrevoked keys and an unexpired record. -/
theorem useNow_facts {e : Enrollment} {hd : Head} (h : useNow env x r = some (e, hd)) :
    r.exec.height ≤ x.parents ∧ r.ctl.head = some hd ∧ r.enrollment = some e ∧
    r.ctl.signerRevoked = false ∧ r.ctl.attesterRevoked = false ∧ x.nowMs < e.expires ∧
    e.attested = true ∧ hd.record = e.record := by
  unfold useNow at h
  split at h
  · rename_i an h' e' han hh he
    split at h
    · rename_i hu
      cases h
      simp only [usable, fresh, Bool.and_eq_true, Bool.not_eq_true', beq_iff_eq, decide_eq_true_eq] at hu
      unfold anchorOf at han
      split at han
      · rename_i hc
        exact ⟨hc.1, hh, he, hu.1.1.1.1.1.1.1.1.1.1.1.1.1.1.1.2, hu.1.1.1.1.1.1.1.1.1.1.1.1.1.1.2,
          hu.1.2.1.1.1.1.1.2, hu.2, hu.1.1.1.1.1.1.1.2⟩
      · cases han
    · cases h
  · cases h

end Iroha.Isi.SorafsPin.Control
