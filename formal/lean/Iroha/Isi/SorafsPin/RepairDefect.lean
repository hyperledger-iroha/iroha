import Iroha.Isi.SorafsPin.RepairReach

/-!
# Repair ledger: authority, replay and the receipt-budget defect
-/

namespace Iroha.Isi.SorafsPin.Repair

variable {env : Env} {a : AccountId} {q : Request} {w w' : World State}

/-! ## Defect: spending the receipt budget strands a task for ever -/

/-- A live, unslashed task whose receipt budget leaves no room for a claim and whose lease is over. -/
structure Stranded (s : State) (id : Nat) (t : Task) : Prop where
  stored : s.tasks.get id = some t
  live : t.terminal = none
  slash : t.slash = none
  spent : 62 ≤ t.receipts.length
  over : ∀ l, t.lease = some l → l.expires ≤ s.nowMs

theorem Stranded.no_action {t : Task} (h : Stranded w.fam q.ticket t) (x : Action) :
    act env w a q t x = none := by
  have hold : ∀ g, holds t a g w.fam.nowMs = false := by
    intro g
    unfold holds
    cases hl : t.lease with
    | none => rfl
    | some l =>
      have := h.over l hl
      have : ¬ w.fam.nowMs < l.expires := by omega
      simp [this]
  have hroom : room t 2 = false := by
    have := h.spent
    have hn : ¬ t.receipts.length + 1 + 2 ≤ maxReceipts := by simp only [maxReceipts]; omega
    simp [room, hn]
  have hp : ∀ st, perform w.fam.nowMs (fun b => w.authz.holds b (worker t.report.provider)) a t st x = none := by
    intro st
    cases x <;> simp [perform, hold, hroom]
  unfold act
  split
  · cases w.fam.status with
    | none => rfl
    | some st => simp [hp]
  · rfl

theorem Stranded.step {t : Task} {id : Nat} (h : Stranded w.fam id t) (hs : Step env w w') :
    Stranded w'.fam id t := by
  cases hs with
  | submit hx =>
    obtain ⟨cm, ⟨_, rfl⟩ | ⟨st, f, rfl⟩⟩ := (Submit.exec_ok_iff ..).1 hx
    · exact h
    · rename_i r
      have : ¬ r.ticket = id := fun he => by have := f.ticket; rw [he, h.stored] at this; cases this
      exact ⟨by simp [submitted, this, h.stored], h.live, h.slash, h.spent, h.over⟩
  | act hx =>
    obtain ⟨hq, hn, u, hu, ⟨_, rfl⟩ | ⟨hk, y, hy, rfl⟩⟩ := (Act.exec_ok_iff ..).1 hx
    · exact h
    · rename_i x b q
      by_cases hid : q.ticket = id
      · subst hid
        rw [h.stored] at hu; cases hu
        rw [h.no_action x] at hy; cases hy
      · exact ⟨by simp [acted, hid, h.stored], h.live, h.slash, h.spent, h.over⟩
  | appeal hx =>
    obtain ⟨hq, hn, u, hu, ⟨_, rfl⟩ | ⟨hk, y, hy, rfl⟩⟩ := (Appeal.exec_ok_iff ..).1 hx
    · exact h
    · rename_i q _ _
      by_cases hid : q.ticket = id
      · subst hid
        rw [h.stored] at hu; cases hu
        obtain ⟨_, sl, _, hsl, _⟩ := appeal_facts hy
        rw [h.slash] at hsl; cases hsl
      · exact ⟨by simp [acted, hid, h.stored], h.live, h.slash, h.spent, h.over⟩
  | other h1 _ h3 =>
    exact ⟨by rw [h1]; exact h.stored, h.live, h.slash, h.spent, fun l hl => Nat.le_trans (h.over l hl) h3⟩

/-- No sequence of instructions, by any accounts, ever completes, fails or escalates a stranded task:
it keeps its lease row, its outcome stays open and no slash can be proposed. -/
theorem Act.stranded_counterexample {t : Task} {id : Nat} (h : Stranded w.fam id t)
    (hr : Reachable env w w') : w'.fam.tasks.get id = some t ∧
    ∀ x b p, p.ticket = id → used t p.key = none → ¬ ∃ v, (Act.exec env x b p).run w' = .ok ((), v) := by
  have hs : Stranded w'.fam id t := by
    induction hr with
    | refl => exact h
    | step _ hx ih => exact ih.step hx
  refine ⟨hs.stored, fun x b p hp hk => ?_⟩
  rintro ⟨v, hv⟩
  subst hp
  obtain ⟨_, _, u, hu, ⟨hc, _⟩ | ⟨_, y, hy, _⟩⟩ := (Act.exec_ok_iff ..).1 hv
  · rw [hs.stored] at hu; cases hu; rw [hk] at hc; cases hc
  · rw [hs.stored] at hu; cases hu; rw [hs.no_action x] at hy; cases hy

/-- The task after one accepted renewal. -/
def renewed (t : Task) (l : Lease) (q : Request) (now d : Nat) : Task :=
  { t with
    lease := some { l with renewed := now, expires := now + d }
    receipts := t.receipts ++ [⟨q.key, q.digest, t.rev + 1⟩], rev := t.rev + 1, updated := now }

/-- A lease holder reaches that state alone: while fewer than 62 receipts are used, each renewal (even
several in one block) is accepted and spends one receipt. -/
theorem Act.renew_spends_budget {t : Task} {st : Status} {l : Lease} {g d : Nat}
    (ht : w.fam.tasks.get q.ticket = some t) (hq : q.ok = true) (hn : w.fam.nowMs ≠ 0)
    (hu : used t q.key = none) (hp : w.authz.holds a (worker t.report.provider) = true)
    (hr : q.expectedRev = t.rev) (hl : t.terminal = none) (htm : t.updated ≤ w.fam.nowMs)
    (hst : w.fam.status = some st) (hsu : st.updated ≤ w.fam.nowMs) (hlease : t.lease = some l)
    (hh : holds t a g w.fam.nowMs = true) (hd : durationOk d = true) (hov : w.fam.nowMs + d ≤ u64Max)
    (hlen : t.receipts.length < 62) (hrv : t.rev + 1 ≤ u64Max)
    (hrec : env.record (renewed t l q w.fam.nowMs d) = true) (hap : env.appends w.fam = true) :
    ∃ v, (Act.exec env (.renew g d) a q).run w = .ok ((), v) ∧
      v.fam.tasks.get q.ticket = some (renewed t l q w.fam.nowMs d) ∧
      (renewed t l q w.fam.nowMs d).receipts.length = t.receipts.length + 1 := by
  have hroom : room t 2 = true := by simp only [room, maxReceipts, decide_eq_true_eq]; omega
  have hperf : perform w.fam.nowMs (fun b => w.authz.holds b (worker t.report.provider)) a t st (.renew g d) =
      some ({ t with lease := some { l with renewed := w.fam.nowMs, expires := w.fam.nowMs + d } }, st) := by
    simp [perform, hroom, hd, hh, hov, hlease]
  have hmax : t.receipts.length < maxReceipts := by simp only [maxReceipts]; omega
  have hact : act env w a q t (.renew g d) = some
      (renewed t l q w.fam.nowMs d, { st with updated := w.fam.nowMs }) := by
    have hrc : receipt { t with lease := some { l with renewed := w.fam.nowMs, expires := w.fam.nowMs + d } } q
        w.fam.nowMs = some (renewed t l q w.fam.nowMs d) := by simp [receipt, hmax, hrv, renewed]
    unfold act
    rw [if_pos ⟨hp, hr, hl, htm⟩, hst]
    simp only [Option.bind_some, if_pos hsu, hperf, hrc, hrec, hap, Bool.and_self, if_true]
  exact ⟨_, (Act.exec_ok_iff ..).2 ⟨hq, hn, t, ht, Or.inr ⟨hu, _, hact, rfl⟩⟩,
    by simp [acted], by simp [renewed]⟩

/-! ## Submission, actions and appeals -/

/-- Only a registered account that is the report's auditor and holds the provider's worker permission
submits (genesis may seed without the permission). -/
theorem Submit.authority {source r} (h : (Submit.exec env a source r).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ r.auditor = a ∧
    (w.fam.genesis = true ∨ w.authz.holds a (worker r.provider) = true) := by
  obtain ⟨cm, _⟩ := (Submit.exec_ok_iff ..).1 h
  exact ⟨cm.account, cm.auditor, cm.permitted⟩

/-- One source identity admits one report, once. -/
theorem Submit.no_replay {source r r'} {b : AccountId}
    (h : (Submit.exec env a source r).run w = .ok ((), w')) :
    ∀ v, (Submit.exec env b source r').run w' = .ok ((), v) → v = w' ∧ r'.payload = r.payload := by
  intro v hv
  have hs : ∃ t, w'.fam.sources source = some (t, r.payload) := by
    obtain ⟨_, ⟨⟨x, t, hx, _, hp, _⟩, rfl⟩ | ⟨st, f, rfl⟩⟩ := (Submit.exec_ok_iff ..).1 h
    · exact ⟨x.1, by rw [hx, ← hp]⟩
    · exact ⟨r.ticket, by simp [submitted]⟩
  obtain ⟨tk, hs⟩ := hs
  obtain ⟨_, ⟨⟨x, t, hx, _, hp, _⟩, hw⟩ | ⟨st, f, _⟩⟩ := (Submit.exec_ok_iff ..).1 hv
  · rw [hs] at hx; cases hx
    exact ⟨hw, hp.symm⟩
  · have := f.unbound; rw [hs] at this; cases this

/-- Every applied action needs the current worker permission, the exact revision and a live task; a
terminal outcome needs the caller's own unexpired lease at that generation. -/
theorem Act.authority {x} (h : (Act.exec env x a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    w' = w ∨ ∃ t u, w.fam.tasks.get q.ticket = some t ∧ w'.fam.tasks.get q.ticket = some u ∧
      w.authz.holds a (worker t.report.provider) = true ∧ q.expectedRev = t.rev ∧ t.terminal = none ∧
      u.rev = t.rev + 1 ∧ ∀ k, u.terminal = some k → k.by_ = a ∧
        ∃ l, t.lease = some l ∧ l.owner = a ∧ l.gen = k.gen ∧ w.fam.nowMs < l.expires := by
  obtain ⟨_, _, t, ht, ⟨_, hw⟩ | ⟨_, y, hy, rfl⟩⟩ := (Act.exec_ok_iff ..).1 h
  · exact Or.inl hw
  · obtain ⟨st, f⟩ := act_facts hy (slash_none (ok.tasks _ _ ht).1)
    exact Or.inr ⟨t, y.1, ht, by simp [acted], f.permitted, f.rev, f.live, f.nextRev, f.outcome.owner⟩

/-- An idempotency key is spent once: a later use of it changes nothing. -/
theorem Act.no_replay {x x'} {b : AccountId} {p : Request} (h : (Act.exec env x a q).run w = .ok ((), w'))
    (ok : Ok w.fam) (hp : p.ticket = q.ticket) (hk : p.key = q.key) :
    ∀ v, (Act.exec env x' b p).run w' = .ok ((), v) → v = w' := by
  intro v hv
  have hu : ∀ t, w'.fam.tasks.get q.ticket = some t → used t q.key ≠ none := by
    obtain ⟨_, _, t, ht, ⟨hc, rfl⟩ | ⟨_, y, hy, rfl⟩⟩ := (Act.exec_ok_iff ..).1 h
    · intro u hu; rw [ht] at hu; cases hu; rw [hc]; simp
    · obtain ⟨st, f⟩ := act_facts hy (slash_none (ok.tasks _ _ ht).1)
      intro u hu
      simp [acted] at hu; subst hu
      simp only [used, f.receipts, ne_eq, Option.map_eq_none_iff, List.find?_eq_none]
      intro hc
      exact hc ⟨q.key, q.digest, t.rev + 1⟩ (by simp) (by simp)
  obtain ⟨_, _, t, ht, ⟨_, hw⟩ | ⟨hn, _⟩⟩ := (Act.exec_ok_iff ..).1 hv
  · exact hw
  · rw [hp] at ht; rw [hk] at hn; exact absurd hn (hu t ht)

/-- Only the provider's registered owner appeals, only a slash, and only once. -/
theorem Appeal.authority {ev rs} (h : (Appeal.exec env a q ev rs).run w = .ok ((), w')) :
    w' = w ∨ ∃ t sl u, w.fam.tasks.get q.ticket = some t ∧ t.slash = some sl ∧ t.appeal = none ∧
      w.fam.owners t.report.provider = some a ∧ w'.fam.tasks.get q.ticket = some u ∧
      u.terminal = t.terminal ∧ ∃ p, u.appeal = some p ∧ p.appellant = a ∧ p.slash = sl.digest := by
  obtain ⟨_, _, t, ht, ⟨_, hw⟩ | ⟨_, y, hy, rfl⟩⟩ := (Appeal.exec_ok_iff ..).1 h
  · exact Or.inl hw
  · obtain ⟨st, sl, _, hsl, hap, _, ho, _, _, _, h4, _, _, _, _, hp, _⟩ := appeal_facts hy
    exact Or.inr ⟨t, sl, y.1, ht, hsl, hap, ho, by simp [acted], h4, hp⟩

end Iroha.Isi.SorafsPin.Repair
