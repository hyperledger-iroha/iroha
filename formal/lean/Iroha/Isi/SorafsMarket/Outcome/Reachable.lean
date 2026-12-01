import Iroha.Isi.SorafsMarket.Outcome.Submit

/-! # SoraFS proof outcomes: reachable states, the unauthenticated archive and catalog entries -/

namespace Iroha.Isi.SorafsMarket.Outcome

theorem append_iff {b s r s'} : State.append b s r = some s' ↔
    ∃ n, b.parents + 1 ≤ u64Max ∧ b.parents + 1 = b.height ∧ s.journalOk = true ∧
      s.slot b = some n ∧ s.events.get n.1 = none ∧ s.recordOk r = true ∧ (r.at_ != 0) = true ∧
      s.outcomes.get (r.body.kind, r.body.id) = some r ∧
      s' = { s with events := s.events.put n.1 ⟨n.1, b.parents + 1, n.2, r⟩
                    head := some ⟨n.1, b.parents + 1, n.2⟩ } := by
  simp only [State.append, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, addMax_some,
    Option.some.injEq, Option.isNone_iff_eq_none, Bool.and_eq_true, beq_iff_eq]
  constructor
  · rintro ⟨t, ⟨h1, rfl⟩, _, h2, _, h3, n, h4, _, h5, _, ⟨h6, h7⟩, _, h8, rfl⟩
    exact ⟨n, h1, h2, h3, h4, h5, h6, h7, h8, rfl⟩
  · rintro ⟨n, h1, h2, h3, h4, h5, h6, h7, h8, rfl⟩
    exact ⟨_, ⟨h1, rfl⟩, (), h2, (), h3, n, h4, (), h5, (), ⟨h6, h7⟩, (), h8, rfl⟩

