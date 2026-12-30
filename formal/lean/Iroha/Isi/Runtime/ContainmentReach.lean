import Iroha.Isi.Runtime.ContainmentFacts

/-! Histories of containment with lease expiry, review, takeover and governed restriction changes;
the unique-active invariant; and a lease that outlives its expiry. -/

namespace Iroha.Isi.Runtime.Containment

/-- `expire_due` on one record: restore every restriction it still holds. -/
def restore (t : Nat → Option Restriction) (es : List Entry) : Nat → Option Restriction := fun d =>
  match es.find? (fun e => e.definition == d) with
  | some e => if t d = some e.imposed then e.previous else t d
  | none => t d

def expire (i : Nat) (r : Record) (s : State) : State :=
  { s with restrictions := restore s.restrictions r.contained
           records := put s.records i (some { r with status := .expired s.height }) }

def Complete (index : List Nat) (s : State) : Prop := ∀ i r, s.records i = some r → i ∈ index

inductive Step (c : Crypto) : World State → World State → Prop
  | contain {w w' index who q es} : Complete index w.fam →
      (contain c index who q es).run w = .ok ((), w') → Step c w w'
  | expire {w : World State} {i r} : w.fam.records i = some r → r.status = .active →
      r.request.leaseUntil ≤ w.fam.nowMs → Step c w { w with fam := expire i r w.fam }
  | review {w : World State} {i r h} : w.fam.records i = some r → r.status = .active →
      Step c w { w with fam := { w.fam with records := put w.fam.records i (some { r with review := some h }) } }
  | resolve {w : World State} {i r h} : w.fam.records i = some r → r.status = .active → held w.fam r = [] →
      Step c w { w with fam := { w.fam with records := put w.fam.records i (some { r with status := .resolved h }) } }
  /-- A later block; governance may change the selection, the restrictions and the panel. -/
  | block {w : World State} {h now t act bs ds p o hooks wires} : w.fam.height ≤ h → w.fam.nowMs ≤ now →
      Step c w { w with fam := { w.fam with height := h, nowMs := now, restrictions := t, active := act,
                                            bindings := bs, definitions := ds, panel := p, orderbooks := o,
                                            sccpVerifiers := hooks, sccpCompletions := wires } }

/-- At most one active containment per incident, stored under its own identity. -/
structure Sound (c : Crypto) (s : State) : Prop where
  own : ∀ i r, s.records i = some r → c.id r.request = i
  single : ∀ i j r t, s.records i = some r → s.records j = some t → r.status = .active →
    t.status = .active → r.request.incident = t.request.incident → i = j

theorem renewing_some {s : State} {index : List Nat} {inc i : Nat} {r : Record}
    (h : renewing s index inc = some (i, r)) :
    s.records i = some r ∧ r.status = .active ∧ r.request.incident = inc := by
  obtain ⟨j, _, hj⟩ := List.exists_of_findSome?_eq_some h
  split at hj
  · split at hj
    · rename_i hr q; cases hj; exact ⟨hr, q⟩
    · cases hj
  · cases hj

theorem renewing_none {s : State} {index : List Nat} {inc : Nat} (cm : Complete index s)
    (h : renewing s index inc = none) (i : Nat) (r : Record) (hr : s.records i = some r)
    (ha : r.status = .active) : r.request.incident ≠ inc := by
  intro e
  have := List.findSome?_eq_none_iff.1 h i (cm i r hr)
  rw [hr] at this
  simp [ha, e] at this

theorem put_case {s : State} {i j : Nat} {x y : Record} (h : put s.records i (some x) j = some y) :
    (j = i ∧ y = x) ∨ (j ≠ i ∧ s.records j = some y) := by
  by_cases e : j = i
  · subst e; rw [put_self] at h; cases h; exact Or.inl ⟨rfl, rfl⟩
  · rw [put_ne e] at h; exact Or.inr ⟨e, h⟩

/-- Changing one record in place, keeping its request and never reviving it, is safe. -/
theorem sound_put {c : Crypto} {s t : State} {i : Nat} {r x : Record} (sd : Sound c s)
    (hr : s.records i = some r) (hq : x.request = r.request) (ha : x.status = .active → r.status = .active)
    (e : t.records = put s.records i (some x)) : Sound c t := by
  have look : ∀ j y, t.records j = some y → ∃ y0, s.records j = some y0 ∧ y.request = y0.request ∧
      (y.status = .active → y0.status = .active) := by
    intro j y h
    rw [e] at h
    rcases put_case h with ⟨rfl, rfl⟩ | ⟨_, h⟩
    · exact ⟨r, hr, hq, ha⟩
    · exact ⟨y, h, rfl, id⟩
  refine ⟨fun j y h => ?_, fun j k y z h1 h2 a1 a2 a3 => ?_⟩
  · obtain ⟨y0, h0, q, _⟩ := look j y h
    rw [q]; exact sd.own _ _ h0
  · obtain ⟨y0, h0, q, a⟩ := look j y h1
    obtain ⟨z0, g0, q', a'⟩ := look k z h2
    exact sd.single _ _ _ _ h0 g0 (a a1) (a' a2) (by rw [← q, ← q', a3])

theorem sound_add {c : Crypto} {s t : State} {x : Record} (sd : Sound c s)
    (alone : ∀ i r, s.records i = some r → r.status = .active → r.request.incident ≠ x.request.incident)
    (e : t.records = put s.records (c.id x.request) (some x)) : Sound c t := by
  refine ⟨fun j y h => ?_, fun j k y z h1 h2 a1 a2 a3 => ?_⟩
  · rw [e] at h
    rcases put_case h with ⟨rfl, rfl⟩ | ⟨_, h⟩
    · rfl
    · exact sd.own _ _ h
  · rw [e] at h1 h2
    rcases put_case h1 with ⟨ej, ey⟩ | ⟨_, g1⟩ <;> rcases put_case h2 with ⟨ek, ez⟩ | ⟨_, g2⟩
    · rw [ej, ek]
    · exact absurd (by rw [← a3, ey]) (alone _ _ g2 a2)
    · exact absurd (by rw [a3, ez]) (alone _ _ g1 a1)
    · exact sd.single _ _ _ _ g1 g2 a1 a2 a3

theorem step_sound {c : Crypto} {w w' : World State} (sd : Sound c w.fam) (st : Step c w w') :
    Sound c w'.fam := by
  cases st with
  | @contain w' index who q es cm h =>
    obtain ⟨_, m⟩ := (contain_ok ..).1 h
    cases hr : renewing w.fam index q.incident with
    | none =>
      rw [hr] at m; obtain ⟨_, rfl⟩ := m
      exact sound_add (x := ⟨q, w.fam.height, w.fam.nowMs, fresh w.fam q, .active, none⟩) sd
        (fun i r h1 h2 => renewing_none cm hr i r h1 h2) rfl
    | some x =>
      obtain ⟨i, r⟩ := x
      rw [hr] at m; obtain ⟨_, rfl⟩ := m
      obtain ⟨hi, ha, hinc⟩ := renewing_some hr
      have mid : Sound c { w.fam with records := put w.fam.records i (some { r with status := .renewed w.fam.height }) } :=
        sound_put (x := { r with status := .renewed w.fam.height }) sd hi rfl (fun h => by cases h) rfl
      refine sound_add (x := ⟨q, w.fam.height, w.fam.nowMs, held w.fam r, .active, r.review⟩) mid ?_ rfl
      intro j t hj ht e
      rcases put_case hj with ⟨rfl, rfl⟩ | ⟨ne, hj⟩
      · cases ht
      · exact ne (sd.single _ _ _ _ hj hi ht ha (by rw [hinc]; exact e))
  | @expire i r h1 h2 _ =>
    exact sound_put (x := { r with status := .expired w.fam.height }) sd h1 rfl (fun h => by cases h) rfl
  | @review i r h h1 h2 => exact sound_put (x := { r with review := some h }) sd h1 rfl (fun _ => h2) rfl
  | @resolve i r h h1 h2 _ =>
    exact sound_put (x := { r with status := .resolved h }) sd h1 rfl (fun h => by cases h) rfl
  | block => exact ⟨sd.own, sd.single⟩

theorem reach_sound {c : Crypto} {w w' : World State} (h : Reach (Step c) w w')
    (sd : Sound c w.fam) : Sound c w'.fam := h.invariant (P := fun w => Sound c w.fam) step_sound sd

theorem contain_sound {c index who q es} {w w' : World State} (sd : Sound c w.fam)
    (cm : Complete index w.fam) (h : (contain c index who q es).run w = .ok ((), w')) : Sound c w'.fam :=
  step_sound sd (.contain cm h)

end Iroha.Isi.Runtime.Containment
