import Iroha.Isi.Runtime.Boundary

/-! The boundary table over all histories: one anchor below every floor, at most two floors, strictly
rising heights, never-falling effective times, and a history boundary that never moves back. -/

namespace Iroha.Isi.Runtime.Boundary

inductive Step (c : Crypto) : World State → World State → Prop
  | ratify {w w' a r ss} : (ratify c a r ss).run w = .ok ((), w') → Step c w w'
  | raise {w w' a f ss} : (raise c a f ss).run w = .ok ((), w') → Step c w w'
  /-- A block boundary: later height and time, longer history, any committee, policy or selection. -/
  | block {w : World State} {h now hashes cm inst keyed pol} : w.fam.height ≤ h → w.fam.nowMs ≤ now →
      Step c w { w with fam := { w.fam with height := h, nowMs := now, hashes := hashes,
                                            committee := cm, installed := inst, keyed := keyed, policy := pol } }

def rising : List Raised → Prop
  | [] => True
  | f :: fs => (∀ g ∈ fs, f.floor.height < g.floor.height ∧ f.effectiveMs ≤ g.effectiveMs) ∧ rising fs

/-- Shape of every reachable table. -/
def Shape (l : List Boundary) : Prop :=
  ∃ (a : Option (Record × List Statement)) (fs : List Raised),
    l = (a.map fun p => Boundary.anchor p.1 p.2).toList ++ fs.map Boundary.floor ∧
    rising fs ∧ fs.length ≤ 2 ∧ ∀ p, a = some p → ∀ f ∈ fs, p.1.height < f.floor.height

theorem filterMap_floors (fs : List Raised) : (fs.map Boundary.floor).filterMap asFloor = fs := by
  induction fs with
  | nil => rfl
  | cons f fs ih => rw [List.map_cons, List.filterMap_cons]; simp only [asFloor, ih]

theorem latest_of {s : State} {a : Option (Record × List Statement)} {fs : List Raised}
    (hi : s.installed = true)
    (h : s.boundaries = (a.map fun p => Boundary.anchor p.1 p.2).toList ++ fs.map Boundary.floor) :
    latest s = fs.getLast? := by
  have e : s.boundaries.filterMap asFloor = fs := by
    rw [h, List.filterMap_append, filterMap_floors]
    cases a <;> simp [asFloor]
  simp [latest, hi, e]

theorem rising_append {fs : List Raised} {g : Raised} (h : rising fs)
    (up : ∀ f ∈ fs, f.floor.height < g.floor.height ∧ f.effectiveMs ≤ g.effectiveMs) :
    rising (fs ++ [g]) := by
  induction fs with
  | nil => exact ⟨(fun _ h => by cases h), trivial⟩
  | cons f fs ih =>
    refine ⟨?_, ih h.2 (fun x hx => up x (List.mem_cons_of_mem _ hx))⟩
    intro x hx
    rcases List.mem_append.1 hx with hx | hx
    · exact h.1 x hx
    · rw [List.mem_singleton.1 hx]; exact up f List.mem_cons_self

theorem rising_last {fs : List Raised} {l : Raised} (h : rising fs) (hl : fs.getLast? = some l) :
    ∀ f ∈ fs, f.floor.height ≤ l.floor.height ∧ f.effectiveMs ≤ l.effectiveMs := by
  induction fs with
  | nil => intro f hf; cases hf
  | cons x xs ih =>
    intro f hf
    cases xs with
    | nil =>
      simp at hl hf; subst hl; subst hf; exact ⟨Nat.le_refl _, Nat.le_refl _⟩
    | cons y ys =>
      have hl' : (y :: ys).getLast? = some l := by simpa using hl
      rcases List.mem_cons.1 hf with rfl | hf
      · have := h.1 y List.mem_cons_self
        have q := ih h.2 hl' y List.mem_cons_self
        omega
      · exact ih h.2 hl' f hf

theorem insert_top {b : Boundary} {l : List Boundary} (h : ∀ x ∈ l, x.height < b.height) :
    insertB b l = l ++ [b] := by
  have h1 : l.filter (fun x => decide (x.height < b.height)) = l := by
    rw [List.filter_eq_self]; intro x hx; simpa using h x hx
  have h2 : l.filter (fun x => decide (b.height < x.height)) = [] := by
    rw [List.filter_eq_nil_iff]; intro x hx; have := h x hx; simp; omega
  simp [insertB, h1, h2]

/-- Floors kept by a raise: those not below the latest one. -/
def kept (fs : List Raised) : List Raised :=
  fs.filter (fun f => !(fs.getLast?).any (fun l => decide (f.floor.height < l.floor.height)))

