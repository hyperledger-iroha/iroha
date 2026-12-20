import Iroha.Isi.Runtime.ThresholdReach

/-! Installed sessions are permanent, no certificate is applied twice, and the catalog entries. -/

namespace Iroha.Isi.Runtime.Threshold

theorem step_tle {c : Crypto} {w w' : World State} (st : Step c w w') {i : Nat} {t : Tle}
    (ht : w.fam.tles i = some t) : w'.fam.tles i = some t := by
  cases st with
  | @apply w' a cert h =>
    obtain ⟨_, g, rfl⟩ := (apply_ok ..).1 h
    unfold actionGuards at g
    show (actionAfter c cert w.fam).tles i = some t
    unfold actionAfter
    cases ha : cert.action with
    | finalizeBeacon => simp only; rw [(beacon_rest c cert w.fam).2]; exact ht
    | retireTle => exact ht
    | installTle =>
      rw [ha] at g
      simp only [installGuards] at g
      simp only [installAfter]
      cases hd : c.decodeTle cert.publicState with
      | none => exact ht
      | some n =>
        rw [hd] at g
        simp only [List.forall_mem_append, List.forall_mem_cons] at g
        have fresh := g.1.1.2.2.1
        have same := g.1.1.2.1
        simp only [Bool.and_eq_true, beq_iff_eq] at same
        have ne : i ≠ cert.session := by
          intro e; subst e
          rw [same.1.1.1.1, ht] at fresh; cases fresh
        simp only [put_ne ne]; exact ht
  | other _ h _ => show _ = _; rw [h]; exact ht

/-- A Parliament timelock session is never replaced or removed. -/
theorem reach_tle {c : Crypto} {w w' : World State} (h : Reach (Step c) w w') {i : Nat} {t : Tle}
    (ht : w.fam.tles i = some t) : w'.fam.tles i = some t :=
  h.invariant (P := fun w => w.fam.tles i = some t) (fun a b => step_tle b a) ht

