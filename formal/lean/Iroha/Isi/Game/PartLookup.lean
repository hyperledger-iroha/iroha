import Iroha.Isi.Game.PartEvolveTransfer

/-! Lookups of one unit through the partition operations. -/

namespace Iroha.Isi.Game.Partition

/-- The sequence of unit `u` when it is live in `p`. -/
def Part.liveSeq (p : Part) (u : Nat) : Option Nat := (p.unit? u).map (·.seq)

theorem find_insertUnit_ne {x : GameUnit} {u : Nat} (h : x.id ≠ u) : ∀ xs : List GameUnit,
    (insertUnit x xs).find? (fun y => y.id == u) = xs.find? (fun y => y.id == u)
  | [] => by simp [insertUnit, h]
  | y :: ys => by
    unfold insertUnit
    split
    · simp [h]
    · simp only [List.find?_cons, find_insertUnit_ne h ys]

theorem find_insertUnit_eq {x : GameUnit} {u : Nat} (h : x.id = u) : ∀ xs : List GameUnit,
    xs.find? (fun y => y.id == u) = none →
    (insertUnit x xs).find? (fun y => y.id == u) = some x
  | [], _ => by simp [insertUnit, h]
  | y :: ys, hn => by
    simp only [List.find?_eq_none, List.mem_cons, forall_eq_or_imp] at hn
    unfold insertUnit
    split
    · simp [h]
    · have hy : (y.id == u) = false := by simpa using hn.1
      simp only [List.find?_cons, hy]
      exact find_insertUnit_eq h ys (by simpa [List.find?_eq_none] using hn.2)

theorem find_insertKnown_ne {x : Known} {u : Nat} (h : x.id ≠ u) : ∀ xs : List Known,
    (insertKnown x xs).find? (fun y => y.id == u) = xs.find? (fun y => y.id == u)
  | [] => by simp [insertKnown, h]
  | y :: ys => by
    unfold insertKnown
    split
    · simp [h]
    · simp only [List.find?_cons, find_insertKnown_ne h ys]

theorem find_insertKnown_some {x : Known} {u : Nat} (h : x.id = u) : ∀ xs : List Known,
    ((insertKnown x xs).find? (fun y => y.id == u)).isSome = true
  | [] => by simp [insertKnown, h]
  | y :: ys => by
    unfold insertKnown
    split
    · simp [h]
    · by_cases hy : y.id = u
      · simp [hy]
      · have : (y.id == u) = false := by simpa using hy
        simp only [List.find?_cons, this]
        exact find_insertKnown_some h ys

theorem find_mapKnown {id s u : Nat} : ∀ xs : List Known,
    ((xs.map fun k => if k.id = id then { k with seq := s } else k).find? fun k => k.id == u).isSome
      = (xs.find? fun k => k.id == u).isSome
  | [] => rfl
  | k :: ks => by
    have e : (if k.id = id then { k with seq := s } else k).id = k.id := by split <;> rfl
    simp only [List.map_cons, List.find?_cons, e]
    cases (k.id == u)
    · exact find_mapKnown ks
    · rfl

/-- A watermark never disappears, and the written one exists. -/
theorem setWatermark_known {p q : Part} {id s u : Nat} (h : setWatermark p id s = some q) :
    ((p.seq? u).isSome = true → (q.seq? u).isSome = true) ∧ (q.seq? id).isSome = true ∧
    (id ≠ u → (q.seq? u).isSome = (p.seq? u).isSome) := by
  unfold setWatermark at h
  split at h
  · rename_i hs
    cases h
    simp only [Part.seq?, Option.isSome_map] at hs ⊢
    exact ⟨fun hp => by rw [find_mapKnown]; exact hp, by rw [find_mapKnown]; exact hs,
      fun _ => by rw [find_mapKnown]⟩
  · split at h <;> cases h
    simp only [Part.seq?, Option.isSome_map]
    refine ⟨fun hp => ?_, find_insertKnown_some (x := ⟨id, s⟩) rfl _, fun hne => ?_⟩
    · by_cases he : id = u
      · exact find_insertKnown_some he _
      · rw [find_insertKnown_ne (by exact he)]; exact hp
    · rw [find_insertKnown_ne (by exact hne)]

theorem unit_frame {p q : Part} {u : Nat} (h : q.units = p.units) : q.liveSeq u = p.liveSeq u := by
  simp [Part.liveSeq, Part.unit?, h]

theorem liveSeq_filter {p : Part} {us : List GameUnit} {id u : Nat}
    (h : us = p.units.filter fun x => x.id != id) :
    (us.find? (fun y => y.id == u)) = if id = u then none else p.units.find? fun y => y.id == u := by
  subst h
  by_cases he : id = u
  · subst he
    simp [List.find?_eq_none]
  · rw [if_neg he]
    induction p.units with
    | nil => rfl
    | cons x xs ih =>
      by_cases hx : x.id = id
      · have h1 : (x.id != id) = false := by simp [hx]
        have h2 : (x.id == u) = false := by simp [hx, he]
        simp only [List.filter_cons, h1, List.find?_cons, h2, Bool.false_eq_true, if_false]
        exact ih
      · have h1 : (x.id != id) = true := by simp [hx]
        simp only [List.filter_cons, h1, if_true, List.find?_cons, ih]

