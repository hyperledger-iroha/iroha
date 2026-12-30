import Iroha.Isi.SorafsMarket.Token.Custody

/-! # Stream-token signer custody: keys are used once, revocations survive, history is append-only -/

namespace Iroha.Isi.SorafsMarket.Token.Custody

theorem putKeys_get (i : Index) (q) : ∀ (l : List (Nat × Bool × Nat)) (t),
    (putKeys t i l).get q = if q ∈ l then some i else t.get q
  | [], t => by simp [putKeys]
  | k :: l, t => by
    rw [putKeys, putKeys_get i q l, Table.get_put]
    by_cases h : q ∈ l
    · simp [h]
    · by_cases e : k = q
      · subst e; simp
      · have e2 : ¬ q = k := fun x => e x.symm
        simp [h, e, e2]

theorem keyPath_spec {s : State} {cur k old l} (h : s.keyPath cur k old = some l) :
    (l = [] ∧ ∃ c, cur = some c ∧ old c.state.policy = k.2.2) ∨
    (l = [k] ∧ s.keys.get k = none) := by
  have hnew : ∀ m, s.newKey k = some m → m = [k] ∧ s.keys.get k = none := by
    intro m hm
    unfold State.newKey at hm
    split at hm
    · rename_i hn; cases hm; exact ⟨rfl, by simpa using hn⟩
    · cases hm
  unfold State.keyPath at h
  split at h
  · exact Or.inr (hnew _ h)
  · rename_i c
    split at h
    · rename_i ho
      split at h
      · cases h; exact Or.inl ⟨rfl, c, rfl, ho⟩
      · cases h
    · exact Or.inr (hnew _ h)

