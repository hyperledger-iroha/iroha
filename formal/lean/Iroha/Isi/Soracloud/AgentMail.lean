import Iroha.Isi.Soracloud.AgentBase

/-!
# Apartment mailboxes

`EnqueueSoracloudAgentMessage` and `AcknowledgeSoracloudAgentMessage`. A message id
`<recipient>:mail:<sequence>` is represented by its sequence.
-/

namespace Iroha.Isi.Soracloud.Agent

/-- Queued messages carry their enqueue sequence as id and stand in strictly increasing order. -/
structure MailGood (s : State) (r : Apartment) : Prop where
  order : (r.mailbox.map (·.seq)).Pairwise (· < ·)
  ids : ∀ m ∈ r.mailbox, m.id = m.seq ∧ m.seq ≤ s.seq

def AllMail (s : State) : Prop := ∀ k r, s.agents.apartments k = some r → MailGood s r

namespace Enqueue
structure Args where
  source : Nat
  target : Nat
  channel : Nat
  payload : Nat
  payloadBytes : Nat
  signed : AccountId → Bool
  fmtOk : Bool

def push (r : Apartment) (x : Args) (n : Nat) : Apartment :=
  Apartment.touch { r with mailbox := r.mailbox ++ [⟨n, x.source, x.channel, x.payload, n⟩] } n

def ev (s : State) (r : Apartment) (n : Nat) : AgentEvent :=
  { event s r .messageEnqueued n with requestId := some n }

def after (s : State) (x : Args) (snd rcv : Apartment) (n : Nat) : State :=
  if x.source = x.target then s.commitAgent (push snd x n) (ev s snd n)
  else { s with
    seq := n
    agents := { apartments := upd (upd s.agents.apartments snd.manifest.name (some (snd.touch n)))
                  rcv.manifest.name (some (push rcv x n))
                events := ev s rcv n :: s.agents.events } }

/-- The recipient row: the sender itself, or another live apartment. -/
def recipient (s : State) (x : Args) (snd : Apartment) : Option Apartment :=
  if x.source = x.target then some snd
  else (s.agents.apartments x.target).filter (·.live s.env.height)

