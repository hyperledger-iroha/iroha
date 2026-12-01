import Iroha.Isi.SorafsPin.Content

/-!
# Content chunk references over every reachable state

While the total references to a chunk fit in `u32`, every stored reference count equals the number
of references held by stored bundles, so no retirement can prune a chunk that a bundle still needs.
-/

namespace Iroha.Isi.SorafsPin.Content

def cnt (t : Table Nat Chunk) (h : Nat) : Nat :=
  match t.get h with | some c => c.refs | none => 0

/-- References to one chunk held by all stored bundles. -/
def references (bs : Table Nat Bundle) (h : Nat) : Nat := bs.sum (fun b => b.chunkHashes.count h)

theorem cnt_put (t : Table Nat Chunk) (j : Nat) (c : Chunk) (h : Nat) :
    cnt (t.put j c) h = if j = h then c.refs else cnt t h := by
  unfold cnt; rw [Table.get_put]; by_cases hj : j = h <;> simp [hj]

theorem cnt_del (t : Table Nat Chunk) (j h : Nat) :
    cnt (t.del j) h = if j = h then 0 else cnt t h := by
  unfold cnt; rw [Table.get_del]; by_cases hj : j = h <;> simp [hj]

theorem cnt_add (t : Table Nat Chunk) (c : Nat × Nat) (h : Nat) (hb : cnt t h + 1 ≤ u32Max) :
    cnt (addChunk t c) h = cnt t h + if c.1 = h then 1 else 0 := by
  unfold addChunk
  split
  · rename_i x hx
    rw [cnt_put]
    by_cases hc : c.1 = h
    · subst hc
      have : cnt t c.1 = x.refs := by simp [cnt, hx]
      rw [this] at hb
      simp [this, satAdd, hb]
    · simp [hc]
  · rename_i hx
    rw [cnt_put]
    by_cases hc : c.1 = h
    · subst hc; simp [cnt, hx]
    · simp [hc]

theorem cnt_addChunks (t : Table Nat Chunk) (cs : List (Nat × Nat)) (h : Nat)
    (hb : cnt t h + (cs.map Prod.fst).count h + 1 ≤ u32Max) :
    cnt (addChunks t cs) h = cnt t h + (cs.map Prod.fst).count h := by
  induction cs generalizing t with
  | nil => simp [addChunks]
  | cons c cs ih =>
    simp only [List.map_cons, List.count_cons] at hb ⊢
    have h1 := cnt_add t c h (by omega)
    have h2 := ih (addChunk t c) (by rw [h1]; by_cases hc : c.1 = h <;> simp [hc] at hb ⊢ <;> omega)
    show cnt (addChunks (addChunk t c) cs) h = _
    rw [h2, h1]; by_cases hc : c.1 = h <;> simp [hc] <;> omega

theorem cnt_drop (t : Table Nat Chunk) (j h : Nat) :
    cnt (dropChunk t j) h = cnt t h - if j = h then 1 else 0 := by
  unfold dropChunk
  split
  · rename_i hx
    by_cases hj : j = h
    · subst hj; simp [cnt, hx]
    · simp [hj]
  · rename_i x hx
    have hc : cnt t j = x.refs := by simp [cnt, hx]
    split
    · rename_i h0; rw [cnt_del]
      by_cases hj : j = h
      · subst hj; simp [hc, h0]
      · simp [hj]
    · split
      · rename_i h0; rw [cnt_del]
        by_cases hj : j = h
        · subst hj; simp [hc, h0]
        · simp [hj]
      · rw [cnt_put]
        by_cases hj : j = h
        · subst hj; simp [hc]
        · simp [hj]

theorem cnt_dropChunks (t : Table Nat Chunk) (hs : List Nat) (h : Nat) :
    cnt (dropChunks t hs) h = cnt t h - hs.count h := by
  induction hs generalizing t with
  | nil => simp [dropChunks]
  | cons j hs ih =>
    show cnt (dropChunks (dropChunk t j) hs) h = _
    rw [ih, cnt_drop, List.count_cons]
    by_cases hj : j = h <;> simp [hj] <;> omega

/-- The family invariant. -/
structure Ok (s : State) : Prop where
  unique : s.bundles.keys.Nodup
  counted : ∀ h, cnt s.chunks h = references s.bundles h

/-- One successful instruction. A publication counts only while every reference total fits. -/
inductive Step : World State → World State → Prop
  | publish {a id t given e w w'} (h : (Publish.exec a id t given e).run w = .ok ((), w'))
      (fits : ∀ c, references w'.fam.bundles c < u32Max) : Step w w'
  | retire {a id w w'} (h : (Retire.exec a id).run w = .ok ((), w')) : Step w w'

