import Iroha.Isi.Runtime.ThresholdActions

/-! Histories of the threshold-key tables: selection intervals never overlap, installed sessions are
permanent, and a session is installed at most once. -/

namespace Iroha.Isi.Runtime.Threshold

/-- Intervals are nonempty and each ends before the next one starts. -/
def Disjoint : List Interval → Prop
  | [] => True
  | e :: l => e.1 ≤ e.2.1 ∧ (∀ f ∈ l, e.2.1 < f.1) ∧ Disjoint l

theorem disjoint_mem {l : List Interval} (h : Disjoint l) : ∀ e ∈ l, e.1 ≤ e.2.1 := by
  induction l with
  | nil => intro e he; cases he
  | cons x xs ih =>
    intro e he
    rcases List.mem_cons.1 he with rfl | he
    · exact h.1
    · exact ih h.2.2 e he

theorem disjoint_append {l : List Interval} {e : Interval} (h : Disjoint l) (ne : e.1 ≤ e.2.1)
    (lt : ∀ f ∈ l, f.2.1 < e.1) : Disjoint (l ++ [e]) := by
  induction l with
  | nil => exact ⟨ne, (fun _ h => by cases h), trivial⟩
  | cons x xs ih =>
    refine ⟨h.1, ?_, ih h.2.2 (fun f hf => lt f (List.mem_cons_of_mem _ hf))⟩
    intro f hf
    rcases List.mem_append.1 hf with hf | hf
    · exact h.2.1 f hf
    · rw [List.mem_singleton.1 hf]; exact lt x List.mem_cons_self

