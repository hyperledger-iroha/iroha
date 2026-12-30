import Iroha.Isi.Soracloud.HfJoin

/-! # Joining preserves the membership invariant -/

namespace Iroha.Isi.Soracloud.Hf

theorem Good.same {h : HfTables} (hg : Good h) {ms : List Member} (hs : SameMembers h.members ms)
    {src : Nat → Option Source} {ev : List HfEvent} : Good ⟨src, h.pools, ms, ev⟩ :=
  ⟨hs.unique, fun k p hp => (hg.pools k p hp).congr (hs.count k) (hs.active k),
    fun k hk => (hs.count k).trans (hg.orphan k hk)⟩

theorem Good.source {h : HfTables} (hg : Good h) (src : Nat → Option Source) :
    Good { h with sources := src } := ⟨hg.unique, hg.pools, hg.orphan⟩

/-- Frame of a shared-lease handler: every other table, and the direction of the sequence. -/
structure Frame (s s' : State) : Prop where
  env : s'.env = s.env
  svc : s'.svc = s.svc
  inrou : s'.inrou = s.inrou
  agents : s'.agents = s.agents
  models : s'.models = s.models

theorem Frame.trans {a b c : State} (h : Frame a b) (g : Frame b c) : Frame a c :=
  ⟨g.env.trans h.env, g.svc.trans h.svc, g.inrou.trans h.inrou, g.agents.trans h.agents,
    g.models.trans h.models⟩

/-- The pool row as the handler sees it after settlement. -/
structure View (s : State) (pool : Nat) (po : Option Pool) : Prop where
  good : Good s.hf
  row : s.hf.pools pool = po
  live : ∀ p, po = some p → p.expires ≤ s.env.nowMs → p.status ≠ .active

theorem count_put_new {ms : List Member} {m : Member} {p : Nat} (hp : m.pool = p)
    (ha : m.active = true) (hu : KeysUnique ms)
    (hg : ∀ x, getMember ms p m.account = some x → x.active = false) :
    count (putMember ms m) p = count ms p + 1 := by
  subst hp
  rw [count_put, if_pos ⟨rfl, ha⟩, Nat.add_comm]
  congr 1
  have h := count_erase hu (memberKey m) m.pool
  change _ + (match getMember ms m.pool m.account with
    | some m' => if m'.pool = m.pool ∧ m'.active = true then 1 else 0 | none => 0) = _ at h
  cases hc : getMember ms m.pool m.account with
  | none => rw [hc] at h; exact h
  | some y => rw [hc] at h; simpa [hg y hc] using h

theorem rebound_safe {a x p m} {w w' : W} (hg : Good w.fam.hf)
    (hm : getMember w.fam.hf.members x.pool a = some m) (ha : m.active = true)
    (h : Rebound a x p m w w') : Good w'.fam.hf ∧ Frame w.fam w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨_, _, n, hn, rfl⟩ := h
  have hs := get_spec hm
  have hsame : SameMembers w.fam.hf.members
      (putMember w.fam.hf.members (reboundRow m x w.fam.env.nowMs)) := by
    refine SameMembers.put hg.unique (m₀ := m) ?_ ha ha
    show getMember _ m.pool m.account = _
    rw [hs.2.1, hs.2.2]; exact hm
  exact ⟨hg.same hsame, ⟨rfl, rfl, rfl, rfl, rfl⟩, by
    show _ < n; rw [(State.next_eq hn).2]; exact Nat.lt_succ_self _⟩

theorem newRow_key {s : State} {a x} {old : Option Member} {paid fee : Nat}
    (ho : ∀ m, old = some m → m.pool = x.pool ∧ m.account = a) :
    (newRow s a x old paid fee).pool = x.pool ∧ (newRow s a x old paid fee).account = a ∧
      (newRow s a x old paid fee).active = true := by
  cases old with
  | none => exact ⟨rfl, rfl, rfl⟩
  | some m => exact ⟨(ho m rfl).1, (ho m rfl).2, rfl⟩

theorem boughtIn_safe {a x p old} {w w' : W} (hg : Good w.fam.hf)
    (hp : w.fam.hf.pools x.pool = some p) (hact : p.status = .active)
    (hold : getMember w.fam.hf.members x.pool a = old)
    (hin : ∀ m, old = some m → m.active = false) (h : BoughtIn a x p old w w') :
    Good w'.fam.hf ∧ Frame w.fam w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨_, sp, _, plan, hplan, v, hv, paid, _, _, _, n, hn, rfl⟩ := h
  have hidp := (hg.pools _ _ hp).id
  have hel : ∀ y ∈ plan.2, y.1 ∈ ordered w.fam.hf.members x.pool := by
    intro y hy
    unfold joinPlan at hplan
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def,
      Option.some.injEq] at hplan
    obtain ⟨_, _, _, _, rs, _, rfl⟩ := hplan
    exact (List.of_mem_zip (b := y.2) hy).1
  obtain ⟨⟨hs, hrest⟩, _⟩ := refunded_frame hv hg.unique (fun y hy => by
    obtain ⟨h1, _, h3⟩ := ordered_lookup hg.unique x.pool y.1 (hel y hy)
    exact ⟨h1, h3⟩)
  obtain ⟨k1, k2, k3⟩ := newRow_key (s := w.fam) (x := x) (paid := paid) (fee := plan.1)
    (old := old) (a := a) (fun m hm => by
      rw [hm] at hold; exact ⟨(get_spec hold).2.1, (get_spec hold).2.2⟩)
  have hpools : v.fam.hf.pools = w.fam.hf.pools := by rw [hrest]; rfl
  have henv : v.fam.env = w.fam.env := by rw [hrest]; rfl
  have hinact : ∀ y, getMember v.fam.hf.members x.pool (newRow w.fam a x old paid plan.1).account =
      some y → y.active = false := by
    intro y hy
    rw [k2] at hy
    cases ho : old with
    | none => rw [ho] at hold; rw [hs.absent _ _ hold] at hy; cases hy
    | some m =>
      rw [ho] at hold
      rw [hs.inactive _ _ _ hold (hin m ho)] at hy
      cases hy; exact hin _ ho
  have hcnt := count_put_new (p := x.pool) k1 k3 hs.unique hinact
  have hok := hg.pools _ _ hp
  have hgv : Good v.fam.hf := by rw [hrest]; exact hg.same hs
  refine ⟨?_, ⟨henv, ?_, ?_, ?_, ?_⟩, ?_⟩
  · show Good ⟨v.fam.hf.sources, upd v.fam.hf.pools (joinedPool w.fam x p).id
      (some (joinedPool w.fam x p)), putMember v.fam.hf.members (newRow w.fam a x old paid plan.1), _⟩
    have hid : (joinedPool w.fam x p).id = x.pool := hidp
    refine Good.write hgv (put_unique hs.unique _) ?_ (fun k hk => ?_) (fun k hk => ?_)
    · rw [hid]
      refine ⟨hid, ?_, ?_, fun q hq => ?_⟩
      · rw [hcnt, hs.count]; rfl
      · rw [hcnt]
        exact ⟨fun _ => Nat.succ_pos _, fun _ => hact⟩
      · obtain ⟨h1, m, hm, ha⟩ := hok.queued q hq
        refine ⟨h1, ?_⟩
        obtain ⟨m', hm', ha'⟩ := hs.active _ _ _ hm ha
        rw [get_put]
        by_cases e : memberKey (newRow w.fam a x old paid plan.1) = (x.pool, q.sponsor)
        · exact ⟨_, if_pos e, k3⟩
        · exact ⟨m', (if_neg e).trans hm', ha'⟩
    · exact (put_other hs.unique _ (by rw [k1, ← hid]; exact hk)).1
    · exact (put_other hs.unique _ (by rw [k1, ← hid]; exact hk)).2
  · show v.fam.svc = _; rw [hrest]; rfl
  · show v.fam.inrou = _; rw [hrest]; rfl
  · show v.fam.agents = _; rw [hrest]; rfl
  · show v.fam.models = _; rw [hrest]; rfl
  · show _ < n
    rw [(State.next_eq hn).2]
    have : v.fam.seq = w.fam.seq := by rw [hrest]; rfl
    omega

theorem openedRow_key {old : Option Member} {a x now paid} :
    (openedRow old a x now paid).pool = x.pool ∧ (openedRow old a x now paid).account = a ∧
      (openedRow old a x now paid).active = true := ⟨rfl, rfl, rfl⟩

/-- Writing a fresh window over a pool without active members. -/
theorem opened_good {s : State} {a x act} {old : Option Member} {now paid fee n : Nat} {p : Pool}
    (hg : Good s.hf) (hz : count s.hf.members x.pool = 0) (hid : p.id = x.pool)
    (hm : p.members = 1) (hact : p.status = .active) (hq : p.queued = none) :
    Good (opened s a act (openedRow old a x now paid) p fee n).hf := by
  have hin : ∀ y, getMember s.hf.members x.pool (openedRow old a x now paid).account = some y →
      y.active = false := by
    intro y hy
    cases hc : y.active with
    | false => rfl
    | true =>
      have hs := get_spec hy
      have : y ∈ activeIn s.hf.members x.pool :=
        List.mem_filter.2 ⟨hs.1, by simp [hs.2.1, hc]⟩
      have hpos : 0 < count s.hf.members x.pool := List.length_pos_of_mem this
      omega
  have hcnt : count (putMember s.hf.members (openedRow old a x now paid)) x.pool = 1 := by
    rw [count_put_new (m := openedRow old a x now paid) (p := x.pool) rfl rfl hg.unique hin, hz]
  show Good ⟨s.hf.sources, upd s.hf.pools p.id (some p),
    putMember s.hf.members (openedRow old a x now paid), _⟩
  refine Good.write hg (put_unique hg.unique _) ?_ (fun k hk => ?_) (fun k hk => ?_)
  · rw [hid]
    refine ⟨hid, by rw [hcnt, hm]; rfl, by rw [hcnt, hact]; simp, fun q hq' => ?_⟩
    rw [hq] at hq'; cases hq'
  · exact (put_other hg.unique _ (by show k ≠ x.pool; rw [← hid]; exact hk)).1
  · exact (put_other hg.unique _ (by show k ≠ x.pool; rw [← hid]; exact hk)).2

theorem opened_safe {a x old} {w w' : W} (hg : Good w.fam.hf)
    (hz : count w.fam.hf.members x.pool = 0) (h : Opened a x old w w') :
    Good w'.fam.hf ∧ Frame w.fam w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨fp, _, v, hv, paid, _, _, _, n, hn, rfl⟩ := h
  obtain ⟨hf, _⟩ := hv.frame
  refine ⟨?_, ?_, ?_⟩
  · show Good (openedState w.fam v.fam a x old paid n).hf
    unfold openedState
    exact opened_good (hf ▸ hg) (hf ▸ hz) rfl rfl rfl rfl
  · show Frame w.fam (openedState w.fam v.fam a x old paid n)
    rw [hf]; exact ⟨rfl, rfl, rfl, rfl, rfl⟩
  · show _ < n
    rw [(State.next_eq hn).2, hf]; exact Nat.lt_succ_self _

end Iroha.Isi.Soracloud.Hf
