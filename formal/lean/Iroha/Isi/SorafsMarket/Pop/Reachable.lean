import Iroha.Isi.SorafsMarket.Pop.Batch

/-! # SoraFS PoP registry: reachable states, the lifetime revocation cap and catalog entries -/

namespace Iroha.Isi.SorafsMarket.Pop

/-- Versions and the audit sequence never go back, across any sequence of registry instructions. -/
def Le (s s' : State) : Prop :=
  ∀ c, s.status = some c → ∃ c', s'.status = some c' ∧ c.tree ≤ c'.tree ∧ c.list ≤ c'.list ∧
    c.seq ≤ c'.seq ∧ c.revoked ≤ c'.revoked

inductive Step : World State → World State → Prop where
  | policy {w w'} (b a p) (h : (SetPolicy.exec b a p).run w = .ok ((), w')) : Step w w'
  | commit {w w'} (b a x) (h : (Commit.exec b a x).run w = .ok ((), w')) : Step w w'
  | publish {w w'} (b a x) (h : (Publish.exec b a x).run w = .ok ((), w')) : Step w w'

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} : Reach init w → Step w w' → Reach init w'

theorem Step.le {w w' : World State} (h : Step w w') : Le w.fam w'.fam := by
  intro c hc
  cases h with
  | policy b a p h =>
    obtain ⟨_, _, _, _, _, _, c0, ha, x, hx, rfl⟩ := (SetPolicy.ok_iff ..).1 h
    have : c0 = c := by
      unfold State.activates at ha
      split at ha
      · rename_i h2; rw [hc] at h2; cases h2
      · rename_i h2
        rw [hc] at h2; cases h2
        simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at ha
        obtain ⟨_, _, _, _, _, _, rfl⟩ := ha
        rfl
      · cases ha
    subst this
    have := (nextAudit_spec hx).1
    exact ⟨_, rfl, Nat.le_refl _, Nat.le_refl _, by show c0.seq ≤ x.seq; omega, Nat.le_refl _⟩
  | commit b a x h =>
    obtain ⟨hv, _, c', hc', ht, hs⟩ := Commit.successor hc h
    obtain ⟨_, _, ⟨p, c0⟩, hp, _, y, hy, _, _, _, _, n, _, u, hu, rfl⟩ := (Commit.ok_iff ..).1 h
    obtain ⟨_, hst, _⟩ := active_spec hp
    rw [hc] at hst; cases hst
    cases hc'
    refine ⟨_, rfl, ?_, ?_, ?_, Nat.le_refl _⟩
    · show c.tree ≤ x.root.version; omega
    · show c.list ≤ x.list.version
      unfold Batch.base at hy
      split at hy
      · rename_i h0
        have h0 : c.tree = 0 := h0
        obtain ⟨_, _, _, ha⟩ : c.tree = 0 ∧ True ∧ True ∧ w.fam.statusOk c = true := by
          refine ⟨h0, trivial, trivial, ?_⟩
          simp only [State.active, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
            Option.some.injEq, Prod.mk.injEq] at hp
          obtain ⟨_, _, _, _, q, _, _, _, _, _, _, _, d, _, _, hd, _, _, _, rfl⟩ := hp
          exact hd
        have hl : c.list = 0 := by
          simp only [State.statusOk, Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq, bne_iff_ne,
            ne_eq] at ha
          rcases ha.2 with h1 | h1
          · exact h1.1.1.1.2
          · exact absurd h0 h1.1.1.1.1.1.2
        omega
      · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Bool.and_eq_true,
          beq_iff_eq] at hy
        obtain ⟨_, _, _, _, _, _, _, ⟨_, h1⟩, _⟩ := hy
        omega
    · have e : u.seq = c.seq + 1 := (nextAudit_spec hu).1
      show c.seq ≤ u.seq
      omega
  | publish b a x h =>
    obtain ⟨c0, l, c', hc0, _, _, hc', h1, h2, _, h3⟩ := Publish.monotone h
    rw [hc] at hc0; cases hc0
    obtain ⟨_, _, ⟨p, d⟩, hp, _, l', _, _, _, _, _, u, _, _, n, _, _, rfl⟩ := (Publish.ok_iff ..).1 h
    obtain ⟨_, hst, _⟩ := active_spec hp
    rw [hc] at hst; cases hst
    cases hc'
    exact ⟨_, rfl, Nat.le_refl _, by show c.list ≤ x.list.version; simp only [Status.link] at h1; omega,
      by omega, by omega⟩

theorem Le.trans {a b c : State} (h1 : Le a b) (h2 : Le b c) : Le a c := by
  intro x hx
  obtain ⟨y, hy, l1, l2, l3, l4⟩ := h1 x hx
  obtain ⟨z, hz, m1, m2, m3, m4⟩ := h2 y hy
  exact ⟨z, hz, Nat.le_trans l1 m1, Nat.le_trans l2 m2, Nat.le_trans l3 m3, Nat.le_trans l4 m4⟩

theorem reachable_monotone {init w : World State} (h : Reach init w) : Le init.fam w.fam := by
  induction h with
  | init => exact fun c hc => ⟨c, hc, Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, Nat.le_refl _⟩
  | step _ hs ih => exact ih.trans hs.le

/-! ## The cumulative list is capped for the life of the registry -/

