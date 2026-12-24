import Iroha.Isi.Soracloud.HfRenewEntry

/-! # Shared-lease events never lie above the sequence -/

namespace Iroha.Isi.Soracloud.Hf

def LogOk (s : State) : Prop := ∀ e ∈ s.hf.events, e.seq ≤ s.seq

theorem LogOk.same {s s' : State} (h : LogOk s) (e1 : s'.hf.events = s.hf.events)
    (e2 : s'.seq = s.seq) : LogOk s' := fun e he => by rw [e2]; exact h e (e1 ▸ he)

/-- Logging under the next sequence of a state whose log agrees with `s`. -/
theorem LogOk.log {s s' : State} (h : LogOk s) (e1 : s'.hf.events = s.hf.events)
    (_ : s'.seq = s.seq) {e : HfEvent} (hn : s.next = some e.seq) : LogOk (s'.logHf e) := by
  intro x hx
  rcases List.mem_cons.1 hx with rfl | hx
  · exact Nat.le_refl _
  · refine Nat.le_trans (h x (e1 ▸ hx)) ?_
    show s.seq ≤ e.seq
    rw [(State.next_eq hn).2]; exact Nat.le_succ _

theorem settle_log {s s' : State} {p p' : Pool} {src : Source} (h : LogOk s)
    (hs : settle s p src = some (s', p')) : LogOk s' := by
  unfold settle at hs
  split at hs
  · split at hs
    · cases hs
    · rename_i r hr
      cases hs
      unfold reconcileQueue at hr
      split at hr
      · cases hr
      · split at hr; · cases hr
        split at hr; · cases hr
        split at hr; · cases hr
        split at hr
        · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hr
          obtain ⟨s1, hs1, n, hn, hr⟩ := hr
          split at hr
          · simp only [Option.some.injEq, Prod.mk.injEq] at hr
            obtain ⟨rfl, _⟩ := hr
            obtain rfl := expire_spec hs1
            exact h.log rfl rfl hn
          · cases hr
        · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hr
          obtain ⟨n, hn, s1, hs1, hr⟩ := hr
          split at hr
          · simp only [Option.some.injEq, Prod.mk.injEq] at hr
            obtain ⟨rfl, _⟩ := hr
            obtain rfl := expire_spec hs1
            exact h.log rfl rfl hn
          · cases hr
    · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
      obtain ⟨s1, hs1, hs⟩ := hs
      split at hs
      · simp only [Option.some.injEq, Prod.mk.injEq] at hs
        obtain ⟨rfl, _⟩ := hs
        obtain rfl := expire_spec hs1
        exact h.same rfl rfl
      · cases hs
  · cases hs; exact h

theorem refunded_log {a d} : ∀ {l : List (Member × Nat)} {w w' : W}, Refunded a d l w w' →
    w'.fam.hf.events = w.fam.hf.events ∧ w'.fam.seq = w.fam.seq
  | [], w, w', h => by
    have e : w' = w := h
    subst e; exact ⟨rfl, rfl⟩
  | (m, r) :: rest, w, w', h => by
    obtain ⟨v, hv, t, _, _, hr⟩ := h
    obtain ⟨e1, e2⟩ := refunded_log hr
    have hf := hv.frame.1
    refine ⟨e1.trans ?_, e2.trans ?_⟩
    · show v.fam.hf.events = _; rw [hf]
    · show v.fam.seq = _; rw [hf]

theorem rebound_log {a x p m} {w w' : W} (hl : LogOk w.fam) (h : Rebound a x p m w w') :
    LogOk w'.fam := by
  obtain ⟨_, _, n, hn, rfl⟩ := h
  exact hl.log (s' := w.fam.putMember _) rfl rfl hn

theorem boughtIn_log {a x p o} {w w' : W} (hl : LogOk w.fam) (h : BoughtIn a x p o w w') :
    LogOk w'.fam := by
  obtain ⟨_, _, _, plan, _, v, hv, paid, _, _, _, n, hn, rfl⟩ := h
  obtain ⟨e1, e2⟩ := refunded_log hv
  have hlv : LogOk v.fam := hl.same e1 e2
  exact hlv.log (s' := (v.fam.putMember _).putPool _) rfl rfl hn

theorem opened_log {a x o} {w w' : W} (hl : LogOk w.fam) (h : Opened a x o w w') :
    LogOk w'.fam := by
  obtain ⟨_, _, v, hv, paid, _, _, _, n, hn, rfl⟩ := h
  have hf := hv.frame.1
  have hlv : LogOk v.fam := hf ▸ hl
  exact hlv.log (s' := (v.fam.putPool _).putMember _) rfl rfl hn

theorem Step.log {w w' : W} (h : Step w w') (hl : LogOk w.fam) : LogOk w'.fam := by
  cases h with
  | join h =>
    obtain ⟨_, _, _, _, _, _, q, hq, hb⟩ := (Join.ok ..).1 h
    have hlq : LogOk q.1 := by
      unfold Join.settled at hq
      split at hq
      · cases hq; exact hl.same rfl rfl
      · rw [Option.map_eq_some_iff] at hq
        obtain ⟨⟨s', p'⟩, hs, rfl⟩ := hq
        exact settle_log (hl.same (s' := w.fam.putSource _) rfl rfl) hs
    unfold Join.Branch at hb
    split at hb
    · split at hb
      · exact rebound_log (w := { w with fam := q.1 }) hlq hb
      · exact boughtIn_log (w := { w with fam := q.1 }) hlq hb
    · exact boughtIn_log (w := { w with fam := q.1 }) hlq hb
    · exact opened_log (w := { w with fam := q.1 }) hlq hb
  | leave h =>
    obtain ⟨_, _, _, _, src, _, p, _, ⟨s, p'⟩, hq, m, _, _, _, _, _, n, hn, rfl⟩ := (Leave.ok ..).1 h
    exact (settle_log hl hq).log (s' := (s.putMember _).putPool _) rfl rfl hn
  | renew h =>
    obtain ⟨_, _, _, _, _, src, _, p, _, _, ⟨s, p'⟩, hq, hb⟩ := (Renew.ok ..).1 h
    have hls := settle_log hl hq
    unfold Renew.Branch at hb
    split at hb
    · obtain ⟨_, m, _, _, _, fp, _, v, hv, paid, _, _, _, n, hn, rfl⟩ := hb
      have hf := hv.frame.1
      have hlv : LogOk v.fam := hf ▸ hls
      exact hlv.log (s' := ((v.fam.putSource _).putMember _).putPool _) rfl rfl hn
    · obtain ⟨s1, hs1, _, fp, _, v, hv, _, paid, _, _, n, hn, rfl⟩ := hb
      obtain rfl := expire_spec hs1
      have hf := hv.frame.1
      have hlv : LogOk v.fam := by rw [hf]; exact hls.same rfl rfl
      exact hlv.log (s' := (v.fam.putPool _).putMember _) rfl rfl hn

end Iroha.Isi.Soracloud.Hf