theorem step_beacon {c : Crypto} {w w' : World State} (st : Step c w w') {i : Nat}
    (hb : (w.fam.beacons i).isSome = true) : (w'.fam.beacons i).isSome = true := by
  cases st with
  | @apply w' a cert h =>
    obtain ⟨_, _, rfl⟩ := (apply_ok ..).1 h
    show ((actionAfter c cert w.fam).beacons i).isSome = true
    unfold actionAfter
    cases ha : cert.action with
    | retireTle => exact hb
    | installTle => simp only [installAfter]; split <;> exact hb
    | finalizeBeacon =>
      simp only [beaconAfter]
      split
      · exact hb
      · split <;> (by_cases e : i = cert.session
                   · subst e; simp
                   · simp only [put_ne e]; exact hb)
  | other _ _ h => exact h i hb

theorem reach_beacon {c : Crypto} {w w' : World State} (h : Reach (Step c) w w') {i : Nat}
    (hb : (w.fam.beacons i).isSome = true) : (w'.fam.beacons i).isSome = true :=
  h.invariant (P := fun w => (w.fam.beacons i).isSome = true) (fun a b => step_beacon b a) hb

/-- A signed PQ epoch cannot install a threshold transcript, even at genesis. -/
theorem finalizeBeacon_excludes_pq {c a cert} {w w' : World State}
    (h : (finalizeBeacon c a cert).run w = .ok ((), w')) :
    ∃ auth, w.fam.authority = some auth ∧ auth.beacon ≠ .pqV1 := by
  obtain ⟨_, g, _⟩ := (finalizeBeacon_ok ..).1 h
  simp only [beaconGuards, asAction] at g
  cases hd : c.decodeBeacon cert.publicState with
  | none => simp [hd] at g
  | some b =>
    simp only [hd, List.forall_mem_cons] at g
    simpa [Option.any_eq_true] using g.2.2.2.2.1

/-- A finalized beacon session is installed at most once over the whole history. -/
theorem finalizeBeacon_once {c a cert} {w w' v v' : World State}
    (h : (finalizeBeacon c a cert).run w = .ok ((), w')) (later : Reach (Step c) w' v)
    (b : AccountId) (cert' : Cert) (same : cert'.session = cert.session) :
    (finalizeBeacon c b cert').run v ≠ .ok ((), v') := by
  intro h2
  obtain ⟨_, g, rfl⟩ := (finalizeBeacon_ok ..).1 h
  obtain ⟨_, g2, _⟩ := (finalizeBeacon_ok ..).1 h2
  simp only [beaconGuards, asAction] at g g2
  cases hd : c.decodeBeacon cert.publicState with
  | none => simp [hd] at g
  | some x =>
    have in1 : ((beaconAfter c (asAction cert .finalizeBeacon) w.fam).beacons cert.session).isSome = true := by
      simp only [beaconAfter, asAction, hd]; split <;> simp
    have in2 := reach_beacon later in1
    cases hd2 : c.decodeBeacon cert'.publicState with
    | none => simp [hd2] at g2
    | some y =>
      simp only [hd2, List.forall_mem_cons] at g2
      have := g2.2.2.1
      rw [same] at this
      cases hv : v.fam.beacons cert.session with
      | none => simp [hv] at in2
      | some z => simp [hv] at this

/-- A timelock session is installed at most once over the whole history, also after retirement. -/
theorem installTle_once {c a cert} {w w' v v' : World State}
    (h : (installTle c a cert).run w = .ok ((), w')) (later : Reach (Step c) w' v)
    (b : AccountId) (cert' : Cert) (same : cert'.session = cert.session) :
    (installTle c b cert').run v ≠ .ok ((), v') := by
  intro h2
  obtain ⟨_, g, rfl⟩ := (installTle_ok ..).1 h
  obtain ⟨_, g2, _⟩ := (installTle_ok ..).1 h2
  simp only [installGuards, asAction] at g g2
  cases hd : c.decodeTle cert.publicState with
  | none => simp [hd] at g
  | some x =>
    have in1 : (installAfter c (asAction cert .installTle) w.fam).tles cert.session = some x := by
      simp [installAfter, asAction, hd]
    have in2 := reach_tle later in1
    cases hd2 : c.decodeTle cert'.publicState with
    | none => simp [hd2] at g2
    | some y =>
      simp only [hd2, List.forall_mem_append, List.forall_mem_cons, Bool.and_eq_true, beq_iff_eq] at g2
      have fresh := g2.1.1.2.2.1
      rw [g2.1.1.2.1.1.1.1.1, same, in2] at fresh
      cases fresh

/-- Retirement waits out every committed ballot deadline and closes only the active session. -/
theorem retireTle_retained {c a cert} {w w' : World State} (h : (retireTle c a cert).run w = .ok ((), w')) :
    w.fam.activeTle = some cert.session ∧ w'.fam.activeTle = none ∧
      (∀ d, w.fam.retention cert.session = some d → d < w.fam.height) ∧ w'.fam.tles = w.fam.tles := by
  obtain ⟨_, g, rfl⟩ := (retireTle_ok ..).1 h
  simp only [retireGuards, asAction, List.forall_mem_cons, List.not_mem_nil, false_implies,
    implies_true, and_true, Option.all_eq_true, decide_eq_true_eq, beq_iff_eq] at g
  exact ⟨g.2.2.2.1, rfl, g.2.2.1, rfl⟩

theorem finalizeBeacon_authority {c a cert} {w w' : World State}
    (h : (finalizeBeacon c a cert).run w = .ok ((), w')) : ∃ r, w.fam.roster = some r ∧
      cert.effective = w.fam.height ∧ cert.sigs.length = 2 * ((r.length - 1) / 3) + 1 ∧
      (cert.sigs.map Prod.fst).Nodup := by
  unfold finalizeBeacon at h
  obtain ⟨r, h1, h2, _, h4, h5, _⟩ := apply_authority h
  exact ⟨r, h1, h2, h4, h5⟩
theorem installTle_authority {c a cert} {w w' : World State}
    (h : (installTle c a cert).run w = .ok ((), w')) : ∃ r, w.fam.roster = some r ∧
      cert.effective = w.fam.height ∧ cert.sigs.length = 2 * ((r.length - 1) / 3) + 1 ∧
      (cert.sigs.map Prod.fst).Nodup := by
  unfold installTle at h
  obtain ⟨r, h1, h2, _, h4, h5, _⟩ := apply_authority h
  exact ⟨r, h1, h2, h4, h5⟩
theorem retireTle_authority {c a cert} {w w' : World State}
    (h : (retireTle c a cert).run w = .ok ((), w')) : ∃ r, w.fam.roster = some r ∧
      cert.effective = w.fam.height ∧ cert.sigs.length = 2 * ((r.length - 1) / 3) + 1 ∧
      (cert.sigs.map Prod.fst).Nodup := by
  unfold retireTle at h
  obtain ⟨r, h1, h2, _, h4, h5, _⟩ := apply_authority h
  exact ⟨r, h1, h2, h4, h5⟩

theorem installTle_disjoint {c a cert} {w w' : World State} (d : Disjoint w.fam.intervals)
    (h : (installTle c a cert).run w = .ok ((), w')) : Disjoint w'.fam.intervals := by
  obtain ⟨_, g, rfl⟩ := (installTle_ok ..).1 h; exact install_disjoint d g
theorem retireTle_disjoint {c a cert} {w w' : World State} (d : Disjoint w.fam.intervals)
    (h : (retireTle c a cert).run w = .ok ((), w')) : Disjoint w'.fam.intervals := by
  obtain ⟨_, g, rfl⟩ := (retireTle_ok ..).1 h; exact retire_disjoint d g

isi "iroha.consensus.threshold-key-lifecycle.apply.v1" / "FinalizeGlobalBeaconKey" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for consensus_keys::ApplyThresholdKeyLifecycleCertificateV1 {",
    "crates/iroha_core/src/state.rs::pub(crate) fn verify_lifecycle_certificate_with_target_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn threshold_key_lifecycle_frozen_roster_v1(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn validate_beacon_finalization(",
    "crates/iroha_core/src/state/validator_committee.rs::fn validate_beacon_preparation("]
  model := finalizeBeacon
  characterization := [finalizeBeacon_ok]
  effects := [finalizeBeacon_within]
  authority := [finalizeBeacon_authority]
  invariant := [finalizeBeacon_once, finalizeBeacon_excludes_pq]

isi "iroha.consensus.threshold-key-lifecycle.apply.v1" / "InstallParliamentTleKey" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for consensus_keys::ApplyThresholdKeyLifecycleCertificateV1 {",
    "crates/iroha_core/src/state.rs::pub(crate) fn verify_lifecycle_certificate_with_target_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn put_tle_key_session(",
    "crates/iroha_core/src/state.rs::pub(crate) fn activate_tle_key_session(",
    "crates/iroha_core/src/state.rs::pub(crate) fn validate_tle_key_session_roster_binding_v1(",
    "crates/iroha_core_timed_ovn/src/tle.rs::pub fn cut_over_after("]
  model := installTle
  characterization := [installTle_ok]
  effects := [installTle_within]
  authority := [installTle_authority]
  invariant := [installTle_once, installTle_disjoint]

isi "iroha.consensus.threshold-key-lifecycle.apply.v1" / "RetireParliamentTleKey" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for consensus_keys::ApplyThresholdKeyLifecycleCertificateV1 {",
    "crates/iroha_core/src/state.rs::pub(crate) fn verify_lifecycle_certificate_with_target_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn retire_tle_key_session(",
    "crates/iroha_core/src/state.rs::fn tle_key_session_retention_deadline_v1("]
  model := retireTle
  characterization := [retireTle_ok]
  effects := [retireTle_within]
  authority := [retireTle_authority]
  invariant := [retireTle_retained, retireTle_disjoint]

end Iroha.Isi.Runtime.Threshold