/-- The custody projections of one change, for a unit it does not concern. -/
theorem sameCustody_live {p q : Part} (h : SameCustody p q) (u : Nat) :
    q.liveSeq u = p.liveSeq u := by
  have aux : ∀ xs ys : List GameUnit,
      xs.map (fun u => (u.id, u.seq)) = ys.map (fun u => (u.id, u.seq)) →
      (xs.find? fun y => y.id == u).map (·.seq) = (ys.find? fun y => y.id == u).map (·.seq) := by
    intro xs
    induction xs with
    | nil => intro ys h; cases ys with | nil => rfl | cons y ys => simp at h
    | cons x xs ih =>
      intro ys h
      cases ys with
      | nil => simp at h
      | cons y ys =>
        simp only [List.map_cons, List.cons.injEq, Prod.mk.injEq] at h
        simp only [List.find?_cons, h.1.1]
        cases (y.id == u)
        · exact ih ys h.2
        · simp [h.1.2]
  exact aux _ _ h.units

theorem sameCustody_known {p q : Part} (h : SameCustody p q) (u : Nat) : q.seq? u = p.seq? u := by
  simp [Part.seq?, h.known]

theorem seeded_live {ctx : Ctx} {p q : Part} {a : SeedArgs} {u : Nat}
    (h : seeded ctx p a = some q) :
    ((seedUnit ctx p a).id ≠ u → q.liveSeq u = p.liveSeq u ∧
      (q.seq? u).isSome = (p.seq? u).isSome) ∧
    ((seedUnit ctx p a).id = u → p.liveSeq u = none →
      q.liveSeq u = some 0 ∧ (q.seq? u).isSome = true) := by
  unfold seeded at h
  simp only [Option.map_eq_some_iff] at h
  obtain ⟨r, hr, rfl⟩ := h
  have hu := (setWatermark_frame hr).2.2.1
  have hk := setWatermark_known (u := u) hr
  refine ⟨fun hne => ⟨?_, hk.2.2 hne⟩, fun he hn => ⟨?_, ?_⟩⟩
  · simp [Part.liveSeq, Part.unit?, hu, find_insertUnit_ne hne]
  · have : p.units.find? (fun y => y.id == u) = none := by
      simpa [Part.liveSeq, Part.unit?] using hn
    have e := find_insertUnit_eq he _ this
    simp only [Part.liveSeq, Part.unit?, hu, e, Option.map_some]
    rfl
  · have := hk.2.1; rw [he] at this; exact this

theorem exported_live {p q : Part} {id dst height : Nat} {who : AccountId} {e : Export} {u : Nat}
    (h : exportCandidate p id dst who height = some (q, e)) :
    (id ≠ u → q.liveSeq u = p.liveSeq u) ∧
    (id = u → q.liveSeq u = none ∧ ∃ s, p.liveSeq u = some s ∧ e.unit.seq = s + 1 ∧
      e.unit.id = u) ∧ ((p.seq? u).isSome = true → (q.seq? u).isSome = true) ∧ e.unit.id = id ∧
    (id ≠ u → (q.seq? u).isSome = (p.seq? u).isSome) := by
  obtain ⟨x, r, hx, _, _, _, _, he, hr, hq, _⟩ := exportCandidate_eq h
  have hf := exportCandidate_frame h
  obtain ⟨_, _, _, _, _, hunits, _⟩ := hf
  have hid : x.id = id := by simpa using List.find?_some hx
  have hfind := fun u => liveSeq_filter (p := p) (u := u) hunits
  have hk := setWatermark_known (u := u) hr
  refine ⟨fun hne => ?_, fun heq => ⟨?_, x.seq, ?_, ?_, ?_⟩, fun hs => ?_, ?_, fun hne => ?_⟩
  · simp [Part.liveSeq, Part.unit?, hfind, hne]
  · simp [Part.liveSeq, Part.unit?, hfind, heq]
  · rw [Part.liveSeq, ← heq, hx]; rfl
  · rw [he]; rfl
  · rw [he, ← heq, ← hid]; rfl
  · have := hk.1 hs; rw [hq]; exact this
  · rw [he, ← hid]; rfl
  · have := hk.2.2 hne; rw [hq]; exact this

theorem imported_live {p q : Part} {e : Export} {u : Nat} (h : insertImport p e = some q) :
    (e.unit.id ≠ u → q.liveSeq u = p.liveSeq u) ∧
    (e.unit.id = u → p.liveSeq u = none ∧ q.liveSeq u = some e.unit.seq) ∧
    ((p.seq? u).isSome = true → (q.seq? u).isSome = true) ∧
    (e.unit.id ≠ u → (q.seq? u).isSome = (p.seq? u).isSome) := by
  obtain ⟨hn, _, _, hunits, _⟩ := insertImport_frame h
  unfold insertImport at h
  split at h
  · cases h
  simp only [Option.bind_eq_some_iff] at h
  obtain ⟨r, hr, h⟩ := h
  replace h : q.known = r.known := by
    split at h
    · simp only [Option.some.injEq] at h; subst h; rfl
    · cases h
  have hk := setWatermark_known (u := u) hr
  refine ⟨fun hne => ?_, fun he => ⟨?_, ?_⟩, fun hs => ?_, fun hne => ?_⟩
  · simp [Part.liveSeq, Part.unit?, hunits, find_insertUnit_ne hne]
  · rw [Part.liveSeq, ← he, hn]; rfl
  · have : p.units.find? (fun y => y.id == u) = none := by rw [← he]; exact hn
    simp [Part.liveSeq, Part.unit?, hunits, find_insertUnit_eq he _ this]
  · have := hk.1 hs; simpa [Part.seq?, h] using this
  · have := hk.2.2 hne; simpa [Part.seq?, h] using this

end Iroha.Isi.Game.Partition