theorem nodup_subset_length {α : Type} [DecidableEq α] : ∀ {l m : List α}, l.Nodup →
    (∀ x ∈ l, x ∈ m) → l.length ≤ m.length
  | [], m, _, _ => Nat.zero_le _
  | a :: l, m, hn, hs => by
    obtain ⟨ha, hn⟩ := List.nodup_cons.1 hn
    have hm : a ∈ m := hs a List.mem_cons_self
    have h1 : l.length ≤ (m.erase a).length := nodup_subset_length hn (fun x hx =>
      (List.mem_erase_of_ne (fun e => by subst e; exact ha hx)).2 (hs x (List.mem_cons_of_mem _ hx)))
    rw [List.length_erase_of_mem hm] at h1
    have h2 : 0 < m.length := List.length_pos_of_mem hm
    simp only [List.length_cons]
    omega

theorem sorted_lt : ∀ {l : List Entry} {a : Entry}, sorted (a :: l) = true →
    ∀ x ∈ l, a.nonce < x.nonce
  | [], a, _, x, hx => by cases hx
  | b :: t, a, h, x, hx => by
    simp only [sorted, Bool.and_eq_true, decide_eq_true_eq] at h
    rcases List.mem_cons.1 hx with rfl | hx
    · exact h.1
    · exact Nat.lt_trans h.1 (sorted_lt h.2 x hx)

theorem sorted_nodup : ∀ {l : List Entry}, sorted l = true → l.Nodup
  | [], _ => List.nodup_nil
  | [a], _ => by simp
  | a :: b :: t, h => by
    have h' := h
    simp only [sorted, Bool.and_eq_true] at h
    refine List.nodup_cons.2 ⟨fun hm => ?_, sorted_nodup h.2⟩
    exact absurd (sorted_lt h' a hm) (Nat.lt_irrefl _)

/-- **Finding.** The published list is cumulative and bounded by 4096 entries. Once the active list
is full, no revocation publication can ever succeed again, whatever the issuer signs. -/
theorem Publish.list_full_counterexample {b a x w w' c l} (hc : w.fam.status = some c)
    (hl : w.fam.list c.list = some l) (hf : l.body.entries.length = 4096) :
    (Publish.exec b a x).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨hv, _, ⟨p, d⟩, hp, _, l', hl', _, hk, hne, _⟩ := (Publish.ok_iff ..).1 h
  obtain ⟨_, hst, _⟩ := active_spec hp
  rw [hc] at hst; cases hst
  rw [hl] at hl'; cases hl'
  have hsub : ∀ e ∈ l.body.entries, e ∈ x.list.entries := fun e he => by
    have := List.all_eq_true.1 hk e he
    simp only [beq_iff_eq] at this
    exact List.mem_of_find?_eq_some this
  have hnd : l.body.entries.Nodup := by
    simp only [State.list, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq, Bool.and_eq_true, RevList.valid] at hl
    obtain ⟨r, _, _, ⟨⟨⟨⟨⟨⟨_, hs⟩, _⟩, _⟩, _⟩, _⟩, _⟩, rfl⟩ := hl
    exact sorted_nodup hs
  cases hadd : x.added l.body.entries with
  | nil => rw [hadd] at hne; cases hne
  | cons e t =>
    have he : e ∈ x.added l.body.entries := by rw [hadd]; exact List.mem_cons_self
    simp only [Publish.added, List.mem_filter, Bool.not_eq_true', List.any_eq_false,
      beq_iff_eq] at he
    have hnot : e ∉ l.body.entries := fun hm => he.2 e hm rfl
    have := nodup_subset_length (l := e :: l.body.entries) (m := x.list.entries)
      (List.nodup_cons.2 ⟨hnot, hnd⟩) (fun y hy => by
        rcases List.mem_cons.1 hy with rfl | hy
        · exact he.1
        · exact hsub y hy)
    simp only [RevList.valid, Bool.and_eq_true, decide_eq_true_eq] at hv
    simp only [List.length_cons] at this
    omega

isi "iroha.instruction.v1::sorafs::CommitSorafsPopCredentialBatch" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::impl Execute for CommitSorafsPopCredentialBatch",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn active_policy(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn validate_publication_identity(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn validate_publication_time(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn read_root_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn read_credential_with_current(",
    "crates/iroha_data_model/src/sorafs/pop_registry.rs::impl PopCredentialCommitmentBatchV1 {",
    "crates/iroha_data_model/src/sorafs/pop_registry.rs::impl PopCredentialCommitmentV1 {"]
  model := Commit.exec
  characterization := [Commit.ok_iff]
  effects := [Commit.within]
  authority := [Commit.authority]
  invariant := [Commit.successor]

isi "iroha.instruction.v1::sorafs::PublishSorafsPopRevocationList" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::impl Execute for PublishSorafsPopRevocationList",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn read_revocation_publication_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn read_nonce_binding_with_current(",
    "crates/sorafs_manifest/src/pop_credentials.rs::impl PopRevocationListV1 {"]
  model := Publish.exec
  characterization := [Publish.ok_iff]
  effects := [Publish.within]
  authority := [Publish.authority]
  invariant := [Publish.monotone]
  property := [Publish.list_full_counterexample]

end Iroha.Isi.SorafsMarket.Pop