theorem keyPaths_vacant {s : State} {cur pr p l} (h : s.keyPaths cur pr p = some l) :
    ∀ k ∈ l, s.keys.get k = none := by
  simp only [State.keyPaths, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
  obtain ⟨x, hx, y, hy, rfl⟩ := h
  intro k hk
  rcases List.mem_append.1 hk with hk | hk
  · rcases keyPath_spec hx with ⟨rfl, _⟩ | ⟨rfl, hn⟩
    · cases hk
    · rw [List.mem_singleton.1 hk]; exact hn
  · rcases keyPath_spec hy with ⟨rfl, _⟩ | ⟨rfl, hn⟩
    · cases hk
    · rw [List.mem_singleton.1 hk]; exact hn

theorem next_vacant {x : Args} {s b cur n} (h : x.next s b cur = some n) :
    ∀ k ∈ n.keys, s.keys.get k = none := by
  unfold Args.next at h
  split at h
  · simp only [nextConfigure, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
    obtain ⟨_, _, c, _, k, hk, rfl⟩ := h
    exact keyPaths_vacant hk
  · simp only [nextEnroll, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
    obtain ⟨c, _, _, _, _, _, m, _, rfl⟩ := h
    intro k hk; cases hk
  · simp only [nextRevoke, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
    obtain ⟨c, _, _, _, rfl⟩ := h
    intro k hk; cases hk

/-- A configured signer key is the current one, or one this provider never used before. -/
theorem configure_key {s : State} {cur pr p n} (h : nextConfigure s cur pr p = some n) :
    (∃ c, cur = some c ∧ c.state.policy.key = p.key) ∨
    (s.keys.get (pr, true, p.key) = none ∧ (pr, true, p.key) ∈ n.keys) := by
  simp only [nextConfigure, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
  obtain ⟨_, _, c, _, k, hk, rfl⟩ := h
  simp only [State.keyPaths, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hk
  obtain ⟨x, hx, y, _, rfl⟩ := hk
  rcases keyPath_spec hx with ⟨_, c, hc, e⟩ | ⟨rfl, hn⟩
  · exact Or.inl ⟨c, hc, e⟩
  · exact Or.inr ⟨hn, by simp⟩

theorem advanced_spec {r r' k k' d} (h : advanced r r' k k' = some d) :
    r ≤ r' ∧ (d = true ↔ r < r') ∧ (r = r' → k' = k) ∧ (r < r' → k' ≠ k) := by
  unfold advanced at h
  split at h
  · cases h
  · rename_i hn
    cases h
    simp only [not_or, not_and, Nat.not_lt, Decidable.not_not] at hn
    exact ⟨hn.1, by simp, fun e => hn.2.1 e.symm, fun hl e => hn.2.2 hl e⟩

/-- What a reconfiguration keeps: sequence, predecessor, generations, and every revocation whose key
did not change. -/
theorem configure_spec {o c p c'} (h : Control.configure o c p = some c') :
    c'.policy = p ∧ c'.next = c.next ∧ c'.pred = c.pred ∧ c'.head = none ∧
    c.policy.keyRev ≤ p.keyRev ∧ c.policy.polRev ≤ p.polRev ∧ p.provider = c.policy.provider ∧
    (c.sRev = true → c'.sRev = true ∨ p.key ≠ c.policy.key) ∧
    (c.aRev = true → c'.aRev = true ∨ p.aKey ≠ c.policy.aKey) := by
  simp only [Control.configure, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Bool.and_eq_true, beq_iff_eq, Policy.follows, decide_eq_true_eq] at h
  obtain ⟨_, _, _, ⟨_, h1⟩, _, _, s, hs, a, ha, _, ⟨⟨⟨h2, _⟩, _⟩, _⟩, _, _, rfl⟩ := h
  obtain ⟨s1, s2, s3, s4⟩ := advanced_spec hs
  obtain ⟨a1, a2, a3, a4⟩ := advanced_spec ha
  refine ⟨rfl, rfl, rfl, rfl, s1, h2, h1, fun hr => ?_, fun hr => ?_⟩
  · cases s with
    | true => exact Or.inr (s4 (s2.1 rfl))
    | false => exact Or.inl (by show (c.sRev && !false) = true; rw [hr]; rfl)
  · cases a with
    | true => exact Or.inr (a4 (a2.1 rfl))
    | false => exact Or.inl (by show (c.aRev && !false) = true; rw [hr]; rfl)

/-- Records, height rows and first-use keys are never replaced; the head never goes back. -/
structure Grows (s s' : State) : Prop where
  recs : ∀ k r, s.recs.get k = some r → s'.recs.get k = some r
  heights : ∀ k i, s.heights.get k = some i → s'.heights.get k = some i
  keys : ∀ k i, s.keys.get k = some i → s'.keys.get k = some i
  heads : ∀ p i, s.heads.get p = some i → ∃ i', s'.heads.get p = some i' ∧ i.revision ≤ i'.revision

theorem Grows.refl (s : State) : Grows s s :=
  ⟨fun _ _ h => h, fun _ _ h => h, fun _ _ h => h, fun _ i h => ⟨i, h, Nat.le_refl _⟩⟩

theorem Grows.trans {a b c : State} (h1 : Grows a b) (h2 : Grows b c) : Grows a c where
  recs k r h := h2.recs k r (h1.recs k r h)
  heights k r h := h2.heights k r (h1.heights k r h)
  keys k r h := h2.keys k r (h1.keys k r h)
  heads p i h := by
    obtain ⟨j, hj, l1⟩ := h1.heads p i h
    obtain ⟨k, hk, l2⟩ := h2.heads p j hj
    exact ⟨k, hk, Nat.le_trans l1 l2⟩

theorem active_head {s : State} {p cur h} (ha : s.active p = some cur) (hh : s.heads.get p = some h) :
    ∃ r, cur = some r ∧ r.index s.op = h ∧ s.recs.get (p, h.revision) = some r := by
  simp only [State.active, hh, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, beq_iff_eq] at ha
  obtain ⟨r, hr, _, hi, _, _, _, _, _, _, rfl⟩ := ha
  refine ⟨r, rfl, hi, ?_⟩
  simp only [State.record, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hr
  obtain ⟨r0, h0, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := hr
  exact h0

theorem exec_grows {b a x w w'} (h : (exec b a x).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨_, _, _, cur, hcur, hd⟩ := (exec_ok ..).1 h
  rcases hd with ⟨hc, s, hs, rfl⟩ | ⟨_, _, rfl⟩
  · obtain ⟨o, n, hn, _, rfl, hr, hh, _⟩ := applied_spec hs
    have hv := next_vacant hn
    refine ⟨fun k r hk => ?_, fun k i hk => ?_, fun k i hk => ?_, fun p i hp => ?_⟩
    · show Table.get (Table.put _ _ _) k = some r
      rw [Table.get_put_ne _ _ (fun e => ?_)]
      · exact hk
      · have e' : (x.provider, x.revision + 1) = k := e
        rw [e', hk] at hr; cases hr
    · show Table.get (Table.put _ _ _) k = some i
      rw [Table.get_put_ne _ _ (fun e => ?_)]
      · exact hk
      · have e' : (x.provider, b.height, o) = k := e
        rw [e', hk] at hh; cases hh
    · show Table.get (putKeys _ _ _) k = some i
      rw [putKeys_get, if_neg (fun hm => by rw [hv k hm] at hk; cases hk)]
      exact hk
    · show ∃ i', Table.get (Table.put _ _ _) p = some i' ∧ _
      by_cases e : x.provider = p
      · subst e
        obtain ⟨r, rfl, hi, _⟩ := active_head hcur hp
        refine ⟨_, Table.get_put_same _ _ _, ?_⟩
        simp only [Args.current, Bool.and_eq_true, beq_iff_eq] at hc
        have : i.revision = r.revision := by rw [← hi]; rfl
        show i.revision ≤ x.revision + 1
        omega
      · exact ⟨i, (Table.get_put_ne _ _ e).trans hp, Nat.le_refl _⟩
  · exact Grows.refl _

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} (b a x) (r : Reach init w) (h : (exec b a x).run w = .ok ((), w')) : Reach init w'

theorem reachable_grows {init w} (h : Reach init w) : Grows init.fam w.fam := by
  induction h with
  | init => exact Grows.refl _
  | step b a x _ h ih => exact ih.trans (exec_grows h)

end Iroha.Isi.SorafsMarket.Token.Custody