theorem Publish.preserves {a id t given e} {w w' : World State}
    (h : (Publish.exec a id t given e).run w = .ok ((), w'))
    (fits : ∀ c, references w'.fam.bundles c < u32Max) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨m, g, rfl⟩ := (Publish.exec_ok_iff ..).1 h
  refine ⟨Table.nodup_put ok.unique _ _, fun c => ?_⟩
  have href : references (published w.fam a t m e).bundles c =
      references w.fam.bundles c + ((t.chunks w.fam.cfg.chunkSize).map Prod.fst).count c := by
    simp only [published, references]
    rw [Table.sum_put_new _ _ _ _ g.fresh]; simp [record]
  have hb := fits c
  simp only [href] at hb ⊢
  show cnt (addChunks _ _) c = _
  rw [cnt_addChunks _ _ _ (by rw [ok.counted c]; omega), ok.counted c]

theorem Retire.preserves {a id} {w w' : World State}
    (h : (Retire.exec a id).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨b, hb, _, rfl⟩ := (Retire.exec_ok_iff ..).1 h
  refine ⟨Table.nodup_del ok.unique _, fun c => ?_⟩
  have := Table.sum_del (fun b => b.chunkHashes.count c) ok.unique hb
  dsimp only at this
  simp only [retired, cnt_dropChunks, ok.counted c]
  unfold references
  omega

theorem Step.preserves {w w' : World State} (h : Step w w') (ok : Ok w.fam) : Ok w'.fam := by
  cases h with
  | publish h fits => exact Publish.preserves h fits ok
  | retire h => exact Retire.preserves h ok

inductive Reachable (init : World State) : World State → Prop
  | refl : Reachable init init
  | step {w w'} : Reachable init w → Step w w' → Reachable init w'

theorem Reachable.ok {init w : World State} (hi : Ok init.fam) (h : Reachable init w) :
    Ok w.fam := by
  induction h with
  | refl => exact hi
  | step _ hs ih => exact hs.preserves ih

/-- In every reachable state each chunk of each stored bundle is stored. -/
theorem Reachable.available {init w : World State} (hi : Ok init.fam) (hr : Reachable init w)
    {id : Nat} {b : Bundle} (hb : w.fam.bundles.get id = some b) {h : Nat}
    (hm : h ∈ b.chunkHashes) : (w.fam.chunks.get h).isSome := by
  have ok := hr.ok hi
  have h1 : b.chunkHashes.count h ≤ references w.fam.bundles h :=
    Table.sum_mem_le (fun b => b.chunkHashes.count h) (Table.mem_of_get _ _ _ hb)
  have h2 : 0 < b.chunkHashes.count h := List.count_pos_iff.2 hm
  have h3 := ok.counted h
  unfold cnt at h3
  cases hc : w.fam.chunks.get h with
  | some c => rfl
  | none => rw [hc] at h3; simp only at h3; omega

/-- A retirement leaves every chunk of every other bundle in place. -/
theorem Retire.keeps_others {a id} {init w w' : World State} (hi : Ok init.fam)
    (hr : Reachable init w) (h : (Retire.exec a id).run w = .ok ((), w')) {j : Nat} {b : Bundle}
    (hb : w'.fam.bundles.get j = some b) {c : Nat} (hm : c ∈ b.chunkHashes) :
    (w'.fam.chunks.get c).isSome :=
  Reachable.available hi (.step hr (.retire h)) hb hm

/-- Saturation breaks the count: at `u32::MAX` references one more publication is not counted, so
releasing exactly the counted references prunes a chunk that is still referenced. -/
theorem Publish.saturation_counterexample (d : Nat) :
    let t : Table Nat Chunk := [(0, ⟨d, u32Max⟩)]
    cnt (addChunk t (0, d)) 0 = u32Max := by
  simp [addChunk, Table.get, Table.put, cnt, satAdd, u32Max]

isi "iroha.instruction.v1::content::PublishContentBundle" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/content.rs::impl Execute for iroha_data_model::isi::content::PublishContentBundle",
    "crates/iroha_core/src/smartcontracts/isi/content.rs::fn build_manifest(",
    "crates/iroha_core/src/smartcontracts/isi/content.rs::pub fn parse_tar_index(",
    "crates/iroha_data_model/src/content.rs::pub fn inc(&mut self)"]
  model := Publish.exec
  characterization := [Publish.exec_ok_iff]
  effects := [Publish.exec_within]
  authority := [Publish.native_permissionless, Publish.baseline_genesis_only]
  invariant := [Publish.preserves, Publish.no_replay]

isi "iroha.instruction.v1::content::RetireContentBundle" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/content.rs::impl Execute for iroha_data_model::isi::content::RetireContentBundle",
    "crates/iroha_data_model/src/content.rs::pub fn dec_and_should_prune(&mut self) -> bool"]
  model := Retire.exec
  characterization := [Retire.exec_ok_iff]
  effects := [Retire.exec_within]
  authority := [Retire.authority]
  invariant := [Retire.preserves, Retire.no_replay, Retire.keeps_others]

end Iroha.Isi.SorafsPin.Content
