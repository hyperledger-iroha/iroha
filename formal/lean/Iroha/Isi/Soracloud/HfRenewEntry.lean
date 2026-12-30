import Iroha.Isi.Soracloud.HfRenew

/-! # `RenewSoracloudHfSharedLease`: invariant, reachability and registration -/

namespace Iroha.Isi.Soracloud.Hf.Renew
open Hf

theorem sponsored_safe {a x p src} {w w' : W} (hg : Good w.fam.hf)
    (hp : w.fam.hf.pools x.pool = some p) (hact : p.status = .active)
    (h : Sponsored a x p src w w') :
    Good w'.fam.hf ∧ Frame w.fam w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨_, m, hm, ha, _, fp, _, v, hv, paid, _, _, _, n, hn, rfl⟩ := h
  obtain ⟨hf, _⟩ := hv.frame
  have hok := hg.pools _ _ hp
  have hms := get_spec hm
  have hid : (sponsoredPool p x a w.fam.env.nowMs).id = x.pool := hok.id
  have hsame : SameMembers w.fam.hf.members
      (putMember w.fam.hf.members (sponsorRow m w.fam.env.nowMs paid x.fee)) := by
    refine SameMembers.put hg.unique (m₀ := m) ?_ ha ha
    show getMember _ m.pool m.account = _
    rw [hms.2.1, hms.2.2]; exact hm
  refine ⟨?_, ?_, ?_⟩
  · show Good (sponsored w.fam v.fam a x p src m paid n).hf
    rw [hf]
    show Good ⟨_, upd w.fam.hf.pools (sponsoredPool p x a w.fam.env.nowMs).id
      (some (sponsoredPool p x a w.fam.env.nowMs)),
      putMember w.fam.hf.members (sponsorRow m w.fam.env.nowMs paid x.fee), _⟩
    refine Good.write hg hsame.unique ?_ (fun k _ => hsame.count k) (fun k hk b => ?_)
    · rw [hid]
      refine ⟨hid, ?_, ?_, fun q hq => ⟨hact, ?_⟩⟩
      · rw [hsame.count]; exact hok.members
      · rw [hsame.count]; exact hok.active
      · have hq : queuedWindow p x a w.fam.env.nowMs = q := Option.some.inj hq
        subst hq
        exact hsame.active _ _ _ hm ha
    · rw [get_put, if_neg]
      intro e
      simp only [memberKey, Prod.mk.injEq] at e
      exact hk (hid.symm ▸ (e.1.symm.trans hms.2.1))
  · show Frame w.fam (sponsored w.fam v.fam a x p src m paid n)
    rw [hf]; exact ⟨rfl, rfl, rfl, rfl, rfl⟩
  · show _ < n
    rw [(State.next_eq hn).2, hf]; exact Nat.lt_succ_self _

theorem restarted_safe {a x p src} {w w' : W} (hg : Good w.fam.hf) (hid : p.id = x.pool)
    (h : Restarted a x p src w w') :
    Good w'.fam.hf ∧ Frame w.fam w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨s, hs, _, fp, _, v, hv, _, paid, _, _, n, hn, rfl⟩ := h
  obtain rfl := expire_spec hs
  obtain ⟨hf, _⟩ := hv.frame
  refine ⟨?_, ?_, ?_⟩
  · -- the pool row is overwritten, so only the other pools of the expired table matter
    have hin : ∀ y, getMember (expireList w.fam.hf.members p.id none w.fam.env.nowMs) x.pool
        (openedRow (getMember w.fam.hf.members x.pool a) a x w.fam.env.nowMs paid).account = some y →
        y.active = false := by
      intro y hy
      cases hc : y.active with
      | false => rfl
      | true =>
        have hsy := get_spec hy
        have : y ∈ activeIn (expireList w.fam.hf.members p.id none w.fam.env.nowMs) x.pool :=
          List.mem_filter.2 ⟨hsy.1, by simp [hsy.2.1, hc]⟩
        have hpos := List.length_pos_of_mem this
        have hz := count_expire_all w.fam.hf.members p.id w.fam.env.nowMs
        rw [hid] at hz
        unfold count at hz
        rw [hid] at hpos
        omega
    have hu := expireList_unique hg.unique p.id none w.fam.env.nowMs
    have hcnt := count_put_new (m := openedRow (getMember w.fam.hf.members x.pool a) a x
      w.fam.env.nowMs paid) (p := x.pool) rfl rfl hu hin
    have hz : count (expireList w.fam.hf.members p.id none w.fam.env.nowMs) x.pool = 0 := by
      rw [← hid]; exact count_expire_all _ _ _
    rw [hz] at hcnt
    show Good (restarted w.fam v.fam a x p (getMember w.fam.hf.members x.pool a) paid n).hf
    rw [hf]
    show Good ⟨_, upd w.fam.hf.pools (restartedPool p x w.fam.env.nowMs).id
      (some (restartedPool p x w.fam.env.nowMs)),
      putMember (expireList w.fam.hf.members p.id none w.fam.env.nowMs)
        (openedRow (getMember w.fam.hf.members x.pool a) a x w.fam.env.nowMs paid), _⟩
    have hid' : (restartedPool p x w.fam.env.nowMs).id = x.pool := hid
    refine Good.write hg (put_unique hu _) ?_ (fun k hk => ?_) (fun k hk b => ?_)
    · rw [hid']
      exact ⟨hid', by rw [hcnt]; rfl, by rw [hcnt]; simp [restartedPool], fun q hq => by cases hq⟩
    · rw [hid'] at hk
      rw [(put_other hu _ (k := k) hk).1]
      exact count_expire_other _ _ _ _ (by rw [hid]; exact hk)
    · rw [hid'] at hk
      rw [(put_other hu _ (k := k) hk).2]
      exact (expire_other _ _ _ _ (by rw [hid]; exact hk)).2 b
  · show Frame w.fam (restarted w.fam v.fam a x p (getMember w.fam.hf.members x.pool a) paid n)
    rw [hf]; exact ⟨rfl, rfl, rfl, rfl, rfl⟩
  · show _ < n
    rw [(State.next_eq hn).2, hf]; exact Nat.lt_succ_self _

theorem safe {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hg : Good w.fam.hf) :
    Good w'.fam.hf ∧ Frame w.fam w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨_, _, _, _, _, src, _, p, hp, _, ⟨s, p'⟩, hq, hb⟩ := (ok ..).1 h
  have hid := (hg.pools _ _ hp).id
  have hs := settle_spec hg (by rw [hid]; exact hp) hq
  have hrow : s.hf.pools x.pool = some p' := hid ▸ hs.row
  have hf : Frame w.fam s := ⟨hs.env, hs.svc, hs.inrou, hs.agents, hs.models⟩
  have fin : ∀ {v : W}, Good v.fam.hf ∧ Frame s v.fam ∧ s.seq < v.fam.seq →
      Good v.fam.hf ∧ Frame w.fam v.fam ∧ w.fam.seq < v.fam.seq :=
    fun ⟨h1, h2, h3⟩ => ⟨h1, hf.trans h2, Nat.lt_of_le_of_lt hs.seq h3⟩
  unfold Branch at hb
  split at hb
  · rename_i ho
    simp only [openNow, Bool.and_eq_true, beq_iff_eq] at ho
    exact fin (sponsored_safe (w := { w with fam := s }) hs.good hrow ho.1 hb)
  · exact fin (restarted_safe (w := { w with fam := s }) hs.good (hs.id.trans hid) hb)

isi "soracloud::RenewSoracloudHfSharedLease" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RenewSoracloudHfSharedLease {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_hf_shared_lease_renew_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn ensure_hf_shared_lease_settlement_asset_matches(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn transfer_hf_shared_lease_amount(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_hf_shared_lease_queued_window(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::impl SoraHfSharedLeaseQueuedWindowV1 {"]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation]
  invariant := [safe]

end Iroha.Isi.Soracloud.Hf.Renew

namespace Iroha.Isi.Soracloud.Hf

/-- Every shared-lease command. -/
inductive Step : W → W → Prop
  | join {a x w w'} : (Join.exec a x).run w = .ok ((), w') → Step w w'
  | leave {a x w w'} : (Leave.exec a x).run w = .ok ((), w') → Step w w'
  | renew {a x w w'} : (Renew.exec a x).run w = .ok ((), w') → Step w w'

inductive Reach (w₀ : W) : W → Prop
  | refl : Reach w₀ w₀
  | step {w w'} : Reach w₀ w → Step w w' → Reach w₀ w'

theorem Step.safe {w w' : W} (h : Step w w') (hg : Good w.fam.hf) :
    Good w'.fam.hf ∧ Frame w.fam w'.fam ∧ w.fam.seq < w'.fam.seq := by
  cases h with
  | join h => exact Join.safe h hg
  | leave h => exact Leave.safe h hg
  | renew h => exact Renew.safe h hg

/-- In every reachable state the stored member counts, the pool statuses and the queued sponsors
agree with the membership table. -/
theorem Reach.good {w₀ w : W} (h : Reach w₀ w) (h₀ : Good w₀.fam.hf) : Good w.fam.hf := by
  induction h with
  | refl => exact h₀
  | step _ hs ih => exact (hs.safe ih).1

/-- The empty tables satisfy the invariant. -/
theorem Good.empty : Good ⟨fun _ => none, fun _ => none, [], []⟩ :=
  ⟨List.nodup_nil, fun _ _ h => by simp at h, fun _ _ => rfl⟩

end Iroha.Isi.Soracloud.Hf