theorem kept_le {fs : List Raised} (h : rising fs) : (kept fs).length ≤ 1 ∧ rising (kept fs) ∧
    (∀ f ∈ kept fs, f ∈ fs) ∧ (∀ l, fs.getLast? = some l → kept fs = [l]) := by
  induction fs with
  | nil => exact ⟨by simp [kept], trivial, fun _ h => by simp [kept] at h, fun _ h => by simp at h⟩
  | cons x xs ih =>
    cases xs with
    | nil => simp [kept, rising]
    | cons y ys =>
      have hl : (x :: y :: ys).getLast? = (y :: ys).getLast? := by simp
      obtain ⟨l, hl'⟩ : ∃ l, (y :: ys).getLast? = some l := ⟨_, List.getLast?_eq_some_getLast (by simp)⟩
      have xl : x.floor.height < l.floor.height := by
        have := h.1 y List.mem_cons_self
        have q := rising_last h.2 hl' y List.mem_cons_self
        omega
      have e : kept (x :: y :: ys) = kept (y :: ys) := by
        unfold kept
        rw [hl, hl', List.filter_cons]
        simp [xl]
      obtain ⟨i1, i2, i3, i4⟩ := ih h.2
      rw [e]
      exact ⟨i1, i2, fun f hf => List.mem_cons_of_mem _ (i3 f hf), fun q hq => i4 q (by rw [← hl]; exact hq)⟩

/-- The successor table of a raise, written out. -/
theorem raise_table {c : Crypto} {f : Floor} {ss : List Statement} {p : Policy} {w : World State}
    (ok : RaiseOk c f ss p w) {a : Option (Record × List Statement)} {fs : List Raised}
    (h : w.fam.boundaries = (a.map fun q => Boundary.anchor q.1 q.2).toList ++ fs.map Boundary.floor)
    (hr : rising fs) (below : ∀ q, a = some q → ∀ g ∈ fs, q.1.height < g.floor.height) :
    (raiseAfter f ss w.fam).boundaries =
      (a.map fun q => Boundary.anchor q.1 q.2).toList ++
        (kept fs ++ [(⟨f, effective w.fam, ss⟩ : Raised)]).map Boundary.floor ∧
    (∀ q, a = some q → q.1.height < f.height) ∧
    (∀ g ∈ kept fs, g.floor.height < f.height ∧ g.effectiveMs ≤ w.fam.nowMs) := by
  have hi : w.fam.installed = true := by
    have := ok.policy; unfold policyOf at this; split at this
    · assumption
    · cases this
  have hl := latest_of hi h
  have anc : ∀ q, a = some q → q.1.height < f.height := by
    intro q hq
    refine ok.above.2 q.1 ?_
    subst hq; simp [anchorOf, hi, h]
  have flo : ∀ g ∈ kept fs, g.floor.height < f.height ∧ g.effectiveMs ≤ w.fam.nowMs := by
    intro g hg
    have mem := (kept_le hr).2.2.1 g hg
    cases hq : fs.getLast? with
    | none => rw [List.getLast?_eq_none_iff] at hq; subst hq; cases mem
    | some l =>
      have q := rising_last hr hq g mem
      have e1 := ok.above.1 l (by rw [hl, hq])
      have e2 := ok.elapsed l (by rw [hl, hq])
      omega
  refine ⟨?_, anc, flo⟩
  have filt : w.fam.boundaries.filter (fun b => !superseded w.fam b) =
      (a.map fun q => Boundary.anchor q.1 q.2).toList ++ (kept fs).map Boundary.floor := by
    rw [h, List.filter_append]
    congr 1
    · cases a <;> simp [superseded]
    · rw [List.filter_map]
      congr 1
      unfold kept
      congr 1
      funext x
      simp [superseded, hl]
  show insertB _ _ = _
  rw [filt, insert_top]
  · simp
  · intro x hx
    rcases List.mem_append.1 hx with hx | hx
    · cases a with
      | none => cases hx
      | some q => simp at hx; subst hx; exact anc q rfl
    · obtain ⟨g, hg, rfl⟩ := List.mem_map.1 hx
      exact (flo g hg).1

theorem step_shape {c : Crypto} {w w' : World State} (sh : Shape w.fam.boundaries)
    (st : Step c w w') : Shape w'.fam.boundaries := by
  cases st with
  | @ratify w' a r ss h =>
    obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := (ratify_ok ..).1 h
    exact ⟨some (r, ss), [], rfl, trivial, by simp, fun _ _ f hf => by cases hf⟩
  | @raise w' a f ss h =>
    obtain ⟨⟨p, ok⟩, rfl⟩ := (raise_ok ..).1 h
    obtain ⟨a, fs, e, hr, _, below⟩ := sh
    obtain ⟨t, anc, flo⟩ := raise_table ok e hr below
    obtain ⟨k1, k2, k3, _⟩ := kept_le hr
    have he : w.fam.nowMs ≤ effective w.fam := by unfold effective; omega
    refine ⟨a, _, t, rising_append k2 ?_, by simp; omega, ?_⟩
    · intro g hg; have := flo g hg; exact ⟨this.1, by show g.effectiveMs ≤ effective w.fam; omega⟩
    · intro q hq g hg
      rcases List.mem_append.1 hg with hg | hg
      · exact below q hq g (k3 g hg)
      · rw [List.mem_singleton.1 hg]; exact anc q hq
  | block => exact sh

theorem reach_shape {c : Crypto} {w w' : World State} (h : Reach (Step c) w w')
    (sh : Shape w.fam.boundaries) : Shape w'.fam.boundaries :=
  h.invariant (P := fun w => Shape w.fam.boundaries) step_shape sh

theorem shape_empty : Shape [] := ⟨none, [], rfl, trivial, by simp, fun _ h => by cases h⟩

theorem ratify_shape {c a r ss} {w w' : World State} (sh : Shape w.fam.boundaries)
    (h : (ratify c a r ss).run w = .ok ((), w')) : Shape w'.fam.boundaries := step_shape sh (.ratify h)
theorem raise_shape {c a f ss} {w w' : World State} (sh : Shape w.fam.boundaries)
    (h : (raise c a f ss).run w = .ok ((), w')) : Shape w'.fam.boundaries := step_shape sh (.raise h)

end Iroha.Isi.Runtime.Boundary
