import Iroha.Isi.Soracloud.HfJoinSafe

/-! # `JoinSoracloudHfSharedLease`: invariant and registration -/

namespace Iroha.Isi.Soracloud.Hf.Join
open Hf

theorem settled_view {s : State} {x : Args} (src : Source) (hg : Good s.hf)
    {q : State × Option Pool} (h : settled (s.putSource src) x (s.hf.pools x.pool) = some q) :
    View q.1 x.pool q.2 ∧ Frame s q.1 ∧ s.seq ≤ q.1.seq := by
  unfold settled at h
  split at h
  · rename_i hp
    cases h
    exact ⟨⟨hg.source _, hp, fun _ hc => by cases hc⟩, ⟨rfl, rfl, rfl, rfl, rfl⟩, Nat.le_refl _⟩
  · rename_i p hp
    rw [Option.map_eq_some_iff] at h
    obtain ⟨⟨s', p'⟩, hs, rfl⟩ := h
    have hid := (hg.pools _ _ hp).id
    have hsp := settle_spec (s := s.putSource src) (p := p) (hg.source _)
      (by rw [hid]; exact hp) hs
    refine ⟨⟨hsp.good, hid ▸ hsp.row, ?_⟩, ⟨hsp.env, hsp.svc, hsp.inrou, hsp.agents, hsp.models⟩,
      hsp.seq⟩
    intro p'' hp'' hle
    cases hp''
    exact hsp.live (by rw [hsp.env] at hle; exact hle)

