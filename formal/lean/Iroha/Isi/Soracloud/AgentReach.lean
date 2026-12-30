import Iroha.Isi.Soracloud.AgentLease
import Iroha.Isi.Soracloud.AgentApprove
import Iroha.Isi.Soracloud.AgentMail
import Iroha.Isi.Soracloud.AgentExecution

/-! # Apartment invariant over every reachable state -/

namespace Iroha.Isi.Soracloud.Agent

/-- One stored apartment: keyed by its name, ordered mailbox, exact byte accounting inside the quota,
budget spent plus remaining equal to the ceiling, and checkpoint keys not from the future. -/
structure RowGood (s : State) (k : Nat) (r : Apartment) : Prop where
  name : r.manifest.name = k
  mail : MailGood s r
  acct : Accounted r
  keys : ∀ q ∈ r.keySizes, q.1 ≤ s.seq

def Good (s : State) : Prop := ∀ k r, s.agents.apartments k = some r → RowGood s k r

theorem Good.keyed {s : State} (h : Good s) : Keyed s := fun k r hr => (h k r hr).name
theorem Good.mails {s : State} (h : Good s) : AllMail s := fun k r hr => (h k r hr).mail

/-- A row that kept these fields stays good under a later sequence. -/
theorem RowGood.later {s s' : State} {k : Nat} {r r' : Apartment} (h : RowGood s k r)
    (hs : s.seq ≤ s'.seq) (e1 : r'.manifest = r.manifest) (e2 : r'.mailbox = r.mailbox)
    (e3 : r'.totalBytes = r.totalBytes) (e4 : r'.keySizes = r.keySizes)
    (e5 : r'.remaining = r.remaining) (e6 : r'.runs = r.runs) (e7 : r'.ceiling = r.ceiling) :
    RowGood s' k r' := by
  refine ⟨by rw [e1]; exact h.name, Enqueue.later_good h.mail e2 hs, ⟨?_, ?_, ?_⟩, ?_⟩
  · rw [e3, e4]; exact h.acct.bytes
  · rw [e3, e1]; exact h.acct.quota
  · rw [e5, e6, e7]; exact h.acct.budget
  · intro q hq; rw [e4] at hq; exact Nat.le_trans (h.keys q hq) hs

/-- A single-row commit. -/
theorem commit_good {s : State} {r : Apartment} {e : AgentEvent} (hg : Good s) (hle : s.seq ≤ e.seq)
    (hr : RowGood (s.commitAgent r e) r.manifest.name r) : Good (s.commitAgent r e) := by
  intro k q hq
  by_cases hk : k = r.manifest.name
  · subst hk
    have : r = q := Option.some.inj ((upd_same _ _ _).symm.trans hq)
    exact this ▸ hr
  · exact (hg k q ((upd_other _ _ hk).symm.trans hq)).later hle rfl rfl rfl rfl rfl rfl rfl

theorem seq_le {s : State} {n : Nat} (h : s.next = some n) : s.seq ≤ n := by
  rw [(State.next_eq h).2]; exact Nat.le_succ _

/-- A commit that keeps the accounted fields of a stored row. -/
theorem same_good {s : State} {k n : Nat} {r r' : Apartment} {e : AgentEvent} (hg : Good s)
    (hr : s.agents.apartments k = some r) (hn : s.next = some n) (he : e.seq = n)
    (e1 : r'.manifest = r.manifest) (e2 : r'.mailbox = r.mailbox)
    (e3 : r'.totalBytes = r.totalBytes) (e4 : r'.keySizes = r.keySizes)
    (e5 : r'.remaining = r.remaining) (e6 : r'.runs = r.runs) (e7 : r'.ceiling = r.ceiling) :
    Good (s.commitAgent r' e) ∧ s.seq < (s.commitAgent r' e).seq := by
  have hle : s.seq ≤ e.seq := he ▸ seq_le hn
  refine ⟨commit_good hg hle ?_, ?_⟩
  · have := (hg k r hr).name
    rw [e1, this]
    exact (hg k r hr).later hle e1 e2 e3 e4 e5 e6 e7
  · show s.seq < e.seq
    rw [he, (State.next_eq hn).2]; exact Nat.lt_succ_self _

/-- Every apartment command. -/
inductive Step : W → W → Prop
  | deploy {a x w w'} : (Deploy.exec a x).run w = .ok ((), w') → Step w w'
  | renew {a x w w'} : (Renew.exec a x).run w = .ok ((), w') → Step w w'
  | restart {a x w w'} : (Restart.exec a x).run w = .ok ((), w') → Step w w'
  | revoke {a x w w'} : (Revoke.exec a x).run w = .ok ((), w') → Step w w'
  | request {a x w w'} : (Request.exec a x).run w = .ok ((), w') → Step w w'
  | approve {a x w w'} : (Approve.exec a x).run w = .ok ((), w') → Step w w'
  | enqueue {a x w w'} : (Enqueue.exec a x).run w = .ok ((), w') → Step w w'
  | ack {a x w w'} : (Ack.exec a x).run w = .ok ((), w') → Step w w'
  | allow {a x w w'} : (Allow.exec a x).run w = .ok ((), w') → Step w w'
  | run {a x w w'} : (Run.exec a x).run w = .ok ((), w') → Step w w'
  | execution {a x w w'} : (Execution.exec a x).run w = .ok ((), w') → Step w w'

theorem enqueue_good {a x} {w w' : W} (h : (Enqueue.exec a x).run w = .ok ((), w'))
    (hg : Good w.fam) : Good w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨hm, hseq⟩ := Enqueue.ordered h hg.mails
  obtain ⟨_, _, _, _, n, hn, snd, hs, _, _, rcv, hr, _, _, rfl⟩ := (Enqueue.ok ..).1 h
  refine ⟨fun k q hq => ?_, by rw [hseq]; exact Nat.lt_succ_self _⟩
  have hmq := hm k q hq
  have hle := seq_le hn
  have hrs := hg _ _ hs
  -- every stored row keeps its accounted fields; only the queue of the recipient grows
  have key : ∃ r, w.fam.agents.apartments k = some r ∧ q.manifest = r.manifest ∧
      q.totalBytes = r.totalBytes ∧ q.keySizes = r.keySizes ∧ q.remaining = r.remaining ∧
      q.runs = r.runs ∧ q.ceiling = r.ceiling := by
    revert hq
    unfold Enqueue.after
    split
    · intro hq
      by_cases e : k = (Enqueue.push snd x n).manifest.name
      · have : Enqueue.push snd x n = q := by
          subst e; exact Option.some.inj ((upd_same _ _ _).symm.trans hq)
        subst this
        have : k = x.source := e.trans hrs.name
        exact ⟨snd, this ▸ hs, rfl, rfl, rfl, rfl, rfl, rfl⟩
      · exact ⟨q, (upd_other _ _ e).symm.trans hq, rfl, rfl, rfl, rfl, rfl, rfl⟩
    · rename_i hne
      intro hq
      have hrcv : w.fam.agents.apartments x.target = some rcv := by
        unfold Enqueue.recipient at hr
        rw [if_neg hne] at hr
        exact (Option.filter_eq_some_iff.1 hr).1
      by_cases e : k = rcv.manifest.name
      · have : Enqueue.push rcv x n = q := by
          subst e; exact Option.some.inj ((upd_same _ _ _).symm.trans hq)
        subst this
        have : k = x.target := e.trans (hg _ _ hrcv).name
        exact ⟨rcv, this ▸ hrcv, rfl, rfl, rfl, rfl, rfl, rfl⟩
      · have hq := (upd_other _ _ e).symm.trans hq
        by_cases e2 : k = snd.manifest.name
        · have : snd.touch n = q := by
            subst e2; exact Option.some.inj ((upd_same _ _ _).symm.trans hq)
          subst this
          have : k = x.source := e2.trans hrs.name
          exact ⟨snd, this ▸ hs, rfl, rfl, rfl, rfl, rfl, rfl⟩
        · exact ⟨q, (upd_other _ _ e2).symm.trans hq, rfl, rfl, rfl, rfl, rfl, rfl⟩
  obtain ⟨r, hk, e1, e3, e4, e5, e6, e7⟩ := key
  have hg' := hg k r hk
  refine ⟨by rw [e1]; exact hg'.name, hmq, ⟨?_, ?_, ?_⟩, fun y hy => ?_⟩
  · rw [e3, e4]; exact hg'.acct.bytes
  · rw [e3, e1]; exact hg'.acct.quota
  · rw [e5, e6, e7]; exact hg'.acct.budget
  · rw [e4] at hy
    rw [hseq]; exact Nat.le_succ_of_le (hg'.keys y hy)

theorem ack_good {a x} {w w' : W} (h : (Ack.exec a x).run w = .ok ((), w')) (hg : Good w.fam) :
    Good w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨hm, hseq, _⟩ := Ack.consumes h hg.mails hg.keyed
  obtain ⟨_, _, _, n, hn, r, hr, _, _, _, _, rfl⟩ := (Ack.ok ..).1 h
  refine ⟨commit_good hg (seq_le hn) ?_, by rw [hseq]; exact Nat.lt_succ_self _⟩
  have hr' := hg _ _ hr
  refine ⟨rfl, hm _ _ (upd_same _ _ _), ⟨hr'.acct.bytes, hr'.acct.quota, hr'.acct.budget⟩,
    fun q hq => Nat.le_trans (hr'.keys q hq) (seq_le hn)⟩

theorem run_good {a x} {w w' : W} (h : (Run.exec a x).run w = .ok ((), w')) (hg : Good w.fam) :
    Good w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨r, r', hr, hr', _, hacct, hseq⟩ := Run.spends h hg.keyed fun r hr => (hg _ _ hr).keys
  obtain ⟨_, _, _, _, n, hn, r₀, hr₀, _, _, u, _, _, _, t, _, _, _, rfl⟩ := (Run.ok ..).1 h
  rw [hr] at hr₀; cases hr₀
  have hgr := hg _ _ hr
  have hrow : Run.row r x t n = r' := by
    have : (w.fam.commitAgent (Run.row r x t n) (Run.ev w.fam r n)).agents.apartments x.apartment =
        some (Run.row r x t n) := by rw [← hgr.name]; exact upd_same _ _ _
    exact Option.some.inj (this.symm.trans hr')
  subst hrow
  refine ⟨commit_good hg (seq_le hn) ?_, by rw [hseq]; exact Nat.lt_succ_self _⟩
  refine ⟨rfl, Enqueue.later_good hgr.mail rfl (seq_le hn), hacct hgr.acct, fun q hq => ?_⟩
  rcases List.mem_cons.1 (show q ∈ (n, x.size) :: mapDel r.keySizes n from hq) with rfl | hq
  · exact Nat.le_refl _
  · exact Nat.le_trans (hgr.keys q (List.mem_filter.1 hq).1) (seq_le hn)

theorem Step.good {w w' : W} (h : Step w w') (hg : Good w.fam) :
    Good w'.fam ∧ w.fam.seq < w'.fam.seq := by
  cases h with
  | @deploy a x _ _ h =>
    obtain ⟨_, _, _, _, _, hf, e, he, n, hn, _, rfl⟩ := (Deploy.ok ..).1 h
    refine ⟨commit_good hg (seq_le hn) ⟨rfl, ⟨List.Pairwise.nil, fun m hm => by cases hm⟩,
      ⟨rfl, Nat.zero_le _, rfl⟩, fun q hq => by cases hq⟩, ?_⟩
    show w.fam.seq < n
    rw [(State.next_eq hn).2]; exact Nat.lt_succ_self _
  | renew h =>
    obtain ⟨_, _, _, _, r, hr, e, _, n, hn, _, rfl⟩ := (Renew.ok ..).1 h
    exact same_good hg hr hn rfl rfl rfl rfl rfl rfl rfl rfl
  | restart h =>
    obtain ⟨_, _, _, n, hn, r, hr, _, _, rfl⟩ := (Restart.ok ..).1 h
    exact same_good hg hr hn rfl rfl rfl rfl rfl rfl rfl rfl
  | revoke h =>
    obtain ⟨_, _, _, n, hn, r, hr, _, _, _, rfl⟩ := (Revoke.ok ..).1 h
    exact same_good hg hr hn rfl rfl rfl rfl rfl rfl rfl rfl
  | request h =>
    obtain ⟨_, _, _, _, d, _, _, _, _, n, hn, r, hr, _, _, _, l, _, _, _, t, _, _, _, rfl⟩ :=
      (Request.ok ..).1 h
    refine same_good hg hr hn rfl ?_ ?_ ?_ ?_ ?_ ?_ ?_ <;> (unfold Request.row; split <;> rfl)
  | approve h =>
    obtain ⟨_, _, _, n, hn, r, hr, _, _, q, _, _, _, _, l, _, _, _, t, _, _, _, rfl⟩ := (Approve.ok ..).1 h
    exact same_good hg hr hn rfl rfl rfl rfl rfl rfl rfl rfl
  | enqueue h => exact enqueue_good h hg
  | ack h => exact ack_good h hg
  | allow h =>
    obtain ⟨_, _, _, n, hn, r, hr, _, _, _, _, rfl⟩ := (Allow.ok ..).1 h
    exact same_good hg hr hn rfl rfl rfl rfl rfl rfl rfl rfl
  | run h => exact run_good h hg
  | execution h =>
    obtain ⟨_, _, _, n, hn, r, hr, u, _, _, _, _, _, _, _, _, rfl⟩ := (Execution.ok ..).1 h
    exact same_good hg hr hn rfl rfl rfl rfl rfl rfl rfl rfl

inductive Reach (w₀ : W) : W → Prop
  | refl : Reach w₀ w₀
  | step {w w'} : Reach w₀ w → Step w w' → Reach w₀ w'

theorem Reach.good {w₀ w : W} (h : Reach w₀ w) (h₀ : Good w₀.fam) : Good w.fam := by
  induction h with
  | refl => exact h₀
  | step _ hs ih => exact (hs.good ih).1

end Iroha.Isi.Soracloud.Agent