/-- Outcomes and journal entries are never replaced, and the sequence never goes back. -/
structure Grows (s s' : State) : Prop where
  outcomes : ∀ k r, s.outcomes.get k = some r → s'.outcomes.get k = some r
  events : ∀ q e, s.events.get q = some e → s'.events.get q = some e
  seq : ∀ x, s.head = some x → ∃ y, s'.head = some y ∧ x.seq ≤ y.seq

theorem Grows.refl (s : State) : Grows s s :=
  ⟨fun _ _ h => h, fun _ _ h => h, fun x h => ⟨x, h, Nat.le_refl _⟩⟩

theorem Grows.trans {a b c : State} (h1 : Grows a b) (h2 : Grows b c) : Grows a c where
  outcomes k r h := h2.outcomes k r (h1.outcomes k r h)
  events q e h := h2.events q e (h1.events q e h)
  seq x h := by
    obtain ⟨y, hy, l1⟩ := h1.seq x h
    obtain ⟨z, hz, l2⟩ := h2.seq y hy
    exact ⟨z, hz, Nat.le_trans l1 l2⟩

theorem Recorded.grows {b a x} {w w' : World State} (h : Recorded b a x w w')
    (hn : w.fam.outcomes.get (x.kind, x.id) = none) : Grows w.fam w'.fam := by
  obtain ⟨_, _, _, _, _, _, s, hs, rfl⟩ := h
  obtain ⟨e, h', rfl, hfree, hseq⟩ := append_spec hs
  refine ⟨fun k r hk => ?_, fun q v hq => ?_, fun y hy => ⟨h', rfl, ?_⟩⟩
  · show Table.get (Table.put _ _ _) k = some r
    rw [Table.get_put_ne _ _ (fun e => by rw [e, hk] at hn; cases hn)]
    exact hk
  · show Table.get (Table.put _ _ _) q = some v
    rw [Table.get_put_ne _ _ (fun e => by rw [← e] at hq; rw [hfree] at hq; cases hq)]
    exact hq
  · have hy' : w.fam.head = some y := hy
    simp only [hy'] at hseq
    omega

theorem outcome_none {s : State} {x : Prepared} (h : s.outcome x = some none) :
    s.outcomes.get (x.kind, x.id) = none := by
  unfold State.outcome at h
  cases hg : s.outcomes.get (x.kind, x.id) with
  | none => rfl
  | some r => simp only [hg] at h; split at h <;> cases h

theorem submit_grows {b a o} {w w' : World State} {u : Unit}
    (h : (submit b a o).run w = .ok (u, w')) : Grows w.fam w'.fam := by
  obtain ⟨x, _, _, e, he, hd⟩ := submit_ok.1 h
  cases e with
  | some r => obtain ⟨_, rfl⟩ := hd; exact Grows.refl _
  | none => exact Recorded.grows hd (outcome_none he)

theorem Pdp.grows {b a x w w'} (h : (Pdp.exec b a x).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  simp only [Pdp.exec, bind_ok_iff, view_ok_iff] at h
  obtain ⟨_, _, ⟨rfl, rfl⟩, h⟩ := h
  exact submit_grows h

theorem Potr.grows {b a x m w w'} (h : (Potr.exec b a x m).run w = .ok ((), w')) :
    Grows w.fam w'.fam := submit_grows h

theorem SetPolicy.grows {b a p w w'} (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := (SetPolicy.ok_iff ..).1 h
  show Grows w.fam (SetPolicy.after b a p w.fam)
  unfold SetPolicy.after
  split <;> exact ⟨fun _ _ h => h, fun _ _ h => h, fun x h => ⟨x, h, Nat.le_refl _⟩⟩

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | policy {w w'} (b a p) (r : Reach init w) (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    Reach init w'
  | pdp {w w'} (b a x) (r : Reach init w) (h : (Pdp.exec b a x).run w = .ok ((), w')) :
    Reach init w'
  | potr {w w'} (b a x m) (r : Reach init w) (h : (Potr.exec b a x m).run w = .ok ((), w')) :
    Reach init w'

theorem reachable_grows {init w : World State} (h : Reach init w) : Grows init.fam w.fam := by
  induction h with
  | init => exact Grows.refl _
  | policy b a p _ h ih => exact ih.trans (SetPolicy.grows h)
  | pdp b a x _ h ih => exact ih.trans (Pdp.grows h)
  | potr b a x m _ h ih => exact ih.trans (Potr.grows h)

/-! ## The archive is not authenticated -/

/-- The same provider-signed proof, reclassified. -/
def Archive.rejected (x : Archive) : Archive := { x with decision := .invalidProof, bytes := 0 }

def Archive.body (x : Archive) (s : State) : Prepared :=
  ⟨.pdp, x.challenge, s.archiveDigest x, x.provider, x.manifest, x.admission,
    decisionCode x.decision, x.issued, x.deadline, x.proof.map (·.2.1), none, x.proof.isSome⟩

theorem rejected_prepare {x : Archive} {s : State} {p} (hx : x.decision = .accepted)
    (h : x.prepare s = some p) : p = x.body s ∧ x.rejected.prepare s = some (x.rejected.body s) := by
  simp only [Archive.prepare, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h ⊢
  obtain ⟨_, hv, _, _, rfl⟩ := h
  refine ⟨rfl, (), ?_, (), ?_, rfl⟩
  · simp only [Archive.valid, hx, Bool.and_eq_true] at hv
    simp only [Archive.valid, Archive.rejected, Bool.and_eq_true]
    obtain ⟨⟨h1, ⟨hp, _⟩, _⟩, h2⟩ := hv
    refine ⟨⟨h1, ⟨⟨?_, ?_⟩, ?_⟩, ?_⟩, ?_⟩ <;> try rfl
    cases hpr : x.proof with
    | none => simp [hpr] at hp
    | some t =>
      obtain ⟨d, k, c, f⟩ := t
      rw [hpr] at h2
      simp only [Bool.and_eq_true] at h2 ⊢
      exact ⟨h2.1, rfl⟩
  · rfl

/-- **Finding.** Whenever the genuine accepted archive of a challenge is admissible, any registered
account can first archive the same signed proof as rejected; the genuine archive is then refused
forever, because the challenge identity is consumed. -/
theorem Pdp.reclassify_counterexample {b a m x w w'} (hx : x.decision = .accepted)
    (hn : w.fam.outcomes.get (.pdp, x.challenge) = none) (hm : w.ledger.account m = true)
    (hr : w.fam.recordOk ⟨x.rejected.body w.fam, m, b.nowMs⟩ = true)
    (h : (Pdp.exec b a x).run w = .ok ((), w')) :
    ∃ v, (Pdp.exec b m x.rejected).run w = .ok ((), v) ∧
      ∀ a' v', (Pdp.exec b a' x).run v ≠ .ok ((), v') := by
  obtain ⟨p, hp, hnow, e, he, hd⟩ := (Pdp.ok_iff ..).1 h
  obtain ⟨rfl, hp'⟩ := rejected_prepare hx hp
  have he' : w.fam.outcome (x.body w.fam) = some none := by
    simp only [State.outcome, Archive.body, hn]
  rw [he'] at he; cases he
  obtain ⟨_, q, hq, hg, hper, _, s, hs, _⟩ := hd
  obtain ⟨n, h1, h2, h3, h4, h5, _, _, _, _⟩ := append_iff.1 hs
  have hproof : (x.body w.fam).hasProof = true := by
    simp only [Archive.prepare, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      hx, Decision.requires, Bool.not_true, Bool.false_or, Bool.and_eq_true] at hp
    obtain ⟨_, _, _, h, _⟩ := hp
    exact h.1
  have hap := (append_iff (r := ⟨x.rejected.body w.fam, m, b.nowMs⟩) (b := b)
    (s := { w.fam with
            outcomes := w.fam.outcomes.put (.pdp, x.challenge)
              (Record.mk (x.rejected.body w.fam) m b.nowMs) })).2
    ⟨n, h1, h2, h3, h4, h5, hr, hnow, Table.get_put_same _ _ _, rfl⟩
  refine ⟨_, (Pdp.ok_iff ..).2 ⟨_, hp', hnow, none, ?_, hm, q, hq, hg, Or.inl hproof, hr, _, hap, rfl⟩,
    fun a' v' hh => ?_⟩
  · simp only [State.outcome, Archive.body, Archive.rejected, hn]
  · obtain ⟨p2, hp2, _, e2, he2, hd2⟩ := (Pdp.ok_iff ..).1 hh
    obtain ⟨rfl, _⟩ := rejected_prepare hx hp2
    simp only [State.outcome, Archive.body, Table.get_put_same] at he2
    split at he2
    · cases he2
      have e3 := hd2.1
      simp only [Archive.body, Archive.rejected, Prepared.mk.injEq, hx, decisionCode] at e3
      exact absurd e3.2.2.2.2.2.2.1 (by decide)
    · cases he2

isi "iroha.instruction.v1::sorafs::SubmitSorafsProofOutcome" / "Pdp" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::impl Execute for SubmitSorafsProofOutcome",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::fn prepare_pdp_outcome(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::fn validate_outcome_against_current_policy(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::fn append_event_journal("]
  model := Pdp.exec
  characterization := [Pdp.ok_iff]
  effects := [Pdp.within]
  authority := [Pdp.authority]
  invariant := [Pdp.once, Pdp.grows]
  property := [Pdp.reclassify_counterexample]

isi "iroha.instruction.v1::sorafs::SubmitSorafsProofOutcome" / "Potr" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::impl Execute for SubmitSorafsProofOutcome",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::fn prepare_potr_outcome(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_proof_outcome.rs::fn read_outcome("]
  model := Potr.exec
  characterization := [Potr.ok_iff]
  effects := [Potr.within]
  authority := [Potr.authority]
  invariant := [Potr.once, Potr.grows]

end Iroha.Isi.SorafsMarket.Outcome
