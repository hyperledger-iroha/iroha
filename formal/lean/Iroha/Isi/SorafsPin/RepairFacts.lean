import Iroha.Isi.SorafsPin.RepairAppeal

/-!
# Every repair action keeps the task lifecycle and the status counters
-/

namespace Iroha.Isi.SorafsPin.Repair

variable {now : Nat} {permitted : AccountId → Bool} {a : AccountId} {t t' : Task} {st st' : Status}
  {x : Action}

theorem terminal_performed (hs : t.slash = none) {k : Kind} {g : Nat}
    (hk : k.isEscalated = false) (hl : holds t a g now = true) :
    Performed a now t (terminalTask t k g a now) := by
  obtain ⟨l, h1, h2, h3, h4⟩ := holds_some hl
  refine ⟨rfl, rfl, rfl, rfl, rfl, fun _ => rfl, ?_, fun k' hk' => ?_⟩
  · simp [terminalTask, hs, hk]
  · simp only [terminalTask, Option.some.injEq] at hk'
    subst hk'
    exact ⟨rfl, l, h1, h2, h3, h4⟩

theorem perform_facts (h : perform now permitted a t st x = some (t', st'))
    (hr : t.terminal = none) (hs : t.slash = none) : Performed a now t t' ∧ Counted t st t' st' := by
  cases x with
  | claim d =>
    simp only [perform] at h
    split at h
    · split at h
      · rename_i l hl
        split at h
        · cases h
        · split at h
          · cases h
            refine ⟨⟨rfl, rfl, rfl, rfl, rfl, by simp [hr], by simp [hr, hs], by simp [hr]⟩, ?_⟩
            constructor <;> simp [leaseW, termW, complW, failW, escW, slashW, appealW, hl, hr]
          · cases h
      · rename_i hl
        simp only [Option.map_eq_some_iff] at h
        obtain ⟨n, hn, h⟩ := h
        cases h
        refine ⟨⟨rfl, rfl, rfl, rfl, rfl, by simp [hr], by simp [hr, hs], by simp [hr]⟩, ?_⟩
        have := inc_some hn
        constructor <;> simp [leaseW, termW, complW, failW, escW, slashW, appealW, hl, hr, this]
    · cases h
  | renew g d =>
    simp only [perform] at h
    split at h
    · simp only [Option.map_eq_some_iff] at h
      obtain ⟨l, hl, h⟩ := h
      cases h
      refine ⟨⟨rfl, rfl, rfl, rfl, rfl, by simp [hr], by simp [hr, hs], by simp [hr]⟩, ?_⟩
      constructor <;> simp [leaseW, termW, complW, failW, escW, slashW, appealW, hl, hr]
    · cases h
  | complete g e =>
    simp only [perform] at h
    split at h
    · rename_i hc
      simp only [Bool.and_eq_true] at hc
      simp only [Option.bind_eq_some_iff, Option.map_eq_some_iff] at h
      obtain ⟨s1, h1, n, hn, h⟩ := h
      cases h
      obtain ⟨rfl, hpos⟩ := close_some h1
      obtain ⟨l, hl, _⟩ := holds_some hc.2
      have hn := inc_some hn
      simp only at hn
      refine ⟨terminal_performed hs rfl hc.2, ?_⟩
      constructor <;> simp [terminalTask, leaseW, termW, complW, failW, escW, slashW, appealW, hl, hr, hn]
      omega
    · cases h
  | fail g e =>
    simp only [perform] at h
    split at h
    · rename_i hc
      simp only [Bool.and_eq_true] at hc
      simp only [Option.bind_eq_some_iff, Option.map_eq_some_iff] at h
      obtain ⟨s1, h1, n, hn, h⟩ := h
      cases h
      obtain ⟨rfl, hpos⟩ := close_some h1
      obtain ⟨l, hl, _⟩ := holds_some hc.2
      have hn := inc_some hn
      simp only at hn
      refine ⟨terminal_performed hs rfl hc.2, ?_⟩
      constructor <;> simp [terminalTask, leaseW, termW, complW, failW, escW, slashW, appealW, hl, hr, hn]
      omega
    · cases h
  | escalate g p =>
    simp only [perform] at h
    split at h
    · rename_i hc
      simp only [Bool.and_eq_true] at hc
      simp only [Option.bind_eq_some_iff, Option.map_eq_some_iff] at h
      obtain ⟨s1, h1, n, hn, m, hm, h⟩ := h
      cases h
      obtain ⟨rfl, hpos⟩ := close_some h1
      obtain ⟨l, hl, ho, hg, hx⟩ := holds_some hc.1.2
      have hn := inc_some hn
      have hm := inc_some hm
      simp only at hn hm
      refine ⟨⟨rfl, rfl, rfl, rfl, rfl, fun _ => rfl, ?_, fun k hk => ?_⟩, ?_⟩
      · simp [terminalTask, Kind.isEscalated]
      · simp only [terminalTask, Option.some.injEq] at hk
        subst hk
        exact ⟨rfl, l, hl, ho, hg, hx⟩
      · constructor <;>
          simp [terminalTask, leaseW, termW, complW, failW, escW, slashW, appealW, hl, hr, hs, hn, hm]
        omega
    · cases h