def rowsOk (s : State) (x : Args) (snd rcv : Apartment) (n : Nat) : Bool :=
  (decide (x.source = x.target) || (snd.touch n).valid) && accepts (push rcv x n) (ev s rcv n)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.fmtOk && decide (x.payloadBytes ≤ 8192)) .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let snd ← expect (w.fam.agents.apartments x.source) .notFound
  require (snd.live w.fam.env.height) .policy
  require (snd.can mailboxSend) .policy
  let rcv ← expect (recipient w.fam x snd) .policy
  require (rcv.can mailboxReceive) .policy
  require (rowsOk w.fam x snd rcv n) .malformed
  setFam (after w.fam x snd rcv n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.payloadBytes ≤ 8192 ∧ x.signed a = true ∧
  ∃ n, w.fam.next = some n ∧ ∃ snd, w.fam.agents.apartments x.source = some snd ∧
  snd.live w.fam.env.height = true ∧ snd.can mailboxSend = true ∧
  ∃ rcv, recipient w.fam x snd = some rcv ∧ rcv.can mailboxReceive = true ∧
  rowsOk w.fam x snd rcv n = true ∧ w' = { w with fam := after w.fam x snd rcv n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.2.1⟩

theorem push_good {s : State} {r : Apartment} {x : Args} {n : Nat} (h : MailGood s r)
    (hn : s.seq < n) {s' : State} (hs : s'.seq = n) : MailGood s' (push r x n) := by
  refine ⟨?_, ?_⟩
  · show (List.map (·.seq) (r.mailbox ++ [_])).Pairwise (· < ·)
    rw [List.map_append, List.pairwise_append]
    refine ⟨h.order, List.pairwise_singleton _ _, ?_⟩
    intro a ha b hb
    obtain ⟨m, hm, rfl⟩ := List.mem_map.1 ha
    have hb' : b = n := by simpa using hb
    rw [hb']
    exact Nat.lt_of_le_of_lt (h.ids m hm).2 hn
  · intro m hm
    rcases List.mem_append.1 (show m ∈ r.mailbox ++ [_] from hm) with hm | hm
    · exact ⟨(h.ids m hm).1, hs ▸ Nat.le_of_lt (Nat.lt_of_le_of_lt (h.ids m hm).2 hn)⟩
    · rw [List.mem_singleton.1 hm]; exact ⟨rfl, hs ▸ Nat.le_refl _⟩

theorem later_good {s s' : State} {r r' : Apartment} (h : MailGood s r) (hm : r'.mailbox = r.mailbox)
    (hs : s.seq ≤ s'.seq) : MailGood s' r' :=
  ⟨hm ▸ h.order, fun m hmem => ⟨(h.ids m (hm ▸ hmem)).1,
    Nat.le_trans (h.ids m (hm ▸ hmem)).2 hs⟩⟩

/-- A message is appended under a fresh, larger id: every queue stays in strict sequence order. -/
theorem ordered {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hg : AllMail w.fam) :
    AllMail w'.fam ∧ w'.fam.seq = w.fam.seq + 1 := by
  obtain ⟨_, _, _, _, n, hn, snd, hs, _, _, rcv, hr, _, _, rfl⟩ := (ok ..).1 h
  have hlt : w.fam.seq < n := by rw [(State.next_eq hn).2]; exact Nat.lt_succ_self _
  unfold after
  split
  · refine ⟨fun k r hk => ?_, (State.next_eq hn).2⟩
    by_cases e : k = (push snd x n).manifest.name
    · have : push snd x n = r := by
        subst e; exact Option.some.inj ((upd_same _ _ _).symm.trans hk)
      subst this
      exact push_good (hg _ _ hs) hlt rfl
    · exact later_good (hg k r ((upd_other _ _ e).symm.trans hk)) rfl (Nat.le_of_lt hlt)
  · rename_i hne
    refine ⟨fun k r hk => ?_, (State.next_eq hn).2⟩
    have hrcv : w.fam.agents.apartments x.target = some rcv := by
      unfold recipient at hr
      rw [if_neg hne] at hr
      exact (Option.filter_eq_some_iff.1 hr).1
    by_cases e : k = rcv.manifest.name
    · have : push rcv x n = r := by
        subst e; exact Option.some.inj ((upd_same _ _ _).symm.trans hk)
      subst this
      exact push_good (hg _ _ hrcv) hlt rfl
    · have hk := (upd_other _ _ e).symm.trans hk
      by_cases e2 : k = snd.manifest.name
      · have : snd.touch n = r := by
          subst e2; exact Option.some.inj ((upd_same _ _ _).symm.trans hk)
        subst this
        exact later_good (hg _ _ hs) rfl (Nat.le_of_lt hlt)
      · exact later_good (hg k r ((upd_other _ _ e2).symm.trans hk)) rfl (Nat.le_of_lt hlt)
end Enqueue

namespace Ack
structure Args where
  apartment : Nat
  id : Nat
  signed : AccountId → Bool
  fmtOk : Bool

def row (r : Apartment) (id n : Nat) : Apartment :=
  Apartment.touch { r with mailbox := r.mailbox.eraseP (·.id == id) } n

def ev (s : State) (r : Apartment) (id n : Nat) : AgentEvent :=
  { event s r .messageAcked n with requestId := some id }

def after (s : State) (r : Apartment) (id n : Nat) : State := s.commitAgent (row r id n) (ev s r id n)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require x.fmtOk .malformed
  require (x.signed a) .verification
  let w ← view
  let n ← expect w.fam.next .policy
  let r ← expect (w.fam.agents.apartments x.apartment) .notFound
  require (r.live w.fam.env.height) .policy
  require (r.can mailboxReceive) .policy
  require (r.mailbox.any (·.id == x.id)) .notFound
  require (accepts (row r x.id n) (ev w.fam r x.id n)) .malformed
  setFam (after w.fam r x.id n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    w.authz.holds a manage = true ∧ x.fmtOk = true ∧ x.signed a = true ∧
    ∃ n, w.fam.next = some n ∧ ∃ r, w.fam.agents.apartments x.apartment = some r ∧
    r.live w.fam.env.height = true ∧ r.can mailboxReceive = true ∧
    r.mailbox.any (·.id == x.id) = true ∧ accepts (row r x.id n) (ev w.fam r x.id n) = true ∧
    w' = { w with fam := after w.fam r x.id n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.2.1⟩

theorem erase_absent : ∀ {l : List Mail} {id : Nat}, (l.map (·.seq)).Pairwise (· < ·) →
    (∀ m ∈ l, m.id = m.seq) → ∀ m ∈ l.eraseP (·.id == id), m.id ≠ id
  | [], _, _, _, m, hm => by simp at hm
  | x :: l, id, hp, hi, m, hm => by
    rw [List.map_cons, List.pairwise_cons] at hp
    by_cases hx : x.id = id
    · rw [List.eraseP_cons_of_pos (by simp [hx])] at hm
      have := hp.1 m.seq (List.mem_map.2 ⟨m, hm, rfl⟩)
      rw [← hi x List.mem_cons_self, ← hi m (List.mem_cons_of_mem _ hm)] at this
      omega
    · rw [List.eraseP_cons_of_neg (by simp [hx])] at hm
      rcases List.mem_cons.1 hm with rfl | hm
      · exact hx
      · exact erase_absent hp.2 (fun y hy => hi y (List.mem_cons_of_mem _ hy)) m hm

/-- An acknowledged message is gone, the remaining ones keep their order. -/
theorem consumes {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hg : AllMail w.fam)
    (hk : Keyed w.fam) : AllMail w'.fam ∧ w'.fam.seq = w.fam.seq + 1 ∧
      ∃ r', w'.fam.agents.apartments x.apartment = some r' ∧ ∀ m ∈ r'.mailbox, m.id ≠ x.id := by
  obtain ⟨_, _, _, n, hn, r, hr, _, _, _, _, rfl⟩ := (ok ..).1 h
  have hgr := hg _ _ hr
  have hle : w.fam.seq ≤ n := by rw [(State.next_eq hn).2]; exact Nat.le_succ _
  have hrow : MailGood (after w.fam r x.id n) (row r x.id n) := by
    refine ⟨List.Pairwise.sublist (List.Sublist.map _ List.eraseP_sublist) hgr.order, fun m hm => ?_⟩
    have := hgr.ids m (List.mem_of_mem_eraseP hm)
    exact ⟨this.1, Nat.le_trans this.2 hle⟩
  refine ⟨fun k r' hk' => ?_, (State.next_eq hn).2, row r x.id n, ?_,
    erase_absent hgr.order fun m hm => (hgr.ids m hm).1⟩
  · by_cases e : k = (row r x.id n).manifest.name
    · have : row r x.id n = r' := by
        subst e; exact Option.some.inj ((upd_same _ _ _).symm.trans hk')
      exact this ▸ hrow
    · exact Enqueue.later_good (hg k r' ((upd_other _ _ e).symm.trans hk')) rfl hle
  · rw [← hk _ _ hr]; exact upd_same _ _ _

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (hg : AllMail w.fam) (hk : Keyed w.fam) (e1 : y.apartment = x.apartment) (e2 : y.id = x.id) :
    (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, r', hr', hm⟩ := consumes h hg hk
  obtain ⟨_, _, _, _, _, r₂, hr₂, _, _, hany, _⟩ := (ok ..).1 h2
  rw [e1, hr'] at hr₂; cases hr₂
  obtain ⟨m, hmem, hid⟩ := List.any_eq_true.1 hany
  exact hm m hmem (by rw [← e2]; simpa using hid)
end Ack

end Iroha.Isi.Soracloud.Agent