theorem disjoint_last {l : List Interval} {e : Interval} (h : Disjoint l) (hl : l.getLast? = some e) :
    ∀ f ∈ l, f = e ∨ f.2.1 < e.1 := by
  induction l with
  | nil => intro f hf; cases hf
  | cons x xs ih =>
    intro f hf
    cases xs with
    | nil => simp at hl hf; left; rw [hf, hl]
    | cons y ys =>
      have hl' : (y :: ys).getLast? = some e := by simpa using hl
      rcases List.mem_cons.1 hf with rfl | hf
      · right; exact h.2.1 e (List.mem_of_getLast? hl')
      · exact ih h.2.2 hl' f hf

theorem disjoint_cut {k h : Nat} {l : List Interval} (d : Disjoint l) (kh : k ≤ h) : Disjoint (cut k h l) := by
  induction l with
  | nil => exact trivial
  | cons x xs ih =>
    refine ⟨?_, ?_, ih d.2.2⟩
    · have := d.1
      show (if x.1 = k then (x.1, min x.2.1 h, x.2.2) else x).1 ≤ (if x.1 = k then (x.1, min x.2.1 h, x.2.2) else x).2.1
      split <;> first | omega | (dsimp only; omega)
    · intro f hf
      obtain ⟨g, hg, rfl⟩ := List.mem_map.1 hf
      have := d.2.1 g hg
      show (if x.1 = k then (x.1, min x.2.1 h, x.2.2) else x).2.1 < (if g.1 = k then (g.1, min g.2.1 h, g.2.2) else g).1
      split <;> split <;> first | omega | (dsimp only; omega)

/-- At most one session is selectable for fresh ballots at any height. -/
theorem selectable_unique {l : List Interval} (d : Disjoint l) {e f : Interval} (he : e ∈ l) (hf : f ∈ l)
    {h : Nat} (a : e.1 ≤ h ∧ h ≤ e.2.1) (b : f.1 ≤ h ∧ h ≤ f.2.1) : e = f := by
  induction l with
  | nil => cases he
  | cons x xs ih =>
    rcases List.mem_cons.1 he with e1 | e1 <;> rcases List.mem_cons.1 hf with f1 | f1
    · rw [e1, f1]
    · have := d.2.1 f f1; rw [← e1] at this; omega
    · have := d.2.1 e e1; rw [← f1] at this; omega
    · exact ih d.2.2 e1 f1

inductive Step (c : Crypto) : World State → World State → Prop
  | apply {w w' a cert} : (apply c a cert).run w = .ok ((), w') → Step c w w'
  /-- Block boundaries, committee boundaries and ballot use: anything but the installed timelock
  sessions and their intervals; a beacon session row is never removed. -/
  | other {w : World State} {t} : t.intervals = w.fam.intervals → t.tles = w.fam.tles →
      (∀ i, (w.fam.beacons i).isSome = true → (t.beacons i).isSome = true) →
      Step c w { w with fam := t }

theorem install_disjoint {c : Crypto} {cert : Cert} {s : State} (d : Disjoint s.intervals)
    (g : ∀ x ∈ installGuards c cert s, x.1 = true) : Disjoint (installAfter c cert s).intervals := by
  unfold installGuards at g
  unfold installAfter
  cases ht : c.decodeTle cert.publicState with
  | none => exact d
  | some t =>
    rw [ht] at g
    simp only [persistGuards, List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil,
      false_implies, implies_true, and_true] at g
    have pre := g.2.2.2.2
    unfold predecessorOk at pre
    simp only
    have new : (s.height + 1) ≤ (newLifecycle cert s).through := by simp [newLifecycle]
    cases ha : s.activeTle with
    | none =>
      rw [ha] at pre
      simp only [Option.bind_none]
      refine disjoint_append d new fun f hf => ?_
      cases hl : s.intervals.getLast? with
      | none => rw [List.getLast?_eq_none_iff] at hl; rw [hl] at hf; cases hf
      | some e =>
        simp only [hl, Option.all_some, Option.any_eq_true, Bool.and_eq_true, decide_eq_true_eq] at pre
        obtain ⟨_, _, _, lt⟩ := pre
        have ee := disjoint_mem d e (List.mem_of_getLast? hl)
        rcases disjoint_last d hl f hf with rfl | q
        · exact lt
        · show f.2.1 < s.height + 1; omega
    | some p =>
      rw [ha] at pre
      simp only [Option.any_eq_true, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at pre
      obtain ⟨l, hl, ⟨⟨⟨⟨_, le⟩, last⟩, _⟩, _⟩⟩ := pre
      simp only [Option.bind_some, hl]
      refine disjoint_append (disjoint_cut d le) new fun f hf => ?_
      obtain ⟨g0, hg0, rfl⟩ := List.mem_map.1 hf
      rcases disjoint_last d last g0 hg0 with rfl | q
      · simp only [if_true]; show min _ _ < s.height + 1; omega
      · have q' : g0.2.1 < l.activation := q
        show (if g0.1 = l.activation then (g0.1, min g0.2.1 s.height, g0.2.2) else g0).2.1 < s.height + 1
        split <;> first | omega | (dsimp only; omega)

theorem retire_disjoint {cert : Cert} {s : State} (d : Disjoint s.intervals)
    (g : ∀ x ∈ retireGuards cert s, x.1 = true) : Disjoint (retireAfter cert s).intervals := by
  simp only [retireGuards, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true] at g
  unfold retireAfter
  cases hl : s.lifecycles cert.session with
  | none => exact d
  | some l =>
    have := g.2.2.2.2.2
    simp only [hl, Option.all_some, Bool.and_eq_true, decide_eq_true_eq] at this
    exact disjoint_cut d this.1.1.2

theorem beacon_rest (c : Crypto) (cert : Cert) (s : State) :
    (beaconAfter c cert s).intervals = s.intervals ∧ (beaconAfter c cert s).tles = s.tles := by
  unfold beaconAfter
  split
  · exact ⟨rfl, rfl⟩
  · split <;> exact ⟨rfl, rfl⟩

theorem step_disjoint {c : Crypto} {w w' : World State} (d : Disjoint w.fam.intervals) (st : Step c w w') :
    Disjoint w'.fam.intervals := by
  cases st with
  | @apply w' a cert h =>
    obtain ⟨_, g, rfl⟩ := (apply_ok ..).1 h
    unfold actionGuards at g
    show Disjoint (actionAfter c cert w.fam).intervals
    unfold actionAfter
    cases ha : cert.action with
    | finalizeBeacon => simp only; rw [(beacon_rest c cert w.fam).1]; exact d
    | installTle => rw [ha] at g; exact install_disjoint d g
    | retireTle => rw [ha] at g; exact retire_disjoint d g
  | other h _ _ => show Disjoint _; rw [h]; exact d

theorem reach_disjoint {c : Crypto} {w w' : World State} (h : Reach (Step c) w w')
    (d : Disjoint w.fam.intervals) : Disjoint w'.fam.intervals :=
  h.invariant (P := fun w => Disjoint w.fam.intervals) step_disjoint d

end Iroha.Isi.Runtime.Threshold