theorem receipt_some {q : Request} (h : receipt t q now = some t') :
    t' = { t with receipts := t.receipts ++ [⟨q.key, q.digest, t.rev + 1⟩], rev := t.rev + 1,
                  updated := now } ∧ t.receipts.length < maxReceipts := by
  unfold receipt at h
  split at h
  · rename_i hc; cases h; exact ⟨rfl, hc.1⟩
  · cases h

/-- `Performed` without the fields the receipt rewrites. -/
structure Outcome (a : AccountId) (now : Nat) (t t' : Task) : Prop where
  source : t'.source = t.source
  report : t'.report = t.report
  exclusive : t'.terminal.isSome = true → t'.lease = none
  slash : t'.slash.isSome = true ↔ ∃ k, t'.terminal = some k ∧ k.kind.isEscalated = true
  appeal : t'.appeal = t.appeal
  owner : ∀ k, t'.terminal = some k → k.by_ = a ∧ ∃ l, t.lease = some l ∧ l.owner = a ∧
    l.gen = k.gen ∧ now < l.expires

/-- The complete description of one applied action. -/
structure Applied (w : World State) (a : AccountId) (q : Request) (t t' : Task) (st st' : Status) :
    Prop where
  permitted : w.authz.holds a (worker t.report.provider) = true
  rev : q.expectedRev = t.rev
  live : t.terminal = none
  time : t.updated ≤ w.fam.nowMs
  status : w.fam.status = some st
  outcome : Outcome a w.fam.nowMs t t'
  counted : Counted t st t' st'
  nextRev : t'.rev = t.rev + 1
  receipts : t'.receipts = t.receipts ++ [⟨q.key, q.digest, t.rev + 1⟩]
  room : t.receipts.length < maxReceipts
  updated : t'.updated = w.fam.nowMs ∧ st'.updated = w.fam.nowMs ∧ st.updated ≤ w.fam.nowMs

theorem act_facts {env : Env} {w : World State} {q : Request} {y : Task × Status}
    (h : act env w a q t x = some y) (hs : t.terminal = none → t.slash = none) :
    ∃ st, Applied w a q t y.1 st y.2 := by
  unfold act at h
  split at h
  · rename_i hg
    simp only [Option.bind_eq_some_iff] at h
    obtain ⟨st, hst, h⟩ := h
    split at h
    · rename_i hu
      simp only [Option.bind_eq_some_iff] at h
      obtain ⟨z, hz, t', ht', h⟩ := h
      split at h
      · cases h
        obtain ⟨p, c⟩ := perform_facts (t' := z.1) (st' := z.2) hz hg.2.2.1 (hs hg.2.2.1)
        obtain ⟨rfl, hroom⟩ := receipt_some ht'
        refine ⟨st, hg.1, hg.2.1, hg.2.2.1, hg.2.2.2, hst,
          ⟨p.source, p.report, p.exclusive, p.slash, p.appeal, p.owner⟩,
          ⟨c.1, c.2, c.3, c.4, c.5, c.6, c.7, c.8⟩, ?_, ?_, ?_, rfl, rfl, hu⟩
        · show z.1.rev + 1 = _; rw [p.rev]
        · show z.1.receipts ++ [⟨q.key, q.digest, z.1.rev + 1⟩] = _; rw [p.receipts, p.rev]
        · rw [p.receipts] at hroom; exact hroom
      · cases h
    · cases h
  · cases h

/-- What one appeal did. -/
theorem appeal_facts {env : Env} {s : State} {q : Request} {ev : Nat} {rs : Reason}
    {y : Task × Status} (h : appeal env s a q t ev rs = some y) :
    ∃ st sl, s.status = some st ∧ t.slash = some sl ∧ t.appeal = none ∧ q.expectedRev = t.rev ∧
      s.owners t.report.provider = some a ∧ y.1.rev = t.rev + 1 ∧
      y.1.receipts = t.receipts ++ [⟨q.key, q.digest, t.rev + 1⟩] ∧
      t.receipts.length < maxReceipts ∧ y.1.terminal = t.terminal ∧ y.1.slash = t.slash ∧
      y.1.lease = t.lease ∧ y.1.source = t.source ∧ y.1.report = t.report ∧
      (∃ p, y.1.appeal = some p ∧ p.appellant = a ∧ p.slash = sl.digest) ∧ Counted t st y.1 y.2 := by
  unfold appeal at h
  split at h
  · rename_i sl term st hsl hterm hst
    split at h
    · rename_i hg
      simp only [Option.bind_eq_some_iff] at h
      obtain ⟨t', ht', n, hn, h⟩ := h
      split at h
      · cases h
        obtain ⟨rfl, hroom⟩ := receipt_some ht'
        have hn := inc_some hn
        refine ⟨st, sl, hst, hsl, hg.2.2.1, hg.1, hg.2.1, rfl, rfl, hroom, rfl, rfl, rfl, rfl, rfl,
          ⟨_, rfl, rfl, rfl⟩, ?_⟩
        constructor <;> simp [leaseW, termW, complW, failW, escW, slashW, appealW, hg.2.2.1, hn]
      · cases h
    · cases h
  · cases h

end Iroha.Isi.SorafsPin.Repair