/-- A join keeps the membership invariant, touches no other table and advances the sequence. -/
theorem safe {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hg : Good w.fam.hf) :
    Good w'.fam.hf ∧ Frame w.fam w'.fam ∧ w.fam.seq < w'.fam.seq := by
  obtain ⟨_, _, _, _, _, _, q, hq, hb⟩ := (ok ..).1 h
  obtain ⟨hv, hf, hle⟩ := settled_view _ hg hq
  have fin : ∀ {v : W}, Good v.fam.hf ∧ Frame q.1 v.fam ∧ q.1.seq < v.fam.seq →
      Good v.fam.hf ∧ Frame w.fam v.fam ∧ w.fam.seq < v.fam.seq :=
    fun ⟨h1, h2, h3⟩ => ⟨h1, hf.trans h2, Nat.lt_of_le_of_lt hle h3⟩
  unfold Branch at hb
  split at hb
  · rename_i p m ho hm
    obtain ⟨hpo, hopen⟩ := Option.filter_eq_some_iff.1 ho
    simp only [openNow, Bool.and_eq_true, beq_iff_eq] at hopen
    have hrow : q.1.hf.pools x.pool = some p := hv.row.trans hpo
    split at hb
    · rename_i ha
      exact fin (rebound_safe (w := { w with fam := q.1 }) hv.good hm ha hb)
    · rename_i ha
      exact fin (boughtIn_safe (w := { w with fam := q.1 }) hv.good hrow hopen.1 hm
        (fun m' hm' => by cases hm'; simpa using ha) hb)
  · rename_i p ho hm
    obtain ⟨hpo, hopen⟩ := Option.filter_eq_some_iff.1 ho
    simp only [openNow, Bool.and_eq_true, beq_iff_eq] at hopen
    exact fin (boughtIn_safe (w := { w with fam := q.1 }) hv.good (hv.row.trans hpo) hopen.1 hm
      (fun _ hm' => by cases hm') hb)
  · rename_i ho
    refine fin (opened_safe (w := { w with fam := q.1 }) hv.good ?_ hb)
    cases hpo : q.2 with
    | none => exact hv.good.orphan _ (hv.row.trans hpo)
    | some p =>
      have hok := hv.good.pools _ _ (hv.row.trans hpo)
      have hna : p.status ≠ .active := by
        intro hact
        by_cases hle : p.expires ≤ q.1.env.nowMs
        · exact hv.live p hpo hle hact
        · rw [hpo] at ho
          simp [openNow, hact] at ho
          exact hle ho
      exact Nat.eq_zero_of_not_pos fun hpos => hna (hok.active.2 hpos)

/-- What a join costs: nothing for an active member; otherwise a fee that equals the sum of the
refunds its members receive; or, without an open window, the full base fee to the fee sink. -/
theorem pays {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hg : Good w.fam.hf) :
    ∃ s : State, (∃ p m, Rebound a x p m { w with fam := s } w') ∨
      (∃ p old fee l, joinPlan s x p = some (fee, l) ∧ (l.map (·.2)).sum = fee ∧
        BoughtIn a x p old { w with fam := s } w') ∨
      (∃ old, Opened a x old { w with fam := s } w') := by
  obtain ⟨_, _, _, _, _, _, q, hq, hb⟩ := (ok ..).1 h
  obtain ⟨hv, _, _⟩ := settled_view _ hg hq
  have buy : ∀ {p old}, q.2.filter (openNow · q.1.env.nowMs) = some p →
      BoughtIn a x p old { w with fam := q.1 } w' → ∃ p old fee l, joinPlan q.1 x p = some (fee, l) ∧
        (l.map (·.2)).sum = fee ∧ BoughtIn a x p old { w with fam := q.1 } w' := by
    intro p old ho hbuy
    obtain ⟨hpo, hopen⟩ := Option.filter_eq_some_iff.1 ho
    simp only [openNow, Bool.and_eq_true, beq_iff_eq] at hopen
    obtain ⟨⟨fee, l⟩, hplan, _⟩ := hbuy.2
    have hc := ((hv.good.pools _ _ (hv.row.trans hpo)).active).1 hopen.1
    exact ⟨p, old, fee, l, hplan, (plan_exact hplan hc).1, hbuy⟩
  refine ⟨q.1, ?_⟩
  unfold Branch at hb
  split at hb
  · rename_i p m ho hm
    split at hb
    · exact Or.inl ⟨p, m, hb⟩
    · exact Or.inr (Or.inl (buy ho hb))
  · rename_i p ho hm
    exact Or.inr (Or.inl (buy ho hb))
  · exact Or.inr (Or.inr ⟨_, hb⟩)

/-- FINDING. A member row must satisfy `refunded ≤ paid`, but nothing bounds how often the same
member is refunded: once a member's refunds reach its payments, every join that owes it a positive
refund is refused, so no further account can enter the open window. -/
theorem refund_cap_counterexample {a d} {m : Member} {r : Nat} {rest : List (Member × Nat)}
    {w w' : W} (hfull : m.refunded = m.paid) (hr : 0 < r) :
    ¬ Refunded a d ((m, r) :: rest) w w' := by
  rintro ⟨v, _, t, ht, hval, _⟩
  have := (checkedAdd_eq_some.1 ht).2
  simp only [Member.valid, refundedRow, Bool.and_eq_true, decide_eq_true_eq] at hval
  have := hval.1.2
  omega

/-- FINDING. The join fee is rounded at nine or more decimals whatever the asset's numeric
specification, and a refund of finer precision than the specification is refused by the ledger. -/
theorem coarse_asset_counterexample {l : Ledger} {src dst : AssetKey} {q : Nat} {sp : NumericSpec}
    (hd : src.definition = dst.definition) (hs : l.spec src.definition = some sp)
    (hq : sp.admits q = false) : l.move src dst q = .error .spec := by
  unfold Ledger.move
  rw [if_neg (by simp [hd]), hs]
  simp [hq]

isi "soracloud::JoinSoracloudHfSharedLease" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::JoinSoracloudHfSharedLease {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn prorated_window_fee(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn divide_quantity_by_member_count(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn distribute_hf_join_refunds(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn transfer_hf_shared_lease_amount(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn canonical_hf_member_order(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_hf_shared_lease_queued_window(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn expire_hf_shared_lease_queued_window(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn expire_hf_shared_lease_members_except(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn ensure_soracloud_audit_sequence_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn resolve_fee_sink_account(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::impl SoraHfSharedLeaseMemberV1 {",
    "crates/iroha_data_model/src/soracloud/hosting.rs::impl SoraHfSharedLeasePoolV1 {"]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  conservation := [conservation, pays]
  invariant := [safe]

end Iroha.Isi.Soracloud.Hf.Join
