import Iroha.Isi.Amx.Atomic

/-! AMX over every reachable network state. -/

namespace Iroha.Isi.Amx
variable {A : Type} {c : Crypto} {S S' : Sys A}

/-- A coordinator step that only adds records keeps the roots' bookkeeping. -/
theorem Consistent.coordinatorStep (hS : Consistent c S) {v : World GState} {h t : Nat}
    (hC : Coord c (Voted { S with coordinator := v, height := h, time := t }) v.fam h t)
    (hw : ∀ r ∈ S.coordinator.fam.written, r ∈ v.fam.written) :
    Consistent c { S with coordinator := v, height := h, time := t } :=
  ⟨hC, hS.books, fun d s hs o ho => hw _ (hS.settled d s hs o ho)⟩

theorem step_consistent (hinj : ∀ a b, c.txId a = c.txId b → a = b) (hS : Consistent c S)
    (h : SysStep c S S') : Consistent c S' := by
  cases h with
  | tick h t hh ht =>
    exact hS.coordinatorStep (v := S.coordinator) (hS.coord.tick hh ht) (fun _ h => h)
  | close =>
    refine hS.coordinatorStep (h := S.height) (t := S.time) hS.coord.closeBlock (fun r hr => ?_)
    exact List.mem_append_left _ hr
  | begin ctx T v hx h1 h2 h =>
    refine hS.coordinatorStep (h := S.height) (t := S.time) ?_ (fun r hr => ?_)
    · have := Coord.begin (P := Voted S) hinj hx (by rw [h1, h2]; exact hS.coord) h
      rw [h1, h2] at this
      exact this
    · obtain ⟨_, rfl⟩ := begin_ok.1 h
      exact List.mem_append_left _ hr
  | expire ctx tx v h1 h2 h =>
    obtain ⟨e, he, hg, rfl⟩ := expire_ok.1 h
    simp only [expireGuards, passed_cons, Option.isNone_iff_eq_none] at hg
    obtain ⟨hm, ht⟩ := entry_mem he
    subst ht
    refine hS.coordinatorStep (h := S.height) (t := S.time) ?_
      (fun r hr => List.mem_append_left _ hr)
    have hC := hS.coord
    rw [← h1, ← h2] at hC ⊢
    exact hC.decide' hm hg.2.1 (hC.votes e hm) (fun x => by cases x)
  | relay ctx x v hx hh h1 h2 h =>
    rcases relay_authority h with rfl | ⟨e, p, t, he, hr, hm, ht, hv, rfl⟩
    · exact hS
    · obtain ⟨hmem, htx, hn⟩ := openEntry_mem he
      have hP : Voted S p := by
        have := hh _ t x ht (by rw [← hx]; exact hv)
        rwa [hr] at this
      have hptx : p.tx = e.begun.tx := by rw [htx, hr]; rfl
      rcases relay_ok.1 h with ⟨h0, _⟩ | ⟨e', p', he', hr', _, hcase⟩
      · rw [he] at h0; cases h0
      · rw [he] at he'; cases he'
        rw [hr] at hr'; cases hr'
        rcases hcase with ⟨_, hsame⟩ | ⟨hy, _⟩
        · rw [hsame]; exact hS
        · refine hS.coordinatorStep (h := S.height) (t := S.time) ?_ (fun r hr => ?_)
          · have hC := hS.coord
            rw [← h1, ← h2] at hC ⊢
            exact hC.counted hmem hn hptx hP hm hy
          · simp only [counted]
            split
            · exact List.mem_append_left _ hr
            · split
              · exact hr
              · exact List.mem_append_left _ hr
  | handoff ctx d b v h =>
    rcases handoff_contiguous h with rfl | ⟨_, _, _, _, _, _, _, he, hw⟩
    · exact hS
    · exact hS.coordinatorStep (h := S.height) (t := S.time) (hS.coord.frame he hw)
        (fun r hr => by rw [hw]; exact hr)
  | register ctx who d inst anchor v h =>
    obtain ⟨a, _, _, rfl⟩ := registerDataspace_ok.1 h
    exact hS.coordinatorStep (h := S.height) (t := S.time) (hS.coord.frame rfl rfl) (fun _ h => h)
  | root d v h =>
    have hm := pstep_moves (hS.books d) h
    refine ⟨hS.coord.mono (fun p hp => ?_), fun e => ?_, fun e s hs o ho => ?_⟩
    · unfold Voted at hp ⊢
      by_cases hd : p.participant = d
      · simp only [hd, put_at] at hp ⊢; exact hm.written _ hp
      · simp only [put_other _ _ hd]; exact hp
    · by_cases hd : e = d
      · subst hd; simp only [put_at]; exact hm.books
      · simp only [put_other _ _ hd]; exact hS.books e
    · by_cases hd : e = d
      · subst hd
        simp only [put_at] at hs
        rcases hm.settled s hs o ho with ⟨s', hs', ht, ho'⟩ | hcert
        · rw [← ht]; exact hS.settled e s' hs' o ho'
        · exact hcert
      · simp only [put_other _ _ hd] at hs
        exact hS.settled e s hs o ho

inductive SysReachable (c : Crypto) (S : Sys A) : Sys A → Prop
  | refl : SysReachable c S S
  | next {T U} : SysReachable c S T → SysStep c T U → SysReachable c S U

theorem reachable_consistent (hinj : ∀ a b, c.txId a = c.txId b → a = b) (hS : Consistent c S)
    (h : SysReachable c S S') : Consistent c S' := by
  induction h with
  | refl => exact hS
  | next _ st ih => exact step_consistent hinj ih st

/-- Genesis: nothing begun, no participant. -/
theorem genesis_consistent (he : S.coordinator.fam.entries = [])
    (hw : S.coordinator.fam.written = []) (hp : ∀ d, (S.root d).fam.participant = none)
    (hr : ∀ d, (S.root d).fam.written = []) : Consistent c S := by
  refine ⟨⟨by simp [he], by simp [he], by simp [hw], by simp [hw], by simp [he], by simp [hw],
    by simp [he], by simp [hw]⟩, fun d => ⟨by simp [escrowsOf, hp], by simp [hr]⟩, fun d s hs => ?_⟩
  simp [escrowsOf, hp] at hs

/-- No transaction is committed on one root and released on another (or on the same one). -/
theorem never_both (hinj : ∀ a b, c.txId a = c.txId b → a = b) (hS : Consistent c S)
    (h : SysReachable c S S') {d d' : Nat} {s s' : Escrow} (hs : s ∈ escrowsOf (S'.root d).fam)
    (hs' : s' ∈ escrowsOf (S'.root d').fam) (ht : s.tx = s'.tx)
    (hc : s.settled = some .commit) : s'.settled ≠ some .abort := by
  intro ha
  have hC := reachable_consistent hinj hS h
  have h1 := hC.settled d s hs _ hc
  have h2 := hC.settled d' s' hs' _ ha
  rw [ht] at h1
  have := hC.coord.unique _ _ _ h1 h2
  cases this

/-- All legs or none: once one leg is committed, every participant of the transaction holds an
escrow for it that is either already committed or still open, never released. -/
theorem all_or_none (hinj : ∀ a b, c.txId a = c.txId b → a = b) (hS : Consistent c S)
    (h : SysReachable c S S') {d : Nat} {s : Escrow} (hs : s ∈ escrowsOf (S'.root d).fam)
    (hc : s.settled = some .commit) :
    ∃ b, Record.begun b ∈ S'.coordinator.fam.written ∧ b.tx = s.tx ∧
      ∀ e ∈ b.participants, ∃ t ∈ escrowsOf (S'.root e).fam, t.tx = s.tx ∧
        (t.settled = none ∨ t.settled = some .commit) := by
  have hC := reachable_consistent hinj hS h
  obtain ⟨b, h1, h2, h3⟩ := hC.coord.unanimous _ (hC.settled d s hs _ hc)
  refine ⟨b, h1, h2, fun e he => ?_⟩
  obtain ⟨eff, hv⟩ := h3 e he
  obtain ⟨t, ht, htx, _⟩ := (hC.books e).voted _ _ _ hv
  refine ⟨t, ht, htx, ?_⟩
  cases hset : t.settled with
  | none => exact .inl rfl
  | some o =>
    cases o with
    | commit => exact .inr rfl
    | abort => exact absurd hset (never_both hinj hS h hs ht htx.symm hc)

/-- No duplicate settlement: a closed escrow keeps its outcome in every later state. -/
theorem settled_once (hinj : ∀ a b, c.txId a = c.txId b → a = b) (hS : Consistent c S)
    (h : SysReachable c S S') {d : Nat} {s : Escrow} {o : Outcome}
    (hs : s ∈ escrowsOf (S.root d).fam) (ho : s.settled = some o) :
    ∃ t ∈ escrowsOf (S'.root d).fam, Continues s t ∧ t.settled = some o := by
  induction h with
  | refl => exact ⟨s, hs, .refl s, ho⟩
  | @next T U hr st ih =>
    obtain ⟨t, ht, hc, hto⟩ := ih
    have hT := reachable_consistent hinj hS hr
    have root : ∃ u ∈ escrowsOf (U.root d).fam, Continues t u := by
      cases st with
      | root e v hst =>
        by_cases hd : d = e
        · subst hd
          have := (pstep_moves (hT.books d) hst).keeps t ht
          simpa only [put_at] using this
        · refine ⟨t, ?_, .refl t⟩
          simp only [put_other _ _ hd]; exact ht
      | _ => exact ⟨t, ht, .refl t⟩
    obtain ⟨u, hu, hcu⟩ := root
    exact ⟨u, hu, ⟨hcu.tx.trans hc.tx, hcu.effects.trans hc.effects, hcu.leg.trans hc.leg,
      hcu.custody.trans hc.custody, fun x hx => hcu.closed x (hc.closed x hx)⟩, hcu.closed o hto⟩

end Iroha.Isi.Amx
