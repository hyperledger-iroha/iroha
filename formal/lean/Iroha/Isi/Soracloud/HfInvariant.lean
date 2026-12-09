import Iroha.Isi.Soracloud.HfWindow

/-!
# Membership invariant of the shared-lease tables

The stored count is the number of active members, a pool is active exactly while it has one, and a
queued window is sponsored by an active member of an active pool. World restore demands the same.
-/

namespace Iroha.Isi.Soracloud.Hf

structure PoolGood (ms : List Member) (k : Nat) (p : Pool) : Prop where
  id : p.id = k
  members : p.members = min (count ms k) maxU32
  active : p.status = .active ↔ 0 < count ms k
  queued : ∀ q, p.queued = some q → p.status = .active ∧
    ∃ m, getMember ms k q.sponsor = some m ∧ m.active = true

structure Good (h : HfTables) : Prop where
  unique : KeysUnique h.members
  pools : ∀ k p, h.pools k = some p → PoolGood h.members k p
  orphan : ∀ k, h.pools k = none → count h.members k = 0

/-- A pool that is not touched stays good when its count and lookups stay the same. -/
theorem PoolGood.congr {ms ms' : List Member} {k : Nat} {p : Pool} (h : PoolGood ms k p)
    (hc : count ms' k = count ms k)
    (hg : ∀ a m, getMember ms k a = some m → m.active = true →
      ∃ m', getMember ms' k a = some m' ∧ m'.active = true) : PoolGood ms' k p := by
  refine ⟨h.id, hc ▸ h.members, by rw [hc]; exact h.active, fun q hq => ?_⟩
  obtain ⟨hs, m, hm, ha⟩ := h.queued q hq
  exact ⟨hs, hg _ _ hm ha⟩

/-- Writing one pool row and changing members of that pool only. -/
theorem Good.write {h : HfTables} (hg : Good h) {ms : List Member} {p : Pool}
    (hu : KeysUnique ms) (hp : PoolGood ms p.id p)
    (hc : ∀ k, k ≠ p.id → count ms k = count h.members k)
    (hl : ∀ k, k ≠ p.id → ∀ a, getMember ms k a = getMember h.members k a)
    {src : Nat → Option Source} {ev : List HfEvent} :
    Good ⟨src, upd h.pools p.id (some p), ms, ev⟩ := by
  refine ⟨hu, fun k q hq => ?_, fun k hk => ?_⟩
  · by_cases e : k = p.id
    · subst e
      have : p = q := Option.some.inj ((upd_same _ _ _).symm.trans hq)
      exact this ▸ hp
    · have hq' : h.pools k = some q := (upd_other _ _ e).symm.trans hq
      exact (hg.pools k q hq').congr (hc k e) fun a m hm ha => ⟨m, (hl k e a).trans hm, ha⟩
  · by_cases e : k = p.id
    · subst e; exact absurd ((upd_same _ _ _).symm.trans hk) (by simp)
    · exact (hc k e).trans (hg.orphan k ((upd_other _ _ e).symm.trans hk))

/-- Members of other pools are untouched by a put. -/
theorem put_other {ms : List Member} (hu : KeysUnique ms) (m : Member) {k : Nat} (h : k ≠ m.pool) :
    count (putMember ms m) k = count ms k ∧ ∀ a, getMember (putMember ms m) k a = getMember ms k a := by
  constructor
  · rw [count_put, count_erase_other hu _ (p := k) (fun e => h e.symm)]
    simp [Ne.symm h]
  · intro a
    rw [get_put, if_neg]
    simp [memberKey, Ne.symm h]

theorem expire_other (ms : List Member) (pool keep t) {k : Nat} (h : k ≠ pool) :
    count (expireList ms pool keep t) k = count ms k ∧
      ∀ a, getMember (expireList ms pool keep t) k a = getMember ms k a := by
  refine ⟨count_expire_other _ _ _ _ h, fun a => ?_⟩
  rw [expireList_get]
  cases hg : getMember ms k a with
  | none => rfl
  | some m =>
    have hm : ¬ expires pool keep m = true := by
      simp [expires, (get_spec hg).2.1, h]
    simp [hm]

theorem expire_spec {s s' : State} {pool keep t} (h : expireMembers s pool keep t = some s') :
    s' = setHf s { s.hf with members := expireList s.hf.members pool keep t } := by
  unfold expireMembers at h
  split at h
  · exact (Option.some.inj h).symm
  · cases h

/-- What settlement returns: a good state in which the pool row is the returned one, the sequence
moved by at most one, and an elapsed window is never left active. -/
structure Settled (s s' : State) (p p' : Pool) : Prop where
  good : Good s'.hf
  row : s'.hf.pools p.id = some p'
  id : p'.id = p.id
  live : p'.expires ≤ s.env.nowMs → p'.status ≠ .active
  env : s'.env = s.env
  svc : s'.svc = s.svc
  agents : s'.agents = s.agents
  models : s'.models = s.models
  inrou : s'.inrou = s.inrou
  seq : s.seq ≤ s'.seq
  asset : p'.asset = p.asset ∨ ∃ q, p.queued = some q ∧ p'.asset = q.asset
  pools : ∀ k, k ≠ p.id → s'.hf.pools k = s.hf.pools k

theorem settle_spec {s s' : State} {p p' : Pool} {src : Source} (hg : Good s.hf)
    (hp : s.hf.pools p.id = some p) (h : settle s p src = some (s', p')) : Settled s s' p p' := by
  unfold settle at h
  split at h
  · rename_i hx
    split at h
    · cases h
    · rename_i r hr
      cases h
      unfold reconcileQueue at hr
      split at hr
      · cases hr
      · rename_i q hq
        split at hr; · cases hr
        split at hr; · cases hr
        rename_i m hm
        split at hr; · cases hr
        rename_i hact
        have hact : m.active = true := by simpa using hact
        split at hr
        · rename_i hexp
          simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hr
          obtain ⟨s1, hs1, n, hn, hr⟩ := hr
          split at hr
          · simp only [Option.some.injEq, Prod.mk.injEq] at hr
            obtain ⟨rfl, rfl⟩ := hr
            obtain rfl := expire_spec hs1
            refine ⟨?_, upd_same _ _ _, rfl, fun _ => by simp [failedPool], rfl, rfl, rfl, rfl, rfl,
              Nat.le_of_lt ((State.next_eq hn).2 ▸ Nat.lt_succ_self _), Or.inr ⟨q, hq, rfl⟩,
              fun k hk => upd_other _ _ hk⟩
            refine Good.write (p := failedPool p q) hg (expireList_unique hg.unique _ _ _) ?_
              (fun k hk => (expire_other _ _ _ _ hk).1) (fun k hk => (expire_other _ _ _ _ hk).2)
            refine ⟨rfl, ?_, ?_, fun q' hq' => ?_⟩
            · rw [show (failedPool p q).id = p.id from rfl, count_expire_all]; rfl
            · rw [show (failedPool p q).id = p.id from rfl, count_expire_all]
              simp [failedPool]
            · cases hq'
          · cases hr
        · rename_i hexp
          simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hr
          obtain ⟨n, hn, s1, hs1, hr⟩ := hr
          split at hr
          · simp only [Option.some.injEq, Prod.mk.injEq] at hr
            obtain ⟨rfl, rfl⟩ := hr
            obtain rfl := expire_spec hs1
            have hkey : memberKey (activatedSponsor m q s.env.nowMs) = (p.id, q.sponsor) := by
              have := get_spec hm
              simp [memberKey, activatedSponsor, bindTargets, this.2.1, this.2.2]
            have hpool : (activatedSponsor m q s.env.nowMs).pool = p.id := congrArg Prod.fst hkey
            have hcnt : count (putMember (expireList s.hf.members p.id (some q.sponsor) q.started)
                (activatedSponsor m q s.env.nowMs)) p.id = 1 := by
              rw [count_put, hkey, count_expire_erase, hpool]
              simp [activatedSponsor, bindTargets, hact]
            refine ⟨?_, upd_same _ _ _, rfl, fun hle => absurd hle hexp, rfl, rfl, rfl, rfl, rfl,
              Nat.le_of_lt ((State.next_eq hn).2 ▸ Nat.lt_succ_self _), Or.inr ⟨q, hq, rfl⟩,
              fun k hk => upd_other _ _ hk⟩
            refine Good.write (p := activatedPool p q) hg
              (put_unique (expireList_unique hg.unique _ _ _) _) ?_ (fun k hk => ?_) (fun k hk => ?_)
            · refine ⟨rfl, ?_, ?_, fun q' hq' => ?_⟩
              · rw [show (activatedPool p q).id = p.id from rfl, hcnt]; rfl
              · rw [show (activatedPool p q).id = p.id from rfl, hcnt]
                simp [activatedPool]
              · cases hq'
            · rw [(put_other (expireList_unique hg.unique _ _ _) _ (by rw [hpool]; exact hk)).1]
              exact (expire_other _ _ _ _ hk).1
            · intro a
              rw [(put_other (expireList_unique hg.unique _ _ _) _ (by rw [hpool]; exact hk)).2]
              exact (expire_other _ _ _ _ hk).2 a
          · cases hr
    · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
      obtain ⟨s1, hs1, h⟩ := h
      split at h
      · simp only [Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        obtain rfl := expire_spec hs1
        rename_i hr _
        refine ⟨?_, upd_same _ _ _, rfl, fun _ => by simp [closedPool], rfl, rfl, rfl, rfl, rfl,
          Nat.le_refl _, Or.inl rfl, fun k hk => upd_other _ _ hk⟩
        refine Good.write (p := closedPool p) hg (expireList_unique hg.unique _ _ _) ?_
          (fun k hk => (expire_other _ _ _ _ hk).1) (fun k hk => (expire_other _ _ _ _ hk).2)
        have hnone : p.queued = none := by
          unfold reconcileQueue at hr
          split at hr
          · assumption
          · split at hr; · cases hr
            split at hr; · cases hr
            split at hr; · cases hr
            split at hr
            · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hr
              obtain ⟨_, _, _, _, hr⟩ := hr
              split at hr <;> simp at hr
            · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hr
              obtain ⟨_, _, _, _, hr⟩ := hr
              split at hr <;> simp at hr
        refine ⟨rfl, ?_, ?_, fun q' hq' => ?_⟩
        · rw [show (closedPool p).id = p.id from rfl, count_expire_all]; rfl
        · rw [show (closedPool p).id = p.id from rfl, count_expire_all]
          simp [closedPool]
        · rw [show (closedPool p).queued = p.queued from rfl, hnone] at hq'; cases hq'
      · cases h
  · rename_i hx
    cases h
    refine ⟨hg, hp, rfl, fun hle => ?_, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _, Or.inl rfl,
      fun _ _ => rfl⟩
    intro hact
    exact hx ⟨hle, by rw [hact]; decide⟩

end Iroha.Isi.Soracloud.Hf
